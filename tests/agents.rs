//! A front end and a runner, each an app (its runtime, the root, its node and core; the runner's
//! with its runner too), syncing over loopback. The runner's agents run in real tmux, on a socket
//! of the test's own, so they never touch your sessions; they run commands, not Claude.

use std::path::Path;
use std::time::Duration;

use ntwk_agents::{Agent, App, Options, RunnerOptions};

struct Pair {
    front: App,
    runner: App,
    /// the runner's key
    key: String,
    socket: String,
    _homes: (tempfile::TempDir, tempfile::TempDir),
}

impl Drop for Pair {
    fn drop(&mut self) {
        let _ = std::process::Command::new("tmux").args(["-L", &self.socket, "kill-server"]).output();
    }
}

fn opts(home: &Path, keys: &Path, runner: Option<RunnerOptions>) -> Options {
    Options { home: home.to_path_buf(), keys: keys.to_path_buf(), sync: ntwk_syncer::free_address().unwrap(), runner, peers_dir: None }
}

/// A front end and a runner of mine (one key folder), connected
async fn pair(keys: &Path, test: &str) -> Pair {
    let (a, b) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let socket = format!("ntwk-agents-test-{}-{test}", std::process::id());
    // a server with someone else's session on it already, like yours: tmux answers some questions
    // about a missing session differently once a server is running
    let decoy = std::process::Command::new("tmux").args(["-L", &socket, "new-session", "-d", "-s", "decoy", "sleep", "600"]).status().unwrap();
    assert!(decoy.success());
    let runner = App::run(opts(b.path(), keys, Some(RunnerOptions { name: "test".into(), socket: Some(socket.clone()) }))).await.unwrap();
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
    Pair { front, runner, key, socket, _homes: (a, b) }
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
