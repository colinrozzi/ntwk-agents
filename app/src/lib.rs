//! ntwk-agents' root actor: see app.pact.
//!
//! Its children are spawned from manifests that live beside their actors (`core/`,
//! `runner/`, `controller/`; the node's, from ntwk-host, through setup), with the blanks filled in; each asks for a share of what this actor was
//! granted, and Theater refuses a child that asks for more.

#![no_std]

extern crate alloc;

use alloc::boxed::Box;
use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec;
use alloc::vec::Vec;
use packr_guest::{export, import, pack_types, Value, ValueType};
use theater_guest::StateCell;

packr_guest::setup_guest!();

pack_types!(file = "app.pact");

#[import(module = "theater:simple/self", name = "log")]
fn log(msg: String);
#[import(module = "theater:simple/self", name = "panic")]
fn die(reason: String) -> Result<(), String>;

#[import(module = "theater:simple/rpc", name = "call")]
fn rpc_call(actor_id: String, function: String, params: Value, options: Value) -> Value;

#[import(module = "theater:simple/runtime", name = "spawn")]
fn rt_spawn(manifest: String, init_state: Value, wasm: Value) -> Value;

#[import(module = "theater:simple/runtime", name = "stop-actor")]
fn rt_stop(id: String) -> Value;

#[import(module = "theater:simple/lifecycle", name = "monitor")]
fn monitor(subject: String) -> Result<(), String>;

const CORE_MANIFEST: &str = include_str!("../../core/manifest.toml");
const RUNNER_MANIFEST: &str = include_str!("../../runner/manifest.toml");
const CONTROLLER_MANIFEST: &str = include_str!("../../controller/manifest.toml");

/// The most times a child is started again before this gives up on it
const MAX_RESTARTS: u32 = 5;

/// How long the controller may take over a tick, in milliseconds: it runs ntwk-tickets, at most twice
const CONTROLLER_PATIENCE: u64 = 100_000;

#[derive(Clone, Copy, PartialEq, Debug)]
enum Kind {
    Node,
    Core,
    Runner,
    Controller,
}

/// To be a controller
#[derive(Clone)]
struct Controls {
    /// ntwk-tickets, as it's run
    tickets: String,
    /// whether that rule is on
    cleanup: bool,
}

struct State {
    /// what the node runs with: ntwk's node/manifest.toml
    node_manifest: String,
    home: String,
    sync: String,
    /// the runner's name: "" for none
    runner_name: String,
    socket: String,
    workspaces: String,
    /// it may run agents in containers, which get the GitHub token in this file ("": the usual one)
    containers: Option<String>,
    /// the folder its kinds are in, a full path: "" for none
    kinds: String,
    /// its core signs as the coordinator, with a key of its own
    as_coordinator: bool,
    /// it's a controller
    controls: Option<Controls>,
    node: String,
    core: String,
    runner: String,
    controller: String,
    /// children this actor stopped itself: their end isn't a failure
    stopping: Vec<String>,
    restarts: u32,
}

static STATE: StateCell<State> = StateCell::new();

// ── small things ────────────────────────────────────────────────────────────

fn s(x: &str) -> Value {
    Value::String(x.to_string())
}

fn answer(r: Result<Value, String>, ok_type: ValueType) -> Value {
    match r {
        Ok(v) => Value::Result { ok_type, err_type: ValueType::String, value: Ok(Box::new(v)) },
        Err(e) => Value::Result { ok_type, err_type: ValueType::String, value: Err(Box::new(Value::String(e))) },
    }
}

fn unit(r: Result<(), String>) -> Value {
    if let Err(ref e) = r {
        log(format!("agents-app: {}", e));
    }
    answer(r.map(|_| Value::Tuple(vec![])), ValueType::Tuple(vec![]))
}

/// A variant error arrives over rpc as its debug text: this makes it `case: detail` again
fn readable(m: &str) -> String {
    let m = m.replace('\\', "");
    let Some(at) = m.find("case_name: \"") else { return m };
    let rest = &m[at + 12..];
    let case = &rest[..rest.find('"').unwrap_or(rest.len())];
    match rest.find("String(\"") {
        Some(p) => {
            let d = &rest[p + 8..];
            format!("{}: {}", case, &d[..d.find("\")").unwrap_or(d.len())])
        }
        None => case.to_string(),
    }
}

fn call(actor: &str, f: &str, args: Vec<Value>) -> Result<Value, String> {
    call_within(None, actor, f, args)
}

/// The same, with its own limit, in milliseconds (none: Theater's, 30 s)
fn call_within(limit: Option<u64>, actor: &str, f: &str, args: Vec<Value>) -> Result<Value, String> {
    let opts = match limit {
        None => Value::Option { inner_type: ValueType::U64, value: None },
        Some(ms) => {
            let ms = Value::Option { inner_type: ValueType::U64, value: Some(Box::new(Value::U64(ms))) };
            let options = Value::Record { type_name: "call-options".to_string(), fields: vec![("timeout-ms".to_string(), ms)] };
            Value::Option { inner_type: options.infer_type(), value: Some(Box::new(options)) }
        }
    };
    match rpc_call(actor.to_string(), f.to_string(), Value::Tuple(args), opts) {
        Value::Result { value: Ok(v), .. } => Ok(*v),
        Value::Result { value: Err(e), .. } => Err(match *e {
            Value::String(m) => readable(&m),
            other => readable(&format!("{:?}", other)),
        }),
        other => Err(format!("{}: {:?}", f, other)),
    }
}

fn get(f: impl FnOnce(&State) -> String) -> String {
    STATE.with(|st| f(st))
}

// ── children ────────────────────────────────────────────────────────────────

/// Spawn a child from its manifest, and watch it
fn spawn(manifest: String) -> Result<String, String> {
    let none = |t: ValueType| Value::Option { inner_type: t, value: None };
    let id = match rt_spawn(format!("inline:{}", manifest), none(ValueType::U64), none(ValueType::List(Box::new(ValueType::U8)))) {
        Value::Result { value: Ok(v), .. } => match *v {
            Value::String(id) => id,
            other => return Err(format!("spawn: {:?}", other)),
        },
        Value::Result { value: Err(e), .. } => return Err(format!("spawn: {}", readable(&format!("{:?}", e)))),
        other => return Err(format!("spawn: {:?}", other)),
    };
    monitor(id.clone())?;
    Ok(id)
}

fn start_node() -> Result<(), String> {
    let (manifest, store) = STATE.with(|st| (st.node_manifest.clone(), format!("{}/node", st.home)));
    let id = spawn(manifest.replace("{store}", &store))?;
    STATE.with_mut(|st| st.node = id);
    Ok(())
}

fn start_core() -> Result<String, String> {
    let (node, sync) = STATE.with(|st| (st.node.clone(), st.sync.clone()));
    let (runner, as_coordinator) = STATE.with(|st| (!st.runner_name.is_empty(), st.as_coordinator));
    let keys = match (runner, as_coordinator) {
        // its node's has a name only once the node has made it
        (true, _) => "\"ntwk-me\", \"ntwk-node-*\", \"ntwk-runner\"",
        (false, true) => "\"ntwk-me\", \"ntwk-node-*\", \"ntwk-coordinator\"",
        (false, false) => "\"ntwk-me\", \"ntwk-node-*\"",
    };
    let id = spawn(CORE_MANIFEST.replace("{listen}", &sync).replace("{keys}", keys))?;
    STATE.with_mut(|st| st.core = id.clone());
    let key = call(&id, "ntwk:agents/peers.setup", vec![s(&node), s(&sync)])?;
    if as_coordinator {
        call(&id, "ntwk:agents/peers.as-coordinator", vec![])?;
    }
    Ok(match key {
        Value::String(k) => k,
        other => format!("{:?}", other),
    })
}

fn start_runner() -> Result<(), String> {
    let (core, name, socket, workspaces, containers) = STATE.with(|st| (st.core.clone(), st.runner_name.clone(), st.socket.clone(), st.workspaces.clone(), st.containers.clone()));
    if name.is_empty() {
        return Ok(());
    }
    let kinds = get(|st| st.kinds.clone());
    if kinds.contains(['"', '\\', '\n']) {
        return Err(format!("{:?} can't be the folder of kinds", kinds));
    }
    let at = if kinds.is_empty() { String::new() } else { format!("path = \"{}\"", kinds) };
    let id = spawn(RUNNER_MANIFEST.replace("{containers}", if containers.is_some() { ", \"ntwk-agents-podman\"" } else { "" }).replace("{kinds}", &at))?;
    STATE.with_mut(|st| st.runner = id.clone());
    call(&id, "ntwk:agents/runner.setup", vec![s(&core), s(&name), s(&socket), s(&workspaces), Value::Bool(containers.is_some()), s(&containers.unwrap_or_default()), s(&kinds)]).map(|_| ())
}

fn start_controller() -> Result<(), String> {
    let (core, as_coordinator, controls) = STATE.with(|st| (st.core.clone(), st.as_coordinator, st.controls.clone()));
    let Some(c) = controls else { return Ok(()) };
    if c.tickets.is_empty() || c.tickets.contains(['"', '\\', '\n']) {
        return Err(format!("{:?} can't be ntwk-tickets", c.tickets));
    }
    let id = spawn(CONTROLLER_MANIFEST.replace("{tickets}", &c.tickets))?;
    STATE.with_mut(|st| st.controller = id.clone());
    call(&id, "ntwk:agents/controller.setup", vec![s(&core), s(&c.tickets), Value::Bool(as_coordinator), Value::Bool(c.cleanup)]).map(|_| ())
}

/// Stop a child this actor is about to replace
fn stop(id: &str) {
    if id.is_empty() {
        return;
    }
    STATE.with_mut(|st| st.stopping.push(id.to_string()));
    let _ = rt_stop(id.to_string());
}

/// A child ended: start it again, and what depends on it
fn restart(kind: Kind) -> Result<(), String> {
    let n = STATE.with_mut(|st| {
        st.restarts += 1;
        st.restarts
    });
    if n > MAX_RESTARTS {
        return Err(format!("{:?} ended, and it's been restarted {} times: not again", kind, MAX_RESTARTS));
    }
    log(format!("agents-app: the {:?} ended; starting it again", kind));
    if kind == Kind::Node {
        stop(&get(|st| st.core.clone()));
        start_node()?;
    }
    if matches!(kind, Kind::Node | Kind::Core) {
        stop(&get(|st| st.runner.clone()));
        stop(&get(|st| st.controller.clone()));
        if kind == Kind::Core {
            STATE.with_mut(|st| st.core.clear());
        }
        start_core()?;
    }
    // it has one of these, or neither
    start_runner()?;
    start_controller()
}

// ── exports ─────────────────────────────────────────────────────────────────

#[export(name = "theater:simple/actor.init")]
fn init(_config: Value) -> Value {
    unit(Ok(()))
}

#[export(name = "ntwk:agents/app.setup")]
fn setup(home: String, sync: String, runner: String, socket: String, workspaces: String, node_manifest: String) -> Value {
    set_up(State { runner_name: runner, socket, workspaces, ..fresh(home, sync, node_manifest) })
}

#[export(name = "ntwk:agents/app.setup-with-containers")]
fn setup_with_containers(home: String, sync: String, runner: String, socket: String, workspaces: String, github_token: String, node_manifest: String) -> Value {
    set_up(State { runner_name: runner, socket, workspaces, containers: Some(github_token), ..fresh(home, sync, node_manifest) })
}

#[export(name = "ntwk:agents/app.setup-runner")]
fn setup_runner(home: String, sync: String, runner: String, socket: String, workspaces: String, kinds: String, containers: String, github_token: String, node_manifest: String) -> Value {
    let containers = match containers.as_str() {
        "yes" => Some(github_token),
        "no" => None,
        other => return answer(Err(format!("containers is yes or no, not {:?}", other)), ValueType::String),
    };
    set_up(State { runner_name: runner, socket, workspaces, containers, kinds, ..fresh(home, sync, node_manifest) })
}

#[export(name = "ntwk:agents/app.setup-as-coordinator")]
fn setup_as_coordinator(home: String, sync: String, node_manifest: String) -> Value {
    set_up(State { as_coordinator: true, ..fresh(home, sync, node_manifest) })
}

#[export(name = "ntwk:agents/app.setup-as-controller")]
fn setup_as_controller(home: String, sync: String, tickets: String, as_coordinator: bool, cleanup: bool, node_manifest: String) -> Value {
    set_up(State { as_coordinator, controls: Some(Controls { tickets, cleanup }), ..fresh(home, sync, node_manifest) })
}

fn fresh(home: String, sync: String, node_manifest: String) -> State {
    State { node_manifest, home, sync, runner_name: String::new(), socket: String::new(), workspaces: String::new(), containers: None, kinds: String::new(), as_coordinator: false, controls: None, node: String::new(), core: String::new(), runner: String::new(), controller: String::new(), stopping: Vec::new(), restarts: 0 }
}

fn set_up(state: State) -> Value {
    let r = (|| {
        STATE.set(state);
        start_node()?;
        start_core()?;
        start_runner()?;
        start_controller()?;
        Ok(Value::String(get(|st| st.core.clone())))
    })();
    answer(r, ValueType::String)
}

#[export(name = "ntwk:agents/app.core")]
fn core() -> Value {
    let r = if STATE.is_set() { Ok(get(|st| st.core.clone())).and_then(|c| if c.is_empty() { Err("no core running".to_string()) } else { Ok(Value::String(c)) }) } else { Err("not set up".to_string()) };
    answer(r, ValueType::String)
}

#[export(name = "ntwk:agents/app.controller-standing")]
fn controller_standing() -> Value {
    let id = if STATE.is_set() { get(|st| st.controller.clone()) } else { String::new() };
    let r = if id.is_empty() { Err("no controller running".to_string()) } else { call(&id, "ntwk:agents/controller.standing", vec![]) };
    let ok_type = r.as_ref().map_or(ValueType::Tuple(vec![]), |v| v.infer_type());
    answer(r, ok_type)
}

fn to_core(f: &str, args: Vec<Value>) -> Result<Value, String> {
    if !STATE.is_set() {
        return Err("not set up".to_string());
    }
    call(&get(|st| st.core.clone()), &format!("ntwk:agents/peers.{}", f), args)
}

#[export(name = "ntwk:agents/peers.add-peer")]
fn add_peer(address: String) -> Value {
    unit(to_core("add-peer", vec![s(&address)]).map(|_| ()))
}

#[export(name = "ntwk:agents/peers.tick")]
fn tick() -> Value {
    let r = to_core("tick", vec![]).map(|_| ());
    let (runner, controller) = if STATE.is_set() { STATE.with(|st| (st.runner.clone(), st.controller.clone())) } else { Default::default() };
    for (child, what, patience) in [(runner, "runner", None), (controller, "controller", Some(CONTROLLER_PATIENCE))] {
        if !child.is_empty() {
            if let Err(e) = call_within(patience, &child, &format!("ntwk:agents/{}.tick", what), vec![]) {
                log(format!("agents-app: {}: {}", what, e));
            }
        }
    }
    unit(r)
}

#[export(name = "ntwk:agents/peers.status")]
fn status() -> Value {
    let r = to_core("status", vec![]);
    answer(r, ValueType::String)
}

#[export(name = "theater:simple/lifecycle-handlers.handle-actor-event")]
fn handle_actor_event(subject: String, event_type: String, _data: Vec<u8>) -> Value {
    if !STATE.is_set() {
        return unit(Ok(()));
    }
    let (expected, kind) = STATE.with_mut(|st| {
        let expected = match st.stopping.iter().position(|x| *x == subject) {
            Some(i) => {
                st.stopping.remove(i);
                true
            }
            None => false,
        };
        let kind = if subject == st.node {
            Some(Kind::Node)
        } else if subject == st.core {
            Some(Kind::Core)
        } else if subject == st.runner {
            Some(Kind::Runner)
        } else if subject == st.controller {
            Some(Kind::Controller)
        } else {
            None
        };
        (expected, kind)
    });
    match kind {
        Some(kind) if !expected => {
            log(format!("agents-app: {} ({:?}): {}", &subject[..8.min(subject.len())], kind, event_type));
            let r = restart(kind);
            if let Err(e) = &r {
                // an app without one of its actors isn't up, so it shouldn't look like it
                let _ = die(e.clone());
            }
            unit(r)
        }
        _ => unit(Ok(())),
    }
}
