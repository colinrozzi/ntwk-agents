//! Agents in containers: a runner and real tmux, but with a `podman` that's a script (its containers
//! are files, and what's run in one runs here, with what's mounted there where it is here), and a
//! `claude` that's one too. So: what the runner does, and what's in the image (podman/room.rs, runner/src/home.sh),
//! not what podman does. Everything of yours they'd touch is in a home of the test's. With real podman, and
//! Claude Code: docs/podman.md.
#![cfg(target_os = "linux")]

use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::OnceLock;
use std::time::Duration;

use ntwk_agents::{Agent, App, Options, RunnerOptions, Start};
use ntwk_host::theater::chain::ChainEvent;
use ntwk_host::theater::id::TheaterId;
use ntwk_host::theater::messages::TheaterCommand;

/// `run` keeps its arguments; `exec` runs the command here, until its container is gone, as podman
/// would: with 137. It notes all it's given, and says, in `calls`
const PODMAN: &str = r#"#!/usr/bin/env bash
at=$PODMAN_AT; mkdir -p "$at"
printf '%s\n' "$@" >> "$at/../calls"
# a command, as in the container that was made with these arguments
inside() {
  local args=$1 from to key value; shift
  local -A mounts
  while read -r option; do
    case $option in
      -v) read -r value; from=${value%%:*}; to=${value#*:}; mounts[${to%:ro}]=$from ;;
      -e) read -r value; key=${value%%=*}; [ "$key" = "$value" ] || { value=${value#*=}; envs[$key]=$value; } ;;
      -w) read -r value; cd "$value" ;;
      localhost/*) break ;;
    esac
  done < "$args"
  for key in "${!envs[@]}"; do value=${envs[$key]}; export "$key=${mounts[$value]:-$value}"; done
  [ "$1" != /bin/ntwk-agents-room ] || { shift; set -- "$ROOM" "$@"; }
  exec "$@"
}
declare -A envs
cmd=$1; shift
case $cmd in
  load) [ -e "$2" ] || { echo "Error: no such file $2" >&2; exit 125; }; echo "Loaded image: localhost/ntwk-agent:test" | tee -a "$at/../calls" ;;
  images) ;;
  run)
    all=("$@")
    while [[ $1 != localhost/* ]]; do case $1 in --name) name=$2 ;; ntwk-runner=*) runner=${1#*=} ;; esac; shift; done
    shift
    printf '%s\n' "${all[@]}" > "$at/$name.$$"
    case " ${all[*]} " in *" --rm "*) inside "$at/$name.$$" "$@" ;; esac
    mv "$at/$name.$$" "$at/$name.args"; echo "$runner" > "$at/$name" ;;
  exec)
    while :; do case $1 in -it | --detach-keys=) shift ;; -e) shift 2 ;; *) break ;; esac; done
    name=$1; shift
    [ -e "$at/$name" ] || { echo "Error: no such container" >&2; exit 125; }
    [ "$1" != sed ] || { cat "$at/$name.oom" 2>/dev/null; exit; }
    (inside "$at/$name.args" "$@") & child=$!
    while kill -0 $child 2>/dev/null; do
      [ -e "$at/$name" ] || { kill -9 $child; wait $child; exit 137; }
      sleep 0.1
    done
    wait $child ;;
  container) [ -e "$at/${!#}" ] && echo true ;;
  ps) [ ! -e "$at/../broken-${3#*runner=}" ] || { echo "Error: it broke" >&2; exit 125; }
    for f in "$at"/*; do case ${f##*/} in *.*) ;; *) grep -qx "${3#*runner=}" "$f" && basename "$f" ;; esac; done; : ;;
  rm) for n; do [ ! -e "$at/../broken-$n" ] || { echo "Error: it broke" >&2; exit 125; }; done
    for n; do case $n in ntwk-*) rm -f "$at/$n" ;; esac; done ;;
  unshare) unshare -r "$@" ;;
  *) echo "podman $cmd?" >&2; exit 1 ;;
esac
"#;

/// The slice that agents are in, which is files here too: it's a folder from /sys/fs/cgroup
const SYSTEMCTL: &str = r#"#!/bin/sh
[ "$2" != show ] || echo "/../../..$PODMAN_AT/../cgroups/agents"
"#;

/// Says what it was given, then does what `do` says, once
const CLAUDE: &str = r#"#!/usr/bin/env bash
printf '%s\n' "$@" > ~/claude-args; echo "${GH_TOKEN:-none}" > ~/claude-token
while :; do
  if [ -e do ]; then what=$(cat do); rm do; case $what in
    die) kill -9 $$ ;; exit) exit 3 ;;
    pipe) rm -f ~/.ntwk-activity; mkfifo ~/.ntwk-activity ;; link) ln -sf "$PWD/note" ~/.ntwk-activity ;; *) echo "$what" > ~/.ntwk-activity.new; mv ~/.ntwk-activity.new ~/.ntwk-activity ;;
  esac; fi
  sleep 0.1
done
"#;

/// This process's home and PATH, which the runner and tmux get theirs from. What's yours there is none of
/// the runner's business: each has a home of its own
fn home() -> &'static Path {
    static HOME: OnceLock<tempfile::TempDir> = OnceLock::new();
    HOME.get_or_init(|| {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().canonicalize().unwrap();
        let bin = home.join("bin");
        std::fs::create_dir(&bin).unwrap();
        for (name, script) in [("podman", PODMAN), ("claude", CLAUDE), ("systemctl", SYSTEMCTL), ("ntwk-agents", "#!/bin/sh\n")] {
            std::fs::write(bin.join(name), script).unwrap();
            std::fs::set_permissions(bin.join(name), std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        std::fs::create_dir_all(home.join("cgroups/agents")).unwrap();
        std::fs::write(home.join("image"), "").unwrap();
        agents_use(&home, 1);
        std::env::set_var("PATH", format!("{}:{}", bin.display(), std::env::var("PATH").unwrap()));
        std::env::set_var("HOME", &home);
        std::env::set_var("PODMAN_AT", home.join("podman"));
        std::env::set_var("ROOM", env!("CARGO_BIN_EXE_ntwk-agents-room"));
        for unset in ["NTWK_KEYS", "NTWK_PEERS", "GH_TOKEN", "NTWK_AGENT_TOKEN"] {
            std::env::remove_var(unset);
        }
        dir
    })
    .path()
}

/// What the kernel says all agents use, in GB of the 18 they may
fn agents_use(home: &Path, gb: u64) {
    let at = home.join("cgroups/agents");
    for (file, says) in [("memory.max", 18 << 30), ("memory.swap.max", 0), ("memory.current", gb << 30), ("memory.stat", 0)] {
        std::fs::write(at.join("new"), if file == "memory.stat" { format!("anon {}\n", gb << 30) } else { format!("{says}\n") }).unwrap();
        std::fs::rename(at.join("new"), at.join(file)).unwrap();
    }
}

/// A tmux server of the test's own: gone, with its socket file, however the test ends
struct Server(PathBuf);

impl Drop for Server {
    fn drop(&mut self) {
        let _ = Command::new("tmux").arg("-S").arg(&self.0).arg("kill-server").output();
    }
}

struct World {
    app: App,
    key: String,
    dir: tempfile::TempDir,
    _server: Server,
}

fn options(dir: &Path) -> RunnerOptions {
    RunnerOptions { name: "test".into(), socket: Some(dir.join("tmux").to_string_lossy().into_owned()), workspaces: None, home: Some(dir.canonicalize().unwrap()) }
}

async fn app(dir: &Path) -> (App, String) {
    let app = App::run(Options { home: dir.join("runner"), keys: dir.join("keys"), sync: ntwk_syncer::free_address().unwrap(), runner: Some(options(dir)), peers_dir: None, as_coordinator: false, controller: None }).await.unwrap();
    for _ in 0..150 {
        if let Some(r) = app.runners().await.unwrap().first() {
            return (app, r.key.clone());
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    panic!("the runner never announced itself");
}

impl World {
    async fn new() -> World {
        home();
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join("work")).unwrap();
        std::fs::create_dir_all(dir.path().join(CONFIG)).unwrap();
        std::fs::write(dir.path().join(".claude.json"), r#"{"theme": "dark", "projects": {"/secret": {"hasTrustDialogAccepted": true}}}"#).unwrap();
        set(dir.path(), "");
        let (app, key) = app(dir.path()).await;
        World { app, key, _server: Server(dir.path().join("tmux")), dir }
    }

    /// The same runner (its key, its events), started afresh
    async fn again(&self) -> App {
        let dir = self.dir.path();
        let home = dir.join("runner2");
        copy(&dir.join("runner/node"), &home.join("node"));
        App::run(Options { home, keys: dir.join("keys"), sync: ntwk_syncer::free_address().unwrap(), runner: Some(options(dir)), peers_dir: None, as_coordinator: false, controller: None }).await.unwrap()
    }

    /// An agent's folder
    fn state(&self, a: &Agent) -> PathBuf {
        self.dir.path().join(".local/share/ntwk-agents/containers").join(&a.session)
    }

    fn work(&self) -> PathBuf {
        self.dir.path().join("work")
    }

    fn agent(&self, name: &str) -> Start {
        Start { name: name.into(), runner: self.key.clone(), run: "claude-code".into(), prompt: "hello there".into(), dir: self.work().to_string_lossy().into_owned(), container: true, ..Start::default() }
    }

    fn tell(&self, what: &str) {
        std::fs::write(self.work().join("doing"), what).unwrap();
        std::fs::rename(self.work().join("doing"), self.work().join("do")).unwrap();
    }

    async fn until(&self, id: &str, what: &str, want: impl Fn(&Agent) -> bool) -> Agent {
        let mut last = None;
        for _ in 0..600 {
            if let Some(a) = self.app.agents().await.unwrap().into_iter().find(|a| a.id == id) {
                if want(&a) {
                    return a;
                }
                last = Some(a);
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        panic!("never {what}; last {last:?}");
    }

    async fn until_is(&self, id: &str, status: &str) -> Agent {
        self.until(id, status, |a| a.status == status).await
    }
}

/// A container, as the podman here has it
fn container(a: &Agent) -> PathBuf {
    home().join("podman").join(format!("ntwk-{}", a.session))
}

const CONFIG: &str = ".config/ntwk-agents";

/// What a runner makes containers with: its runner.toml, with these lines more
fn set(its_home: &Path, more: &str) {
    let h = home().display();
    std::fs::write(its_home.join(CONFIG).join("runner.toml"), format!("image = \"{h}/image\"\nprograms = [\"{h}/bin/claude\", \"{h}/bin/ntwk-agents\"]\n{more}")).unwrap();
}

fn read(p: impl AsRef<Path>) -> String {
    std::fs::read_to_string(p.as_ref()).unwrap_or_else(|e| panic!("{}: {e}", p.as_ref().display()))
}

/// Wait for a file to have this in it
async fn until_says(p: PathBuf, what: &str) -> String {
    for _ in 0..200 {
        if let Some(t) = std::fs::read_to_string(&p).ok().filter(|t| t.contains(what)) {
            return t;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    panic!("{} never said {what}", p.display());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_agent_in_a_container_from_start_to_clean() {
    let w = World::new().await;
    std::fs::write(w.dir.path().join(CONFIG).join("github-token"), "ghp_test\n").unwrap();
    let mut chain = chain(&w.app).await;
    std::fs::create_dir(w.dir.path().join("data")).unwrap();
    let data = w.dir.path().join("data").to_string_lossy().into_owned();
    // as long as a ticket makes it (src/ticket.rs): tmux still takes the whole command
    let prompt = format!("{:<12000}", "hello there");
    let id = w.app.start_agent(&Start { reads: vec![data.clone()], prompt, ..w.agent("boxed") }).await.unwrap();
    let a = w.until_is(&id, "running").await;
    assert!(a.container && a.reads == [data.clone()] && a.socket.ends_with("/tmux"), "{a:?}");

    let args = read(container(&a).with_extension("args"));
    let has = |x: &str| args.contains(x);
    for limit in ["--memory\n8589934592\n", "--memory-swap\n10737418240\n", "--cpus\n4\n", "--pids-limit\n2048\n", "--cgroup-parent\nntwkagents.slice\n", "--read-only\n"] {
        assert!(has(limit), "{limit:?} in {args}");
    }
    let work = w.work();
    assert!(has(&format!("-v\n{0}:{0}\n", work.display())) && has(&format!("-v\n{data}:{data}:ro\n")), "{args}");
    assert!(!args.contains("ghp_test"), "podman isn't told the token");
    // what has its builds wait for room (tests/room.rs) is told where that's measured
    for with in ["NTWK_ROOM_CGROUP=/run/ntwk-agents/cgroup\n", "NTWK_ROOM_AGENT=8589934592\n", ":/run/ntwk-agents/cgroup:ro\n"] {
        assert!(has(with), "{with:?} in {args}");
    }

    // and it has the apps it may report and ask for another agent with, where the host has them
    assert!(has(&format!("-v\n{}:/run/host/bin/ntwk-agents:ro\n", home().join("bin/ntwk-agents").display())), "{args}");

    // Claude Code has its first message and the token, and ~/.claude.json without other projects
    let given = until_says(w.state(&a).join("home/claude-args"), "hello there").await;
    assert!(given.starts_with("--session-id\n") && !given.contains("dangerously") && !given.contains("permission-mode"), "{given}");
    assert_eq!(until_says(w.state(&a).join("home/claude-token"), "\n").await, "ghp_test\n");
    let json = read(w.state(&a).join("home/.claude.json"));
    assert!(json.contains("dark") && !json.contains("/secret"), "{json}");

    // what it says it's doing comes out of the container
    w.tell("idle all \"done\" ✓;");
    w.until(&id, "idle", |a| a.activity == "idle" && a.note == "all \"done\" ✓;").await;

    // all that the runner does and is told is in its chain: what's secret isn't, nor is any of it podman's to tell
    let (mut kept, calls) = (Vec::new(), read(home().join("calls")));
    while let Ok(event) = chain.try_recv() {
        kept.push(String::from_utf8_lossy(&event.1.data).into_owned());
    }
    for there in ["Loaded image: localhost/ntwk-agent:test", "all \\\"done"] {
        assert!(kept.iter().any(|e| e.contains(there) || e.contains(&there.replace('\\', ""))), "the chain has what it's told: {there}");
    }
    for secret in ["ghp_test", "/secret"] {
        assert!(!kept.iter().any(|e| e.contains(secret)) && !calls.contains(secret), "{secret}");
    }

    // downloads are often in folders that can't be written
    std::fs::create_dir(w.state(&a).join("home/registry")).unwrap();
    std::fs::write(w.state(&a).join("home/registry/file"), "").unwrap();
    std::fs::set_permissions(w.state(&a).join("home/registry"), std::fs::Permissions::from_mode(0o555)).unwrap();

    w.app.stop(&id).await.unwrap();
    assert_eq!(w.until_is(&id, "ended").await.why, "stopped");
    assert!(!container(&a).exists(), "its container is gone");
    assert!(w.state(&a).exists(), "and its folder stays, until it's cleaned");
    w.app.clean(&id, false).await.unwrap();
    w.until(&id, "cleaned", |a| a.clean == "done").await;
    assert!(!w.state(&a).exists());
}

/// What a runner's chain has from here on
async fn chain(app: &App) -> tokio::sync::mpsc::Receiver<(TheaterId, ChainEvent)> {
    let (tx, rx) = tokio::sync::oneshot::channel();
    app.runtime().commands.send(TheaterCommand::GetActors { response_tx: tx }).unwrap();
    let (id, ..) = rx.await.unwrap().unwrap().into_iter().find(|(_, name, _)| name.contains("agent-runner")).unwrap();
    let (event_tx, events) = tokio::sync::mpsc::channel(1 << 16);
    let (tx, rx) = tokio::sync::oneshot::channel();
    app.runtime().commands.send(TheaterCommand::SubscribeToActor { actor_id: id, event_tx, response_tx: Some(tx) }).unwrap();
    rx.await.unwrap();
    events
}

/// (the tests beside this one wait too, meanwhile)
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_agent_waits_to_start_while_there_is_no_room_in_memory() {
    /// However this ends, the tests beside it go on
    struct Room;
    impl Drop for Room {
        fn drop(&mut self) {
            agents_use(home(), 1);
        }
    }
    let w = World::new().await;
    let room = Room;
    agents_use(home(), 17);
    let id = w.app.start_agent(&w.agent("later")).await.unwrap();
    let called_off = w.app.start_agent(&w.agent("never")).await.unwrap();
    let pane = || {
        let o = Command::new("tmux").arg("-S").arg(w.dir.path().join("tmux")).args(["capture-pane", "-p", "-t", &format!("later-{}:", &id[..6])]).output().unwrap();
        String::from_utf8_lossy(&o.stdout).into_owned()
    };
    for _ in 0..600 {
        if pane().contains("waiting for memory") {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    let says = pane();
    assert!(says.contains("waiting for memory"), "{says}");
    tokio::time::sleep(Duration::from_secs(2)).await;
    w.until_is(&id, "starting").await;
    w.app.stop(&called_off).await.unwrap();
    assert_eq!(w.until_is(&called_off, "ended").await.why, "stopped before it started");
    drop(room);
    w.until_is(&id, "running").await;
}

/// Claude Code asks about a worktree by its repository's own checkout, whatever is trusted above it,
/// and waits for a person until it's answered. So both are trusted in the agent's own copy, though
/// you never opened the repository; and nothing else is, nor is your own file changed
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_agent_in_a_repo_never_opened_before_has_it_trusted() {
    let w = World::new().await;
    let before = read(w.dir.path().join(".claude.json"));
    let repo = w.dir.path().canonicalize().unwrap().join("repo");
    for args in [&["init", "-q"][..], &["commit", "-q", "--allow-empty", "-m", "first"]] {
        std::fs::create_dir_all(&repo).unwrap();
        let o = Command::new("git").args(["-c", "user.name=test", "-c", "user.email=test@example.com", "-C"]).arg(&repo).args(args).output().unwrap();
        assert!(o.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&o.stderr));
    }
    let trusted = |a: &Agent| -> Vec<String> {
        let json: serde_json::Value = serde_json::from_str(&read(w.state(a).join("home/.claude.json"))).unwrap();
        let mut all: Vec<String> = json["projects"].as_object().unwrap().iter().filter(|(_, p)| p["hasTrustDialogAccepted"] == true).map(|(at, _)| at.clone()).collect();
        all.sort();
        all
    };

    let id = w.app.start_agent(&Start { dir: String::new(), repos: vec![repo.to_string_lossy().into_owned()], ..w.agent("first") }).await.unwrap();
    let a = w.until_is(&id, "running").await;
    let tree = Path::new(&a.workspace).join("repo");
    assert!(tree.join(".git").is_file(), "a worktree: {a:?}");
    let mut both = vec![repo.to_string_lossy().into_owned(), tree.to_string_lossy().into_owned()];
    both.sort();
    assert_eq!(trusted(&a), both);

    // and a folder that's no repository
    let id = w.app.start_agent(&w.agent("plain")).await.unwrap();
    let b = w.until_is(&id, "running").await;
    assert_eq!(trusted(&b), [w.work().to_string_lossy()]);
    assert_eq!(read(w.dir.path().join(".claude.json")), before, "yours is as it was");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_crashed_agent_is_resumed_once_and_then_waits() {
    let w = World::new().await;
    let id = w.app.start_agent(&w.agent("crasher")).await.unwrap();
    let a = w.until_is(&id, "running").await;
    let args = w.state(&a).join("home/claude-args");
    let uuid = until_says(args.clone(), "hello there").await.lines().nth(1).unwrap().to_string();
    assert_eq!(read(w.state(&a).join("home/claude-token")), "none\n", "with no token file there's no token");
    assert!(w.app.resume(&id).await.is_err(), "it hasn't crashed");

    w.tell("die");
    let b = w.until(&id, "resumed", |a| a.status == "running" && a.crashes == 1).await;
    assert_eq!((b.crash.as_str(), &b.session), ("it was killed", &a.session));
    let again = until_says(args.clone(), "--resume").await;
    assert!(again.starts_with(&format!("--resume\n{uuid}\n")) && again.contains("You were stopped: it was killed"), "{again}");
    assert!(!again.contains("hello there"), "its first message isn't said again");

    // the second time, its container killed: it waits
    std::fs::remove_file(container(&a)).unwrap();
    let b = w.until(&id, "crashed again", |a| a.crashes == 2).await;
    assert_eq!((b.status.as_str(), b.crash.as_str()), ("crashed", "its container was killed"));
    tokio::time::sleep(Duration::from_secs(5)).await;
    assert_eq!(w.until_is(&id, "crashed").await.crashes, 2, "it's still waiting");
    assert!(!container(&a).exists());

    // until it's asked for; and then an exit of its own is its end
    w.app.resume(&id).await.unwrap();
    w.until_is(&id, "running").await;
    until_says(args, "its container was killed").await;
    w.tell("exit");
    assert_eq!(w.until_is(&id, "ended").await.why, "exited 3");
    assert!(!container(&a).exists());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_crashed_agent_can_be_stopped() {
    let w = World::new().await;
    let id = w.app.start_agent(&w.agent("quitter")).await.unwrap();
    w.until_is(&id, "running").await;
    for n in 1..=2 {
        w.tell("die");
        w.until(&id, "crashed", |a| a.crashes == n && (n == 2 || a.status == "running")).await;
    }
    w.app.stop(&id).await.unwrap();
    assert_eq!(w.until_is(&id, "ended").await.why, "stopped");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_command_that_is_killed_is_over_and_what_cannot_start_says_why() {
    let w = World::new().await;
    // not run again: who knows what it did already
    std::fs::write(w.work().join("k.sh"), "kill -9 $$").unwrap();
    let id = w.app.start_agent(&Start { run: "command".into(), prompt: "sh k.sh".into(), ..w.agent("command") }).await.unwrap();
    let a = w.until_is(&id, "ended").await;
    assert_eq!((a.why.as_str(), a.crashes), ("it was killed", 0));

    let refused = |a: Start| { let app = &w.app; async move { app.start_agent(&a).await } };
    let gone = Start { reads: vec!["/no/such/folder".into()], ..w.agent("reader") };
    let home_too = Start { reads: vec!["~".into()], ..w.agent("nosy") };
    let outside = Start { reads: vec!["/data".into()], container: false, ..w.agent("outside") };
    assert!(refused(outside).await.unwrap_err().contains("in a container"));
    let id = w.app.start_agent(&gone).await.unwrap();
    assert_eq!(w.until_is(&id, "ended").await.why, "no such directory: /no/such/folder");
    let id = w.app.start_agent(&home_too).await.unwrap();
    let why = w.until_is(&id, "ended").await.why;
    assert!(why.starts_with("couldn't make its container: ") && why.contains("has your home in it"), "{why}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_runner_that_comes_back_keeps_its_agents_containers_and_removes_the_rest() {
    let w = World::new().await;
    let id = w.app.start_agent(&w.agent("stays")).await.unwrap();
    let a = w.until_is(&id, "running").await;
    let (left, others) = (home().join("podman/ntwk-left-123456"), home().join("podman/ntwk-another-123456"));
    std::fs::write(&left, &w.key).unwrap();
    std::fs::write(&others, "another runner's key").unwrap();
    let again = w.again().await;
    until_gone(&left).await;
    assert!(others.exists() && container(&a).exists(), "another runner's, and a running agent's");
    drop(again);
}

/// Enough cleans, each an event, for several of the pages of 64 a node tells its history in
const LONG: u32 = 300;

/// The runner's first tick comes before it's been told the last of a long history: what it knows of
/// by then isn't all its agents
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_runner_with_a_long_history_comes_back_to_all_its_agents() {
    let w = World::new().await;
    let past = w.app.start_agent(&w.agent("past")).await.unwrap();
    w.until_is(&past, "running").await;
    w.app.stop(&past).await.unwrap();
    w.until_is(&past, "ended").await;
    // (two asked for before the core has seen the first are one event)
    while w.app.agents().await.unwrap()[0].cleans < LONG {
        w.app.clean(&past, false).await.unwrap();
    }
    // the last its node was told of: it's in none of the first pages
    let id = w.app.start_agent(&w.agent("latest")).await.unwrap();
    let a = w.until_is(&id, "running").await;
    let left = home().join("podman/ntwk-over-123456");
    std::fs::write(&left, &w.key).unwrap();

    let again = w.again().await;
    until_gone(&left).await;
    assert!(container(&a).exists(), "a running agent's container was removed");
    // and it still is after a few ticks more
    tokio::time::sleep(Duration::from_secs(5)).await;
    let now = again.agents().await.unwrap().into_iter().find(|a| a.id == id).unwrap();
    assert_eq!((now.status.as_str(), now.crashes), ("running", 0), "{now:?}");
    assert!(container(&a).exists());
}

/// Wait for a container that no agent has to be removed: the runner has begun
async fn until_gone(left: &Path) {
    for _ in 0..300 {
        if !left.exists() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    panic!("no agent has {}, and it's still there", left.display());
}

fn copy(from: &Path, to: &Path) {
    assert!(Command::new("mkdir").arg("-p").arg(to.parent().unwrap()).status().unwrap().success());
    assert!(Command::new("cp").arg("-r").args([from, to]).status().unwrap().success());
}

/// A kind's defaults, and what a start says over them; the longest brief and the most of a ticket with one
/// (src/ticket.rs) still fit in tmux's command
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_kind_says_whether_it_is_in_a_container_unless_its_start_does() {
    let w = World::new().await;
    let kind = w.dir.path().join(CONFIG).join("kinds/boxed-kind");
    std::fs::create_dir_all(&kind).unwrap();
    let (data, more) = (w.dir.path().join("data"), w.dir.path().join("more"));
    for d in [&data, &more] {
        std::fs::create_dir(d).unwrap();
    }
    let (data, more) = (data.to_string_lossy().into_owned(), more.to_string_lossy().into_owned());
    std::fs::write(kind.join("kind.toml"), format!("container = true\nmodel = \"opus\"\nreads = [\"{data}\"]\n")).unwrap();
    std::fs::write(kind.join("brief.md"), format!("{:x<6000}", "You review.")).unwrap();
    let of_kind = |name: &str| Start { container: false, kind: "boxed-kind".into(), prompt: format!("{:y<6000}", "a ticket"), ..w.agent(name) };

    let id = w.app.start_agent(&of_kind("k-boxed")).await.unwrap();
    let a = w.until_is(&id, "running").await;
    assert_eq!((a.container, &a.reads, a.model.as_str(), a.kind.as_str(), a.brief.len()), (true, &vec![data.clone()], "opus", "boxed-kind", 64));
    assert!(read(container(&a).with_extension("args")).contains(&format!("-v\n{data}:{data}:ro\n")));
    let given = until_says(w.state(&a).join("home/claude-args"), "a ticket").await;
    assert!(given.contains("--model\nopus\nYou review.xxx") && given.contains("xxx\n\na ticketyyy"), "{given}");

    // it goes on as it was, with its model, and isn't briefed again
    std::fs::write(kind.join("kind.toml"), "model = \"other\"\n").unwrap();
    w.tell("die");
    let a = w.until(&id, "resumed", |a| a.status == "running" && a.crashes == 1).await;
    let given = until_says(w.state(&a).join("home/claude-args"), "You were stopped").await;
    assert!(a.container && given.contains("--model\nopus\nYou were stopped") && !given.contains("You review."), "{given}");
    w.app.stop(&id).await.unwrap();
    w.until_is(&id, "ended").await;

    std::fs::write(kind.join("kind.toml"), format!("container = true\nreads = [\"{data}\"]\n")).unwrap();
    let id = w.app.start_agent(&Start { reads: vec![more.clone()], ..of_kind("k-reads") }).await.unwrap();
    let a = w.until_is(&id, "running").await;
    assert!(a.container && a.reads == [more], "{a:?}");
    let id = w.app.start_agent(&Start { no_container: true, ..of_kind("k-host") }).await.unwrap();
    let a = w.until_is(&id, "running").await;
    assert!(!a.container && a.reads.is_empty() && !container(&a).exists(), "{a:?}");

    // one that says nothing of it is in one
    std::fs::remove_file(kind.join("kind.toml")).unwrap();
    let id = w.app.start_agent(&of_kind("k-silent")).await.unwrap();
    assert!(w.until_is(&id, "running").await.container);
}

/// Each waits for the next: an agent can't keep the runner from the others
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_agent_that_makes_something_else_of_what_it_says_holds_up_no_one() {
    let w = World::new().await;
    let id = w.app.start_agent(&w.agent("odd")).await.unwrap();
    w.until_is(&id, "running").await;
    w.tell("idle first");
    w.until(&id, "idle", |a| a.note == "first").await;
    std::fs::write(w.work().join("note"), "blocked yours").unwrap();
    for what in ["pipe", "link"] {
        w.tell(what);
        let other = w.app.start_agent(&w.agent(what)).await.unwrap();
        w.until_is(&other, "running").await;
        w.app.stop(&other).await.unwrap();
        w.until_is(&other, "ended").await;
        assert_eq!(w.until_is(&id, "running").await.note, "first", "{what}");
    }
    w.tell("idle again");
    w.until(&id, "idle again", |a| a.note == "again").await;
}

/// One that a runner from before this started has in its pane what sets the options on its session: it isn't asked
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_agent_from_before_the_runner_made_containers_goes_on_as_it_was() {
    let w = World::new().await;
    let id = w.app.start_agent(&w.agent("older")).await.unwrap();
    let a = w.until_is(&id, "running").await;
    let tmux = |args: &[&str]| assert!(Command::new("tmux").arg("-S").arg(w.dir.path().join("tmux")).args(args).status().unwrap().success());
    let pane = format!("={}:", a.session);
    tmux(&["set-option", "-t", &pane, "-u", "@ntwk-asked"]);
    tmux(&["set-option", "-t", &pane, "@ntwk-activity", "idle said by its pane "]);
    w.until(&id, "said by its pane", |a| a.note == "said by its pane").await;
    tmux(&["set-option", "-t", &pane, "@ntwk-why", "out of memory: it may have 8g "]);
    w.tell("die");
    let a = w.until(&id, "resumed", |a| a.status == "running" && a.crashes == 1).await;
    assert_eq!(a.crash, "out of memory: it may have 8g");
    w.tell("idle in a new one");
    w.until(&id, "asked", |a| a.note == "in a new one").await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn what_containers_are_made_with_is_read_each_time_and_says_what_is_wrong() {
    let w = World::new().await;
    let toml = w.dir.path().join(CONFIG).join("runner.toml");
    for (says, why) in [
        (None, "this runner runs no agents in containers: there's no ~/.config/ntwk-agents/runner.toml"),
        (Some("programs = []"), "runner.toml: it doesn't say what the agents' image is"),
        (Some("image = \"/no/such\"\nprograms = []"), "there's no claude in programs"),
        (Some("image = \"/no/such\"\nprograms = [\"/no/such/claude\"]"), "there's no program /no/such/claude"),
        (Some("image = \"/i\"\n[limits]\nmemory = \"lots\""), "memory is a size"),
        (Some("imgae = \"/i\""), "there's no imgae"),
    ] {
        match says {
            Some(s) => std::fs::write(&toml, s).unwrap(),
            None => std::fs::remove_file(&toml).unwrap(),
        }
        let id = w.app.start_agent(&w.agent("wrong")).await.unwrap();
        let a = w.until_is(&id, "ended").await;
        assert!(a.why.starts_with("couldn't make its container: ") && a.why.contains(why), "{why}: {}", a.why);
    }
    // one outside a container has no need of any of it
    let id = w.app.start_agent(&Start { container: false, ..w.agent("outside") }).await.unwrap();
    w.until_is(&id, "running").await;
    // (the next is in the same folder, and would share what it's told)
    w.app.stop(&id).await.unwrap();
    w.until_is(&id, "ended").await;

    set(w.dir.path(), "[limits]\nmemory = \"1g\"\ncpus = 2\n");
    let id = w.app.start_agent(&w.agent("small")).await.unwrap();
    let a = w.until_is(&id, "running").await;
    let args = read(container(&a).with_extension("args"));
    assert!(args.contains("--memory\n1073741824\n--memory-swap\n3221225472\n--cpus\n2\n"), "{args}");

    // killed when memory had run out; and there's no container to go on in, so it waits
    std::fs::write(container(&a).with_extension("oom"), "1\n").unwrap();
    std::fs::remove_file(&toml).unwrap();
    w.tell("die");
    let a = w.until(&id, "crashed again", |a| a.crashes == 2).await;
    assert!(a.crash.starts_with("couldn't make its container: this runner runs no agents"), "{a:?}");
    set(w.dir.path(), "");
    w.app.resume(&id).await.unwrap();
    w.until_is(&id, "running").await;
}

/// A repo in a folder that the runner looks for names in
fn named_repo(w: &World, at: &str) -> PathBuf {
    let repo = w.dir.path().canonicalize().unwrap().join(at);
    std::fs::create_dir_all(&repo).unwrap();
    git(&repo, &["init", "-q"]);
    git(&repo, &["commit", "-q", "--allow-empty", "-m", "first"]);
    repo
}

fn git(dir: &Path, args: &[&str]) -> String {
    let o = Command::new("git").args(["-c", "user.name=test", "-c", "user.email=test@example.com", "-C"]).arg(dir).args(args).output().unwrap();
    assert!(o.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&o.stderr));
    String::from_utf8_lossy(&o.stdout).trim().to_string()
}

/// Between the start of its container and its own there may be a long wait, and what its repo's name leads to may change
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_agent_that_waits_keeps_the_workspace_it_was_made_and_one_that_never_began_leaves_none() {
    struct Room;
    impl Drop for Room {
        fn drop(&mut self) {
            agents_use(home(), 1);
        }
    }
    let w = World::new().await;
    let repo = named_repo(&w, "src/thing");
    let toml = w.dir.path().join(CONFIG).join("runner.toml");
    let made_with = read(&toml);
    std::fs::write(&toml, format!("repos = [\"~/src\"]\n{made_with}")).unwrap();
    let on_thing = |name: &str| Start { dir: String::new(), repos: vec!["thing".into()], ..w.agent(name) };

    let room = Room;
    agents_use(home(), 17);
    let id = w.app.start_agent(&on_thing("waits")).await.unwrap();
    let never = w.app.start_agent(&on_thing("never")).await.unwrap();
    let space = |name: &str, id: &str| repo.parent().unwrap().join(".agents").join(format!("{name}-{}", &id[..6]));
    for s in [space("waits", &id), space("never", &never)] {
        for _ in 0..300 {
            // its session is there once its container is
            let there = Command::new("tmux").arg("-S").arg(w.dir.path().join("tmux")).args(["has-session", "-t", &format!("={}", s.file_name().unwrap().to_str().unwrap())]).output().unwrap();
            if there.status.success() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        assert!(s.join("thing/.git").exists(), "{}", s.display());
    }
    named_repo(&w, "other/thing");
    std::fs::write(&toml, format!("repos = [\"~/other\"]\n{made_with}")).unwrap();
    w.app.stop(&never).await.unwrap();
    assert_eq!(w.until_is(&never, "ended").await.why, "stopped before it started");
    assert!(!space("never", &never).exists(), "nobody was told of it, so it's gone");

    drop(room);
    let a = w.until_is(&id, "running").await;
    assert_eq!(a.workspace, space("waits", &id).to_string_lossy());
    w.app.stop(&id).await.unwrap();
    w.until_is(&id, "ended").await;
    w.app.clean(&id, false).await.unwrap();
    w.until(&id, "cleaned", |a| a.clean == "done").await;
    assert!(!space("waits", &id).exists() && !w.state(&a).exists());
    assert_eq!(git(&repo, &["branch", "--list", "agent/*"]), "");
}

/// What goes wrong that's the runner's, and no agent's end, is where `ntwk-agents runner status` finds it
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn what_goes_wrong_in_a_runner_is_in_its_status() {
    let w = World::new().await;
    let status = |f: &str| w.dir.path().join("runner/status").join(f);
    assert_eq!(read(status("up")).lines().take(2).collect::<Vec<_>>(), ["test", &w.key]);
    assert!(!status("failing").exists());
    let broken = home().join(format!("broken-{}", w.key));
    std::fs::write(&broken, "").unwrap();
    let id = w.app.start_agent(&w.agent("fine")).await.unwrap();
    w.until_is(&id, "running").await;
    until_says(status("failing"), "yes").await;
    let error = read(status("error"));
    assert!(error.contains("containers may be left over") && error.contains("it broke"), "{error}");
    // it isn't over because it's some ticks later, but once it has been done
    let over = async || {
        for _ in 0..450 {
            if read(status("failing")) == "no" {
                return;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        panic!("it's never over: {}", read(status("error")));
    };
    tokio::time::sleep(Duration::from_secs(6)).await;
    assert_eq!(read(status("failing")), "yes");
    std::fs::remove_file(broken).unwrap();
    over().await;

    // and so for a container that stays when its agent has ended
    let a = w.until_is(&id, "running").await;
    let broken = home().join(format!("broken-ntwk-{}", a.session));
    std::fs::write(&broken, "").unwrap();
    w.app.stop(&id).await.unwrap();
    w.until_is(&id, "ended").await;
    until_says(status("failing"), "yes").await;
    tokio::time::sleep(Duration::from_secs(6)).await;
    assert!(read(status("failing")) == "yes" && container(&a).exists());
    std::fs::remove_file(broken).unwrap();
    over().await;
    assert!(!container(&a).exists());
}

/// A few containers are asked each tick, in turn, and one is made: all come to it
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn more_agents_than_are_asked_at_once_are_all_heard() {
    let w = World::new().await;
    let mut ids = Vec::new();
    for n in 0..6 {
        let dir = w.work().join(n.to_string());
        std::fs::create_dir(&dir).unwrap();
        std::fs::write(dir.join("do"), format!("done number {n}")).unwrap();
        ids.push(w.app.start_agent(&Start { dir: dir.to_string_lossy().into_owned(), ..w.agent(&format!("many{n}")) }).await.unwrap());
    }
    for (n, id) in ids.iter().enumerate() {
        w.until(id, "heard", |a| a.activity == "done" && a.note == format!("number {n}")).await;
    }
}
