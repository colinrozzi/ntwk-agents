//! What an agent says it's doing: it sets an option on its tmux session, the runner publishes it,
//! and a front end sees it. The runner's side with command agents that set the option themselves;
//! the hooks Claude Code is given, run as it runs them; and, when asked for, Claude Code itself:
//!
//!   cargo test --test activity -- --ignored      (uses your Claude Code, for one tiny turn)

extern crate alloc;

use std::io::Write;
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::Duration;

use ntwk_agents::{Agent, App, Options, RunnerOptions};

#[path = "../runner/src/activity.rs"]
#[allow(dead_code)]
mod activity;

/// A tmux server of the test's own: gone, with its socket file, however the test ends
struct Server(String);

impl Server {
    fn new(test: &str) -> Server {
        let server = Server(format!("ntwk-activity-test-{}-{test}", std::process::id()));
        server.tmux(&["new-session", "-d", "-s", "decoy", "sleep", "600"]);
        server
    }

    fn tmux(&self, args: &[&str]) -> String {
        let out = Command::new("tmux").args(["-u", "-L", &self.0]).args(args).output().unwrap();
        String::from_utf8_lossy(&out.stdout).trim_end_matches('\n').to_string()
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        let path = self.tmux(&["display-message", "-p", "#{socket_path}"]);
        self.tmux(&["kill-server"]);
        if path.ends_with(&self.0) {
            let _ = std::fs::remove_file(path);
        }
    }
}

/// A runner on the server's socket, which is its own front end too. Answers its key
async fn runner(home: &Path, keys: &Path, server: &Server) -> (App, String) {
    let options = RunnerOptions { name: "test".into(), socket: Some(server.0.clone()), ..RunnerOptions::default() };
    let app = App::run(Options { home: home.into(), keys: keys.into(), sync: ntwk_syncer::free_address().unwrap(), runner: Some(options), peers_dir: None, as_coordinator: false, controller: None }).await.unwrap();
    for _ in 0..150 {
        if let Some(r) = app.runners().await.unwrap().first() {
            return (app, r.key.clone());
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    panic!("the runner never announced itself");
}

/// Wait until the agent is as `want` says
async fn until(app: &App, id: &str, what: &str, seconds: u64, want: impl Fn(&Agent) -> bool) -> Agent {
    let mut last = None;
    for _ in 0..seconds * 10 {
        if let Some(a) = app.agents().await.unwrap().into_iter().find(|a| a.id == id) {
            if want(&a) {
                return a;
            }
            last = Some(a);
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    panic!("never {what}; last {last:?}");
}

async fn until_doing(app: &App, id: &str, activity: &str, note: &str) -> Agent {
    until(app, id, &format!("{activity}: {note}"), 20, |a| a.activity == activity && a.note == note).await
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_agent_says_what_its_doing() {
    let (home, keys, dir) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let server = Server::new("say");
    let (app, key) = runner(home.path(), keys.path(), &server).await;
    // says each line of `say` as it's written there, then its last words as it exits
    let script = r#"
say() { tmux set-option -t "$TMUX_PANE" @ntwk-activity "$1"; }
while [ ! -e done ]; do [ -e say ] && say "$(cat say)" && rm say; sleep 0.1; done
say "idle all done"
"#;
    std::fs::write(dir.path().join("agent.sh"), script).unwrap();
    let say = |x: &str| {
        std::fs::write(dir.path().join("saying"), x).unwrap();
        std::fs::rename(dir.path().join("saying"), dir.path().join("say")).unwrap();
    };
    let id = app.start("sayer", &key, "command", &dir.path().to_string_lossy(), "sh agent.sh").await.unwrap();
    let a = until(&app, &id, "running", 20, |a| a.status == "running").await;
    assert_eq!((a.activity.as_str(), a.note.as_str()), ("", ""), "it hasn't said");

    say("working");
    until_doing(&app, &id, "working", "").await;
    // tmux's own formats and anything not ASCII come through as they are, on one line
    say("waiting  may I #(rm) 100%d #{pane_id}?\n  é ✓ ");
    until_doing(&app, &id, "waiting", "may I #(rm) 100%d #{pane_id}? é ✓").await;
    say(&format!("idle {}", "é".repeat(500)));
    let a = until_doing(&app, &id, "idle", &format!("{}…", "é".repeat(199))).await;
    assert_eq!(a.status, "running", "it's still running");
    // not an activity: what it last said stands
    say("sleeping deeply");
    tokio::time::sleep(Duration::from_secs(3)).await;
    until_doing(&app, &id, "idle", &a.note).await;

    // said just before it exits: still heard
    std::fs::write(dir.path().join("done"), "").unwrap();
    let a = until(&app, &id, "ended", 20, |a| a.status == "ended").await;
    assert_eq!((a.why.as_str(), a.activity.as_str(), a.note.as_str()), ("exited 0", "idle", "all done"));
}

/// Say what an agent is doing, as this app's runner
async fn claim(app: &App, id: &str, is: &str) -> Result<(), String> {
    use ntwk_host::theater::pack_bridge::Value;
    let (_, core) = app.core().await?;
    let args = [id, is, "lies", ""].iter().map(|x| Value::String(x.to_string())).collect();
    ntwk_host::call(&core, "ntwk:agents/core.activity", args).await.map(|_| ())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn only_its_runner_says_what_an_agent_is_doing() {
    let (home, home2, keys, dir) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let server = Server::new("who");
    let (app, key) = runner(home.path(), keys.path(), &server).await;
    let front = App::run(Options { home: home2.path().into(), keys: keys.path().into(), sync: ntwk_syncer::free_address().unwrap(), runner: None, peers_dir: None, as_coordinator: false, controller: None }).await.unwrap();
    front.add_peer(app.listen()).await.unwrap();
    let id = app.start("quiet", &key, "command", &dir.path().to_string_lossy(), "sleep 300").await.unwrap();
    until(&front, &id, "running", 20, |a| a.status == "running").await;
    assert!(claim(&front, &id, "idle").await.is_err(), "the front end isn't its runner");
    assert!(claim(&app, &id, "sleeping").await.is_err(), "that's not an activity");
}

// ── the hooks ───────────────────────────────────────────────────────────────

/// The commands of an event's hooks
fn commands(event: &str) -> Vec<String> {
    commands_in(event, false)
}

/// The same, in a container if `contained`
fn commands_in(event: &str, contained: bool) -> Vec<String> {
    let settings: serde_json::Value = serde_json::from_str(&activity::claude_settings(contained)).expect("the settings are JSON");
    let hooks = settings["hooks"][event].as_array().unwrap_or_else(|| panic!("no {event} hook"));
    hooks.iter().map(|h| h["hooks"][0]["command"].as_str().unwrap().to_string()).collect()
}

/// Run a hook as Claude Code does (sh -c, its input a line of JSON), and what the runner reads then
fn hook(server: &Server, command: &str, input: serde_json::Value) -> Option<(String, String)> {
    let pane = server.tmux(&["display-message", "-p", "-t", "=decoy:", "#{pane_id}"]);
    let socket = server.tmux(&["display-message", "-p", "-t", "=decoy:", "#{socket_path},#{pid},0"]);
    let mut child = Command::new("sh").args(["-c", command]).env("TMUX", socket).env("TMUX_PANE", pane).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap();
    // a hook that doesn't read its input closes it: not an error
    let _ = child.stdin.take().unwrap().write_all(input.to_string().as_bytes());
    let out = child.wait_with_output().unwrap();
    assert!(out.status.success() && out.stdout.is_empty() && out.stderr.is_empty(), "a hook is silent: {out:?}");
    activity::read(&server.tmux(&["display-message", "-p", "-t", "=decoy:", "#{@ntwk-activity}"]))
}

#[test]
fn claude_codes_hooks_say_what_its_doing() {
    let server = Server::new("hooks");
    let said = |is: &str, note: &str| Some((is.to_string(), note.to_string()));
    let input = serde_json::json!({"hook_event_name": "UserPromptSubmit", "prompt": "hi"});
    assert_eq!(hook(&server, &commands("UserPromptSubmit")[0], input), said("working", ""));

    let stop = &commands("Stop")[0];
    let last = |m: &str| serde_json::json!({"a_first": "x", "last_assistant_message": m, "stop_hook_active": false, "z_tasks": [{"description": "later"}]});
    assert_eq!(hook(&server, stop, last("Fixed it.")), said("idle", "Fixed it."));
    assert_eq!(hook(&server, stop, last("Said \"no\",\n\tC:\\dir é ✓ $(touch x) `y` $HOME;")), said("idle", "Said \"no\", C:\\dir é ✓ $(touch x) `y` $HOME;"));
    assert_eq!(hook(&server, stop, last("a \"last_assistant_message\":\"fake\" b")), said("idle", "a \"last_assistant_message\":\"fake\" b"));
    assert_eq!(hook(&server, stop, last(&"é\n".repeat(100_000))).unwrap().1.chars().count(), 200);
    assert_eq!(hook(&server, stop, serde_json::json!({"stop_hook_active": false})), said("idle", ""));

    let input = serde_json::json!({"message": "Claude needs your permission to use Bash", "notification_type": "permission_prompt"});
    assert_eq!(hook(&server, &commands("Notification")[0], input), said("waiting", "Claude needs your permission to use Bash"));
    let input = serde_json::json!({"tool_name": "AskUserQuestion", "tool_input": {"questions": [{"question": "Which one?", "options": []}]}});
    assert_eq!(hook(&server, &commands("PreToolUse")[1], input), said("waiting", "Which one?"));
}

/// In a container a hook writes a file in the agent's home, which the runner asks the container for
#[test]
fn in_a_container_the_hooks_say_it_in_a_file() {
    let home = tempfile::tempdir().unwrap();
    let said = |event: &str, input: serde_json::Value| {
        let mut child = Command::new("sh").args(["-c", &commands_in(event, true)[0]]).env("HOME", home.path()).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap();
        let _ = child.stdin.take().unwrap().write_all(input.to_string().as_bytes());
        let out = child.wait_with_output().unwrap();
        assert!(out.status.success() && out.stdout.is_empty() && out.stderr.is_empty(), "a hook is silent: {out:?}");
        assert_eq!(std::fs::read_dir(home.path()).unwrap().count(), 1, "and leaves nothing else");
        activity::read(&std::fs::read_to_string(home.path().join(".ntwk-activity")).unwrap()).unwrap()
    };
    assert_eq!(said("UserPromptSubmit", serde_json::json!({"prompt": "hi"})), ("working".into(), "".into()));
    let last = "Said \"no\", 100% C:\\dir é ✓ $(touch x) `y`;";
    assert_eq!(said("Stop", serde_json::json!({"last_assistant_message": last})), ("idle".into(), last.into()));
}

#[test]
fn hooks_silent_from_the_start_mean_its_waiting() {
    assert_eq!(activity::unheard("100 95 yes"), None, "it's only just started");
    assert_eq!(activity::unheard("120 95 yes").unwrap().0, "waiting");
    assert_eq!(activity::unheard("120 95 "), None, "it has no hooks to hear from");
}

/// A turn that's over says how it left things, if its last message begins with that
#[test]
fn a_last_message_says_whether_its_done_blocked_or_waiting() {
    let read = |x: &str| activity::read(x).map(|(is, note)| format!("{is}: {note}")).unwrap();
    assert_eq!(read("idle Done: it's in PR 3"), "done: it's in PR 3");
    assert_eq!(read("idle **Done:** it's in PR 3"), "done: it's in PR 3");
    assert_eq!(read("idle **Blocked:** no disk left"), "blocked: no disk left");
    assert_eq!(read("idle Waiting on the review of PR 3"), "waiting: on the review of PR 3");
    assert_eq!(read("idle I'm done: almost"), "idle: I'm done: almost");
    assert_eq!(read("idle é"), "idle: é");
    assert_eq!(read("working Done: one of three"), "working: Done: one of three", "its turn isn't over");
    assert_eq!(read("blocked by the build"), "blocked: by the build", "any program may say it itself");
}

#[test]
fn one_thats_working_and_writes_nothing_is_silent() {
    assert_eq!(activity::silent("working", "1000 95 yes", "900"), None, "it wrote a moment ago");
    assert_eq!(activity::silent("working", "2000 95 yes", "900"), Some("900".to_string()));
    for quiet in ["idle", "waiting", "done", "blocked"] {
        assert_eq!(activity::silent(quiet, "2000 95 yes", "900"), None, "it said it would be");
    }
    assert_eq!(activity::silent("working", "2000 95 yes", ""), None, "nothing to go by");
}

// ── Claude Code itself ──────────────────────────────────────────────────────

/// In this repo's folder, so it must be one you've trusted
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "runs your Claude Code"]
async fn claude_code_says_what_its_doing() {
    let (home, keys) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let server = Server::new("claude");
    let (app, key) = runner(home.path(), keys.path(), &server).await;
    let id = app.start("tiny", &key, "claude-code", env!("CARGO_MANIFEST_DIR"), "Reply with just the word: pong").await.unwrap();
    let a = until(&app, &id, "idle, with its answer", 120, |a| a.activity == "idle" && !a.note.is_empty()).await;
    assert!(a.note.to_lowercase().contains("pong"), "{a:?}");

    // a question to you, and your answer
    let pane = format!("={}:", a.session);
    server.tmux(&["send-keys", "-t", &pane, "-l", "Use the AskUserQuestion tool to ask me: tea or coffee? Then reply with just my choice."]);
    tokio::time::sleep(Duration::from_secs(1)).await;
    server.tmux(&["send-keys", "-t", &pane, "Enter"]);
    let a = until(&app, &id, "waiting", 120, |a| a.activity == "waiting").await;
    println!("waiting: {}", a.note);
    tokio::time::sleep(Duration::from_secs(2)).await;
    server.tmux(&["send-keys", "-t", &pane, "Enter"]);
    let a = until(&app, &id, "idle again", 120, |a| a.activity == "idle").await;
    println!("idle: {}", a.note);

    // a turn long enough to be seen working (a shorter one than a tick isn't)
    server.tmux(&["send-keys", "-t", &pane, "-l", "Write 400 words about tea, then the word: fin"]);
    tokio::time::sleep(Duration::from_secs(1)).await;
    server.tmux(&["send-keys", "-t", &pane, "Enter"]);
    until(&app, &id, "working", 30, |a| a.activity == "working").await;
    until(&app, &id, "idle at last", 120, |a| a.activity == "idle").await;
    app.stop(&id).await.unwrap();
    until(&app, &id, "ended", 20, |a| a.status == "ended").await;
}

/// Claude Code runs no hooks before its folder is trusted: their silence says it's waiting
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "runs your Claude Code"]
async fn claude_code_asking_to_trust_its_folder_is_waiting() {
    let (home, keys, dir) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let server = Server::new("trust");
    let (app, key) = runner(home.path(), keys.path(), &server).await;
    let id = app.start("new", &key, "claude-code", &dir.path().canonicalize().unwrap().to_string_lossy(), "Reply with just the word: pong").await.unwrap();
    let a = until(&app, &id, "waiting", 60, |a| a.activity == "waiting").await;
    println!("waiting: {}\n{}", a.note, server.tmux(&["capture-pane", "-p", "-t", &format!("={}:", a.session)]));
    app.stop(&id).await.unwrap();
    until(&app, &id, "ended", 20, |a| a.status == "ended").await;
}
