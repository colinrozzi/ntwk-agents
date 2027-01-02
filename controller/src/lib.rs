//! The controller: see controller.pact.

#![no_std]

extern crate alloc;

mod ticket;

use alloc::boxed::Box;
use alloc::collections::{BTreeMap, BTreeSet};
use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec;
use alloc::vec::Vec;
use packr_guest::{export, import, pack_types, Value, ValueType};
use theater_guest::StateCell;

packr_guest::setup_guest!();

pack_types!(file = "controller.pact");

#[import(module = "theater:simple/self", name = "log")]
fn log(msg: String);
#[import(module = "theater:simple/rpc", name = "call")]
fn rpc_call(actor_id: String, function: String, params: Value, options: Value) -> Value;
#[import(module = "theater:simple/process", name = "run")]
fn p_run(spec: Value, input: Vec<u8>, timeout_ms: Value) -> Value;

/// How many ticks (of two seconds) until the tickets are asked for again, if no agent's turn ends before that
const EVERY: u32 = 150;
/// And until anything is tried again, after they couldn't be read, or an agent couldn't be acted on
const AGAIN: u32 = 15;
/// How long ntwk-tickets may take over a command, in seconds
const PATIENCE: u64 = 40;

#[derive(Default)]
struct State {
    core: String,
    /// ntwk-tickets
    tickets: String,
    as_coordinator: bool,
    cleanup: bool,
    /// what there was to do if its ticket were done, by agent, when the tickets were last asked for
    asked_for: BTreeMap<String, Todo>,
    /// ticks until they're asked for again whatever happens
    wait: u32,
    /// the last time it did all there was to do. Not so before the first time
    works: bool,
    /// how many times in a row it couldn't, and why the last time
    failures: u32,
    error: String,
    /// what it last did
    last: String,
    /// ticks until it's tried again
    pause: u32,
    /// the first that went wrong with the agents of this queue
    fault: Option<String>,
    /// agents whose tickets are done, to be seen to, one each tick
    queue: Vec<String>,
    /// agents whose ticket says that their workspace was kept
    told: BTreeSet<String>,
    /// what ntwk-tickets last said beside an answer, so as to log it once
    said: String,
    /// what was last logged of each agent that's left alone, so as to say it once
    left: BTreeMap<String, String>,
}

static STATE: StateCell<State> = StateCell::new();

/// What's next for an agent whose ticket is done
#[derive(Clone, Copy, PartialEq)]
enum Todo {
    Stop,
    Clean,
    /// say that its workspace was kept
    Tell,
}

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

/// A record's text
fn text(v: &Value, name: &str) -> String {
    match field(v, name) {
        Some(Value::String(x)) => x.clone(),
        _ => String::new(),
    }
}

fn bytes(v: Option<&Value>) -> String {
    String::from_utf8_lossy(&v.and_then(Value::as_bytes).unwrap_or_default()).into_owned()
}

fn unit(r: Result<(), String>) -> Value {
    let ok_type = ValueType::Tuple(vec![]);
    let value = match r {
        Ok(()) => Ok(Box::new(Value::Tuple(vec![]))),
        Err(e) => Err(Box::new(Value::String(e))),
    };
    Value::Result { ok_type, err_type: ValueType::String, value }
}

fn short(id: &str) -> &str {
    id.get(..12).unwrap_or(id)
}

/// Ask the core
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

/// Run one of ntwk-tickets' commands: what it prints. Whether it did it is its exit code's to say. What it says
/// besides, as that it hasn't caught up with the other nodes, is logged (controller.pact says why that's enough)
fn tickets(command: &str, args: &[&str]) -> Result<String, String> {
    let program = STATE.with(|st| st.tickets.clone());
    let patience = PATIENCE.to_string();
    let all = [command, "--timeout", &patience].into_iter().chain(args.iter().copied());
    let none = |t: ValueType| Value::Option { inner_type: t, value: None };
    let spec = Value::Record {
        type_name: "spawn-spec".to_string(),
        fields: vec![
            ("program".to_string(), s(&program)),
            ("args".to_string(), Value::List { elem_type: ValueType::String, items: all.map(s).collect() }),
            ("cwd".to_string(), none(ValueType::String)),
            ("env".to_string(), Value::List { elem_type: ValueType::Tuple(vec![ValueType::String, ValueType::String]), items: Vec::new() }),
            ("clear-env".to_string(), Value::Bool(false)),
            ("pty".to_string(), none(ValueType::Tuple(vec![ValueType::U16, ValueType::U16]))),
            ("stdin".to_string(), s("null")),
            ("stdout".to_string(), s("")),
            ("stderr".to_string(), s("")),
        ],
    };
    let timeout = Value::Option { inner_type: ValueType::U64, value: Some(Box::new(Value::U64((PATIENCE + 5) * 1000))) };
    let out = match p_run(spec, Vec::new(), timeout) {
        Value::Result { value: Ok(v), .. } => *v,
        Value::Result { value: Err(e), .. } => {
            return Err(match *e {
                Value::String(m) => format!("ntwk-tickets {}: {}", command, m),
                other => format!("ntwk-tickets {}: {:?}", command, other),
            })
        }
        other => other,
    };
    let code = match field(&out, "status").and_then(|st| field(st, "exit-code")) {
        Some(Value::Option { value: Some(c), .. }) => match **c {
            Value::S32(n) => n,
            _ => -1,
        },
        _ => -1,
    };
    let said = bytes(field(&out, "stderr"));
    if code != 0 {
        return Err(match ticket::why(&said) {
            Some(why) => format!("ntwk-tickets {}: {}", command, why),
            None => format!("ntwk-tickets {}: exit {}", command, code),
        });
    }
    // it may say the same with every command, for days
    let said = said.trim();
    if STATE.with_mut(|st| core::mem::replace(&mut st.said, said.to_string())) != said && !said.is_empty() {
        log(format!("ntwk-tickets {} did it, and said: {}", command, said));
    }
    Ok(bytes(field(&out, "stdout")))
}

// ── cleanup ─────────────────────────────────────────────────────────────────

/// What there is to do about an agent, if its ticket is done
fn todo(a: &Value) -> Option<Todo> {
    let (clean, has_workspace) = (text(a, "clean"), !text(a, "repos").is_empty() || !text(a, "within").is_empty());
    match text(a, "status").as_str() {
        "running" if text(a, "activity") != "working" => Some(Todo::Stop),
        "crashed" => Some(Todo::Stop),
        "ended" if has_workspace && clean.is_empty() => Some(Todo::Clean),
        "ended" if clean.starts_with("kept") && !STATE.with(|st| st.told.contains(&text(a, "id"))) => Some(Todo::Tell),
        _ => None,
    }
}

/// Say once why an agent is left alone
fn leave(a: &Value, why: String) {
    let id = text(a, "id");
    if STATE.with(|st| st.left.get(&id) == Some(&why)) {
        return;
    }
    log(format!("cleanup: {} left alone: {}", called(a), why));
    STATE.with_mut(|st| st.left.insert(id, why));
}

/// What to call an agent: its session, or its name while it has none
fn called(a: &Value) -> String {
    let session = text(a, "session");
    if session.is_empty() {
        format!("{} ({})", text(a, "name"), short(&text(a, "id")))
    } else {
        session
    }
}

/// The agents that were given a ticket, and that whoever this writes as started
fn mine(agents: &Value) -> Result<Vec<&Value>, String> {
    let writer = match call("writer", vec![])? {
        Value::String(k) => k,
        other => return Err(format!("writer: {:?}", other)),
    };
    let (mine, others): (Vec<&Value>, Vec<&Value>) = items(agents).iter().filter(|a| !text(a, "for").is_empty()).partition(|a| text(a, "author") == writer);
    for a in others.iter().filter(|a| text(a, "status") != "ended") {
        leave(a, format!("{} started it, so only they may stop it", short(&text(a, "author"))));
    }
    Ok(mine)
}

/// Do the next step; answers whether that was the last there was to do, with all of it done
fn cleanup() -> Result<bool, String> {
    // at a start, the core has a part of what its node holds
    if !matches!(call("has-read", vec![])?, Value::Bool(true)) {
        return Ok(false);
    }
    if let Some(id) = STATE.with_mut(|st| st.queue.pop()) {
        // one that can't be seen to doesn't keep the others waiting
        if let Err(e) = see_to(&id) {
            log(format!("cleanup: {}: {}", short(&id), e));
            STATE.with_mut(|st| {
                st.fault.get_or_insert(e);
            });
        }
        return over();
    }
    let agents = call("agents", vec![])?;
    let mine = mine(&agents)?;
    let now: BTreeMap<String, Todo> = mine.iter().filter_map(|a| Some((text(a, "id"), todo(a)?))).collect();
    let ask = STATE.with_mut(|st| {
        st.wait = st.wait.saturating_sub(1);
        // one that's no longer there (it works again, say) is no reason to ask
        let new = now.iter().any(|(id, t)| st.asked_for.get(id) != Some(t));
        st.asked_for.retain(|id, t| now.get(id) == Some(t));
        // with no agent to ask for, it's still to be known whether it could: at a start, and after a failure
        !st.works || !now.is_empty() && (new || st.wait == 0)
    });
    if !ask {
        return Ok(false);
    }
    STATE.with_mut(|st| st.asked_for = now.clone());
    let done = ticket::ids(&tickets("ls", &["--json", "--status", "done"])?)?;
    STATE.with_mut(|st| {
        st.wait = EVERY;
        st.queue = mine.iter().filter(|a| now.contains_key(&text(a, "id")) && done.contains(&text(a, "for"))).map(|a| text(a, "id")).collect();
    });
    over()
}

/// Whether every agent in the queue has been seen to; an error if one couldn't be
fn over() -> Result<bool, String> {
    STATE.with_mut(|st| match st.queue.is_empty() {
        false => Ok(false),
        true => st.fault.take().map_or(Ok(true), Err),
    })
}

/// It did something: that's logged, and in its status
fn did(what: String) {
    log(what.clone());
    STATE.with_mut(|st| st.last = what);
}

/// Do what's next for an agent, if its ticket is done for it
fn see_to(id: &str) -> Result<(), String> {
    let find = || Ok::<_, String>(items(&call("agents", vec![])?).iter().find(|a| text(a, "id") == id).cloned());
    let Some(a) = find()? else { return Ok(()) };
    let t = format!("t-{}", short(&text(&a, "for")));
    let ticket = ticket::read(&tickets("show", &["--json", &t])?)?;
    // what it was told it had is named by the id it had then
    let by = match ticket.done_since_given(&[&text(&a, "id"), &text(&a, "was")]) {
        Ok(by) => by,
        Err(why) => {
            leave(&a, format!("{} {}", t, why));
            return Ok(());
        }
    };
    // as it is now: reading the ticket took a while, and it may be at work again
    let Some(a) = find()? else { return Ok(()) };
    let (who, why) = (called(&a), format!("{} made its ticket {} done", by.get(..8).unwrap_or(&by), t));
    match todo(&a) {
        Some(Todo::Stop) => {
            call("stop", vec![s(id)])?;
            did(format!("cleanup: stopping {}: {}", who, why));
        }
        Some(Todo::Clean) => {
            call("clean", vec![s(id), Value::Bool(false)])?;
            did(format!("cleanup: cleaning {}'s workspace, unless that loses work: {}", who, why));
        }
        Some(Todo::Tell) => {
            let kept = text(&a, "clean");
            let kept = kept.trim_start_matches("kept: ");
            // (a runner from before this said with it how to force it)
            let kept = kept.split(" (/clean").next().unwrap_or(kept);
            let start = format!("The workspace of agent {} was kept, not cleaned", who);
            if ticket.says(&start) {
                leave(&a, "its ticket says already that its workspace was kept".to_string());
            } else {
                let (place, branch) = (text(&a, "workspace"), text(&a, "branch"));
                // only whoever started it may stop it
                let signed = if STATE.with(|st| st.as_coordinator) { " --as coordinator" } else { "" };
                let said = format!("{}: {}.\n\nIt's in {}, on {}. Once what's there is pushed, `ntwk-agents stop{signed} {who}` removes it; if it isn't wanted, `ntwk-agents stop{signed} --force {who}`.\n\n(ntwk-agents' controller)", start, kept, place, branch);
                let mut args = if STATE.with(|st| st.as_coordinator) { vec!["--as", "coordinator"] } else { Vec::new() };
                args.extend([t.as_str(), &said]);
                tickets("comment", &args)?;
                did(format!("cleanup: said on {} that {}'s workspace was kept: {}", t, who, kept));
            }
            STATE.with_mut(|st| st.told.insert(id.to_string()));
        }
        None => {}
    }
    Ok(())
}

// ── exports ─────────────────────────────────────────────────────────────────

#[export(name = "theater:simple/actor.init")]
fn init(_config: Value) -> Value {
    unit(Ok(()))
}

#[export(name = "ntwk:agents/controller.setup")]
fn setup(core: String, tickets: String, as_coordinator: bool, cleanup: bool) -> Value {
    // switched off, there's nothing it can't do
    STATE.set(State { core, tickets, as_coordinator, cleanup, works: !cleanup, ..State::default() });
    log(format!("cleanup: {}", if cleanup { "on. An agent whose ticket is done is stopped, and its workspace cleaned" } else { "off" }));
    unit(Ok(()))
}

#[export(name = "ntwk:agents/controller.tick")]
fn tick() -> Value {
    if !STATE.is_set() || !STATE.with(|st| st.cleanup) {
        return unit(Ok(()));
    }
    let paused = STATE.with_mut(|st| {
        st.pause = st.pause.saturating_sub(1);
        st.pause > 0
    });
    if paused {
        return unit(Ok(()));
    }
    match cleanup() {
        Ok(false) => {}
        Ok(true) => STATE.with_mut(|st| (st.works, st.failures) = (true, 0)),
        Err(e) => {
            let n = STATE.with_mut(|st| {
                (st.works, st.failures, st.pause) = (false, st.failures + 1, AGAIN);
                st.error = e.clone();
                st.failures
            });
            log(format!("cleanup: failed ({} in a row), and it's tried again: {}", n, e));
        }
    }
    unit(Ok(()))
}

#[export(name = "ntwk:agents/controller.standing")]
fn standing() -> Value {
    let (works, failures, error, last) = if STATE.is_set() { STATE.with(|st| (st.works, st.failures, st.error.clone(), st.last.clone())) } else { Default::default() };
    Value::Record {
        type_name: "standing".to_string(),
        fields: vec![
            ("works".to_string(), Value::Bool(works)),
            ("failures".to_string(), Value::U32(failures)),
            ("error".to_string(), Value::String(error)),
            ("last".to_string(), Value::String(last)),
        ],
    }
}

#[export(name = "theater:simple/process-client.on-output")]
fn on_output(_process_id: String, _stream: String, _data: Vec<u8>) -> Value {
    unit(Ok(()))
}

#[export(name = "theater:simple/process-client.on-exit")]
fn on_exit(_process_id: String, _status: Value) -> Value {
    unit(Ok(()))
}

#[export(name = "theater:simple/process-client.handle-process-transfer")]
fn handle_process_transfer(_process_id: String) -> Value {
    unit(Ok(()))
}
