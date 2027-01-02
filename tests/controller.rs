//! The controller's cleanup rule, with what it goes by: the real ntwk-tickets, with a keeper of its own, a runner whose
//! tmux is on a socket of the test's own, and `ntwk-agents controller` as a process. `nix develop .#test` says where
//! ntwk-tickets is. Only `claude` is a stand-in: a script that does what the test has its agent do.

extern crate alloc;

use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};
use std::time::Duration;

use ntwk_agents::{Agent, App, Options, RunnerOptions};
use serde_json::Value;

#[path = "../controller/src/ticket.rs"]
mod ticket;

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

/// A process that's stopped however the test ends
struct Kill(Child);

impl Drop for Kill {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// What every agent here does: what its name's script says, in its worktree, with these to say how it stands
const CLAUDE: &str = r#"#!/bin/sh
here=$(cd "$(git rev-parse --git-common-dir)/../.." && pwd)
says() { tmux set-option -t "$TMUX_PANE" @ntwk-activity "$*"; }
# until the test says so
when() { until [ -e "$here/$1" ]; do sleep 0.1; done; }
. "$here/env"
# it's assigned the ticket just after it has started
finish() { until $TICKETS status --as runner "$ticket" done > "$here/$name.out" 2>&1; do sleep 0.5; done; }
while [ $# -gt 0 ]; do [ "$1" = --name ] && name=$2; shift; done
ticket=$(cat "$here/$name.ticket")
. "$here/$name.sh"
exec sleep 600
"#;

fn stand_in_claude() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        let bin = Path::new(env!("CARGO_TARGET_TMPDIR")).join("bin-controller");
        std::fs::create_dir_all(&bin).unwrap();
        std::fs::write(bin.join("claude"), CLAUDE).unwrap();
        std::fs::set_permissions(bin.join("claude"), std::fs::Permissions::from_mode(0o755)).unwrap();
        std::env::set_var("PATH", format!("{}:{}", bin.display(), std::env::var("PATH").unwrap()));
    });
}

fn git(dir: &Path, args: &[&str]) {
    let o = Command::new("git").arg("-C").arg(dir).args(["-c", "user.name=t", "-c", "user.email=t@example.com"]).args(args).output().unwrap();
    assert!(o.status.success(), "git {args:?}: {o:?}");
}

struct World {
    dir: tempfile::TempDir,
    _server: Server,
    _tickets: Kill,
    runner: App,
}

impl World {
    /// A runner, a keeper of tickets with the project `p`, and a repo, `src/one`, with a remote
    async fn new(test: &str) -> World {
        stand_in_claude();
        let dir = tempfile::tempdir().unwrap();
        let at = |p: &str| dir.path().canonicalize().unwrap().join(p);
        let socket = format!("ntwk-controller-test-{}-{test}", std::process::id());
        let server = Server(socket.clone());
        assert!(Command::new("tmux").args(["-L", &socket, "new-session", "-d", "-s", "decoy", "sleep", "600"]).status().unwrap().success());
        let runner = App::run(Options {
            runner: Some(RunnerOptions { name: "test".into(), socket: Some(socket), ..RunnerOptions::default() }),
            keys: at("keys"),
            peers_dir: Some(at("peers/agents")),
            ..Options::new(at("runner"), ntwk_syncer::free_address().unwrap())
        })
        .await
        .unwrap();

        let repo = at("src/one");
        std::fs::create_dir_all(&repo).unwrap();
        git(&repo, &["init", "-q", "-b", "main"]);
        git(&repo, &["commit", "-q", "--allow-empty", "-m", "first"]);
        git(dir.path(), &["init", "-q", "--bare", "remote"]);
        git(&repo, &["remote", "add", "origin", at("remote").to_str().unwrap()]);
        git(&repo, &["push", "-q", "origin", "main"]);
        let env = [("NTWK_TICKETS_HOME", at("tickets")), ("NTWK_KEYS", at("keys")), ("NTWK_PEERS", at("peers")), ("TICKETS", tickets_bin())];
        let env: String = env.iter().map(|(n, v)| format!("export {n}='{}'\n", v.display())).collect();
        std::fs::write(at("src/env"), env + "export GIT_AUTHOR_NAME=t GIT_AUTHOR_EMAIL=t@example.com GIT_COMMITTER_NAME=t GIT_COMMITTER_EMAIL=t@example.com\n").unwrap();

        let keep = Kill(Self::tickets_in(dir.path(), &["keep"]).stdout(Stdio::null()).stderr(Stdio::null()).spawn().unwrap());
        let w = World { dir, _server: server, _tickets: keep, runner };
        w.until("the keeper of tickets", async || std::fs::read_dir(w.at("peers/tickets")).is_ok_and(|d| d.count() > 0).then_some(())).await;
        w.tickets(&["project", "new", "p"]).await;
        w
    }

    fn at(&self, p: &str) -> PathBuf {
        self.dir.path().canonicalize().unwrap().join(p)
    }

    fn tickets_in(dir: &Path, args: &[&str]) -> Command {
        let mut c = Command::new(tickets_bin());
        c.args(args).env("NTWK_TICKETS_HOME", dir.join("tickets")).env("NTWK_KEYS", dir.join("keys")).env("NTWK_PEERS", dir.join("peers"));
        c.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
        c
    }

    /// Run one of ntwk-tickets' commands, which should succeed: its stdout
    async fn tickets(&self, args: &[&str]) -> String {
        finish(Self::tickets_in(self.dir.path(), args)).await
    }

    async fn ticket(&self, t: &str) -> Value {
        serde_json::from_str(&self.tickets(&["show", "--json", t]).await).unwrap()
    }

    /// The comments on a ticket, each with its author
    async fn comments(&self, t: &str) -> Vec<(String, String)> {
        let t = self.ticket(t).await;
        let of = |c: &Value, x: &str| c[x].as_str().unwrap().to_string();
        t["changes"].as_array().unwrap().iter().filter(|c| c["kind"] == "comment").map(|c| (of(c, "author"), of(c, "text"))).collect()
    }

    fn agents(&self, home: &str, args: &[&str]) -> Command {
        let mut c = Command::new(env!("CARGO_BIN_EXE_ntwk-agents"));
        c.args(args).env("NTWK_AGENTS_HOME", self.at(home)).env("NTWK_TICKETS", tickets_bin());
        c.env("NTWK_TICKETS_HOME", self.at("tickets")).env("NTWK_KEYS", self.at("keys")).env("NTWK_PEERS", self.at("peers"));
        c.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
        c
    }

    /// Open a ticket, and have an agent of this name do it, as its script says. `signs`: whoever does both, as options
    async fn work(&self, name: &str, script: &str, signs: &[&str]) -> (Agent, String) {
        let new = [&["new", "--json"][..], signs, &["p", name]].concat();
        let t: Value = serde_json::from_str(&self.tickets(&new).await).unwrap();
        let t = t["id"].as_str().unwrap().to_string();
        std::fs::write(self.at(&format!("src/{name}.ticket")), &t).unwrap();
        std::fs::write(self.at(&format!("src/{name}.sh")), script).unwrap();
        let repo = self.at("src/one");
        finish(self.agents("front", &[&["work", "--timeout", "300"][..], signs, &["--host", "--ticket", &t, "--name", name, repo.to_str().unwrap()]].concat())).await;
        (self.agent(name).await, t)
    }

    /// The controller, and what it logs goes in a file
    fn controller(&self, args: &[&str]) -> (Kill, PathBuf) {
        self.controller_with(&tickets_bin(), args)
    }

    /// The same, with its ntwk-tickets at this path
    fn controller_with(&self, tickets: &Path, args: &[&str]) -> (Kill, PathBuf) {
        static N: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
        let log = self.at(&format!("controller-{}.log", N.fetch_add(1, std::sync::atomic::Ordering::Relaxed)));
        let to = std::fs::File::create(&log).unwrap();
        let mut c = self.agents("controller", &[&["controller", "start"][..], args].concat());
        c.env("NTWK_TICKETS", tickets);
        (Kill(c.stdout(to.try_clone().unwrap()).stderr(to).spawn().unwrap()), log)
    }

    async fn agent(&self, name: &str) -> Agent {
        self.runner.agents().await.unwrap().into_iter().find(|a| a.name == name).unwrap()
    }

    async fn until<T>(&self, what: &str, mut f: impl AsyncFnMut() -> Option<T>) -> T {
        for _ in 0..900 {
            if let Some(t) = f().await {
                return t;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        let logs: Vec<String> = (0..9).filter_map(|n| std::fs::read_to_string(self.at(&format!("controller-{n}.log"))).ok()).collect();
        panic!("not in 90 s: {what}\n{:#?}\n{}", self.runner.agents().await, logs.join("\n---\n"));
    }

    async fn until_agent(&self, name: &str, what: &str, is: impl Fn(&Agent) -> bool) -> Agent {
        self.until(&format!("{name} {what}"), async || Some(self.agent(name).await).filter(|a| is(a))).await
    }

    async fn until_logged(&self, log: &Path, what: &str) -> String {
        self.until(&format!("logged: {what}"), async || std::fs::read_to_string(log).ok().filter(|l| l.contains(what))).await
    }

    fn go(&self, file: &str) {
        std::fs::write(self.at("src").join(file), "").unwrap();
    }
}

fn tickets_bin() -> PathBuf {
    std::env::var_os("TICKETS_BIN").expect("no $TICKETS_BIN: run this in `nix develop .#test`, which has the real ntwk-tickets").into()
}

async fn finish(mut c: Command) -> String {
    let o: Output = tokio::task::spawn_blocking(move || c.output().unwrap()).await.unwrap();
    assert!(o.status.success(), "{o:?}");
    String::from_utf8_lossy(&o.stdout).trim().to_string()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_agent_that_makes_its_ticket_done_is_stopped_and_its_workspace_cleaned() {
    let w = World::new("done").await;
    // as its brief has it: it pushes, makes its ticket done, and goes on to the end of its turn
    let pushed = "says working\ngit commit -q --allow-empty -m work && git push -q origin HEAD\nfinish\n";
    let (finisher, t) = w.work("finisher", &format!("{pushed}: > $here/finisher.done\nwhen finisher.go\nsays idle all done"), &[]).await;
    // it has ended its turn, and not its ticket
    let (_, open) = w.work("asker", "says idle which colour?", &[]).await;
    assert!(finisher.prompt.contains(&format!("ntwk-tickets status --as runner t-{} done", &t[..12])), "{}", finisher.prompt);
    w.until("the ticket is done", async || w.at("src/finisher.done").exists().then_some(())).await;
    let ticket = w.ticket(&t).await;
    let last = ticket["changes"].as_array().unwrap().iter().rfind(|c| c["kind"] == "status").unwrap();
    assert_eq!((&ticket["status"], &last["author"]), (&"done".into(), &finisher.runner.as_str().into()), "by its runner's key");

    // switched off, it does nothing, also to one whose turn is over
    let (idler, _) = w.work("idler", &format!("{pushed}says done pushed"), &[]).await;
    w.until_agent("idler", "has ended its turn", |a| a.activity == "done").await;
    let (off, log) = w.controller(&["--cleanup", "off"]);
    w.until_logged(&log, "cleanup: off").await;
    tokio::time::sleep(Duration::from_secs(10)).await;
    assert_eq!(w.agent("idler").await.status, "running");
    drop(off);

    // on, it ends the one whose turn is over, and not the one that's still at work, nor the one whose ticket isn't done
    let (_on, log) = w.controller(&[]);
    let a = w.until_agent("idler", "is cleaned up", |a| a.clean == "done").await;
    assert_eq!((a.status.as_str(), a.why.as_str()), ("ended", "stopped"));
    assert!(!Path::new(&a.workspace).exists());
    let (f, k) = (w.agent("finisher").await, w.agent("asker").await);
    assert_eq!((f.status.as_str(), f.activity.as_str()), ("running", "working"));
    assert_eq!((k.status.as_str(), k.activity.as_str()), ("running", "idle"));

    // once its turn is over too, it isn't five minutes until someone looks
    w.go("finisher.go");
    let a = w.until_agent("finisher", "is cleaned up", |a| a.clean == "done").await;
    assert!(!Path::new(&a.workspace).exists());

    // and its status says the last of it
    let o = w.agents("controller", &["controller", "status", "--json"]).output().unwrap();
    let s: Value = serde_json::from_slice(&o.stdout).unwrap();
    assert!(o.status.success() && s["up"] == true && s["name"] == "controller" && s["failing"] == false && s["agents"].is_null(), "{s}");
    assert!(s["last"].as_str().unwrap().starts_with(&format!("cleanup: cleaning {}'s workspace", finisher.session)), "{s}");

    // each thing it did is logged, with why
    let log = std::fs::read_to_string(&log).unwrap();
    for (session, t) in [(&finisher.session, t.as_str()), (&idler.session, &idler.r#for)] {
        let why = format!("{} made its ticket t-{} done", &finisher.runner[..8], &t[..12]);
        assert!(log.contains(&format!("cleanup: stopping {session}: {why}")), "{log}");
        assert!(log.contains(&format!("cleanup: cleaning {session}'s workspace, unless that loses work: {why}")), "{log}");
    }
    assert!(!log.contains(&k.session), "{log}");
    assert_eq!(w.agent("asker").await.status, "running");
    // there's nothing to say on a ticket whose workspace is gone
    assert!(w.comments(&t).await.is_empty() && w.comments(&open).await.is_empty());

    // whoever makes a ticket done: here, not its agent. It has to look by itself, so this starts one afresh
    drop(_on);
    w.tickets(&["status", &open, "done"]).await;
    let _again = w.controller(&[]);
    w.until_agent("asker", "is cleaned up", |a| a.clean == "done").await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_workspace_with_work_that_isnt_pushed_is_kept_and_its_ticket_says_so() {
    let w = World::new("kept").await;
    let done = "finish\nsays idle done";
    let (dirty, dirty_t) = w.work("dirty", &format!("says working\necho x > notes.txt\n{done}"), &[]).await;
    // on a branch that isn't the one it was given: that's nowhere else either
    let (unpushed, unpushed_t) = w.work("unpushed", &format!("says working\ngit checkout -q -b mine && git commit -q --allow-empty -m work\n{done}"), &[]).await;
    // one the coordinator started isn't this one's to stop
    let coordinator = w.tickets(&["me", "--as", "coordinator"]).await;
    w.tickets(&["project", "add", "p", &coordinator]).await;
    let (theirs, theirs_t) = w.work("theirs", &format!("says working\necho x > notes.txt\n{done}"), &["--as", "coordinator"]).await;

    let (on, log) = w.controller(&[]);
    let me = w.runner.key().to_string();
    for (a, t, why) in [(&dirty, &dirty_t, "uncommitted changes in one"), (&unpushed, &unpushed_t, "1 commit in one on no remote")] {
        let kept = w.until_agent(&a.name, "is kept", |a| a.clean.starts_with("kept: ")).await;
        assert_eq!(kept.status, "ended");
        assert!(Path::new(&kept.workspace).join("one").exists());
        w.until_logged(&log, &format!("said on t-{} that {}'s workspace was kept: {why}", &t[..12], a.session)).await;
        let said = w.comments(t).await;
        let [(by, said)] = &said[..] else { panic!("{said:?}") };
        assert_eq!(*by, me);
        assert!(said.starts_with(&format!("The workspace of agent {} was kept, not cleaned: {why}.\n", a.session)), "{said}");
        assert!(said.contains(&kept.workspace) && said.contains(&format!("`ntwk-agents stop {0}` removes it; if it isn't wanted, `ntwk-agents stop --force {0}`", a.session)), "{said}");
    }
    let text = w.until_logged(&log, &format!("cleanup: {} left alone: {} started it", theirs.session, &coordinator[..12])).await;
    assert!(!text.contains(&format!("stopping {}", theirs.session)), "{text}");
    assert_eq!(w.agent("theirs").await.status, "running");
    drop(on);

    // the coordinator's does stop that one, and comments as it; and one that starts again doesn't say it twice
    let (_coordinators, _) = w.controller(&["--as", "coordinator"]);
    w.until("the coordinator's comment", async || Some(w.comments(&theirs_t).await).filter(|c| c.len() == 1 && c[0].0 == coordinator)).await;
    let said = &w.comments(&theirs_t).await[0].1;
    assert!(said.contains(&format!("`ntwk-agents stop --as coordinator {0}` removes it; if it isn't wanted, `ntwk-agents stop --as coordinator --force {0}`", theirs.session)), "{said}");
    drop(_coordinators);
    let (_again, log) = w.controller(&[]);
    for a in [&dirty, &unpushed] {
        w.until_logged(&log, &format!("{} left alone: its ticket says already that its workspace was kept", a.session)).await;
    }
    assert_eq!((w.comments(&dirty_t).await.len(), w.comments(&unpushed_t).await.len()), (1, 1));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_controller_that_loses_ntwk_tickets_says_so_in_ls_and_exits() {
    let w = World::new("loud").await;
    // linked, as it's installed, and the link dangles once what it's to is gone
    let (link, gone) = (w.at("ntwk-tickets"), w.at("gone"));
    std::os::unix::fs::symlink(&gone, &link).unwrap();
    let json = async || -> Vec<Value> { serde_json::from_str(&finish(w.agents("controller", &["ls", "--json", "--timeout", "300"])).await).unwrap() };
    let (a, _) = w.work("idler", "says working\nfinish\nsays idle done", &[]).await;

    let before = std::time::SystemTime::UNIX_EPOCH.elapsed().unwrap().as_secs();
    let (mut c, log) = w.controller_with(&link, &["--give-up", "2"]);
    // at the first failure, and while it runs
    w.until("the file that `ls` reads", async || w.at("controller/failing.json").exists().then_some(())).await;
    assert!(c.0.try_wait().unwrap().is_none(), "it's tried again before it gives up");
    let all = json().await;
    let [agent, failing] = &all[..] else { panic!("{all:#?}") };
    assert_eq!(agent["id"], a.id.as_str(), "the agents are as ever");
    // in an agent's fields, for who reads each as an agent
    let fields = |v: &Value| v.as_object().unwrap().keys().cloned().collect::<Vec<_>>();
    assert_eq!(fields(failing), fields(agent));
    assert_eq!(["name", "status", "activity", "id"].map(|f| failing[f].as_str().unwrap()), ["controller", "failing", "failing", ""]);
    let since = failing["since"].as_u64().unwrap();
    assert!(since >= before && since < before + 300, "{failing}");
    let error = failing["note"].as_str().unwrap();
    assert!(error.contains("ntwk-tickets") && error.contains("No such file"), "{error}");
    let table = finish(w.agents("controller", &["ls", "--timeout", "300"])).await;
    let line = table.lines().next().unwrap();
    assert!(line.starts_with("controller: failing since ") && line.ends_with(error), "{table}");
    // its status says the same, and that it's up as yet
    let o = w.agents("controller", &["controller", "status"]).output().unwrap();
    let said = String::from_utf8_lossy(&o.stdout).into_owned();
    assert!(o.status.code() == Some(1) && said.starts_with("controller: ") && said.contains(line.trim_start_matches("controller: ")), "{said}");

    // then it exits, as failed, and `ls` still says so
    let status = w.until("it has given up", async || c.0.try_wait().unwrap()).await;
    assert_eq!(status.code(), Some(1));
    let text = std::fs::read_to_string(&log).unwrap();
    assert!(text.contains(&format!("the controller gives up, as it failed 2 times in a row: {error}")), "{text}");
    assert_eq!(json().await[1]["since"], since);

    // once it's back, one that's started again does its job, and says no more
    std::os::unix::fs::symlink(tickets_bin(), &gone).unwrap();
    let (_again, _) = w.controller_with(&link, &["--give-up", "2"]);
    w.until_agent("idler", "is cleaned up", |a| a.clean == "done").await;
    w.until("`ls` has only the agent", async || Some(json().await).filter(|all| all.len() == 1)).await;
}

/// ntwk-tickets may warn with every command, for days, and do it all the same
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_controller_whose_ntwk_tickets_warns_goes_by_its_exit_code() {
    let w = World::new("warned").await;
    let warning = "this home hasn't caught up with the other nodes: this goes by what's here so far, which may be old";
    let (warns, alone) = (w.at("warns"), w.at("alone"));
    let script = format!("#!/bin/sh\necho \"ntwk-tickets: {warning}\" >&2\n[ ! -e '{}' ] || {{ echo 'ntwk-tickets: no other node is up here' >&2; exit 3; }}\nexec '{}' \"$@\"\n", alone.display(), tickets_bin().display());
    std::fs::write(&warns, script).unwrap();
    std::fs::set_permissions(&warns, std::fs::Permissions::from_mode(0o755)).unwrap();
    std::fs::write(&alone, "").unwrap();
    let (idler, _) = w.work("idler", "says working\nfinish\nsays idle done", &[]).await;
    let (_, dirty_t) = w.work("dirty", "says working\necho x > notes.txt\nfinish\nsays idle done", &[]).await;

    // with no other node up it exits 3, and that's failing, as any but 0 is. Why isn't the warning
    let (_on, log) = w.controller_with(&warns, &[]);
    let text = w.until_logged(&log, "cleanup: failed (1 in a row)").await;
    assert!(text.contains("it's tried again: ntwk-tickets ls: no other node is up here\n") && !text.contains(warning), "{text}");
    assert_eq!(w.agent("idler").await.status, "running");
    let table = finish(w.agents("controller", &["ls", "--timeout", "300"])).await;
    let line = table.lines().next().unwrap();
    assert!(line.starts_with("controller: failing since ") && line.ends_with("ntwk-tickets ls: no other node is up here"), "{table}");

    // one that only warns has done it: an agent is cleaned up, and a comment written, once
    std::fs::remove_file(&alone).unwrap();
    w.until_agent("idler", "is cleaned up", |a| a.clean == "done").await;
    let text = w.until_logged(&log, &format!("said on t-{} that", &dirty_t[..12])).await;
    assert_eq!(w.comments(&dirty_t).await.len(), 1);
    assert!(text.contains(&format!("cleanup: stopping {}", idler.session)) && !text.contains("2 in a row"), "{text}");
    assert_eq!(text.matches(warning).count(), 1, "it's logged, and not with every command: {text}");
    let o = w.agents("controller", &["controller", "status"]).output().unwrap();
    assert!(o.status.success(), "{o:?}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_controller_whose_node_doesnt_start_says_so_in_ls() {
    let dir = tempfile::tempdir().unwrap();
    let node = dir.path().join("home/node");
    std::fs::create_dir_all(&node).unwrap();
    std::fs::write(node.join("log"), [0xff, 0xfe, 0xff]).unwrap();
    let run = |args: &[&str]| {
        let mut c = Command::new(env!("CARGO_BIN_EXE_ntwk-agents"));
        c.args(args).env("NTWK_AGENTS_HOME", dir.path().join("home")).env("NTWK_KEYS", dir.path().join("keys")).env("NTWK_PEERS", dir.path().join("peers"));
        c.stdin(Stdio::null()).output().unwrap()
    };
    let o = run(&["controller", "start"]);
    assert_eq!(o.status.code(), Some(1), "{o:?}");
    let why = String::from_utf8_lossy(&o.stderr).trim().trim_start_matches("ntwk-agents: ").to_string();
    // a command has a home of its own, so `ls` works
    let o = run(&["ls", "--json", "--timeout", "300"]);
    let all: Vec<Value> = serde_json::from_slice(&o.stdout).unwrap_or_else(|e| panic!("{e}: {o:?}"));
    assert_eq!(all.len(), 1, "{all:#?}");
    assert_eq!((all[0]["name"].as_str(), all[0]["status"].as_str()), (Some("controller"), Some("failing")));
    let note = all[0]["note"].as_str().unwrap();
    assert!(note.contains("ntwk-node") && why.contains(note), "{note}\n{why}");
}

#[test]
fn a_ticket_is_done_for_an_agent_only_if_it_was_made_so_after_it_had_it() {
    let read = |changes: &[(&str, &str)]| {
        let changes: Vec<Value> = changes.iter().map(|(k, t)| serde_json::json!({ "author": "me", "kind": k, "text": t })).collect();
        ticket::read(&serde_json::json!({ "changes": changes }).to_string()).unwrap()
    };
    let (given, working, done) = (("link", "agent:aa"), ("status", "in-progress"), ("status", "done"));
    let is = |changes: &[(&str, &str)]| read(changes).done_since_given(&["aa", ""]).is_ok();
    assert!(is(&[given, working, done]) && is(&[given, done, ("comment", "thanks")]));
    // done from before, and being handed out again
    assert!(!is(&[done, given]) && !is(&[done, given, working]));
    // opened again, or never done
    assert!(!is(&[given, done, ("status", "open")]) && !is(&[given]) && !is(&[given, ("status", "closed")]));
    // someone else's
    assert!(!is(&[("link", "agent:bb"), done]) && !is(&[done]));
    // it was given it under the id it had before it was moved
    assert!(read(&[("link", "agent:bb"), done]).done_since_given(&["aa", "bb"]).is_ok());
    assert!(read(&[("comment", "It's kept")]).says("It's") && !read(&[("status", "It's")]).says("It's"));
    // why a command failed: after a warning, and before its usage
    assert_eq!(ticket::why("ntwk-tickets: it may be old\nntwk-tickets: no ticket\nusage: ntwk-tickets ls\n"), Some("no ticket"));
    assert_eq!((ticket::why("\nkilled\n"), ticket::why("\n")), (Some("killed"), None));
    assert!(ticket::read("").is_err() && ticket::read("{}").is_err() && ticket::ids("{}").is_err());
    assert_eq!(ticket::ids(r#"[{"id":"aa"},{"id":"bb"}]"#).unwrap().len(), 2);
}
