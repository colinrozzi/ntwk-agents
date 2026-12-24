//! ntwk-agents, from a host: run the app, and talk to its agent core.
//!
//! [`App::run`] starts a Theater runtime (runtime.rs) and the root actor in it, which spawns the
//! app's node, agent core and (on a runner) runner as its children. The terminal front end and
//! the tests are this host: they call the core through [`App`].

pub mod runtime;

use std::path::PathBuf;

use ntwk_host::theater::actor::ActorHandle;
use ntwk_host::theater::id::TheaterId;
use ntwk_host::theater::pack_bridge::{Value, ValueType};

/// Where agent cores on this machine list themselves, to find each other: `$NTWK_PEERS/agents`
pub fn default_peers_dir() -> PathBuf {
    ntwk_syncer::default_peers_dir().join("agents")
}

/// An agent, as every node of mine sees it
#[derive(Debug, Clone, PartialEq)]
pub struct Agent {
    pub id: String,
    pub name: String,
    /// who started it
    pub author: String,
    /// the key of the runner that runs it
    pub runner: String,
    /// claude-code or command
    pub run: String,
    pub dir: String,
    pub prompt: String,
    /// starting, running, stopping or ended
    pub status: String,
    /// its tmux session, once running
    pub session: String,
    /// why it ended
    pub why: String,
    /// what it was doing when last heard from: working, idle (it finished its turn), waiting (on
    /// you), or empty (it doesn't say)
    pub activity: String,
    /// a few words with that: its last result, or what it's waiting for
    pub note: String,
    /// with a workspace of its own: its repos, and the ref its worktrees start from
    pub repos: Vec<String>,
    pub base: String,
    /// once running: its workspace, and the branch it works on there
    pub workspace: String,
    pub branch: String,
    /// its workspace's removal: "", asked, asked force, done, or kept: <why>
    pub clean: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Runner {
    pub key: String,
    pub name: String,
}

/// To be a runner: what it's called, and the tmux socket its agents' sessions are on
#[derive(Clone)]
pub struct RunnerOptions {
    pub name: String,
    /// `tmux -L <socket>`; none: tmux's own (what `tmux attach` finds)
    pub socket: Option<String>,
    /// where agents' workspaces go; none: beside an agent's first repo, in `.agents`
    pub workspaces: Option<PathBuf>,
}

/// What to run
pub struct Options {
    /// the app's files: its node's store is `home/node`
    pub home: PathBuf,
    /// your keys ([`ntwk_host::default_keys`])
    pub keys: PathBuf,
    /// where the core syncs
    pub sync: String,
    /// to run agents too
    pub runner: Option<RunnerOptions>,
    /// where the cores on this machine list themselves (none: not listed, and finding no one)
    pub peers_dir: Option<PathBuf>,
}

impl Options {
    /// Not a runner, your keys, listed in [`default_peers_dir`]
    pub fn new(home: impl Into<PathBuf>, sync: String) -> Self {
        Options { home: home.into(), keys: ntwk_host::default_keys(), sync, runner: None, peers_dir: Some(default_peers_dir()) }
    }
}

/// The app, running. Dropping it takes it out of the peers folder
pub struct App {
    runtime: runtime::Runtime,
    root: ActorHandle,
    key: String,
    sync: String,
    _discovery: ntwk_syncer::Discovery,
}

impl App {
    pub async fn run(opts: Options) -> Result<App, String> {
        let home = std::fs::canonicalize({
            std::fs::create_dir_all(&opts.home).map_err(|e| format!("{}: {e}", opts.home.display()))?;
            &opts.home
        })
        .map_err(|e| e.to_string())?;
        let listen = vec![opts.sync.clone()];
        let runtime = runtime::start(&home, &opts.keys, listen.clone())?;
        let root = runtime.spawn_root(&home, listen, opts.runner.is_some()).await?;
        let (name, socket, workspaces) = match &opts.runner {
            Some(r) => (r.name.clone(), r.socket.clone().unwrap_or_default(), r.workspaces.as_ref().map(|w| w.to_string_lossy().into_owned()).unwrap_or_default()),
            None => (String::new(), String::new(), String::new()),
        };
        runtime::call(&root, "ntwk:agents/app.setup", vec![s(&home.to_string_lossy()), s(&opts.sync), s(&name), s(&socket), s(&workspaces)]).await?;
        let discovery = ntwk_syncer::discover(root.clone(), "ntwk:agents/peers", opts.sync.clone(), opts.peers_dir.clone())?;
        let mut app = App { runtime, root, key: String::new(), sync: opts.sync, _discovery: discovery };
        app.key = text(app.call("me", vec![]).await?);
        Ok(app)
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

    /// My key: who I write as, and how my nodes know each other
    pub fn key(&self) -> &str {
        &self.key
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
                repos: string(field(a, "repos")).split_whitespace().map(String::from).collect(),
                base: string(field(a, "base")),
                workspace: string(field(a, "workspace")),
                branch: string(field(a, "branch")),
                clean: string(field(a, "clean")),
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
        self.call("start", vec![s(name), s(runner), s(run), s(dir), s(prompt), list(&[]), s("")]).await.map(text)
    }

    /// Start an agent in a workspace of its own: a worktree of each repo (full paths), from `base`
    /// (empty: each repo's HEAD), on a branch of its own, side by side as the repos are. It starts
    /// in the first. Answers its id
    pub async fn start_in(&self, name: &str, runner: &str, run: &str, repos: &[String], base: &str, prompt: &str) -> Result<String, String> {
        if repos.is_empty() {
            return Err("a workspace needs a repo".to_string());
        }
        self.call("start", vec![s(name), s(runner), s(run), s(""), s(prompt), list(repos), s(base)]).await.map(text)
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

fn string(v: Option<&Value>) -> String {
    match v {
        Some(Value::String(x)) => x.clone(),
        _ => String::new(),
    }
}
