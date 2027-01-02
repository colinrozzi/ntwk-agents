//! The one-shot commands, as a script runs them: the built binary, a process each, against a runner
//! whose tmux is on a socket of the test's own. Everything they'd share with yours (homes, keys,
//! the peers folder) is in a folder of the test's, and `claude` is a script of the test's.

use std::collections::BTreeSet;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};

use ntwk_agents::{App, Options, RunnerOptions};
use serde_json::Value;

/// A tmux server of the test's own: gone, with its socket file, however the test ends
struct Server(String);

impl Drop for Server {
    fn drop(&mut self) {
        let path = Command::new("tmux").args(["-L", &self.0, "display-message", "-p", "#{socket_path}"]).output();
        let _ = Command::new("tmux").args(["-L", &self.0, "kill-server"]).output();
        if let Ok(out) = path {
            let path = String::from_utf8_lossy(&out.stdout).trim().to_string();
            if path.ends_with(&self.0) {
                let _ = std::fs::remove_file(path);
            }
        }
    }
}

struct World {
    dir: tempfile::TempDir,
    socket: String,
    _server: Server,
}

/// A process that's stopped however the test ends
struct Kill(Child);

impl Drop for Kill {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// Put a claude first in this process's PATH that says what it was given (in its worktree's own part of .git, so it's no
/// work of its own), and stays: no test starts
/// a real one. An agent gets the PATH of the tmux client that starts it, so the runner's, which
/// runs in this process
fn stand_in_claude() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        let bin = Path::new(env!("CARGO_TARGET_TMPDIR")).join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        std::fs::write(bin.join("claude"), "#!/bin/sh\nprintf '%s\\n' \"$@\" > \"$(git rev-parse --git-dir)/claude-args\"\nexec sleep 300\n").unwrap();
        std::fs::set_permissions(bin.join("claude"), std::fs::Permissions::from_mode(0o755)).unwrap();
        std::env::set_var("PATH", format!("{}:{}", bin.display(), std::env::var("PATH").unwrap()));
    });
}

impl World {
    fn new(test: &str) -> World {
        stand_in_claude();
        let dir = tempfile::tempdir().unwrap();
        let socket = format!("ntwk-agents-test-{}-{test}", std::process::id());
        let server = Server(socket.clone());
        assert!(Command::new("tmux").args(["-L", &socket, "new-session", "-d", "-s", "decoy", "sleep", "600"]).status().unwrap().success());
        World { dir, socket, _server: server }
    }

    fn at(&self, p: &str) -> PathBuf {
        self.dir.path().canonicalize().unwrap().join(p)
    }

    /// A repo for agents to work on
    fn repo(&self) -> String {
        let at = self.at("src/one");
        if at.exists() { at.to_string_lossy().into_owned() } else { repo(&at) }
    }

    /// What its runner goes by
    fn set(&self, toml: &str) {
        std::fs::create_dir_all(self.at(".config/ntwk-agents")).unwrap();
        std::fs::write(self.at(".config/ntwk-agents/runner.toml"), toml).unwrap();
    }

    async fn runner(&self) -> App {
        self.runner_as("test", "keys").await
    }

    async fn runner_as(&self, name: &str, keys: &str) -> App {
        App::run(Options {
            home: self.at(&format!("runner-{name}")),
            keys: self.at(keys),
            sync: ntwk_syncer::free_address().unwrap(),
            runner: Some(RunnerOptions { name: name.into(), socket: Some(self.socket.clone()), home: Some(self.at("")), ..RunnerOptions::default() }),
            peers_dir: Some(self.at("peers/agents")),
            as_coordinator: false,
            controller: None,
        })
        .await
        .unwrap()
    }

    fn command(&self, args: &[&str]) -> Command {
        let mut c = Command::new(env!("CARGO_BIN_EXE_ntwk-agents"));
        c.args(args).env("NTWK_AGENTS_HOME", self.at("front")).env("NTWK_KEYS", self.at("keys")).env("NTWK_PEERS", self.at("peers"));
        c.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
        c
    }

    /// Run a command to its end, with longer than its own minute: a debug build takes seconds to
    /// start, and many times that with every test at once
    async fn cmd(&self, args: &[&str]) -> Output {
        self.start(args).await
    }

    /// The same, on its way already: several of these run at once
    fn start(&self, args: &[&str]) -> impl std::future::Future<Output = Output> + 'static {
        let mut all = vec![args[0], "--timeout", "300"];
        all.extend(&args[1..]);
        finish(self.command(&all).spawn().unwrap())
    }

    /// Run a command that should succeed: its stdout
    async fn ok(&self, args: &[&str]) -> String {
        let o = self.cmd(args).await;
        assert!(o.status.success(), "{args:?}: {o:?}");
        out(&o)
    }

    async fn json(&self, command: &str) -> Vec<Value> {
        serde_json::from_str(&self.ok(&[command, "--json"]).await).unwrap()
    }

    fn has(&self, session: &str) -> bool {
        Command::new("tmux").args(["-L", &self.socket, "has-session", "-t", &format!("={session}")]).stderr(Stdio::null()).status().unwrap().success()
    }
}

async fn finish(c: Child) -> Output {
    tokio::task::spawn_blocking(move || c.wait_with_output().unwrap()).await.unwrap()
}

fn out(o: &Output) -> String {
    String::from_utf8_lossy(&o.stdout).trim().to_string()
}

fn err(o: &Output) -> String {
    String::from_utf8_lossy(&o.stderr).trim().to_string()
}

/// The session in an attach line, which is all `work` prints
fn session(line: &str) -> &str {
    let s = line.strip_prefix("tmux attach -t ").unwrap_or_else(|| panic!("not an attach line: {line}"));
    assert!(!s.contains(char::is_whitespace), "{line}");
    s
}

fn git(dir: &Path, args: &[&str]) -> String {
    let o = Command::new("git").args(["-c", "user.name=test", "-c", "user.email=test@example.com", "-c", "init.defaultBranch=main", "-C"]).arg(dir).args(args).output().unwrap();
    assert!(o.status.success(), "git {args:?}: {}", err(&o));
    out(&o)
}

fn repo(dir: &Path) -> String {
    std::fs::create_dir_all(dir).unwrap();
    git(dir, &["init", "-q"]);
    std::fs::write(dir.join("a.txt"), "a").unwrap();
    git(dir, &["add", "."]);
    git(dir, &["commit", "-qm", "first"]);
    dir.to_string_lossy().into_owned()
}

/// What the stand-in claude was given, once it's all there
async fn given(w: &World, line: &str) -> String {
    let tree = w.at("src/.agents").join(session(line)).join("one");
    let args = PathBuf::from(git(&tree, &["rev-parse", "--absolute-git-dir"])).join("claude-args");
    for _ in 0..200 {
        if let Some(a) = std::fs::read_to_string(&args).ok().filter(|a| a.ends_with('\n')) {
            return a;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    panic!("no {}", args.display());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_agent_from_start_to_stop() {
    let w = World::new("one");
    let _r = w.runner().await;
    let runners = w.json("runners").await;
    assert_eq!(runners.len(), 1);
    assert_eq!(runners[0]["name"], "test");

    let line = w.ok(&["work", "--host", "--name", "sleeper", &w.repo(), "sleep a while"]).await;
    let s = session(&line);
    assert!(w.has(s), "it's running by the time the command is back");

    let agents = w.json("ls").await;
    assert_eq!(agents.len(), 1);
    let a = &agents[0];
    assert_eq!((&a["name"], &a["status"], &a["session"], &a["prompt"]), (&"sleeper".into(), &"running".into(), &s.into(), &"sleep a while".into()));
    assert_eq!(a["runner"], runners[0]["key"]);
    assert!(w.ok(&["ls"]).await.contains(&line), "and the table says how to attach");

    assert_eq!(w.ok(&["stop", "sleeper"]).await, "ended: stopped; workspace removed");
    assert!(!w.has(s) && !w.at("src/.agents").join(s).exists(), "it's gone by the time the command is back, and its workspace");
    assert_eq!(w.json("ls").await[0]["status"], "ended");
    // stopping it again has nothing to do, by its session's name too
    assert_eq!(w.ok(&["stop", s]).await, "ended: stopped; workspace removed");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn with_no_command_it_says_how_it_is_used_and_what_went_is_gone() {
    let w = World::new("usage");
    let o = finish(w.command(&[]).spawn().unwrap()).await;
    assert_eq!(o.status.code(), Some(0));
    assert!(out(&o).starts_with("usage: ntwk-agents <command>") && out(&o).contains("theater#12"), "{o:?}");
    for gone in ["start", "run", "clean", "migrate", "cli"] {
        let o = finish(w.command(&[gone, "x"]).spawn().unwrap()).await;
        assert_eq!(o.status.code(), Some(1));
        assert!(err(&o).starts_with(&format!("ntwk-agents: no command {gone}\nusage: ")), "{o:?}");
    }
    assert!(!w.at("front").exists(), "nothing was started for it");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn failures_say_why_and_exit_so() {
    let w = World::new("fail");
    let _r = w.runner().await;
    let o = w.cmd(&["work", "--host", "--name", "lost", "/no/such/dir/anywhere"]).await;
    assert_eq!(o.status.code(), Some(1));
    assert!(err(&o).contains("lost ended: couldn't make its workspace: anywhere: ") && err(&o).contains("/no/such/dir/anywhere"), "{o:?}");
    assert_eq!(out(&o), "");
    // there's nothing of it to remove, which is as it should be
    assert!(w.ok(&["stop", "lost"]).await.starts_with("ended: couldn't make its workspace"));

    for args in [&["stop", "nobody"][..], &["resume", "nobody"], &["resume", "lost"], &["work", "--runner", "nobody", "one"]] {
        let o = w.cmd(args).await;
        assert_eq!(o.status.code(), Some(1), "{args:?}: {o:?}");
    }
    let o = w.cmd(&["work", "--name", "x"]).await;
    assert_eq!(o.status.code(), Some(2));
    // what was wrong, and how that command is used, not all of them
    assert!(err(&o).starts_with("ntwk-agents: work: no <target>: a repo to work on\nusage:\n  ntwk-agents work [") && !err(&o).contains("controller"), "{o:?}");

    // in a container, unless it's said that it isn't: this runner has none
    let o = w.cmd(&["work", &w.repo()]).await;
    assert!(err(&o).contains("couldn't make its container: this runner runs no agents in containers"), "{o:?}");
    assert_eq!(w.json("ls").await.iter().filter(|a| a["container"] == true).count(), 1);
    let left = std::fs::read_dir(w.at("src/.agents")).map_or(0, |d| d.count());
    assert_eq!((left, git(&w.at("src/one"), &["branch", "--list", "agent/*"])), (0, String::new()), "nothing is left of what never began");

    // two of a name: neither is stopped on a guess
    let twin = ["work", "--host", "--name", "twin", &w.repo()];
    let (a, b) = (w.ok(&twin).await, w.ok(&twin).await);
    let o = w.cmd(&["stop", "twin"]).await;
    assert_eq!(o.status.code(), Some(1));
    assert!(err(&o).contains("more than one agent twin"), "{o:?}");
    w.ok(&["stop", session(&a)]).await;
    assert!(w.has(session(&b)));
    w.ok(&["stop", "twin"]).await;
    assert!(!w.has(session(&b)));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn with_no_runner_a_start_times_out_and_is_not_left_to_happen_later() {
    let w = World::new("alone");
    let o = w.cmd(&["work", "--timeout", "45", "--host", "--name", "ghost", &w.repo()]).await;
    assert_eq!(o.status.code(), Some(124), "{o:?}");
    assert!(err(&o).contains("timed out after 45s: no runner is up here"), "{o:?}");

    // ls says what it knows, and that no one is there
    let o = w.cmd(&["ls", "--json"]).await;
    assert_eq!((o.status.code(), out(&o).as_str()), (Some(0), "[]"));
    assert!(err(&o).contains("no runner is up here"), "{o:?}");

    let _r = w.runner().await;
    assert!(w.json("ls").await.is_empty(), "nothing waited for the runner");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn stop_keeps_work_that_would_be_lost_until_it_is_pushed_or_forced() {
    let w = World::new("work");
    let _r = w.runner().await;
    let (one, two) = (w.repo(), repo(&w.at("src/two")));
    git(&w.at("src"), &["init", "-q", "--bare", "remote"]);
    git(Path::new(&one), &["remote", "add", "origin", &w.at("src/remote").to_string_lossy()]);
    let line = w.ok(&["work", "--host", "--name", "maker", &one, &format!("{two}@main"), "fix the test"]).await;
    let ws = w.at("src/.agents").join(session(&line));
    assert!(ws.join("two/a.txt").exists());
    // the test's claude got the prompt, as one argument
    assert_eq!(given(&w, &line).await.lines().last(), Some("fix the test"));
    assert!(w.ok(&["ls"]).await.contains(" one,two@main  "));

    // kept, each time it's asked, as there's work in it: that's no failure, and it says where
    std::fs::write(ws.join("one/b.txt"), "b").unwrap();
    for why in ["uncommitted changes in one", "1 commit in one on no remote"] {
        let o = w.cmd(&["stop", "maker"]).await;
        assert_eq!(o.status.code(), Some(0), "{o:?}");
        assert_eq!(out(&o), format!("ended: stopped; workspace kept: {why}, in {} on agent/{}", ws.display(), session(&line)));
        assert!(err(&o).contains(&format!("`ntwk-agents stop --force {}` does as it is", session(&line))), "{o:?}");
        assert!(ws.join("one/b.txt").exists());
        git(&ws.join("one"), &["add", "."]);
        if why.starts_with("uncommitted") {
            git(&ws.join("one"), &["commit", "-qm", "b"]);
        }
    }
    git(&ws.join("one"), &["push", "-q", "origin", "HEAD:mine"]);
    assert_eq!(w.ok(&["stop", "maker"]).await, "ended: stopped; workspace removed");
    assert!(!ws.exists());

    // forced, by several at once: each gets its answer
    let line = w.ok(&["work", "--host", "--name", "forced", &one]).await;
    let ws = w.at("src/.agents").join(session(&line));
    std::fs::write(ws.join("one/b.txt"), "b").unwrap();
    let all: Vec<_> = (0..4).map(|_| tokio::spawn(w.start(&["stop", "--force", "forced"]))).collect();
    for c in all {
        let o = c.await.unwrap();
        assert!(o.status.success(), "{o:?}");
        assert_eq!(out(&o), "ended: stopped; workspace removed");
    }
    assert!(!ws.exists());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn stop_keeps_commits_that_the_agent_has_left_on_its_branch() {
    let w = World::new("left");
    let _r = w.runner().await;
    let one = w.repo();
    let line = w.ok(&["work", "--host", "--name", "leaver", &one]).await;
    let tree = w.at("src/.agents").join(session(&line)).join("one");
    let kept = async |why: &str| {
        let said = w.ok(&["stop", "leaver"]).await;
        assert!(said.contains(&format!("workspace kept: {why}, in ")), "{said}");
    };
    git(&tree, &["commit", "-q", "--allow-empty", "-m", "work"]);
    let work = git(&tree, &["rev-parse", "HEAD"]);
    // on no branch, then on another, and then on one with no commit yet
    git(&tree, &["checkout", "-q", "--detach", "HEAD~1"]);
    kept("1 commit in one on no remote").await;
    git(&tree, &["checkout", "-q", "-b", "other"]);
    kept("1 commit in one on no remote").await;
    git(&tree, &["checkout", "-q", "--orphan", "anew"]);
    git(&tree, &["rm", "-rqf", "."]);
    kept("1 commit in one on no remote").await;
    assert_eq!(git(Path::new(&one), &["rev-parse", &format!("agent/{}", session(&line))]), work);

    // once another branch has it, it can go
    git(Path::new(&one), &["branch", "saved", &work]);
    assert_eq!(w.ok(&["stop", "leaver"]).await, "ended: stopped; workspace removed");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_agent_with_much_to_know_of_its_workspace_runs_and_stops() {
    let w = World::new("long");
    let _r = w.runner().await;
    // forks' PRs, each with its path in what's said of it. (Of two bytes a letter: it may be cut between letters only)
    let src = w.at(&"é".repeat(100));
    let all: Vec<String> = (0..6).map(|i| repo(&src.join(format!("r{i}")))).collect();
    for r in &all {
        // (a folder may be its own origin)
        git(Path::new(r), &["update-ref", "refs/pull/1/head", &git(Path::new(r), &["commit-tree", "-m", "PR", "main^{tree}"])]);
        git(Path::new(r), &["remote", "add", "origin", r]);
    }
    let targets: Vec<String> = all.iter().map(|r| format!("{r}#1")).collect();
    let line = w.ok(&[&["work", "--host", "--name", "many"][..], &targets.iter().map(|t| t.as_str()).collect::<Vec<_>>()].concat()).await;
    let note = w.json("ls").await[0]["workspace_note"].as_str().unwrap().to_string();
    assert!(note.starts_with(&format!("{}: origin has no branch", targets[0])) && note.ends_with(" ... (cut: there is more)"), "{note}");
    assert!((990..=1024).contains(&note.len()), "{}", note.len());
    assert_eq!(w.ok(&["stop", "many"]).await, "ended: stopped; workspace removed");
    assert!(!w.has(session(&line)));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_repo_goes_by_its_name_on_the_runner() {
    let w = World::new("names");
    let _r = w.runner().await;
    let one = w.repo();
    let host = |name: &'static str, target: &'static str| ["work", "--host", "--name", name, target];
    let refused = async |target, says: &str| {
        let o = w.cmd(&host("x", target)).await;
        assert!(o.status.code() == Some(1) && err(&o).contains(says), "{target}: {o:?}");
    };
    refused("one", "no repo one on test: ~/.config/ntwk-agents/runner.toml there doesn't say what folders they're in").await;
    w.set("repos = [\"~/src\", \"~/other\"]\n");
    refused("fix", &format!("no repo fix on test, in {0}/src or {0}/other. (A prompt is one argument", w.at("").display().to_string().trim_end_matches('/'))).await;
    std::fs::create_dir_all(w.at("src/plain")).unwrap();
    refused("plain", "no repo plain on test").await;

    // named by its repo, if not otherwise; from a base, if it says one
    git(Path::new(&one), &["branch", "older"]);
    git(Path::new(&one), &["commit", "-q", "--allow-empty", "-m", "second"]);
    let line = w.ok(&["work", "--host", "one@older", "hi there"]).await;
    let a = w.json("ls").await.into_iter().find(|a| a["status"] == "running").unwrap();
    assert_eq!((&a["name"], &a["repos"], &a["session"]), (&"one".into(), &serde_json::json!(["one@older"]), &session(&line).into()));
    let ws = PathBuf::from(a["workspace"].as_str().unwrap());
    assert_eq!(ws, w.at("src/.agents").join(session(&line)));
    assert_eq!(git(&ws.join("one"), &["log", "--format=%s"]), "first");

    // what a name leads to was settled at its start: another of that name by now changes nothing for it
    repo(&w.at("other/one"));
    refused("one", "more than one repo one on test: give the path of one, ").await;
    w.set("repos = [\"~/other\"]\n");
    assert_eq!(w.ok(&["stop", session(&line)]).await, "ended: stopped; workspace removed");
    assert!(!ws.exists());
    assert_eq!(git(Path::new(&one), &["branch", "--list", "agent/*"]), "", "its branch went where it was made");
    assert_eq!(git(Path::new(&one), &["worktree", "list"]).lines().count(), 1);
}

/// A repo with a remote that has PRs: 1, whose branch is fix; 2, of a fork: on no branch; 3, whose branch has another
/// beside it; and 4, which was merged as it was, and its branch removed
fn with_prs(w: &World) -> PathBuf {
    let one = PathBuf::from(w.repo());
    git(&w.at("src"), &["init", "-q", "--bare", "remote"]);
    git(&one, &["remote", "add", "origin", &w.at("src/remote").to_string_lossy()]);
    git(&one, &["push", "-q", "origin", "main", "main:refs/pull/4/head"]);
    for (n, to) in [(1, &["fix"][..]), (2, &[]), (3, &["this", "that"])] {
        git(&one, &["checkout", "-q", "--detach", "main"]);
        git(&one, &["commit", "-q", "--allow-empty", "-m", &format!("PR {n}")]);
        let to: Vec<String> = to.iter().map(|b| format!("HEAD:refs/heads/{b}")).chain([format!("HEAD:refs/pull/{n}/head")]).collect();
        git(&one, &[&["push", "-q", "origin"][..], &to.iter().map(|t| t.as_str()).collect::<Vec<_>>()].concat());
    }
    git(&one, &["checkout", "-q", "main"]);
    // as on another machine: this one has heard of none of them
    for b in ["fix", "this", "that"] {
        git(&one, &["update-ref", "-d", &format!("refs/remotes/origin/{b}")]);
    }
    one
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_pr_is_checked_out_and_a_push_goes_to_its_branch() {
    let w = World::new("pr");
    let _r = w.runner().await;
    let one = with_prs(&w);
    w.set("repos = [\"~/src\"]\n");
    // whoever made it has its branch in a worktree of the same repo
    git(&one, &["fetch", "-q", "origin", "fix"]);
    git(&one, &["worktree", "add", "-q", "-b", "fix", &w.at("src/theirs").to_string_lossy(), "FETCH_HEAD"]);

    let o = w.cmd(&["work", "--host", "--name", "fixer", "one#1", "see to it"]).await;
    let note = "one#1: a plain `git push` there goes to origin's branch fix. It's taken for the PR's";
    assert!(o.status.success() && err(&o).contains(note), "{o:?}");
    assert!(given(&w, &out(&o)).await.contains(&format!("\nsee to it\n\n{note}")));
    let tree = w.at("src/.agents").join(session(&out(&o))).join("one");
    assert_eq!(git(&tree, &["log", "-1", "--format=%s"]), "PR 1");
    assert!(w.ok(&["ls"]).await.contains(" one#1  "));
    git(&tree, &["commit", "-q", "--allow-empty", "-m", "seen to"]);
    assert!(w.ok(&["stop", "fixer"]).await.contains("kept: 1 commit in one on no remote"));
    git(&tree, &["push", "-q"]);
    assert_eq!(git(&w.at("src/remote"), &["log", "-1", "--format=%s", "fix"]), "seen to");
    assert!(git(&one, &["config", "--default", "simple", "push.default"]) == "simple", "the repo's other worktrees push as they did");
    assert_eq!(w.ok(&["stop", "fixer"]).await, "ended: stopped; workspace removed");

    // ones with no branch to push to say so, to whoever asks and to the agent. Untouched, they're no work to be lost
    for (pr, why) in [("one#2", "origin has no branch of its own for it"), ("one#3", "2 branches of origin are at its commit (that, this)"), ("one#4", "origin has no branch of its own")] {
        let o = w.cmd(&["work", "--host", "--name", "reviewer", pr, "review it"]).await;
        assert!(o.status.success(), "{o:?}");
        let note = format!("{pr}: {why}");
        assert!(err(&o).contains(&note), "{o:?}");
        assert!(given(&w, &out(&o)).await.contains(&format!("\nreview it\n\n{note}")), "{pr}");
        let a = w.json("ls").await.into_iter().find(|a| a["status"] == "running").unwrap();
        assert!(a["workspace_note"].as_str().unwrap().starts_with(&note), "it's on record: {a}");
        // also once the PR is gone, and what the repo had of origin is pruned
        git(&w.at("src/remote"), &["update-ref", "-d", &format!("refs/pull/{}/head", &pr[4..])]);
        git(&one, &["fetch", "-q", "--prune", "origin"]);
        assert_eq!(w.ok(&["stop", session(&out(&o))]).await, "ended: stopped; workspace removed", "{pr}");
    }
    // a branch that isn't the PR's may be the only one at its commit: so it's said which a push goes to. Two are too many,
    // also if one is origin's default
    git(&one, &["push", "-q", "origin", &format!("{}:refs/pull/5/head", git(&one, &["commit-tree", "-p", "main", "-m", "PR 5", "main^{tree}"]))]);
    git(&w.at("src/remote"), &["update-ref", "refs/heads/stacked", "refs/pull/5/head"]);
    let o = w.cmd(&["work", "--host", "--name", "stacker", "one#5"]).await;
    assert!(err(&o).contains("one#5: a plain `git push` there goes to origin's branch stacked. "), "{o:?}");
    w.ok(&["stop", "stacker"]).await;
    git(&w.at("src/remote"), &["update-ref", "refs/pull/6/head", "main"]);
    git(&w.at("src/remote"), &["update-ref", "refs/heads/beside", "main"]);
    let o = w.cmd(&["work", "--host", "--name", "merged", "one#6"]).await;
    assert!(err(&o).contains("one#6: 2 branches of origin are at its commit (beside, main), so a plain `git push` there goes nowhere"), "{o:?}");
    let tree = w.at("src/.agents").join(session(&out(&o))).join("one");
    git(&tree, &["commit", "-q", "--allow-empty", "-m", "more"]);
    let push = Command::new("git").arg("-C").arg(&tree).args(["push", "-q"]).output().unwrap();
    assert!(!push.status.success(), "{push:?}");
    w.ok(&["stop", "--force", "merged"]).await;

    assert_eq!(git(&one, &["for-each-ref", "refs/remotes/pull", "refs/heads/agent"]), "", "nothing is left of them");

    let o = w.cmd(&["work", "--host", "one#9"]).await;
    assert!(err(&o).contains("couldn't make its workspace: one: origin has no PR 9"), "{o:?}");
    // the first was made, and the second can't be: neither is left
    repo(&w.at("src/two"));
    let o = w.cmd(&["work", "--host", "two", "one#9"]).await;
    assert!(err(&o).contains("origin has no PR 9"), "{o:?}");
    assert_eq!(std::fs::read_dir(w.at("src/.agents")).unwrap().count(), 0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn many_at_once_keep_stores_of_their_own() {
    let w = World::new("many");
    let _r = w.runner().await;
    let n = 6;
    let one = w.repo();
    for round in 0..2 {
        let all: Vec<_> = (0..n).map(|i| tokio::spawn(w.start(&["work", "--host", "--name", &format!("a{round}{i}"), &one]))).collect();
        for c in all {
            let o = c.await.unwrap();
            assert!(o.status.success(), "{o:?}");
            assert!(w.has(session(&out(&o))), "{o:?}");
        }
    }
    let names: BTreeSet<String> = w.json("ls").await.iter().map(|a| a["name"].as_str().unwrap().to_string()).collect();
    assert_eq!(names.len(), 2 * n);

    // every store holds each of its events once: two nodes writing to one would each add it
    let stores: Vec<PathBuf> = std::fs::read_dir(w.at("front/spare")).unwrap().map(|d| d.unwrap().path().join("node")).collect();
    assert!(stores.len() >= n, "a home each: {stores:?}");
    assert!(stores.len() <= n + 1, "used again by the next: {stores:?}");
    for s in stores {
        let log = std::fs::read_to_string(s.join("log")).unwrap();
        let ids: Vec<&str> = log.lines().map(|l| l.split(' ').next().unwrap()).collect();
        assert_eq!(ids.iter().collect::<BTreeSet<_>>().len(), ids.len(), "{}", s.display());
        assert_eq!(std::fs::read_dir(s.join("events")).unwrap().count(), ids.len(), "{}", s.display());
    }
    // and none of the commands is left in the peers folder: the runner is
    assert_eq!(std::fs::read_dir(w.at("peers/agents")).unwrap().count(), 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn with_two_runners_one_is_picked() {
    let w = World::new("two");
    let _a = w.runner_as("a", "keys").await;
    // another runner of mine: my key, and a runner key of its own
    std::fs::create_dir(w.at("keys-b")).unwrap();
    std::fs::copy(w.at("keys/ntwk-me.key"), w.at("keys-b/ntwk-me.key")).unwrap();
    let _b = w.runner_as("b", "keys-b").await;

    let o = w.cmd(&["work", "--host", &w.repo()]).await;
    assert_eq!(o.status.code(), Some(1));
    assert!(err(&o).contains("more than one runner"), "{o:?}");
    w.ok(&["work", "--host", "--runner", "b", &w.repo()]).await;
    let b = w.json("runners").await.into_iter().find(|r| r["name"] == "b").unwrap();
    assert_eq!(w.json("ls").await[0]["runner"], b["key"]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_home_is_one_apps_at_a_time() {
    let w = World::new("lock");
    let _r = w.runner().await;
    let again = Options { home: w.at("runner-test"), keys: w.at("keys"), sync: ntwk_syncer::free_address().unwrap(), runner: None, peers_dir: None, as_coordinator: false, controller: None };
    let e = App::run(again).await.err().expect("the runner has it");
    assert!(e.contains("in use"), "{e}");
}

// ── tickets ─────────────────────────────────────────────────────────────────

const TICKET: &str = "3f9a2c3f9a2c3f9a2c3f9a2c3f9a2c3f9a2c3f9a2c3f9a2c3f9a2c3f9a2c3f9a";

/// An ntwk-tickets of the test's: it answers from files, and keeps what it was asked. Reading is
/// what `ntwk-tickets show --json` and `projects --json` say; writing fails while there's a file
/// `refuse`, or if that says which commands, only by those; and one that's in a file `hang` never ends. Each says
/// first that it hasn't caught up, as the real one may, whether or not it then does it
fn stand_in_tickets(w: &World, reporter: &str) -> String {
    let dir = w.at("tickets");
    std::fs::create_dir_all(&dir).unwrap();
    let change = |kind: &str, text: &str| serde_json::json!({"id": "1", "author": reporter, "kind": kind, "text": text, "parents": [], "depth": 1});
    let ticket = serde_json::json!({
        "name": "t-3f9a2c", "id": TICKET, "project": "ntwk", "project_id": "cd".repeat(32), "parent": null, "title": "Fix the timer",
        "body": "It's late;\n\nby a \"lot\".", "reporter": reporter, "assignee": null, "status": "open", "comments": 1, "links": 0,
        "children": [], "changes": [change("status", "open"), change("comment", "Only on $Mondays.")],
    });
    std::fs::write(dir.join("ticket"), ticket.to_string()).unwrap();
    let projects = serde_json::json!([{"name": "ntwk", "id": "cd".repeat(32), "author": reporter, "members": [reporter], "tickets": 1, "here": true}]);
    std::fs::write(dir.join("projects"), projects.to_string()).unwrap();
    let script = format!(
        "#!/bin/sh\ncd '{}'\nc=$1; shift 3\necho \"$c $*\" >> asked\necho \"ntwk-tickets: this home hasn't caught up with the other nodes: this goes by what's here so far, which may be old\" >&2\ncase $c in\nshow) cat ticket;;\nprojects) cat projects;;\n*) if [ -e hang ] && grep -qx $c hang; then exec sleep 100; fi; if [ -e refuse ] && {{ [ ! -s refuse ] || grep -qx $c refuse; }}; then echo 'ntwk-tickets: not today' >&2; exit 1; fi;;\nesac\n",
        dir.display()
    );
    let path = dir.join("tickets.sh");
    std::fs::write(&path, script).unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    path.to_string_lossy().into_owned()
}

impl World {
    async fn with_tickets(&self, tickets: &str, args: &[&str]) -> Output {
        let mut all = vec![args[0], "--timeout", "300"];
        all.extend(&args[1..]);
        finish(self.command(&all).env("NTWK_TICKETS", tickets).spawn().unwrap()).await
    }

    /// What the stand-in was asked since the last time
    fn asked(&self) -> Vec<String> {
        let path = self.at("tickets/asked");
        let asked = std::fs::read_to_string(&path).unwrap_or_default();
        let _ = std::fs::remove_file(path);
        asked.lines().map(String::from).collect()
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_ticket_is_handed_to_an_agent_and_each_names_the_other() {
    let w = World::new("ticket");
    let r = w.runner().await;
    let tickets = stand_in_tickets(&w, r.key());
    let runner = w.json("runners").await[0]["key"].as_str().unwrap().to_string();
    let repo = repo(&w.at("src/one"));

    let o = w.with_tickets(&tickets, &["work", "--host", "--ticket", "t-3f9a2c", "--name", "fixer", &repo, "mind the --tests"]).await;
    assert!(o.status.success(), "{o:?}");
    let line = out(&o);
    let agents = w.json("ls").await;
    let a = &agents[0];
    assert_eq!((&a["for"], &a["status"], &a["session"]), (&TICKET.into(), &"running".into(), &session(&line).into()));
    assert!(w.ok(&["ls"]).await.contains(" for 3f9a2c3f9a2c  "), "and the table shows it");

    // the ticket was read, the runner made a member before there was an agent, and then given it
    let id = a["id"].as_str().unwrap();
    let project = "cd".repeat(32);
    let handed = |t: &str| [format!("link {t} agent:{id}"), format!("status {t} in-progress"), format!("assign {t} {runner}")];
    let mut want = vec!["show --json t-3f9a2c".to_string(), "projects --json".to_string(), format!("project add {project} {runner}")];
    want.extend(handed("t-3f9a2c3f9a2c"));
    assert_eq!(w.asked(), want);

    // its prompt, whole and as one argument (the agent's record has it as it was sent)
    let prompt = a["prompt"].as_str().unwrap();
    for x in ["# Fix the timer", "It's late;\n\nby a \"lot\".", "Only on $Mondays.", "mind the --tests", "ntwk-tickets comment --as runner t-3f9a2c3f9a2c ", "ntwk-tickets new --as runner --parent t-3f9a2c3f9a2c cdcdcdcdcdcd ", "ntwk-tickets status --as runner t-3f9a2c3f9a2c done\n"] {
        assert!(prompt.contains(x), "no {x:?} in {prompt}");
    }
    assert!(given(&w, &line).await.ends_with(&format!("\n{prompt}\n")));

    // a member already: it isn't added again. And if the ticket can't be written, it says what's left
    let members = format!("[{{\"id\": \"{project}\", \"members\": [\"{}\", \"{runner}\"]}}]", r.key());
    std::fs::write(w.at("tickets/projects"), members).unwrap();
    std::fs::write(w.at("tickets/refuse"), "").unwrap();
    let o = w.with_tickets(&tickets, &["work", "--host", "--ticket", "t-3f9a2c", "--name", "second", &repo]).await;
    assert_eq!(o.status.code(), Some(4), "{o:?}");
    assert!(w.has(session(&out(&o))), "it's running, and how to attach was said");
    let agents = w.json("ls").await;
    let id = agents.iter().find(|a| a["name"] == "second").unwrap()["id"].as_str().unwrap();
    assert!(err(&o).contains("not today") && err(&o).contains(&format!("  ntwk-tickets link t-3f9a2c3f9a2c agent:{id}\n  ntwk-tickets status")), "{o:?}");
    assert_eq!(err(&o).matches("hasn't caught up").count(), 1, "what it warned of is passed on, once: {o:?}");
    assert_eq!(w.asked()[2..], [format!("link t-3f9a2c3f9a2c agent:{id}"), "status t-3f9a2c3f9a2c in-progress".to_string(), format!("assign t-3f9a2c3f9a2c {runner}")]);
}

/// Once the agent runs, what fails is only its ticket: the rest of that is written all the same, and the command says
/// that it runs and what's left, so that no one asks for it again
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_ticket_that_cannot_all_be_written_has_its_agent_all_the_same() {
    let w = World::new("half");
    let r = w.runner().await;
    let tickets = stand_in_tickets(&w, r.key());
    let runner = w.json("runners").await[0]["key"].as_str().unwrap().to_string();
    let repo = repo(&w.at("src/one"));
    std::fs::write(w.at("tickets/refuse"), "link\n").unwrap();
    let o = w.with_tickets(&tickets, &["work", "--host", "--ticket", "t-3f9a2c", "--name", "fixer", &repo]).await;
    assert_eq!(o.status.code(), Some(4), "{o:?}");
    let a = w.json("ls").await.remove(0);
    assert_eq!(a["status"], "running");
    let link = format!("link t-3f9a2c3f9a2c agent:{}", a["id"].as_str().unwrap());
    assert!(err(&o).contains("fixer was started and runs, so don't ask for it again") && err(&o).ends_with(&format!("Still to run:\n  ntwk-tickets {link}")), "{o:?}");
    assert_eq!(w.asked()[3..], [link, "status t-3f9a2c3f9a2c in-progress".to_string(), format!("assign t-3f9a2c3f9a2c {runner}")]);

    // nor if it takes too long: what's left is then that one, and all after it
    std::fs::remove_file(w.at("tickets/refuse")).unwrap();
    std::fs::write(w.at("tickets/hang"), "status\n").unwrap();
    let o = w.with_tickets(&tickets, &["work", "--timeout", "30", "--host", "--ticket", "t-3f9a2c", "--name", "second", &repo]).await;
    assert_eq!(o.status.code(), Some(4), "{o:?}");
    assert!(err(&o).contains("timed out after 30s: second was started and runs") && err(&o).ends_with(&format!("  ntwk-tickets status t-3f9a2c3f9a2c in-progress\n  ntwk-tickets assign t-3f9a2c3f9a2c {runner}")), "{o:?}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_ticket_that_cannot_be_handed_over_starts_no_agent() {
    let w = World::new("noticket");
    let r = w.runner().await;
    let repo = repo(&w.at("src/one"));
    let work = ["work", "--host", "--ticket", "t-3f9a2c", "--name", "fixer", &repo];

    let o = w.with_tickets("/no/such/ntwk-tickets", &work).await;
    assert_eq!(o.status.code(), Some(1));
    assert!(err(&o).contains("needs ntwk-tickets, and there's no /no/such/ntwk-tickets") && err(&o).contains("$NTWK_TICKETS"), "{o:?}");

    // someone else's ticket
    let tickets = stand_in_tickets(&w, &"ee".repeat(32));
    let o = w.with_tickets(&tickets, &work).await;
    assert_eq!(o.status.code(), Some(1));
    assert!(err(&o).contains("only its reporter, its owner and its assignee may"), "{o:?}");

    // the runner can't be made a member
    let tickets = stand_in_tickets(&w, r.key());
    std::fs::write(w.at("tickets/refuse"), "").unwrap();
    let o = w.with_tickets(&tickets, &work).await;
    assert_eq!(o.status.code(), Some(1));
    assert!(err(&o).lines().last().unwrap().ends_with("ntwk-tickets project: not today"), "{o:?}");
    assert!(w.json("ls").await.is_empty());

    // one a runner of mine opened is mine to hand over: this gets as far as the agent's start
    let ticket = std::fs::read_to_string(w.at("tickets/ticket")).unwrap();
    let mut ticket: serde_json::Value = serde_json::from_str(&ticket).unwrap();
    (ticket["reporter"], ticket["owner"]) = ("ee".repeat(32).into(), r.key().into());
    std::fs::write(w.at("tickets/ticket"), ticket.to_string()).unwrap();
    // and an agent that didn't start leaves the ticket as it was
    std::fs::remove_file(w.at("tickets/refuse")).unwrap();
    w.asked();
    let o = w.with_tickets(&tickets, &["work", "--host", "--ticket", "t-3f9a2c", "--name", "fixer", &format!("{repo}@nowhere")]).await;
    assert_eq!(o.status.code(), Some(1));
    assert!(err(&o).contains("couldn't make its workspace"), "{o:?}");
    assert!(w.asked().iter().all(|a| !a.starts_with("link") && !a.starts_with("status") && !a.starts_with("assign")));
}

// ── kinds ───────────────────────────────────────────────────────────────────

/// Make a kind on the runner
fn kind(w: &World, name: &str, files: &[(&str, &str)]) -> PathBuf {
    let dir = w.at(".config/ntwk-agents/kinds").join(name);
    std::fs::create_dir_all(&dir).unwrap();
    for (file, text) in files {
        std::fs::write(dir.join(file), text).unwrap();
    }
    dir
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_agent_of_a_kind_has_its_brief_first_and_its_defaults() {
    let w = World::new("kind");
    let r = w.runner().await;
    let one = repo(&w.at("src/one"));
    let dir = kind(&w, "builder", &[("kind.toml", "# what it runs as\nmodel = \"opus\"\ncontainer = false\nreads = [\"~/notes\"]\n"), ("brief.md", "You build: \"it\" all;\n\nin $HOME.\n")]);

    // from a folder with another home: the kind is the runner's
    let o = finish(w.command(&["work", "--timeout", "300", "--kind", "builder", "--name", "maker", &one, "fix it"]).env("HOME", "/Users/me").spawn().unwrap()).await;
    assert!(o.status.success(), "{o:?}");
    let args = given(&w, &out(&o)).await;
    assert!(args.contains("\n--model\nopus\nYou build: \"it\" all;\n\nin $HOME.\n\nfix it\n"), "{args}");

    let sum = out(&Command::new("sha256sum").arg(dir.join("brief.md")).output().unwrap())[..64].to_string();
    let a = w.json("ls").await.remove(0);
    assert_eq!((&a["kind"], &a["brief"], &a["model"], &a["prompt"], &a["container"]), (&"builder".into(), &sum.as_str().into(), &"opus".into(), &"fix it".into(), &false.into()));
    assert!(w.ok(&["ls"]).await.contains(&format!(" as builder (brief {})", &sum[..12])));

    // what the command says goes before that, and what an agent got stays, whatever the kind is by then
    std::fs::write(dir.join("brief.md"), "Build less.").unwrap();
    let line = w.ok(&["work", "--kind", "builder", "--model", "haiku", "--name", "second", &one]).await;
    assert!(given(&w, &line).await.contains("\n--model\nhaiku\nBuild less."));
    let agents = w.json("ls").await;
    let brief = |name: &str| agents.iter().find(|a| a["name"] == name).unwrap()["brief"].clone();
    assert_eq!(brief("maker"), sum.as_str());
    assert_ne!(brief("second"), sum.as_str());

    // a ticket is between the brief and the prompt
    let tickets = stand_in_tickets(&w, r.key());
    let o = w.with_tickets(&tickets, &["work", "--kind", "builder", "--host", "--ticket", "t-3f9a2c", "--name", "fixer", &one, "mind the tests"]).await;
    assert!(o.status.success(), "{o:?}");
    let args = given(&w, &out(&o)).await;
    let at = |x: &str| args.find(x).unwrap_or_else(|| panic!("no {x:?} in {args}"));
    assert!([at("Build less."), at("# Fix the timer"), at("mind the tests")].is_sorted(), "{args}");

    // with no kind, a model still goes to claude
    let line = w.ok(&["work", "--host", "--model", "sonnet", &one, "--", "hi"]).await;
    assert!(given(&w, &line).await.contains("\n--model\nsonnet\nhi\n"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_kind_that_is_not_there_or_says_something_wrong_is_an_error() {
    let w = World::new("nokind");
    let _r = w.runner().await;
    let one = repo(&w.at("src/one"));
    kind(&w, "briefless", &[("kind.toml", "")]);
    kind(&w, "misspelled", &[("kind.toml", "contianer = true\n"), ("brief.md", "x")]);
    kind(&w, "mistyped", &[("kind.toml", "container = \"yes\"\n"), ("brief.md", "x")]);
    kind(&w, "broken", &[("kind.toml", "container = \n"), ("brief.md", "x")]);
    kind(&w, "astray", &[("kind.toml", "container = true\nreads = [\"notes\"]\n"), ("brief.md", "x")]);
    std::fs::write(w.at("secret"), "x").unwrap();
    std::os::unix::fs::symlink(w.at("secret"), kind(&w, "linked", &[]).join("brief.md")).unwrap();
    for (kind, says) in [
        ("nosuch", "ended: no kind nosuch: there's no "),
        ("briefless", "briefless/brief.md: "),
        ("misspelled", "misspelled/kind.toml: there's no contianer"),
        ("mistyped", "mistyped/kind.toml: container is true or false"),
        ("broken", "broken/kind.toml: TOML parse error"),
        // what may be read is the folder of kinds, and not what a link there leads to
        ("linked", "brief.md' is outside the allowed-paths"),
        ("astray", "a folder to read is a full path"),
        ("../kinds/broken", "a kind is a folder's name"),
    ] {
        let o = w.cmd(&["work", "--kind", kind, &one]).await;
        assert_eq!(o.status.code(), Some(1), "{kind}: {o:?}");
        assert!(err(&o).contains(says), "{kind}: {o:?}");
    }
    assert!(!w.at("src/.agents").exists(), "nothing was made for them");
}

// ── paths ───────────────────────────────────────────────────────────────────

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn paths_are_the_runners_and_relative_ones_are_refused() {
    let w = World::new("paths");
    let _r = w.runner().await;
    repo(&w.at("src/one"));
    repo(&w.at("src/two"));

    // as if on another machine: in a folder that has these names too, and with another home
    let elsewhere = |args: &[&str]| finish(w.command(args).current_dir(w.at("src")).env("HOME", "/Users/me").spawn().unwrap());
    for args in [["work", "src/one"], ["work", "."], ["work", "./two@main"], ["work", "../src/one"]] {
        let o = elsewhere(&args).await;
        assert_eq!(o.status.code(), Some(2), "{args:?}: {o:?}");
        assert!(err(&o).contains("is a relative path") && err(&o).contains("runner"), "{args:?}: {o:?}");
    }
    assert!(w.json("ls").await.is_empty(), "nothing was asked for");

    // ~ is the home its runner was given
    let home = w.at("home").parent().unwrap().to_string_lossy().into_owned();
    let o = elsewhere(&["work", "--timeout", "300", "--host", "~/src/one"]).await;
    assert!(o.status.success(), "{o:?}");
    let pane = format!("={}:", session(&out(&o)));
    let at = Command::new("tmux").args(["-L", &w.socket, "display-message", "-p", "-t", &pane, "#{pane_start_path}"]).output().unwrap();
    assert!(Path::new(&out(&at)).starts_with(Path::new(&home).join("src/.agents")), "{at:?}");
    let o = elsewhere(&["work", "--timeout", "300", "--host", "~/no/such/repo"]).await;
    assert_eq!(o.status.code(), Some(1), "{o:?}");
    assert!(err(&o).contains(&format!("{home}/no/such/repo")), "{o:?}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_coordinator_signs_what_it_starts_and_hands_over() {
    let w = World::new("coordinator");
    let r = w.runner().await;
    let dir = w.repo();
    let key = w.at("keys/ntwk-coordinator.key");
    assert!(!key.exists());

    // one each: its key is made the first time
    w.ok(&["work", "--host", "--name", "mine", &dir]).await;
    w.ok(&["work", "--host", "--as", "coordinator", "--name", "its", &dir]).await;
    assert!(key.exists());
    let agents = w.json("ls").await;
    let author = |name: &str| agents.iter().find(|a| a["name"] == name).unwrap()["author"].as_str().unwrap().to_string();
    let coordinator = author("its");
    assert_eq!(author("mine"), r.key());
    assert_ne!(coordinator, r.key());

    // only whoever started one stops it, as before
    let o = w.cmd(&["stop", "its"]).await;
    assert_eq!(o.status.code(), Some(1));
    assert!(err(&o).contains("you didn't start it") && err(&o).contains("--as coordinator"), "{o:?}");
    let o = w.cmd(&["stop", "--as", "coordinator", "mine"]).await;
    assert_eq!(o.status.code(), Some(1));
    assert!(err(&o).contains("the coordinator didn't start it"), "{o:?}");
    assert_eq!(w.ok(&["stop", "--as", "coordinator", "its"]).await, "ended: stopped; workspace removed");
    w.ok(&["stop", "mine"]).await;

    // a ticket of its own, handed over with its key, the same one
    let tickets = stand_in_tickets(&w, &coordinator);
    let repo = w.repo();
    let o = w.with_tickets(&tickets, &["work", "--host", "--ticket", "t-3f9a2c", "--name", "fixer", &repo]).await;
    assert!(err(&o).contains("only its reporter"), "it isn't mine: {o:?}");
    w.asked();
    let o = w.with_tickets(&tickets, &["work", "--as", "coordinator", "--host", "--ticket", "t-3f9a2c", "--name", "fixer", &repo]).await;
    assert!(o.status.success(), "{o:?}");
    let a = w.json("ls").await.into_iter().find(|a| a["name"] == "fixer").unwrap();
    assert_eq!(a["author"], coordinator.as_str());
    let (id, runner, project) = (a["id"].as_str().unwrap(), a["runner"].as_str().unwrap(), "cd".repeat(32));
    let t = "t-3f9a2c3f9a2c";
    let want = [
        "show --json t-3f9a2c".to_string(),
        "projects --json".to_string(),
        format!("project --as coordinator add {project} {runner}"),
        format!("link --as coordinator {t} agent:{id}"),
        format!("status --as coordinator {t} in-progress"),
        format!("assign --as coordinator {t} {runner}"),
    ];
    assert_eq!(w.asked(), want);

    // if it can't be written, what's left to run is signed so too
    std::fs::write(w.at("tickets/refuse"), "").unwrap();
    std::fs::write(w.at("tickets/projects"), format!("[{{\"id\": \"{project}\", \"members\": [\"{runner}\"]}}]")).unwrap();
    let o = w.with_tickets(&tickets, &["work", "--as", "coordinator", "--host", "--ticket", "t-3f9a2c", "--name", "again", &repo]).await;
    assert!(err(&o).contains(&format!("  ntwk-tickets status --as coordinator {t} in-progress")), "{o:?}");

    assert_eq!(w.ok(&["stop", "--as", "coordinator", "--force", "fixer"]).await, "ended: stopped; workspace removed");
}

/// The runner as a process, so with an environment of its own; its agents' sessions are on the
/// socket it names, whatever TMUX_TMPDIR says, and ones on tmux's own are still found
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_runner_names_its_socket_and_finds_sessions_from_before_it_did() {
    let w = World::new("socket");
    let (run, tmp) = (w.at("run"), w.at("tmp"));
    std::fs::create_dir_all(&run).unwrap();
    std::fs::create_dir_all(&tmp).unwrap();
    let uid = out(&Command::new("id").arg("-u").output().unwrap());
    let (own, before) = (run.join(format!("tmux-{uid}/default")), tmp.join(format!("tmux-{uid}/default")));
    let _servers = [ServerAt(own.clone()), ServerAt(before.clone())];
    let start = || {
        let mut c = w.command(&["runner", "start", "--name", "test"]);
        c.env("NTWK_AGENTS_HOME", w.at("runner")).env("XDG_RUNTIME_DIR", &run).env("TMUX_TMPDIR", &tmp).env_remove("TMUX");
        Kill(c.stdout(Stdio::null()).stderr(Stdio::null()).spawn().unwrap())
    };
    let r = start();
    // the peers folder is made when it's up
    for _ in 0..300 {
        if std::fs::read_dir(w.at("peers/agents")).is_ok_and(|mut d| d.next().is_some()) {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    let line = w.ok(&["work", "--host", "--name", "sleeper", &w.repo()]).await;
    let s = line.strip_prefix(&format!("tmux -S {} attach -t ", own.display())).unwrap_or_else(|| panic!("{line}")).to_string();
    let has = |at: &Path| Command::new("tmux").arg("-S").arg(at).args(["has-session", "-t", &format!("={s}")]).stderr(Stdio::null()).status().unwrap().success();
    assert!(has(&own) && !has(&before));

    // as if a runner before this had started it, where TMUX_TMPDIR said
    drop(r);
    let moved = Command::new("tmux").env("TMUX_TMPDIR", &tmp).env_remove("TMUX").args(["new-session", "-d", "-s", &s, "sleep", "300"]).status().unwrap();
    assert!(moved.success() && has(&before));
    drop(ServerAt(own.clone()));
    assert!(!has(&own));
    let _r = start();
    tokio::time::sleep(std::time::Duration::from_secs(6)).await;
    assert_eq!(w.json("ls").await[0]["status"], "running", "it's found");
    assert_eq!(w.ok(&["stop", "sleeper"]).await, "ended: stopped; workspace removed");
    assert!(!has(&before), "and stopped there");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_runners_status_is_whether_its_up_its_agents_and_what_went_wrong() {
    let w = World::new("status");

    let as_runner = |args: &[&str]| {
        let mut c = w.command(args);
        c.env("NTWK_AGENTS_HOME", w.at("runner")).env("HOME", w.at(""));
        c
    };
    let status = async |args: &[&str]| finish(as_runner(&[&["runner", "status", "--timeout", "300"][..], args].concat()).spawn().unwrap()).await;
    let json = async || -> Value {
        let o = status(&["--json"]).await;
        serde_json::from_str(&out(&o)).unwrap_or_else(|e| panic!("{e}: {o:?}"))
    };
    let o = status(&[]).await;
    assert_eq!((o.status.code(), out(&o).as_str()), (Some(1), "runner: not up"));
    assert!(!w.at("runner/lock").exists());

    let before = std::time::SystemTime::UNIX_EPOCH.elapsed().unwrap().as_secs();
    let start = || {
        let socket = w.at("tmux.sock");
        Kill(as_runner(&["runner", "start", "--name", "box", "--socket", socket.to_str().unwrap()]).stdout(Stdio::null()).stderr(Stdio::null()).spawn().unwrap())
    };
    let _server = ServerAt(w.at("tmux.sock"));
    let until = async |what: &str, is: &dyn Fn(&Value) -> bool| {
        for _ in 0..60 {
            let s = json().await;
            if is(&s) {
                return s;
            }
            tokio::time::sleep(std::time::Duration::from_millis(500)).await;
        }
        panic!("never {what}: {}", json().await);
    };
    let r = start();
    let s = until("up", &|s| s["up"] == true && s["agents"].is_array()).await;
    assert!(s["name"] == "box" && s["failing"] == false && s["started"].as_u64().unwrap() >= before, "{s}");

    let line = w.ok(&["work", "--host", "--name", "sleeper", &w.repo()]).await;
    w.ok(&["work", "--host", "--name", "over", &w.repo()]).await;
    w.ok(&["stop", "over"]).await;
    let o = status(&[]).await;
    let said = out(&o);
    assert!(o.status.success() && said.starts_with("box: up since ") && said.contains("\n  1 agent:\n") && said.contains(" attach -t ") && !said.contains("over"), "{line}: {o:?}");

    // one that hangs doesn't answer, whoever else here does
    std::fs::create_dir(w.at("keys-b")).unwrap();
    std::fs::copy(w.at("keys/ntwk-me.key"), w.at("keys-b/ntwk-me.key")).unwrap();
    let other = w.runner_as("b", "keys-b").await;
    let signal = |s: &str| assert!(Command::new("kill").args([s, &r.0.id().to_string()]).status().unwrap().success());
    signal("-STOP");
    let (o, j) = (status(&[]).await, json().await);
    signal("-CONT");
    assert!(o.status.code() == Some(1) && out(&o).starts_with("box: up since ") && out(&o).contains("\n  it doesn't answer"), "{o:?}");
    assert!(j["up"] == true && j["answers"] == false && j["agents"].is_null(), "{j}");
    until("answering", &|s| s["answers"] == true).await;
    drop(other);

    drop(r);
    let s = json().await;
    assert!(s["up"] == false && s["started"].is_u64() && s["agents"].is_null(), "{s}");
    let o = status(&[]).await;
    assert!(o.status.code() == Some(1) && out(&o).starts_with("box: not up (last started "), "{o:?}");

    // one that can't start says why, until it does
    let log = w.at("runner/node/log");
    let good = std::fs::read(&log).unwrap();
    std::fs::write(&log, [0xff, 0xfe, 0xff]).unwrap();
    let mut r = start();
    until("failing", &|s| s["failing"] == true).await;
    for _ in 0..200 {
        if r.0.try_wait().unwrap().is_some() {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    let o = status(&[]).await;
    let said = out(&o);
    assert!(o.status.code() == Some(1) && said.starts_with("box: not up (") && said.contains("\n  failing since ") && said.contains("ntwk-node"), "{o:?}");
    std::fs::write(&log, good).unwrap();
    let _r = start();
    until("well again", &|s| s["up"] == true && s["failing"] == false && s["agents"].is_array()).await;
    let o = status(&[]).await;
    assert!(o.status.success() && out(&o).contains("\n  last error, over ") && out(&o).contains("\n  1 agent:\n"), "{o:?}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_service_is_started_or_asked_how_it_is() {
    let w = World::new("service");
    for (args, says) in [
        (&["runner"][..], "runner: start or status"),
        (&["runner", "--name", "x"], "runner: start or status"),
        (&["controller", "--cleanup", "off"], "controller: start or status"),
        (&["controller", "stop"], "controller: there's no stop"),
        (&["runner", "status", "--as", "coordinator"], "runner status has no option --as"),
        (&["controller", "status", "x"], "controller status: it takes no words"),
    ] {
        let o = finish(w.command(args).spawn().unwrap()).await;
        assert!(o.status.code() == Some(2) && err(&o).starts_with(&format!("ntwk-agents: {says}")) && err(&o).contains(&format!("ntwk-agents {} start", args[0])), "{args:?}: {o:?}");
    }
    assert!(!w.at("front").exists(), "and nothing was");
}

/// A tmux server at a path: gone however the test ends
struct ServerAt(PathBuf);

impl Drop for ServerAt {
    fn drop(&mut self) {
        let _ = Command::new("tmux").arg("-S").arg(&self.0).arg("kill-server").output();
    }
}
