//! The Theater runtime ntwk-agents runs in, and the root actor in it.
//!
//! One runtime per front end or runner: this process's. In it, one actor of the host's, the root
//! (`app/`), which is the app: the host grants it everything the app may reach, and it spawns the
//! node, the agent core and (on a runner) the runner as its children, each with a share of that
//! (each from the manifest beside its actor). So the tree is
//!
//! ```text
//! agents-app                  granted here
//!   ├── ntwk-node             ntwk's node/manifest.toml
//!   ├── agent-core            core/manifest.toml
//!   ├── agent-runner          runner/manifest.toml (on a runner)
//!   └── agent-controller      controller/manifest.toml (on a controller)
//! ```
//!
//! and nothing in it reaches further than the root's grant below: the files under `home` (on a runner with
//! kinds, under the folder that has both those and `home` in it, often yours: a grant has one path. The root reads
//! none, its node gets only its store, the runner only the kinds, to read, and the others are denied any), your
//! key `ntwk-me`, its node's own `ntwk-node-*` (and on a runner its key `ntwk-runner`, and running tmux,
//! test, git and rmdir, and ntwk-agents-podman if it may run agents in containers; on a controller, ntwk-tickets), listening on
//! where it syncs (and connecting anywhere: peers), and spawning children of the packages built in
//! here, and only those.

use std::path::Path;
use std::sync::Arc;

use ntwk_host::theater;
use serde::Serialize;
use theater::actor::ActorHandle;
use theater::config::actor_manifest::{FileSystemHandlerConfig, HandlerConfig, ManifestConfig};
use theater::config::inheritance::{HandlerInheritance, HandlerPermissionPolicy};
use theater::config::permissions::RuntimePermissions;
use theater::handler::HandlerRegistry;
use theater::id::TheaterId;
use theater::messages::{default_init_state, TheaterCommand};
use theater::pack_bridge::Value;
use theater::utils::ResourceCache;
use theater_handler_filesystem::FileSystemHandler;
use theater_handler_keys::{KeysHandler, KeysHandlerConfig};
use theater_handler_lifecycle::LifecycleHandler;
use theater_handler_message_server::{MessageRouter, MessageServerHandler};
use theater_handler_process::{ProcessHandler, ProcessHandlerConfig};
use theater_handler_random::{RandomHandler, RandomHandlerConfig};
use theater_handler_rpc::RpcHandler;
use theater_handler_runtime::{RuntimeHandler, RuntimeHostConfig};
use theater_handler_self::{SelfHandler, SelfHostConfig};
use theater_handler_tcp::{TcpHandler, TcpHandlerConfig};
use tokio::sync::{mpsc, oneshot};

/// The root actor, built from app/
const APP_WASM: &[u8] = include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/app/target/wasm32-unknown-unknown/release/agents_app.wasm"));
/// The agent core, composed by build.sh
const CORE_WASM: &[u8] = include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/build/agent-core.wasm"));
/// The runner, built from runner/
const RUNNER_WASM: &[u8] = include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/runner/target/wasm32-unknown-unknown/release/agent_runner.wasm"));

/// The controller, built from controller/
const CONTROLLER_WASM: &[u8] = include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/controller/target/wasm32-unknown-unknown/release/agent_controller.wasm"));

/// What a runner may run: tmux for its agents' sessions, test to see a directory is there, and
/// git and rmdir for their workspaces; and what makes containers, if its agents may have them
fn runner_programs(containers: bool) -> Vec<&'static str> {
    ["tmux", "test", "git", "rmdir"].into_iter().chain(containers.then_some("ntwk-agents-podman")).collect()
}

fn running(programs: &[&str]) -> ProcessHandlerConfig {
    ProcessHandlerConfig { allowed_programs: Some(programs.iter().map(|p| p.to_string()).collect()), inherit_env: true, ..ProcessHandlerConfig::default() }
}

/// May spawn its own children, only of the packages built in here, and do nothing else to other
/// actors. The children may not drop `built_in_only`: nothing in the tree runs wasm that isn't
/// this binary's
const CHILDREN: RuntimePermissions = RuntimePermissions { inspect: false, mutate: false, children: true, built_in_only: true };

/// A runtime, running
pub struct Runtime {
    pub commands: mpsc::UnboundedSender<TheaterCommand>,
    pub router: MessageRouter,
}

/// Start a runtime: its handlers, and the packages its actors may spawn by name. With `logs`, what
/// its actors log goes to stdout
///
/// - self, rpc, message-server (`router`), random, lifecycle (watching children)
/// - filesystem, rooted at `files`, which is `home` or has it in it; keys, from the folder `keys`
/// - tcp: listening on `listen` only, connecting anywhere
/// - process: tmux, test, git, rmdir and ntwk-agents-podman only, and for a controller `tickets`
/// - runtime: spawning children, of the built-in packages ntwk-node, agent-core, agent-runner and agent-controller
pub fn start(home: &Path, files: &Path, keys: &Path, listen: Vec<String>, tickets: Option<&str>, logs: bool) -> Result<Runtime, String> {
    for p in [home.to_path_buf(), home.join("node"), keys.to_path_buf()] {
        std::fs::create_dir_all(&p).map_err(|e| format!("{}: {e}", p.display()))?;
    }
    let (tx, rx) = mpsc::unbounded_channel();
    let router = MessageRouter::new();
    let mut registry = HandlerRegistry::new();
    registry.register(SelfHandler::new(SelfHostConfig {}, tx.clone(), None).with_show_logs(logs));
    registry.register(RpcHandler::new(tx.clone()));
    registry.register(MessageServerHandler::new(None, router.clone()));
    registry.register(RandomHandler::new(RandomHandlerConfig::default()));
    registry.register(LifecycleHandler::new(tx.clone()));
    registry.register(FileSystemHandler::new(FileSystemHandlerConfig { path: Some(files.to_path_buf()), new_dir: None, allowed_commands: None }, None));
    registry.register(KeysHandler::new(KeysHandlerConfig { dir: Some(keys.to_path_buf()) }));
    registry.register(TcpHandler::new(TcpHandlerConfig { allowed_listen: Some(listen), allowed_connect: None, ..Default::default() }));
    registry.register(ProcessHandler::new(running(&[runner_programs(true), tickets.into_iter().collect()].concat())));
    registry.register(
        RuntimeHandler::new(RuntimeHostConfig {}, Some(CHILDREN))
            .with_built_in("ntwk-node", Arc::new(ntwk_host::NODE_WASM.to_vec()))
            .with_built_in("agent-core", Arc::new(CORE_WASM.to_vec()))
            .with_built_in("agent-runner", Arc::new(RUNNER_WASM.to_vec()))
            .with_built_in("agent-controller", Arc::new(CONTROLLER_WASM.to_vec())),
    );
    let tx_rt = tx.clone();
    tokio::spawn(async move {
        match theater::theater_runtime::TheaterRuntime::new(tx_rt, rx, registry, Arc::new(ResourceCache::new()), theater_native::TokioSpawn).await {
            Ok(mut rt) => {
                let _ = rt.run().await;
            }
            Err(e) => eprintln!("ntwk-agents: the runtime didn't start: {e}"),
        }
    });
    Ok(Runtime { commands: tx, router })
}

#[derive(Serialize)]
struct Keys {
    keys: Vec<String>,
}

#[derive(Serialize)]
struct Tcp {
    allowed_listen: Vec<String>,
}

impl Runtime {
    /// Spawn the root actor with the app's grant: the files in `files`, your key, listening on `listen`,
    /// and spawning children; and to be a runner, its key and running tmux (and with `containers`,
    /// what makes those);
    /// or to write as the coordinator, its key; or to be a controller, running `tickets`, which is ntwk-tickets
    pub async fn spawn_root(&self, files: &Path, listen: Vec<String>, runner: bool, containers: bool, as_coordinator: bool, tickets: Option<&str>) -> Result<ActorHandle, String> {
        // and the key its node makes for itself, which has a name only once it has: ntwk docs/NODE-KEYS.md
        let mut keys = vec!["ntwk-me".to_string(), "ntwk-node-*".to_string()];
        if runner {
            keys.push("ntwk-runner".to_string());
        }
        if as_coordinator {
            keys.push("ntwk-coordinator".to_string());
        }
        let mut handlers = vec![
            HandlerConfig::unit("self"),
            HandlerConfig::unit("rpc"),
            HandlerConfig::unit("message-server"),
            HandlerConfig::unit("random"),
            HandlerConfig::unit("lifecycle"),
            HandlerConfig::unit("runtime"),
            HandlerConfig::new("filesystem", FileSystemHandlerConfig { path: Some(files.to_path_buf()), new_dir: None, allowed_commands: None }),
            HandlerConfig::new("keys", Keys { keys }),
            HandlerConfig::new("tcp", Tcp { allowed_listen: listen }),
        ];
        if runner {
            handlers.push(HandlerConfig::new("process", running(&runner_programs(containers))));
        } else if let Some(t) = tickets {
            handlers.push(HandlerConfig::new("process", running(&[t])));
        }
        let manifest = ManifestConfig {
            name: "agents-app".to_string(),
            version: "0.1.0".to_string(),
            package: "agents-app.wasm".to_string(),
            description: None,
            long_description: None,
            initial_state: None,
            static_package: false,
            permission_policy: HandlerPermissionPolicy { runtime: HandlerInheritance::Restrict(CHILDREN), ..Default::default() },
            handlers,
        };
        let (s_tx, s_rx) = oneshot::channel();
        self.commands
            .send(TheaterCommand::SetupActor {
                wasm_bytes: APP_WASM.to_vec(),
                name: Some("agents-app".to_string()),
                manifest: Some(manifest),
                init_state: default_init_state(),
                response_tx: s_tx,
                subscription_tx: None,
                parent_id: None,
            })
            .map_err(|e| e.to_string())?;
        let id = s_rx.await.map_err(|e| e.to_string())?.map_err(|e| format!("agents-app: {e:?}"))?;
        let handle = self.handle(id).await?;
        ntwk_host::call(&handle, "theater:simple/actor.init", vec![]).await.map_err(|e| format!("agents-app didn't start: {e}"))?;
        Ok(handle)
    }

    /// An actor's handle, by id
    pub async fn handle(&self, id: TheaterId) -> Result<ActorHandle, String> {
        let (h_tx, h_rx) = oneshot::channel();
        self.commands.send(TheaterCommand::GetActorHandle { actor_id: id, response_tx: h_tx }).map_err(|e| e.to_string())?;
        h_rx.await.map_err(|e| e.to_string())?.ok_or_else(|| format!("{id}: no such actor"))
    }

    /// Stop an actor (a test's way to see the root start it again)
    pub async fn stop(&self, id: TheaterId) -> Result<(), String> {
        let (tx, rx) = oneshot::channel();
        self.commands.send(TheaterCommand::StopActor { actor_id: id, response_tx: tx }).map_err(|e| e.to_string())?;
        rx.await.map_err(|e| e.to_string())?.map_err(|e| e.to_string())
    }
}

/// Call the root
pub async fn call(root: &ActorHandle, f: &str, args: Vec<Value>) -> Result<Value, String> {
    ntwk_host::call(root, f, args).await
}
