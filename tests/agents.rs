//! A front end and a runner, each an app (its runtime, the root, its node and core; the runner's
//! with its runner too), syncing over loopback. The runner's agents run in real tmux, on a socket
//! of the test's own, so they never touch your sessions; they run commands, not Claude.

mod accepts;
mod stalls;

use std::path::Path;
use std::time::Duration;

use ntwk_agents::{Agent, App, Options, RunnerOptions, Start};

struct Pair {
    front: App,
    runner: App,
    /// the runner's key
    key: String,
    socket: String,
    _homes: (tempfile::TempDir, tempfile::TempDir),
    _server: Server,
}

/// A tmux server of the test's own: gone, with its socket file, however the test ends
struct Server(String);

impl Drop for Server {
    fn drop(&mut self) {
        let path = std::process::Command::new("tmux").args(["-L", &self.0, "display-message", "-p", "#{socket_path}"]).output();
        let _ = std::process::Command::new("tmux").args(["-L", &self.0, "kill-server"]).output();
        if let Ok(out) = path {
            let path = String::from_utf8_lossy(&out.stdout).trim().to_string();
            if path.ends_with(&self.0) {
                let _ = std::fs::remove_file(path);
            }
        }
    }
}

fn opts(home: &Path, keys: &Path, runner: Option<RunnerOptions>) -> Options {
    Options { home: home.to_path_buf(), keys: keys.to_path_buf(), sync: ntwk_syncer::free_address().unwrap(), runner, peers_dir: None, as_coordinator: false, controller: None }
}

/// A front end and a runner of mine (one key folder), connected
async fn pair(keys: &Path, test: &str) -> Pair {
    pair_in(keys, test, None).await
}

/// The same, its runner putting workspaces in `workspaces`
async fn pair_in(keys: &Path, test: &str, workspaces: Option<&Path>) -> Pair {
    let (a, b) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let socket = format!("ntwk-agents-test-{}-{test}", std::process::id());
    // a server with someone else's session on it already, like yours: tmux answers some questions
    // about a missing session differently once a server is running
    let server = Server(socket.clone());
    let decoy = std::process::Command::new("tmux").args(["-L", &socket, "new-session", "-d", "-s", "decoy", "sleep", "600"]).status().unwrap();
    assert!(decoy.success());
    let runner = App::run(opts(b.path(), keys, Some(RunnerOptions { name: "test".into(), socket: Some(socket.clone()), workspaces: workspaces.map(Path::to_path_buf), ..RunnerOptions::default() }))).await.unwrap();
    let front = App::run(opts(a.path(), keys, None)).await.unwrap();
    front.add_peer(runner.listen()).await.unwrap();
    // the runner's announcement arrives at the front end
    let mut key = String::new();
    for _ in 0..150 {
        if let Some(r) = front.runners().await.unwrap().first() {
            key = r.key.clone();
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert!(!key.is_empty(), "the runner showed up at the front end");
    Pair { front, runner, key, socket, _homes: (a, b), _server: server }
}

/// Wait until the front end sees the agent in this status
async fn until(app: &App, id: &str, status: &str) -> Agent {
    let mut last = None;
    for _ in 0..200 {
        if let Some(a) = app.agents().await.unwrap().into_iter().find(|a| a.id == id) {
            if a.status == status {
                return a;
            }
            last = Some(a);
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    panic!("{id}: never {status}; last {last:?}");
}

fn tmux_has(socket: &str, session: &str) -> bool {
    std::process::Command::new("tmux").args(["-L", socket, "has-session", "-t", &format!("={session}")]).status().map(|s| s.success()).unwrap_or(false)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_agent_runs_in_tmux_and_stops() {
    let keys = tempfile::tempdir().unwrap();
    let p = pair(keys.path(), "stop").await;
    let dir = tempfile::tempdir().unwrap();
    let id = p.front.start("sleeper", &p.key, "command", &dir.path().to_string_lossy(), "sleep 300").await.unwrap();

    let a = until(&p.front, &id, "running").await;
    assert!(a.session.starts_with("sleeper-"), "{}", a.session);
    assert!(tmux_has(&p.socket, &a.session), "its tmux session is there");
    // the runner's node sees the same
    assert_eq!(until(&p.runner, &id, "running").await.session, a.session);

    p.front.stop(&id).await.unwrap();
    let a = until(&p.front, &id, "ended").await;
    assert_eq!(a.why, "stopped");
    assert!(!tmux_has(&p.socket, &a.session), "its session is gone");

    // each node has written what counts, for itself: the same, and neither has the other's
    let status = p.front.status().await.unwrap();
    let fleet = format!("sha256:{}", status.lines().find_map(|l| l.strip_prefix("fleet ")).unwrap());
    let (mut front, mut runner) = (accepts::accepts(p._homes.0.path(), &fleet), accepts::accepts(p._homes.1.path(), &fleet));
    for _ in 0..50 {
        if front.graph == runner.graph {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
        (front, runner) = (accepts::accepts(p._homes.0.path(), &fleet), accepts::accepts(p._homes.1.path(), &fleet));
    }
    assert_eq!(front.graph, runner.graph);
    // the fleet, the runner's add, the agent, running, stop, ended
    assert!(front.graph.len() >= 6, "{front:?}");
    assert_ne!(front.producer, runner.producer);
    assert!(!accepts::stored(p._homes.0.path()).iter().any(|id| runner.ids.contains(id)));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_agent_that_exits_is_ended_with_its_status() {
    let keys = tempfile::tempdir().unwrap();
    let p = pair(keys.path(), "exit").await;
    let dir = tempfile::tempdir().unwrap();
    let id = p.front.start("quitter", &p.key, "command", &dir.path().to_string_lossy(), "true").await.unwrap();
    assert_eq!(until(&p.front, &id, "ended").await.why, "exited 0");

    let id = p.front.start("failer", &p.key, "command", &dir.path().to_string_lossy(), "false").await.unwrap();
    assert_eq!(until(&p.front, &id, "ended").await.why, "exited 1");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_missing_directory_is_refused_not_run_at_home() {
    let keys = tempfile::tempdir().unwrap();
    let p = pair(keys.path(), "dir").await;
    let id = p.front.start("lost", &p.key, "command", "/no/such/dir/anywhere", "sleep 300").await.unwrap();
    let a = until(&p.front, &id, "ended").await;
    assert_eq!(a.why, "no such directory: /no/such/dir/anywhere");
    assert!(!tmux_has(&p.socket, "lost-"), "nothing started");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn only_whoever_started_an_agent_stops_it_and_only_its_runner_reports() {
    let keys = tempfile::tempdir().unwrap();
    let p = pair(keys.path(), "who").await;
    let dir = tempfile::tempdir().unwrap();
    let id = p.front.start("mine", &p.key, "command", &dir.path().to_string_lossy(), "sleep 300").await.unwrap();
    until(&p.front, &id, "running").await;
    // the front end holds no runner key: it can't say an agent ended
    let (_, core) = p.front.core().await.unwrap();
    let r = ntwk_host::call(&core, "ntwk:agents/core.ended", vec![ntwk_host::theater::pack_bridge::Value::String(id.clone()), ntwk_host::theater::pack_bridge::Value::String("lies".into())]).await;
    assert!(r.is_err(), "{r:?}");
    p.front.stop(&id).await.unwrap();
    assert_eq!(until(&p.front, &id, "ended").await.why, "stopped");
}

// ── workspaces ──────────────────────────────────────────────────────────────

fn git(dir: &Path, args: &[&str]) -> String {
    let out = std::process::Command::new("git")
        .args(["-c", "user.name=test", "-c", "user.email=test@example.com", "-c", "init.defaultBranch=main", "-C"])
        .arg(dir)
        .args(args)
        .output()
        .unwrap();
    assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

/// Two repos side by side, each with a commit: `<parent>/one` and `<parent>/two`
fn repos(parent: &Path) -> Vec<String> {
    ["one", "two"]
        .iter()
        .map(|n| {
            let r = parent.join(n);
            std::fs::create_dir(&r).unwrap();
            git(&r, &["init", "-q"]);
            std::fs::write(r.join(format!("{n}.txt")), n).unwrap();
            git(&r, &["add", "."]);
            git(&r, &["commit", "-qm", "first"]);
            r.canonicalize().unwrap().to_string_lossy().into_owned()
        })
        .collect()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_agent_works_in_a_workspace_of_its_own_beside_its_other_repos() {
    let keys = tempfile::tempdir().unwrap();
    let (work, spaces) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let spaces_dir = spaces.path().canonicalize().unwrap();
    let p = pair_in(keys.path(), "ws", Some(&spaces_dir)).await;
    let rs = repos(work.path());

    // it starts in the first repo's worktree, and the second is beside it, as ../two
    let id = p.front.start_in("seer", &p.key, "command", &rs, "", "test -f ../two/two.txt").await.unwrap();
    let a = until(&p.front, &id, "ended").await;
    assert_eq!(a.why, "exited 0", "{a:?}");
    assert_eq!(a.workspace, spaces_dir.join(&a.session).to_string_lossy());
    assert_eq!(a.branch, format!("agent/{}", a.session));
    let ws = Path::new(&a.workspace);
    for (r, n) in rs.iter().zip(["one", "two"]) {
        assert_eq!(git(&ws.join(n), &["branch", "--show-current"]), a.branch, "its worktree of {n} is on its branch");
        assert_eq!(git(Path::new(r), &["branch", "--show-current"]), "main", "the repo itself is left alone");
    }

    // the workspace outlives it, until it's cleaned
    p.front.clean(&id, false).await.unwrap();
    let a = until_clean(&p.front, &id, 1).await;
    assert_eq!(a.clean, "done");
    assert!(!ws.exists(), "its workspace is gone");
    for r in &rs {
        assert_eq!(git(Path::new(r), &["branch", "--list", &a.branch]), "", "and its branch");
        assert_eq!(git(Path::new(r), &["worktree", "list"]).lines().count(), 1, "and its worktree");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_workspace_with_work_in_it_is_kept_unless_forced() {
    let keys = tempfile::tempdir().unwrap();
    let work = tempfile::tempdir().unwrap();
    let p = pair_in(keys.path(), "keep", None).await;
    let rs = repos(work.path());

    // with no place for workspaces given, they go beside the first repo, in .agents
    let id = p.front.start_in("maker", &p.key, "command", &rs, "", "touch made.txt").await.unwrap();
    let a = until(&p.front, &id, "ended").await;
    assert_eq!(a.why, "exited 0");
    let root = work.path().canonicalize().unwrap().join(".agents");
    assert_eq!(Path::new(&a.workspace), root.join(&a.session));
    let one = Path::new(&a.workspace).join("one");

    // it can't be cleaned while it's running, and only once asked for
    p.front.clean(&id, false).await.unwrap();
    let a = until_clean(&p.front, &id, 1).await;
    assert_eq!(a.clean, "kept: uncommitted changes in one (/clean force removes it anyway)");
    assert!(one.join("made.txt").exists());

    // committed, but on no other branch and no remote: still kept
    git(&one, &["add", "."]);
    git(&one, &["commit", "-qm", "made"]);
    p.front.clean(&id, false).await.unwrap();
    let a = until_clean(&p.front, &id, 2).await;
    assert_eq!(a.clean, "kept: 1 commit in one on no remote (/clean force removes it anyway)");

    // once main has it, nothing would be lost
    git(Path::new(&rs[0]), &["merge", "-q", "--ff-only", &a.branch]);
    p.front.clean(&id, false).await.unwrap();
    assert_eq!(until_clean(&p.front, &id, 3).await.clean, "done");

    // and forced, it goes whatever is in it
    let id = p.front.start_in("dirty", &p.key, "command", &rs, "", "touch mess.txt").await.unwrap();
    until(&p.front, &id, "ended").await;
    p.front.clean(&id, true).await.unwrap();
    let a = until_clean(&p.front, &id, 1).await;
    assert_eq!(a.clean, "done");
    assert!(!Path::new(&a.workspace).exists());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_workspace_from_a_base_that_isnt_there_is_refused() {
    let keys = tempfile::tempdir().unwrap();
    let work = tempfile::tempdir().unwrap();
    let p = pair_in(keys.path(), "base", None).await;
    let rs = repos(work.path());
    let id = p.front.start_in("lost", &p.key, "command", &rs, "no-such-branch", "sleep 300").await.unwrap();
    let a = until(&p.front, &id, "ended").await;
    assert!(a.why.starts_with("couldn't make its workspace: one: "), "{}", a.why);
    assert!(!tmux_has(&p.socket, "lost-"), "nothing started");

    // and cleaning is for ended agents only
    let id = p.front.start_in("busy", &p.key, "command", &rs, "main", "sleep 300").await.unwrap();
    until(&p.front, &id, "running").await;
    assert!(p.front.clean(&id, false).await.is_err(), "it's still running");
    p.front.stop(&id).await.unwrap();
    until(&p.front, &id, "ended").await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn what_an_agent_is_for_is_kept_on_every_node_and_is_an_id() {
    let keys = tempfile::tempdir().unwrap();
    let work = tempfile::tempdir().unwrap();
    let p = pair_in(keys.path(), "for", None).await;
    let rs = repos(work.path());
    let ticket = "3f".repeat(32);
    let fixer = |ticket: &str| Start { r#for: ticket.into(), name: "fixer".into(), runner: p.key.clone(), run: "command".into(), repos: rs.clone(), prompt: "true".into(), ..Start::default() };
    let id = p.front.start_agent(&fixer(&ticket)).await.unwrap();
    assert_eq!(until(&p.front, &id, "ended").await.r#for, ticket);
    assert_eq!(until(&p.runner, &id, "ended").await.r#for, ticket);
    // most are for nothing in particular, whatever their prompt says
    let id = p.front.start_in("other", &p.key, "command", &rs, "", &format!("true for {ticket}")).await.unwrap();
    assert_eq!(until(&p.front, &id, "ended").await.r#for, "");
    let short = p.front.start_agent(&fixer("t-3f3f3f")).await;
    assert!(short.unwrap_err().contains("64 hex"));
}

/// Wait until the agent's workspace has been cleaned, or kept, the `nth` time that was asked. For a moment
/// after asking again, the app still has the answer from before
async fn until_clean(app: &App, id: &str, nth: u32) -> Agent {
    let mut last = None;
    for _ in 0..200 {
        if let Some(a) = app.agents().await.unwrap().into_iter().find(|a| a.id == id) {
            if a.cleans == nth && (a.clean == "done" || a.clean.starts_with("kept")) {
                return a;
            }
            last = Some(a);
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    panic!("{id}: never cleaned; last {last:?}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_store_with_events_before_their_genesis_still_shows_every_agent_whole() {
    // a node that syncs from nothing stores events as they come, so a machine's later events may
    // be stored (and listed again on start) before its genesis
    let keys = tempfile::tempdir().unwrap();
    let p = pair(keys.path(), "order").await;
    let dir = tempfile::tempdir().unwrap();
    let id = p.front.start("early", &p.key, "command", &dir.path().to_string_lossy(), "sleep 300").await.unwrap();
    until(&p.front, &id, "running").await;
    p.front.stop(&id).await.unwrap();
    until(&p.front, &id, "ended").await;

    // the front end's events, logged with every genesis last
    let from = p._homes.0.path().join("node");
    let copy = tempfile::tempdir().unwrap();
    let to = copy.path().join("node");
    std::fs::create_dir_all(to.join("events")).unwrap();
    for f in std::fs::read_dir(from.join("events")).unwrap() {
        let f = f.unwrap();
        std::fs::copy(f.path(), to.join("events").join(f.file_name())).unwrap();
    }
    let log = std::fs::read_to_string(from.join("log")).unwrap();
    let (geneses, rest): (Vec<&str>, Vec<&str>) = log.lines().partition(|l| l.split(' ').nth(1) == Some("-"));
    assert!(!geneses.is_empty() && !rest.is_empty());
    let reordered: String = rest.iter().chain(&geneses).map(|l| format!("{l}\n")).collect();
    std::fs::write(to.join("log"), reordered).unwrap();

    // on its own, with no one to sync with, it shows the agent ended
    let alone = App::run(opts(copy.path(), keys.path(), None)).await.unwrap();
    let a = until(&alone, &id, "ended").await;
    assert_eq!(a.why, "stopped");
    assert_eq!(a.session, until(&p.front, &id, "ended").await.session, "its running event too");
}

/// A repo with a script that builds as cargo would, and leaves other things too; then stays, if told to
fn builder(repo: &Path) {
    std::fs::write(repo.join(".gitignore"), "target\n*.env\n").unwrap();
    let script = "mkdir -p target/debug app/target/dep/.git\n\
        for f in target/debug/bin app/target/dep/.git/HEAD notes.txt my.env; do echo x > $f; done\n\
        touch built\n\
        [ -z \"$1\" ] || exec sleep 300\n";
    std::fs::write(repo.join("build.sh"), script).unwrap();
    // a folder of that name that's tracked isn't build output
    std::fs::create_dir_all(repo.join("src/target")).unwrap();
    std::fs::write(repo.join("src/target/mod.rs"), "x").unwrap();
    git(repo, &["add", "."]);
    git(repo, &["add", "-f", "src/target/mod.rs"]);
    git(repo, &["commit", "-qm", "builds"]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_ended_agents_build_output_goes_and_the_rest_of_its_workspace_stays() {
    let keys = tempfile::tempdir().unwrap();
    let work = tempfile::tempdir().unwrap();
    let p = pair_in(keys.path(), "built", None).await;
    let rs = repos(work.path());
    let repo = Path::new(&rs[0]);
    builder(repo);
    // the checkout's own is its owner's
    std::fs::create_dir(repo.join("target")).unwrap();

    for (name, command) in [("exits", "sh build.sh"), ("stopped", "sh build.sh stay")] {
        let id = p.front.start_in(name, &p.key, "command", &rs, "", command).await.unwrap();
        if name == "stopped" {
            let one = Path::new(&until(&p.front, &id, "running").await.workspace).join("one");
            for _ in 0..100 {
                if one.join("built").exists() {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
            assert!(one.join("target/debug/bin").exists(), "it's left alone while its agent runs");
            p.front.stop(&id).await.unwrap();
        }
        let a = until(&p.front, &id, "ended").await;
        let one = Path::new(&a.workspace).join("one");
        assert!(one.join("built").exists(), "{a:?}");
        assert!(!one.join("target").exists() && !one.join("app/target").exists(), "{name}: its build output is gone");
        for kept in ["notes.txt", "my.env", "src/target/mod.rs"] {
            assert!(one.join(kept).exists(), "{name}: {kept} is kept");
        }
    }
    assert!(repo.join("target").exists());
}

/// The key of a runner of mine that this front end knows, and that has gone: an agent on it is just an event
async fn gone_runner(front: &App, keys: &Path, socket: &str) -> String {
    let away = tempfile::tempdir().unwrap();
    std::fs::copy(keys.join("ntwk-me.key"), away.path().join("ntwk-me.key")).unwrap();
    let elsewhere = tempfile::tempdir().unwrap();
    let gone = App::run(opts(elsewhere.path(), away.path(), Some(RunnerOptions { name: "gone".into(), socket: Some(socket.to_string()), ..RunnerOptions::default() }))).await.unwrap();
    gone.add_peer(front.listen()).await.unwrap();
    for _ in 0..150 {
        if let Some(r) = front.runners().await.unwrap().into_iter().find(|r| r.name == "gone") {
            return r.key;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    panic!("the other runner never showed up");
}

/// A front end that has nothing yet has all there is once it's caught up, also when that's more than a
/// node tells of at once
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_new_front_end_that_caught_up_has_the_whole_fleet() {
    let keys = tempfile::tempdir().unwrap();
    let p = pair(keys.path(), "whole").await;
    let dir = tempfile::tempdir().unwrap();
    let key = gone_runner(&p.front, keys.path(), &p.socket).await;
    for n in 0..150 {
        p.front.start(&format!("a{n}"), &key, "command", &dir.path().to_string_lossy(), "true").await.unwrap();
    }
    for _ in 0..3 {
        let home = tempfile::tempdir().unwrap();
        let new = App::run(opts(home.path(), keys.path(), None)).await.unwrap();
        new.add_peer(p.front.listen()).await.unwrap();
        let connected = tokio::time::Instant::now();
        while new.caught_up().await.unwrap().is_none() {
            assert!(connected.elapsed() < Duration::from_secs(10), "it never connected");
        }
        assert_eq!(new.agents().await.unwrap().len(), 150, "after {:?}", connected.elapsed());
    }
}

/// A node of mine that stops reading holds up no other of mine: another connects, gets everything, and is
/// heard. One whose ntwk is older is dropped first, which takes a little longer
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_node_that_stops_reading_holds_up_no_other() {
    for before in [false, true] {
        let (keys, homes) = (tempfile::tempdir().unwrap(), (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap()));
        let k = App::run(opts(homes.0.path(), keys.path(), None)).await.unwrap();
        let b = App::run(opts(homes.1.path(), keys.path(), None)).await.unwrap();
        let gone = gone_runner(&k, keys.path(), &format!("ntwk-agents-test-{}-stops", std::process::id())).await;
        // with more to say to them, in all, than the sockets hold
        let mut last = String::new();
        for n in 0..7 {
            last = k.start(&format!("a{n}"), &gone, "command", "/", &"x".repeat(900 << 10)).await.unwrap();
        }
        let _stopped = stalls::stops_reading(keys.path(), k.listen(), before).await;
        b.add_peer(k.listen()).await.unwrap();
        for _ in 0..600 {
            if b.agents().await.unwrap().len() == 7 {
                break;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        assert_eq!(b.agents().await.unwrap().len(), 7);
        b.stop(&last).await.unwrap();
        for _ in 0..600 {
            if k.agents().await.unwrap() == b.agents().await.unwrap() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        assert_eq!(k.agents().await.unwrap(), b.agents().await.unwrap());
    }
}
