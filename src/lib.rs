//! ntwk-agents, from a host: run the app, and talk to its agent core.
//!
//! [`App::run`] starts a Theater runtime (runtime.rs) and the root actor in it, which spawns the
//! app's node, agent core and (on a runner) runner as its children. The commands and
//! the tests are this host: they call the core through [`App`].

extern crate alloc;

pub mod runtime;
#[path = "../rules/src/target.rs"]
pub mod target;

use std::fs::File;
use std::path::{Path, PathBuf};
use std::time::Duration;

use ntwk_host::theater::actor::ActorHandle;
use ntwk_host::theater::id::TheaterId;
use ntwk_host::theater::pack_bridge::{Value, ValueType};

/// Where agent cores on this machine list themselves, to find each other: `$NTWK_PEERS/agents`
pub fn default_peers_dir() -> PathBuf {
    ntwk_syncer::default_peers_dir().join("agents")
}

/// An agent, as every node of mine sees it
#[derive(Debug, Clone, Default, PartialEq, serde::Serialize)]
pub struct Agent {
    pub id: String,
    /// the id it had before it was moved here from the format before this one, or empty: a name for it too, and
    /// what its session and its branch are named by
    pub was: String,
    pub name: String,
    /// who started it
    pub author: String,
    /// the key of the runner that runs it
    pub runner: String,
    /// claude-code or command
    pub run: String,
    pub dir: String,
    pub prompt: String,
    /// starting, running, crashed, stopping or ended
    pub status: String,
    /// its tmux session, once running
    pub session: String,
    /// why it ended
    pub why: String,
    /// what it was doing when last heard from: working, idle (its turn is over), waiting, done or
    /// blocked; silent (it said it was working, and isn't heard from any more); or empty (it doesn't
    /// say)
    pub activity: String,
    /// a few words with that: its last result, or what it's waiting for or blocked by
    pub note: String,
    /// silent: since when, in seconds of Unix time
    pub since: Option<u64>,
    /// with a workspace of its own: what it works on ([`target::Target`]), and the ref that worktrees of the ones that
    /// don't name one start from
    pub repos: Vec<String>,
    pub base: String,
    /// once running: its workspace, and the branch it works on there
    pub workspace: String,
    pub branch: String,
    /// what there is to know of that workspace: where a push goes of a PR's. Or empty
    pub workspace_note: String,
    /// what it's for, by id (a ticket of ntwk-tickets), or empty
    pub r#for: String,
    /// its workspace's removal: "", asked, asked force, done, or kept: <why>
    pub clean: String,
    /// how many times its workspace's removal has been asked for
    pub cleans: u32,
    /// it runs in a container of its own, with limits
    pub container: bool,
    /// in one: the folders it may read besides its own
    pub reads: Vec<String>,
    /// the model Claude Code is to use, or empty: its own default
    pub model: String,
    /// the kind it was started as, or empty; and, once its runner has read that, the sha256 of the brief it
    /// got from it. Until then the three above are only what its start says itself
    pub kind: String,
    pub brief: String,
    /// the tmux socket its session is on, a full path; empty: tmux's own, or its runner didn't say
    pub socket: String,
    /// how many times it has crashed, and why the last time
    pub crashes: u32,
    pub crash: String,
    /// crashed, and asked to be resumed
    pub resume: bool,
}

#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct Runner {
    pub key: String,
    pub name: String,
}

/// An agent to start. Only `name`, `runner` and `run` are always needed, and `dir` or `repos`
#[derive(Debug, Clone, Default)]
pub struct Start {
    pub name: String,
    /// its key
    pub runner: String,
    /// claude-code (the prompt is its first message) or command (the prompt is its command line)
    pub run: String,
    pub prompt: String,
    /// where it runs, if it has no workspace
    pub dir: String,
    /// for a workspace of its own: a worktree of each repo, by its [`target::Target`] (`theater`, `~/work/theater@main`,
    /// `theater#12`), else from `base` (empty: each repo's HEAD), on a branch of its own, side by side
    /// as the repos are. It starts in the first
    pub repos: Vec<String>,
    pub base: String,
    /// what it's for: a ticket's id
    pub r#for: String,
    /// in a container of its own, with limits
    pub container: bool,
    /// and there, folders it may read besides its own
    pub reads: Vec<String>,
    /// the model Claude Code is to use; empty: its kind's, or its own default
    pub model: String,
    /// a kind: a folder on its runner (`~/.config/ntwk-agents/kinds/<kind>`) with defaults for
    /// `container`, `reads` and `model`, and a brief that comes before the prompt
    pub kind: String,
    /// not in a container, whatever its kind says
    pub no_container: bool,
}

/// To be a runner: what it's called, and the tmux socket its agents' sessions are on
#[derive(Clone, Default)]
pub struct RunnerOptions {
    pub name: String,
    /// a full path (`tmux -S`), or a name (`tmux -L`); none: `$XDG_RUNTIME_DIR/tmux-<uid>/default`
    pub socket: Option<String>,
    /// where agents' workspaces go; none: beside an agent's first repo, in `.agents`
    pub workspaces: Option<PathBuf>,
    /// your home, a full path: in `.config/ntwk-agents` there are its kinds, and runner.toml, what it makes containers
    /// with. None: it has no kinds, and runs no agents in containers
    pub home: Option<PathBuf>,
}

/// The folder that has both of these in it
fn around(a: &Path, b: &Path) -> PathBuf {
    a.ancestors().find(|x| b.starts_with(x)).unwrap_or(Path::new("/")).to_path_buf()
}

/// To be a controller, which does what follows from an event, by rules (docs/controllers.md)
#[derive(Clone)]
pub struct ControllerOptions {
    /// ntwk-tickets: a name on its PATH, or a path
    pub tickets: String,
    /// the rule that stops an agent whose ticket is done, and cleans its workspace, is on
    pub cleanup: bool,
    /// the rule that starts the next agent of a ticket, once its plan is posted, or approved: with this, which is
    /// ntwk-agents, by its path. None: it's off
    pub handoffs: Option<String>,
}

/// Whether a controller can do its job
#[derive(Debug, Clone, PartialEq)]
pub struct Standing {
    /// the last time, it did all there was to do. Before the first time it isn't so, with no failures either
    pub works: bool,
    /// how many times in a row it couldn't, half a minute apart
    pub failures: u32,
    /// why, the last time
    pub error: String,
}

/// What to run
pub struct Options {
    /// the app's files: its node's store is `home/node`
    pub home: PathBuf,
    /// your keys ([`ntwk_host::default_keys`])
    pub keys: PathBuf,
    /// where the core syncs. On port 0 (any free one) no other core can be told where it is, so it
    /// isn't listed: it connects to the ones that are ([`UNLISTED`])
    pub sync: String,
    /// to run agents too
    pub runner: Option<RunnerOptions>,
    /// where the cores on this machine list themselves (none: not listed, and finding no one)
    pub peers_dir: Option<PathBuf>,
    /// to sign what's written as the agent that coordinates the others for you, with its own key
    /// (`ntwk-coordinator`, made if there's none yet). The node is still yours, and syncs as you.
    /// Not for a runner, which writes as itself
    pub as_coordinator: bool,
    /// to be a controller, of the agents that whoever this signs as started. Not for a runner
    pub controller: Option<ControllerOptions>,
}

impl Options {
    /// Not a runner, your keys, listed in [`default_peers_dir`]
    pub fn new(home: impl Into<PathBuf>, sync: String) -> Self {
        Options { home: home.into(), keys: ntwk_host::default_keys(), sync, runner: None, peers_dir: Some(default_peers_dir()), as_coordinator: false, controller: None }
    }
}

/// Where a core syncs that others needn't find: any free port, unlisted. For an app that's gone
/// again soon, as every core keeps trying the addresses it has found
pub const UNLISTED: &str = "127.0.0.1:0";

/// What an agent's genesis says for one in a container
const CONTAINER: &str = "container";
/// And for one that isn't to be in one, though its kind may say so
const HOST: &str = "host";

/// How often an unlisted core looks for others
const LOOK: Duration = Duration::from_secs(1);

/// How long nothing new must arrive, for [`App::caught_up`]: from this app's own store, if it's connected
/// to no one; and before it gives up on the others
const QUIET: Duration = Duration::from_millis(500);
const PATIENCE: Duration = Duration::from_secs(5);

/// How many homes [`App::run_spare`] tries
const SPARES: u32 = 1000;

/// A home is one app's at a time: its node reads its store once, at start, and then only adds to
/// it. None: another app has it. The lock goes with the file, however the process ends
fn lock(home: &Path) -> Result<Option<File>, String> {
    std::fs::create_dir_all(home).map_err(|e| format!("{}: {e}", home.display()))?;
    let path = home.join("lock");
    let file = File::options().create(true).truncate(false).write(true).open(&path).map_err(|e| format!("{}: {e}", path.display()))?;
    match file.try_lock() {
        Ok(()) => Ok(Some(file)),
        Err(std::fs::TryLockError::WouldBlock) => Ok(None),
        Err(std::fs::TryLockError::Error(e)) => Err(format!("{}: {e}", path.display())),
    }
}

/// The same, but if another has it that's asked once more in a moment: it may only be someone who asks whether it's
/// [`in_use`]
async fn lock_soon(home: &Path) -> Result<Option<File>, String> {
    if let Some(l) = lock(home)? {
        return Ok(Some(l));
    }
    tokio::time::sleep(Duration::from_millis(20)).await;
    lock(home)
}

/// Whether an app is up in this home: ntwk-agents' own, or a keeper's, which takes the same lock. Nothing is made there.
/// (It's asked by taking the lock for a moment, with others who ask)
pub fn in_use(home: &Path) -> Result<bool, String> {
    let path = home.join("lock");
    let failed = |e: std::io::Error| format!("{}: {e}", path.display());
    let file = match File::open(&path) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        r => r.map_err(failed)?,
    };
    match file.try_lock_shared() {
        Ok(()) => Ok(false),
        Err(std::fs::TryLockError::WouldBlock) => Ok(true),
        Err(std::fs::TryLockError::Error(e)) => Err(failed(e)),
    }
}

/// The addresses listed in a peers folder
fn listed(dir: &Path) -> Vec<String> {
    let Ok(entries) = std::fs::read_dir(dir) else { return Vec::new() };
    entries.filter_map(|e| std::fs::read_to_string(e.ok()?.path()).ok()).map(|a| a.trim().to_string()).filter(|a| !a.is_empty()).collect()
}

/// Tell the root of every core listed in `dir`: it connects to the ones new to it
async fn meet(root: &ActorHandle, dir: &Path) {
    for address in listed(dir) {
        let _ = runtime::call(root, "ntwk:agents/peers.add-peer", vec![s(&address)]).await;
    }
}

/// A task that ends with its owner
struct Task(tokio::task::JoinHandle<()>);

impl Drop for Task {
    fn drop(&mut self) {
        self.0.abort();
    }
}

/// The app, running. Dropping it takes it out of the peers folder
pub struct App {
    runtime: runtime::Runtime,
    root: ActorHandle,
    key: String,
    writer: String,
    sync: String,
    _discovery: ntwk_syncer::Discovery,
    _looking: Option<Task>,
    _lock: File,
}

impl App {
    pub async fn run(opts: Options) -> Result<App, String> {
        match lock_soon(&opts.home).await? {
            Some(l) => App::run_locked(opts, l, true).await,
            None => Err(format!("{} is in use by another ntwk-agents", opts.home.display())),
        }
    }

    /// Run in the first home no other app is using, of the folders `1`, `2`, ... in `spares` (and not in
    /// `opts.home`). So any number run at once, each with a node store of its own, which it keeps for whoever is
    /// next. What its actors log goes nowhere
    pub async fn run_spare(mut opts: Options, spares: &Path) -> Result<App, String> {
        for n in 1..=SPARES {
            let home = spares.join(n.to_string());
            if let Some(l) = lock(&home)? {
                opts.home = home;
                return App::run_locked(opts, l, false).await;
            }
        }
        Err(format!("every home in {} is in use", spares.display()))
    }

    async fn run_locked(opts: Options, lock: File, logs: bool) -> Result<App, String> {
        if opts.as_coordinator && opts.runner.is_some() {
            return Err("a runner writes as itself, not as the coordinator".to_string());
        }
        if opts.controller.is_some() && opts.runner.is_some() {
            return Err("a controller is an app of its own, not a runner's".to_string());
        }
        let home = std::fs::canonicalize({
            std::fs::create_dir_all(&opts.home).map_err(|e| format!("{}: {e}", opts.home.display()))?;
            &opts.home
        })
        .map_err(|e| e.to_string())?;
        let listen = vec![opts.sync.clone()];
        let programs: Vec<&str> = opts.controller.iter().flat_map(|c| [Some(c.tickets.as_str()), c.handoffs.as_deref()]).flatten().collect();
        // a grant of files is one folder: on a runner, the one that has your home and the app's in it
        let files = match opts.runner.as_ref().and_then(|r| r.home.as_ref()) {
            Some(yours) => around(&home, &std::fs::canonicalize(yours).map_err(|e| format!("{}: {e}", yours.display()))?),
            None => home.clone(),
        };
        let runtime = runtime::start(&home, &files, &opts.keys, listen.clone(), &programs, logs)?;
        let root = runtime.spawn_root(&files, listen, opts.runner.is_some(), opts.as_coordinator, &programs).await?;
        let (at, sync, node) = (s(&home.to_string_lossy()), s(&opts.sync), s(ntwk_host::NODE_MANIFEST));
        if let Some(c) = &opts.controller {
            runtime::call(&root, "ntwk:agents/app.setup-as-controller", vec![at, sync, s(&c.tickets), Value::Bool(opts.as_coordinator), Value::Bool(c.cleanup), s(c.handoffs.as_deref().unwrap_or_default()), node]).await?;
        } else if opts.as_coordinator {
            runtime::call(&root, "ntwk:agents/app.setup-as-coordinator", vec![at, sync, node]).await?;
        } else {
            let path = |p: Option<&PathBuf>| s(&p.map(|p| p.to_string_lossy()).unwrap_or_default());
            let r = opts.runner.clone().unwrap_or_default();
            let args = vec![at, sync, s(&r.name), s(&r.socket.unwrap_or_default()), path(r.workspaces.as_ref()), path(r.home.as_ref()), node];
            runtime::call(&root, "ntwk:agents/app.setup-runner", args).await?;
        }
        let unlisted = opts.sync.ends_with(":0");
        let list_in = if unlisted { None } else { opts.peers_dir.clone() };
        let discovery = ntwk_syncer::discover(root.clone(), "ntwk:agents/peers", opts.sync.clone(), list_in)?;
        let looking = match opts.peers_dir.filter(|_| unlisted) {
            Some(dir) => {
                // once now, so whoever is up is connected to by the time this answers
                meet(&root, &dir).await;
                let root = root.clone();
                Some(Task(tokio::spawn(async move {
                    loop {
                        tokio::time::sleep(LOOK).await;
                        meet(&root, &dir).await;
                    }
                })))
            }
            None => None,
        };
        let mut app = App { runtime, root, key: String::new(), writer: String::new(), sync: opts.sync, _discovery: discovery, _looking: looking, _lock: lock };
        app.key = text(app.call("me", vec![]).await?);
        app.writer = text(app.call("writer", vec![]).await?);
        Ok(app)
    }

    /// The runtime it's in
    pub fn runtime(&self) -> &runtime::Runtime {
        &self.runtime
    }

    /// The core the root is running now
    pub async fn core(&self) -> Result<(TheaterId, ActorHandle), String> {
        let id = text(runtime::call(&self.root, "ntwk:agents/app.core", vec![]).await?);
        let id = TheaterId::parse(&id).map_err(|e| e.to_string())?;
        Ok((id, self.runtime.handle(id).await?))
    }

    async fn call(&self, f: &str, args: Vec<Value>) -> Result<Value, String> {
        let (_, core) = self.core().await?;
        ntwk_host::call(&core, &format!("ntwk:agents/core.{f}"), args).await
    }

    /// My key: how my nodes know each other, and who I write as (but see [`App::writer`])
    pub fn key(&self) -> &str {
        &self.key
    }

    /// The key that signs what's written: mine, or the coordinator's
    pub fn writer(&self) -> &str {
        &self.writer
    }

    /// Where it syncs
    pub fn listen(&self) -> &str {
        &self.sync
    }

    pub async fn agents(&self) -> Result<Vec<Agent>, String> {
        let v = self.call("agents", vec![]).await?;
        Ok(items(&v)
            .iter()
            .map(|a| Agent {
                id: string(field(a, "id")),
                was: string(field(a, "was")),
                name: string(field(a, "name")),
                author: string(field(a, "author")),
                runner: string(field(a, "runner")),
                run: string(field(a, "run")),
                dir: string(field(a, "dir")),
                prompt: string(field(a, "prompt")),
                status: string(field(a, "status")),
                session: string(field(a, "session")),
                why: string(field(a, "why")),
                activity: string(field(a, "activity")),
                note: string(field(a, "note")),
                since: string(field(a, "since")).parse().ok(),
                repos: string(field(a, "repos")).split_whitespace().map(String::from).collect(),
                base: string(field(a, "base")),
                workspace: string(field(a, "workspace")),
                branch: string(field(a, "branch")),
                workspace_note: string(field(a, "workspace-note")),
                r#for: string(field(a, "for")),
                clean: string(field(a, "clean")),
                cleans: number(field(a, "cleans")),
                container: string(field(a, "within")) == CONTAINER,
                reads: string(field(a, "reads")).split_whitespace().map(String::from).collect(),
                model: string(field(a, "model")),
                kind: string(field(a, "kind")),
                brief: string(field(a, "brief-id")),
                socket: string(field(a, "socket")),
                crashes: number(field(a, "crashes")),
                crash: string(field(a, "crash")),
                resume: matches!(field(a, "resume"), Some(Value::Bool(true))),
            })
            .collect())
    }

    pub async fn runners(&self) -> Result<Vec<Runner>, String> {
        let v = self.call("runners", vec![]).await?;
        Ok(items(&v).iter().map(|r| Runner { key: string(field(r, "key")), name: string(field(r, "name")) }).collect())
    }

    /// Start an agent on a runner: `run` is claude-code (the prompt its first message) or command
    /// (the prompt its command line). Answers its id
    pub async fn start(&self, name: &str, runner: &str, run: &str, dir: &str, prompt: &str) -> Result<String, String> {
        self.start_agent(&Start { name: name.into(), runner: runner.into(), run: run.into(), dir: dir.into(), prompt: prompt.into(), ..Start::default() }).await
    }

    /// Start an agent. Answers its id
    pub async fn start_agent(&self, a: &Start) -> Result<String, String> {
        let within = match (a.container, a.no_container) {
            (true, true) => return Err("in a container, or not: one of the two".to_string()),
            (true, _) => CONTAINER,
            // with no kind, that's how it is anyway
            (_, true) if !a.kind.is_empty() => HOST,
            _ => "",
        };
        self.call("start", vec![s(&a.name), s(&a.runner), s(&a.run), s(&a.dir), s(&a.prompt), list(&a.repos), s(&a.base), s(&a.r#for), s(within), list(&a.reads), s(&a.kind), s(&a.model)]).await.map(text)
    }

    /// Go on with an agent that crashed: its runner does by itself the first time only
    pub async fn resume(&self, agent: &str) -> Result<String, String> {
        self.call("resume", vec![s(agent)]).await.map(text)
    }

    /// Start an agent in a workspace of its own: a worktree of each repo ([`target::Target`]),
    /// else from `base` (empty: each repo's HEAD), on a branch of its own, side by side as the repos are. It starts
    /// in the first. Answers its id
    pub async fn start_in(&self, name: &str, runner: &str, run: &str, repos: &[String], base: &str, prompt: &str) -> Result<String, String> {
        if repos.is_empty() {
            return Err("a workspace needs a repo".to_string());
        }
        self.start_agent(&Start { name: name.into(), runner: runner.into(), run: run.into(), repos: repos.into(), base: base.into(), prompt: prompt.into(), ..Start::default() }).await
    }

    /// Remove an ended agent's workspace. Unless forced, its runner keeps it if that would lose
    /// work: uncommitted changes, or commits on no other branch and no remote
    pub async fn clean(&self, agent: &str, force: bool) -> Result<String, String> {
        self.call("clean", vec![s(agent), Value::Bool(force)]).await.map(text)
    }

    pub async fn stop(&self, agent: &str) -> Result<String, String> {
        self.call("stop", vec![s(agent)]).await.map(text)
    }

    pub async fn add_peer(&self, address: &str) -> Result<(), String> {
        runtime::call(&self.root, "ntwk:agents/peers.add-peer", vec![s(address)]).await.map(|_| ())
    }

    /// Whether this app has caught up with the others it's connected to: it has every event they had when
    /// this was called. None, if it's connected to none, and has read its own store. False, if nothing has
    /// come from them for [`PATIENCE`] and that still isn't so
    pub async fn caught_up(&self) -> Result<Option<bool>, String> {
        let (mut last, mut since) = (None, tokio::time::Instant::now());
        loop {
            let step = self.call("in-step", vec![]).await?;
            let (peers, events) = (number(field(&step, "peers")), number(field(&step, "events")));
            if peers > 0 && matches!(field(&step, "whole"), Some(Value::Bool(true))) {
                return Ok(Some(true));
            }
            if last != Some((peers, events)) {
                (last, since) = (Some((peers, events)), tokio::time::Instant::now());
            }
            if peers == 0 && since.elapsed() >= QUIET {
                return Ok(None);
            }
            if since.elapsed() >= PATIENCE {
                return Ok(Some(false));
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }

    /// How its controller stands, if it's one
    pub async fn controller_standing(&self) -> Result<Standing, String> {
        let v = runtime::call(&self.root, "ntwk:agents/app.controller-standing", vec![]).await?;
        Ok(Standing { works: matches!(field(&v, "works"), Some(Value::Bool(true))), failures: number(field(&v, "failures")), error: string(field(&v, "error")) })
    }

    pub async fn status(&self) -> Result<String, String> {
        runtime::call(&self.root, "ntwk:agents/peers.status", vec![]).await.map(text)
    }
}

fn s(x: &str) -> Value {
    Value::String(x.to_string())
}

fn list(xs: &[String]) -> Value {
    Value::List { elem_type: ValueType::String, items: xs.iter().map(|x| s(x)).collect() }
}

fn text(v: Value) -> String {
    match v {
        Value::String(x) => x,
        other => format!("{other:?}"),
    }
}

fn field<'a>(v: &'a Value, name: &str) -> Option<&'a Value> {
    match v {
        Value::Record { fields, .. } => fields.iter().find(|(n, _)| n == name).map(|(_, v)| v),
        _ => None,
    }
}

fn items(v: &Value) -> &[Value] {
    match v {
        Value::List { items, .. } => items,
        _ => &[],
    }
}

fn number(v: Option<&Value>) -> u32 {
    match v {
        Some(Value::U32(n)) => *n,
        _ => 0,
    }
}

fn string(v: Option<&Value>) -> String {
    match v {
        Some(Value::String(x)) => x.clone(),
        _ => String::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_home_that_someone_asks_about_can_be_locked_all_the_same() {
        let dir = tempfile::tempdir().unwrap();
        drop(lock(dir.path()).unwrap().unwrap());
        // one that asks, as in_use does, just as it's started
        let asks = File::open(dir.path().join("lock")).unwrap();
        asks.try_lock_shared().unwrap();
        let (got, ()) = tokio::join!(lock_soon(dir.path()), async {
            tokio::time::sleep(Duration::from_millis(1)).await;
            drop(asks);
        });
        let got = got.unwrap().expect("it's free by then");
        // and one that has it keeps it
        assert!(in_use(dir.path()).unwrap() && lock_soon(dir.path()).await.unwrap().is_none());
        drop(got);
        assert!(!in_use(dir.path()).unwrap());
    }
}
