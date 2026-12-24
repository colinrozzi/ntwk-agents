//! The runner: see runner.pact.

#![no_std]

extern crate alloc;

use alloc::boxed::Box;
use alloc::collections::BTreeSet;
use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec;
use alloc::vec::Vec;
use packr_guest::{export, import, pack_types, Value, ValueType};
use theater_guest::StateCell;

packr_guest::setup_guest!();

pack_types!(file = "runner.pact");

#[import(module = "theater:simple/self", name = "log")]
fn log(msg: String);
#[import(module = "theater:simple/rpc", name = "call")]
fn rpc_call(actor_id: String, function: String, params: Value, options: Value) -> Value;
#[import(module = "theater:simple/process", name = "run")]
fn p_run(spec: Value, input: Vec<u8>, timeout_ms: Value) -> Value;

struct State {
    core: String,
    key: String,
    socket: String,
    /// (agent, what) published, until the core shows it: not published again meanwhile
    done: BTreeSet<(String, String)>,
}

static STATE: StateCell<State> = StateCell::new();

// ── values ──────────────────────────────────────────────────────────────────

fn s(x: &str) -> Value {
    Value::String(x.to_string())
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

fn text(v: Option<&Value>) -> String {
    match v {
        Some(Value::String(x)) => x.clone(),
        _ => String::new(),
    }
}

fn bytes(v: Option<&Value>) -> Vec<u8> {
    v.map(|l| items(l).iter().filter_map(|x| if let Value::U8(b) = x { Some(*b) } else { None }).collect()).unwrap_or_default()
}

fn answer(r: Result<Value, String>, ok_type: ValueType) -> Value {
    if let Err(ref e) = r {
        log(format!("agent-runner: {}", e));
    }
    match r {
        Ok(v) => Value::Result { ok_type, err_type: ValueType::String, value: Ok(Box::new(v)) },
        Err(e) => Value::Result { ok_type, err_type: ValueType::String, value: Err(Box::new(Value::String(e))) },
    }
}

fn unit() -> Value {
    answer(Ok(Value::Tuple(vec![])), ValueType::Tuple(vec![]))
}

fn call(f: &str, args: Vec<Value>) -> Result<Value, String> {
    let core = STATE.with(|st| st.core.clone());
    let opts = Value::Option { inner_type: ValueType::U64, value: None };
    match rpc_call(core, format!("ntwk:agents/core.{}", f), Value::Tuple(args), opts) {
        Value::Result { value: Ok(v), .. } => Ok(*v),
        Value::Result { value: Err(e), .. } => Err(match *e {
            Value::String(m) => m,
            other => format!("{:?}", other),
        }),
        other => Ok(other),
    }
}

// ── processes ───────────────────────────────────────────────────────────────

/// Run a program to its end: its exit code and stdout
fn run(program: &str, args: Vec<String>) -> Result<(i32, String), String> {
    let spec = Value::Record {
        type_name: "spawn-spec".to_string(),
        fields: vec![
            ("program".to_string(), s(program)),
            ("args".to_string(), Value::List { elem_type: ValueType::String, items: args.into_iter().map(Value::String).collect() }),
            ("cwd".to_string(), Value::Option { inner_type: ValueType::String, value: None }),
            ("env".to_string(), Value::List { elem_type: ValueType::Tuple(vec![ValueType::String, ValueType::String]), items: Vec::new() }),
            ("clear-env".to_string(), Value::Bool(false)),
            ("pty".to_string(), Value::Option { inner_type: ValueType::Tuple(vec![ValueType::U16, ValueType::U16]), value: None }),
            ("stdin".to_string(), s("null")),
            ("stdout".to_string(), s("")),
            ("stderr".to_string(), s("")),
        ],
    };
    let timeout = Value::Option { inner_type: ValueType::U64, value: Some(Box::new(Value::U64(10_000))) };
    let out = match p_run(spec, Vec::new(), timeout) {
        Value::Result { value: Ok(v), .. } => *v,
        Value::Result { value: Err(e), .. } => return Err(format!("{}: {:?}", program, e)),
        other => other,
    };
    let status = field(&out, "status").cloned().unwrap_or(Value::Bool(false));
    let code = match field(&status, "exit-code") {
        Some(Value::Option { value: Some(c), .. }) => match **c {
            Value::S32(n) => n,
            _ => -1,
        },
        _ => -1,
    };
    Ok((code, String::from_utf8_lossy(&bytes(field(&out, "stdout"))).into_owned()))
}

fn tmux(args: &[&str]) -> Result<(i32, String), String> {
    let socket = STATE.with(|st| st.socket.clone());
    let mut all: Vec<String> = Vec::new();
    if !socket.is_empty() {
        all.push("-L".to_string());
        all.push(socket);
    }
    all.extend(args.iter().map(|a| a.to_string()));
    run("tmux", all)
}

enum Pane {
    Alive,
    /// exited, with its status
    Dead(String),
    Gone,
}

/// The pane of a session, as tmux names it: `=name:` (exactly that session, its current window);
/// set-option, respawn-pane and display-message take a pane, so `=name` alone would be a window
fn pane_of(session: &str) -> String {
    format!("={}:", session)
}

fn pane(session: &str) -> Pane {
    // has-session first: display-message on a session that isn't there answers nothing, and exit 0
    if !matches!(tmux(&["has-session", "-t", &format!("={}", session)]), Ok((0, _))) {
        return Pane::Gone;
    }
    match tmux(&["display-message", "-p", "-t", &pane_of(session), "#{pane_dead} #{pane_dead_status}"]) {
        Ok((0, out)) => match out.trim().split_once(' ') {
            Some(("1", status)) => Pane::Dead(status.to_string()),
            _ if out.trim() == "1" => Pane::Dead(String::new()),
            _ => Pane::Alive,
        },
        _ => Pane::Gone,
    }
}

/// A tmux session name of an agent: its name (what tmux allows of it) and the start of its id
fn session_name(name: &str, id: &str) -> String {
    let clean: String = name.chars().map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' { c } else { '-' }).collect();
    format!("{}-{}", clean, &id[..6.min(id.len())])
}

/// A UUID made from an agent's id, for its Claude Code session (version 4, its variant bits set)
fn uuid(id: &str) -> String {
    let mut h: Vec<char> = id.chars().take(32).collect();
    h.resize(32, '0');
    h[12] = '4';
    let v = h[16].to_digit(16).unwrap_or(0);
    h[16] = core::char::from_digit((v & 3) | 8, 16).unwrap();
    let h: String = h.into_iter().collect();
    format!("{}-{}-{}-{}-{}", &h[..8], &h[8..12], &h[12..16], &h[16..20], &h[20..])
}

/// What an agent runs, as tmux's command: its words, no shell
fn command(a: &Value) -> Vec<String> {
    let prompt = text(field(a, "prompt"));
    match text(field(a, "run")).as_str() {
        "claude-code" => {
            // named as the agent, so other sessions can message it by that name
            let mut c = vec!["claude".to_string(), "--session-id".to_string(), uuid(&text(field(a, "id"))), "--name".to_string(), text(field(a, "name"))];
            if !prompt.trim().is_empty() {
                c.push(prompt);
            }
            c
        }
        _ => prompt.split_whitespace().map(|w| w.to_string()).collect(),
    }
}

// ── reconciling ─────────────────────────────────────────────────────────────

/// Publish what became of an agent, once
fn tell(id: &str, what: &str, detail: &str) {
    let k = (id.to_string(), what.to_string());
    if STATE.with(|st| st.done.contains(&k)) {
        return;
    }
    let r = match what {
        "running" => call("running", vec![s(id), s(detail)]),
        _ => call("ended", vec![s(id), s(detail)]),
    };
    match r {
        Ok(_) => {
            log(format!("agent-runner: {} {}: {}", &id[..8], what, detail));
            STATE.with_mut(|st| st.done.insert(k));
        }
        Err(e) => log(format!("agent-runner: {} {}: {}", &id[..8], what, e)),
    }
}

fn start(a: &Value, id: &str, session: &str) {
    let dir = text(field(a, "dir"));
    if !matches!(run("test", vec!["-d".to_string(), dir.clone()]), Ok((0, _))) {
        // tmux would start it in the home directory instead: don't
        return tell(id, "ended", &format!("no such directory: {}", dir));
    }
    let cmd = command(a);
    if cmd.is_empty() {
        return tell(id, "ended", "nothing to run");
    }
    let target = pane_of(session);
    // the session first, holding a placeholder; then keep its end (remain-on-exit); then the
    // agent in place of the placeholder. So even an agent that exits at once leaves its status
    let mut args: Vec<&str> = vec!["new-session", "-d", "-s", session, "-c", &dir, "cat"];
    args.extend([";", "set-option", "-t", &target, "remain-on-exit", "on"]);
    args.extend([";", "respawn-pane", "-k", "-t", &target, "-c", &dir]);
    args.extend(cmd.iter().map(|c| c.as_str()));
    match tmux(&args) {
        Ok((0, _)) => tell(id, "running", session),
        Ok((code, _)) => match pane(session) {
            Pane::Gone => tell(id, "ended", &format!("couldn't start it (tmux exit {})", code)),
            _ => tell(id, "running", session),
        },
        Err(e) => tell(id, "ended", &format!("couldn't start it: {}", e)),
    }
}

fn reconcile() -> Result<(), String> {
    let (me, agents) = (STATE.with(|st| st.key.clone()), call("agents", vec![])?);
    let mine: Vec<&Value> = items(&agents).iter().filter(|a| text(field(a, "runner")) == me).collect();
    for a in mine {
        let id = text(field(a, "id"));
        let session = session_name(&text(field(a, "name")), &id);
        match text(field(a, "status")).as_str() {
            "starting" => match pane(&session) {
                // a runner before this one started it
                Pane::Alive | Pane::Dead(_) => tell(&id, "running", &session),
                Pane::Gone if !STATE.with(|st| st.done.contains(&(id.clone(), "running".to_string()))) => start(a, &id, &session),
                Pane::Gone => {}
            },
            "running" => match pane(&session) {
                Pane::Alive => {}
                Pane::Dead(status) => {
                    tell(&id, "ended", &format!("exited {}", status));
                    let _ = tmux(&["kill-session", "-t", &format!("={}", session)]);
                }
                Pane::Gone => tell(&id, "ended", "its session is gone"),
            },
            "stopping" => {
                let had = !text(field(a, "session")).is_empty();
                if !matches!(pane(&session), Pane::Gone) {
                    let _ = tmux(&["kill-session", "-t", &format!("={}", session)]);
                }
                tell(&id, "ended", if had { "stopped" } else { "stopped before it started" });
            }
            // ended: the core shows it, so forget what was published
            _ => STATE.with_mut(|st| st.done.retain(|(i, _)| *i != id)),
        }
    }
    Ok(())
}

// ── exports ─────────────────────────────────────────────────────────────────

#[export(name = "theater:simple/actor.init")]
fn init(_config: Value) -> Value {
    unit()
}

#[export(name = "ntwk:agents/runner.setup")]
fn setup(core: String, name: String, socket: String) -> Value {
    STATE.set(State { core, key: String::new(), socket, done: BTreeSet::new() });
    let r = call("announce", vec![s(&name)]).and_then(|k| match k {
        Value::String(k) => Ok(k),
        other => Err(format!("announce: {:?}", other)),
    });
    if let Ok(ref k) = r {
        STATE.with_mut(|st| st.key = k.clone());
        log(format!("agent-runner: {} is runner {}", name, &k[..8]));
    }
    answer(r.map(Value::String), ValueType::String)
}

#[export(name = "ntwk:agents/runner.tick")]
fn tick() -> Value {
    if STATE.is_set() && !STATE.with(|st| st.key.is_empty()) {
        if let Err(e) = reconcile() {
            log(format!("agent-runner: {}", e));
        }
    }
    unit()
}

#[export(name = "theater:simple/process-client.on-output")]
fn on_output(_process_id: String, _stream: String, _data: Vec<u8>) -> Value {
    unit()
}

#[export(name = "theater:simple/process-client.on-exit")]
fn on_exit(_process_id: String, _status: Value) -> Value {
    unit()
}

#[export(name = "theater:simple/process-client.handle-process-transfer")]
fn handle_process_transfer(_process_id: String) -> Value {
    unit()
}
