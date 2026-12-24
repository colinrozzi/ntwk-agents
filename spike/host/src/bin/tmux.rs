//! Spike host: a Theater actor starts Claude Code in a tmux session, and checks it is there.
use std::sync::Arc;
use std::time::{Duration, Instant};

use theater::config::actor_manifest::{HandlerConfig, ManifestConfig};
use theater::config::inheritance::HandlerPermissionPolicy;
use theater::handler::HandlerRegistry;
use theater::messages::{default_init_state, TheaterCommand};
use theater::pack_bridge::{Value, ValueType};
use theater::utils::ResourceCache;
use theater_handler_process::{ProcessHandler, ProcessHandlerConfig};
use theater_handler_self::{SelfHandler, SelfHostConfig};
use tokio::sync::{mpsc, oneshot};

const ACTOR: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../actor/target/wasm32-unknown-unknown/release/agent_spike_actor.wasm");

async fn call(h: &theater::actor::ActorHandle, f: &str, args: Vec<Value>) -> Value {
    h.call_function(format!("spike:agent/agent.{f}"), Value::Tuple(args)).await.unwrap_or_else(|e| panic!("{f}: {e:?}"))
}

fn ok(v: Value) -> Value {
    match v {
        Value::Result { value: Ok(i), .. } => *i,
        Value::Result { value: Err(e), .. } => panic!("{e:?}"),
        other => other,
    }
}

fn user(text: &str) -> String {
    serde_json::json!({"type": "user", "message": {"role": "user", "content": text}}).to_string()
}

/// Read new lines until a `result` line; print each event briefly
async fn turn(h: &theater::actor::ActorHandle, seen: &mut u32) -> serde_json::Value {
    let deadline = Instant::now() + Duration::from_secs(120);
    loop {
        if let Value::List { items, .. } = ok(call(h, "lines", vec![Value::U32(*seen)]).await) {
            for item in items {
                *seen += 1;
                let Value::String(line) = item else { continue };
                let e: serde_json::Value = match serde_json::from_str(&line) {
                    Ok(e) => e,
                    Err(_) => { println!("  raw: {}", &line[..line.len().min(120)]); continue }
                };
                match e["type"].as_str() {
                    Some("assistant") => {
                        for c in e["message"]["content"].as_array().into_iter().flatten() {
                            println!("  assistant {}: {}", c["type"].as_str().unwrap_or("?"), c["text"].as_str().unwrap_or(""));
                        }
                    }
                    Some("result") => {
                        println!("  result {} (cost ${:.4}, session {})", e["subtype"], e["total_cost_usd"].as_f64().unwrap_or(0.0), &e["session_id"].as_str().unwrap_or("")[..8]);
                        return e;
                    }
                    other => println!("  {} {}", other.unwrap_or("?"), e["subtype"].as_str().unwrap_or("")),
                }
            }
        }
        let ended = ok(call(h, "ended", vec![]).await);
        if !matches!(&ended, Value::String(s) if s.is_empty()) {
            panic!("the process ended mid-turn: {ended:?}");
        }
        assert!(Instant::now() < deadline, "no result in 120s");
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
}

/// Run a program through the actor; answer its exit code
async fn run(h: &theater::actor::ActorHandle, args: &[&str]) -> i32 {
    let list = Value::List { elem_type: ValueType::String, items: args.iter().map(|a| Value::String(a.to_string())).collect() };
    ok(call(h, "start", vec![Value::String("tmux".into()), list, Value::String("/".into())]).await);
    for _ in 0..100 {
        if let Value::String(s) = ok(call(h, "ended", vec![]).await) {
            if !s.is_empty() {
                // ... ("exit-code", Option { .. value: Some(S32(n)) }) ...
                let at = s.find("S32(").expect("an exit code") + 4;
                return s[at..at + s[at..].find(')').unwrap()].parse().unwrap();
            }
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    panic!("tmux {args:?} didn't exit");
}

#[tokio::main]
async fn main() {
    let work = std::env::args().nth(1).expect("a working directory");
    let session = std::env::args().nth(2).unwrap_or("agent-spike".into());
    let id = std::env::args().nth(3).expect("a session uuid");
    let (tx, rx) = mpsc::unbounded_channel();
    let mut registry = HandlerRegistry::new();
    registry.register(SelfHandler::new(SelfHostConfig {}, tx.clone(), None));
    registry.register(ProcessHandler::new(ProcessHandlerConfig { allowed_programs: Some(vec!["tmux".into()]), max_processes: Some(4), inherit_env: true, ..ProcessHandlerConfig::default() }));
    let tx_rt = tx.clone();
    tokio::spawn(async move {
        let mut rt = theater::theater_runtime::TheaterRuntime::new(tx_rt, rx, registry, Arc::new(ResourceCache::new()), theater_native::TokioSpawn).await.unwrap();
        rt.run().await
    });
    let manifest = ManifestConfig {
        name: "agent-spike".into(), version: "0.1.0".into(), package: String::new(), description: None, long_description: None,
        initial_state: None, static_package: false, permission_policy: HandlerPermissionPolicy::default(),
        handlers: vec![HandlerConfig::unit("self"), HandlerConfig::unit("process")],
    };
    let (s_tx, s_rx) = oneshot::channel();
    tx.send(TheaterCommand::SpawnActor { wasm_bytes: std::fs::read(ACTOR).unwrap(), name: Some("agent-spike".into()), manifest: Some(manifest), init_state: default_init_state(), response_tx: s_tx, subscription_tx: None, parent_id: None }).unwrap();
    let actor = s_rx.await.unwrap().expect("spawned");
    let (h_tx, h_rx) = oneshot::channel();
    tx.send(TheaterCommand::GetActorHandle { actor_id: actor, response_tx: h_tx }).unwrap();
    let h = h_rx.await.unwrap().unwrap();

    let prompt = "Hi! You're a test agent started from a Theater actor. Say hello in one short line, then wait.";
    let code = run(&h, &["new-session", "-d", "-s", &session, "-c", &work, "claude", "--session-id", &id, prompt]).await;
    println!("tmux new-session: exit {code}");
    let code = run(&h, &["has-session", "-t", &session]).await;
    println!("tmux has-session: exit {code} ({})", if code == 0 { "running" } else { "missing" });
    let _ = std::any::type_name::<fn(&str) -> String>();
    let _ = user;
    let _ = turn;
}
