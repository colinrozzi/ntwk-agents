//! The controller: see controller.pact.

#![no_std]

extern crate alloc;

#[path = "../../rules/src/target.rs"]
#[allow(dead_code)]
mod target;
mod ticket;

use alloc::boxed::Box;
use alloc::collections::{BTreeMap, BTreeSet};
use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec;
use alloc::vec::Vec;
use packr_guest::{export, import, pack_types, Value, ValueType};
use theater_guest::StateCell;
use ticket::{Agent, Line, Next, Start, Ticket};

packr_guest::setup_guest!();

pack_types!(file = "controller.pact");

#[import(module = "theater:simple/self", name = "log")]
fn log(msg: String);
#[import(module = "theater:simple/rpc", name = "call")]
fn rpc_call(actor_id: String, function: String, params: Value, options: Value) -> Value;
#[import(module = "theater:simple/process", name = "run")]
fn p_run(spec: Value, input: Vec<u8>, timeout_ms: Value) -> Value;
#[import(module = "theater:simple/process", name = "spawn")]
fn p_spawn(spec: Value) -> Result<String, String>;
#[import(module = "theater:simple/process", name = "set-active")]
fn p_set_active(process_id: String, mode: String) -> Result<(), String>;
#[import(module = "theater:simple/process", name = "close")]
fn p_close(process_id: String) -> Result<(), String>;

/// How many ticks (of two seconds) until anything is tried again, after the tickets couldn't be followed, or an agent
/// couldn't be acted on
const AGAIN: u32 = 15;
/// How many ticks ntwk-tickets may be out of step with the other nodes: a minute
const OUT: u32 = 30;
/// And how many it may say nothing at all: two minutes. It says something every half minute
const SILENT: u32 = 60;
/// How many times an agent is asked for, if none is made
const TRIES: u32 = 3;
/// How long `ntwk-agents work` may take, in seconds: an agent in a container waits while there's no memory for it
const WORK: &str = "3600";
/// How much of what a program says is kept, in bytes: its end
const MOST_SAID: usize = 4000;
/// How long ntwk-tickets may take over a command, in seconds
const PATIENCE: u64 = 40;

#[derive(Default)]
struct State {
    core: String,
    /// ntwk-tickets
    program: String,
    /// ntwk-agents, to start agents with: "", if the handoff rule is off
    agents: String,
    as_coordinator: bool,
    cleanup: bool,
    /// the ntwk-tickets that tells of the tickets, while it's up
    follower: Option<Follower>,
    /// what it has told of, by id
    tickets: BTreeMap<String, Ticket>,
    /// processes that have ended, to be forgotten
    ended: Vec<String>,
    /// the last time it did all there was to do. Not so before the first time
    well: bool,
    /// how many times in a row it couldn't, and why the last time
    failures: u32,
    error: String,
    /// what it last did
    last: String,
    /// ticks until it's tried again
    pause: u32,
    /// agents that couldn't be seen to, and why the first of them couldn't. They don't keep the others waiting
    failed: BTreeSet<String>,
    fault: Option<String>,
    /// agents whose ticket says that their workspace was kept
    told: BTreeSet<String>,
    /// what ntwk-tickets last said beside an answer, so as to log it once
    said: String,
    /// what was last logged of each agent that's left alone, so as to say it once
    left: BTreeMap<String, String>,
    /// each `ntwk-agents work` that runs, or has ended and is still to be seen to
    works: Vec<Work>,
    /// by the name of an agent: how often it was asked for in vain, and ticks until it's seen to again
    tries: BTreeMap<String, u32>,
    waits: BTreeMap<String, u32>,
    /// the agents that are dealt with: the tickets may not say so yet
    handed: BTreeSet<String>,
    /// comments still to be written: a ticket's id, the agent it's about, and what it says
    tell: Vec<(String, String, String)>,
}

static STATE: StateCell<State> = StateCell::new();

/// `ntwk-tickets show --follow`
#[derive(Default)]
struct Follower {
    process: String,
    /// what it printed of a line that isn't whole yet
    part: Vec<u8>,
    /// the end of what it said on stderr
    said: Vec<u8>,
    in_step: bool,
    /// ticks since it was in step, and since it printed anything
    out: u32,
    silent: u32,
    /// what's wrong with it, for good
    fault: Option<String>,
}

/// `ntwk-agents work`, for one agent
struct Work {
    process: String,
    /// the agent's name, and its ticket
    name: String,
    ticket: String,
    said: Vec<u8>,
    /// none while it runs. Its exit code, or -1
    code: Option<i32>,
}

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

/// A process' exit code; -1 if a signal ended it
fn exit_code(status: Option<&Value>) -> i32 {
    match status.and_then(|st| field(st, "exit-code")) {
        Some(Value::Option { value: Some(c), .. }) => match **c {
            Value::S32(n) => n,
            _ => -1,
        },
        _ => -1,
    }
}

/// Keep the end of what a program says
fn keep(said: &mut Vec<u8>, more: &[u8]) {
    said.extend_from_slice(more);
    let over = said.len().saturating_sub(MOST_SAID);
    said.drain(..over);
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

/// A program to run, with nothing to read
fn spec(program: &str, args: &[&str]) -> Value {
    let none = |t: ValueType| Value::Option { inner_type: t, value: None };
    Value::Record {
        type_name: "spawn-spec".to_string(),
        fields: vec![
            ("program".to_string(), s(program)),
            ("args".to_string(), Value::List { elem_type: ValueType::String, items: args.iter().map(|a| s(a)).collect() }),
            ("cwd".to_string(), none(ValueType::String)),
            ("env".to_string(), Value::List { elem_type: ValueType::Tuple(vec![ValueType::String, ValueType::String]), items: Vec::new() }),
            ("clear-env".to_string(), Value::Bool(false)),
            ("pty".to_string(), none(ValueType::Tuple(vec![ValueType::U16, ValueType::U16]))),
            ("stdin".to_string(), s("null")),
            ("stdout".to_string(), s("")),
            ("stderr".to_string(), s("")),
        ],
    }
}

/// Run one of ntwk-tickets' commands, signed by whoever this writes as. Whether it did it is its exit code's to say. What
/// it says besides, as that it hasn't caught up with the other nodes, is logged
fn tickets(command: &str, args: &[&str]) -> Result<(), String> {
    let (program, as_coordinator) = STATE.with(|st| (st.program.clone(), st.as_coordinator));
    let patience = PATIENCE.to_string();
    let mut all = vec![command, "--timeout", &patience];
    if as_coordinator {
        all.extend(["--as", "coordinator"]);
    }
    all.extend(args);
    let timeout = Value::Option { inner_type: ValueType::U64, value: Some(Box::new(Value::U64((PATIENCE + 5) * 1000))) };
    let out = match p_run(spec(&program, &all), Vec::new(), timeout) {
        Value::Result { value: Ok(v), .. } => *v,
        Value::Result { value: Err(e), .. } => {
            return Err(match *e {
                Value::String(m) => format!("ntwk-tickets {}: {}", command, m),
                other => format!("ntwk-tickets {}: {:?}", command, other),
            })
        }
        other => other,
    };
    let code = exit_code(field(&out, "status"));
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
    Ok(())
}

// ── following the tickets ───────────────────────────────────────────────────

/// Start a program whose output comes to `on_output`. `is` has its id before the first of that
fn start(program: &str, args: &[&str], is: impl FnOnce(&mut State, String)) -> Result<(), String> {
    let process = p_spawn(spec(program, args))?;
    STATE.with_mut(|st| is(st, process.clone()));
    p_set_active(process, "active".to_string())
}

/// See that the tickets are followed: whether all that's here of them is so now. An error: they aren't, and it's to be
/// started again
fn follow() -> Result<bool, String> {
    for p in STATE.with_mut(|st| core::mem::take(&mut st.ended)) {
        let _ = p_close(p);
    }
    let wrong = STATE.with(|st| {
        st.follower.as_ref().map(|f| match &f.fault {
            Some(e) => Err(e.clone()),
            None if f.silent > SILENT => Err("it has said nothing for two minutes".to_string()),
            None if f.out > OUT => Err("it hasn't been in step with another node for a minute".to_string()),
            None => Ok(f.in_step),
        })
    });
    let called = |e: String| format!("ntwk-tickets show --follow: {}", e);
    match wrong {
        Some(Ok(in_step)) => Ok(in_step),
        Some(Err(e)) => {
            unfollow();
            Err(called(e))
        }
        None => {
            let program = STATE.with(|st| st.program.clone());
            let started = start(&program, &["show", "--follow", "--json"], |st, process| {
                st.tickets.clear();
                st.follower = Some(Follower { process, ..Follower::default() });
            });
            started.map(|_| false).map_err(|e| {
                unfollow();
                called(e)
            })
        }
    }
}

/// End the follower, if it's up
fn unfollow() {
    if let Some(f) = STATE.with_mut(|st| st.follower.take()) {
        let _ = p_close(f.process);
    }
}

/// What the follower printed: whole lines are read, and the rest waits for more
fn told(st: &mut State, data: &[u8]) {
    let Some(f) = &mut st.follower else { return };
    f.silent = 0;
    f.part.extend_from_slice(data);
    let Some(end) = f.part.iter().rposition(|b| *b == b'\n') else { return };
    let rest = f.part.split_off(end + 1);
    let lines = core::mem::replace(&mut f.part, rest);
    for l in lines.split(|b| *b == b'\n').filter(|l| !l.is_empty()) {
        match ticket::line(&String::from_utf8_lossy(l)) {
            Ok(Line::InStep(is)) => (f.in_step, f.out) = (is, 0),
            Ok(Line::Ticket(t)) => {
                st.tickets.insert(t.id.clone(), t);
            }
            Err(e) => f.fault = Some(e),
        }
    }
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
fn mine<'a>(agents: &'a Value, writer: &str) -> Vec<&'a Value> {
    let (mine, others): (Vec<&Value>, Vec<&Value>) = items(agents).iter().filter(|a| !text(a, "for").is_empty()).partition(|a| text(a, "author") == writer);
    for a in others.iter().filter(|a| text(a, "status") != "ended") {
        leave(a, format!("{} started it, so only they may stop it", short(&text(a, "author"))));
    }
    mine
}

/// Do what's next for one agent: answers whether there was none left, with all of it done
fn cleanup(agents: &Value, writer: &str) -> Result<bool, String> {
    for a in mine(agents, writer) {
        let id = text(a, "id");
        let Some(next) = todo(a).filter(|_| !STATE.with(|st| st.failed.contains(&id))) else { continue };
        match see_to(a, next) {
            Ok(false) => {}
            Ok(true) => return Ok(false),
            Err(e) => {
                log(format!("cleanup: {}: {}", short(&id), e));
                STATE.with_mut(|st| {
                    st.failed.insert(id);
                    st.fault.get_or_insert(e);
                });
                return Ok(false);
            }
        }
    }
    STATE.with_mut(|st| {
        st.failed.clear();
        st.fault.take().map_or(Ok(true), Err)
    })
}

/// It did something: that's logged, and in its status
fn did(what: String) {
    log(what.clone());
    STATE.with_mut(|st| st.last = what);
}

/// Do this, which is next for an agent, if its ticket is done for it: answers whether it was
fn see_to(a: &Value, next: Todo) -> Result<bool, String> {
    let (id, t) = (text(a, "id"), format!("t-{}", short(&text(a, "for"))));
    let start = format!("The workspace of agent {} was kept, not cleaned", called(a));
    // what it was told it had is named by the id it had then
    let done = STATE.with(|st| st.tickets.get(&text(a, "for")).filter(|x| x.status == "done").map(|x| (x.done_since_given(&[&id, &text(a, "was")]), x.says(&start))));
    let Some((done, said_already)) = done else { return Ok(false) };
    let by = match done {
        Ok(by) => by,
        Err(why) => {
            leave(a, format!("{} {}", t, why));
            return Ok(false);
        }
    };
    let (who, why) = (called(a), format!("{} made its ticket {} done", by.get(..8).unwrap_or(&by), t));
    match next {
        Todo::Stop => {
            call("stop", vec![s(&id)])?;
            did(format!("cleanup: stopping {}: {}", who, why));
        }
        Todo::Clean => {
            call("clean", vec![s(&id), Value::Bool(false)])?;
            did(format!("cleanup: cleaning {}'s workspace, unless that loses work: {}", who, why));
        }
        Todo::Tell => {
            let kept = text(a, "clean");
            let kept = kept.trim_start_matches("kept: ");
            // (a runner from before this said with it how to force it)
            let kept = kept.split(" (/clean").next().unwrap_or(kept);
            if said_already {
                leave(a, "its ticket says already that its workspace was kept".to_string());
            } else {
                let (place, branch) = (text(a, "workspace"), text(a, "branch"));
                // only whoever started it may stop it
                let signed = if STATE.with(|st| st.as_coordinator) { " --as coordinator" } else { "" };
                let said = format!("{}: {}.\n\nIt's in {}, on {}. Once what's there is pushed, `ntwk-agents stop{signed} {who}` removes it; if it isn't wanted, `ntwk-agents stop{signed} --force {who}`.\n\n(ntwk-agents' controller)", start, kept, place, branch);
                tickets("comment", &[t.as_str(), &said])?;
                did(format!("cleanup: said on {} that {}'s workspace was kept: {}", t, who, kept));
            }
            STATE.with_mut(|st| st.told.insert(id));
        }
    }
    Ok(true)
}

// ── handoff ─────────────────────────────────────────────────────────────────

/// Start the next agent of each ticket whose plan is posted, or approved. What goes wrong is said on that ticket: it's no
/// reason to stop seeing to the others, so it doesn't count as the controller failing
fn handoff(agents: &Value, writer: &str) -> Result<(), String> {
    let agents: Vec<Agent> = items(agents).iter().map(as_agent).collect();
    STATE.with_mut(|st| {
        st.waits.retain(|_, n| {
            *n = n.saturating_sub(1);
            *n > 0
        })
    });
    for w in STATE.with_mut(|st| {
        let (over, on): (Vec<Work>, Vec<Work>) = core::mem::take(&mut st.works).into_iter().partition(|w| w.code.is_some());
        st.works = on;
        over
    }) {
        worked(w, &agents);
    }

    // of the commands that take a while, one each tick
    if let Some((ticket, name, said)) = STATE.with_mut(|st| st.tell.iter().position(|(_, n, _)| !st.waits.contains_key(n)).map(|i| st.tell.remove(i))) {
        let t = format!("t-{}", short(&ticket));
        match tickets("comment", &[&t, &said]) {
            Ok(()) => did(format!("handoff: said on {} that {}", t, said.lines().next().unwrap_or(""))),
            Err(e) => {
                later(&name, &e);
                STATE.with_mut(|st| st.tell.push((ticket, name, said)));
            }
        }
        return Ok(());
    }

    let due: Vec<(String, String, Next)> = STATE.with(|st| {
        let next = st.tickets.values().filter_map(|t| t.next(&agents, writer).map(|(name, next)| (t.id.clone(), name, next)));
        next.filter(|(_, name, _)| !st.handed.contains(name) && !st.waits.contains_key(name) && !st.works.iter().any(|w| w.name == *name)).collect()
    });
    // an agent that this hasn't heard of may be there already, from before this started
    if due.is_empty() || !heard()? {
        return Ok(());
    }
    for (ticket, name, next) in due {
        let t = format!("t-{}", short(&ticket));
        match next {
            Next::Start(new) => {
                if let Err(e) = work(&ticket, &name, &new) {
                    in_vain(&ticket, &name, &e);
                }
            }
            Next::Refuse(why) => give_up(&ticket, &name, &why),
            Next::Link(id) => {
                match tickets("link", &[&t, &format!("agent:{}", id)]) {
                    Ok(()) => {
                        did(format!("handoff: said on {} that {} has it", t, name));
                        STATE.with_mut(|st| st.handed.insert(name));
                    }
                    Err(e) => later(&name, &e),
                }
                return Ok(());
            }
        }
    }
    Ok(())
}

fn as_agent(a: &Value) -> Agent {
    let of = |name: &str| text(a, name);
    Agent { id: of("id"), was: of("was"), name: of("name"), kind: of("kind"), ticket: of("for"), author: of("author"), runner: of("runner"), status: of("status"), repos: of("repos") }
}

/// Whether the core has all that the others it's connected to have, and is connected to one
fn heard() -> Result<bool, String> {
    let step = call("in-step", vec![])?;
    Ok(matches!(field(&step, "peers"), Some(Value::U32(n)) if *n > 0) && matches!(field(&step, "whole"), Some(Value::Bool(true))))
}

/// Ask for an agent
fn work(ticket: &str, name: &str, new: &Start) -> Result<(), String> {
    let (program, as_coordinator) = STATE.with(|st| (st.agents.clone(), st.as_coordinator));
    let mut args = vec!["work", "--kind", new.kind, "--ticket", ticket, "--name", name, "--runner", &new.runner, "--timeout", WORK];
    if as_coordinator {
        args.extend(["--as", "coordinator"]);
    }
    args.extend(new.targets.iter().map(|t| t.as_str()));
    args.extend(["--", &new.prompt]);
    start(&program, &args, |st, process| st.works.push(Work { process, name: name.to_string(), ticket: ticket.to_string(), said: Vec::new(), code: None }))?;
    did(format!("handoff: starting {} for t-{}, on {}", name, short(ticket), new.targets.join(", ")));
    Ok(())
}

/// What became of asking for an agent
fn worked(w: Work, agents: &[Agent]) {
    let said = String::from_utf8_lossy(&w.said).trim().to_string();
    if w.code == Some(0) {
        did(format!("handoff: {} has t-{}", w.name, short(&w.ticket)));
        STATE.with_mut(|st| st.handed.insert(w.name));
        return;
    }
    let why = if said.is_empty() { format!("exit {}", w.code.unwrap_or(-1)) } else { said };
    if agents.iter().any(|a| a.name == w.name && a.ticket == w.ticket) {
        // there's one, so it isn't asked for again. If it's up, the ticket will be told that it has it
        let say = format!("{} was asked for, and something went wrong:\n\n{}\n\n(ntwk-agents' controller)", w.name, why);
        log(format!("handoff: {}", say));
        STATE.with_mut(|st| {
            st.waits.insert(w.name.clone(), AGAIN);
            st.tell.push((w.ticket, w.name, say));
        });
    } else {
        in_vain(&w.ticket, &w.name, &why);
    }
}

/// An agent wasn't made: it's asked for again, but not for ever
fn in_vain(ticket: &str, name: &str, why: &str) {
    let n = STATE.with_mut(|st| {
        let n = st.tries.entry(name.to_string()).or_insert(0);
        *n += 1;
        *n
    });
    if n >= TRIES {
        return give_up(ticket, name, &format!("{} (tried {} times)", why, n));
    }
    later(name, why);
}

fn later(name: &str, why: &str) {
    log(format!("handoff: {}: it's tried again: {}", name, why));
    STATE.with_mut(|st| st.waits.insert(name.to_string(), AGAIN));
}

/// An agent won't be asked for again, and its ticket is to say so
fn give_up(ticket: &str, name: &str, why: &str) {
    log(format!("handoff: {}: {}", ticket::not_started(name), why));
    let say = format!("{}: {}\n\nIt isn't tried again for this plan: someone has to start it, with `ntwk-agents work`.\n\n(ntwk-agents' controller)", ticket::not_started(name), why);
    STATE.with_mut(|st| {
        st.handed.insert(name.to_string());
        st.tell.push((ticket.to_string(), name.to_string(), say));
    });
}

// ── exports ─────────────────────────────────────────────────────────────────

#[export(name = "theater:simple/actor.init")]
fn init(_config: Value) -> Value {
    unit(Ok(()))
}

#[export(name = "ntwk:agents/controller.setup")]
fn setup(core: String, tickets: String, as_coordinator: bool, cleanup: bool, agents: String) -> Value {
    let handoff = !agents.is_empty();
    // switched off, there's nothing it can't do
    STATE.set(State { core, program: tickets, agents, as_coordinator, cleanup, well: !cleanup && !handoff, ..State::default() });
    log(format!("cleanup: {}", if cleanup { "on. An agent whose ticket is done is stopped, and its workspace cleaned" } else { "off" }));
    log(format!("handoff: {}", if handoff { "on. A plan gets a plan-reviewer, and an approved one a builder" } else { "off" }));
    unit(Ok(()))
}

/// Do what there is to do: answers whether that was all
fn step() -> Result<bool, String> {
    // at a start, the core has a part of what its node holds
    if !follow()? || !matches!(call("has-read", vec![])?, Value::Bool(true)) {
        return Ok(false);
    }
    let agents = call("agents", vec![])?;
    let writer = match call("writer", vec![])? {
        Value::String(k) => k,
        other => return Err(format!("writer: {:?}", other)),
    };
    let (cleans, hands) = STATE.with(|st| (st.cleanup, !st.agents.is_empty()));
    if hands {
        handoff(&agents, &writer)?;
    }
    if cleans { cleanup(&agents, &writer) } else { Ok(true) }
}

#[export(name = "ntwk:agents/controller.tick")]
fn tick() -> Value {
    if !STATE.is_set() || !STATE.with(|st| st.cleanup || !st.agents.is_empty()) {
        return unit(Ok(()));
    }
    let paused = STATE.with_mut(|st| {
        if let Some(f) = &mut st.follower {
            f.silent += 1;
            f.out = if f.in_step { 0 } else { f.out + 1 };
        }
        st.pause = st.pause.saturating_sub(1);
        st.pause > 0
    });
    if paused {
        return unit(Ok(()));
    }
    match step() {
        Ok(false) => {}
        Ok(true) => STATE.with_mut(|st| (st.well, st.failures) = (true, 0)),
        Err(e) => {
            let n = STATE.with_mut(|st| {
                (st.well, st.failures, st.pause) = (false, st.failures + 1, AGAIN);
                st.error = e.clone();
                st.failures
            });
            log(format!("controller: failed ({} in a row), and it's tried again: {}", n, e));
        }
    }
    unit(Ok(()))
}

#[export(name = "ntwk:agents/controller.standing")]
fn standing() -> Value {
    let (works, failures, error, last) = if STATE.is_set() { STATE.with(|st| (st.well, st.failures, st.error.clone(), st.last.clone())) } else { Default::default() };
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
fn on_output(process: String, stream: String, data: Vec<u8>) -> Value {
    if STATE.is_set() {
        STATE.with_mut(|st| {
            if st.follower.as_ref().is_some_and(|f| f.process == process) {
                match (&mut st.follower, stream.as_str()) {
                    (Some(f), "stderr") => keep(&mut f.said, &data),
                    _ => told(st, &data),
                }
            } else if let Some(w) = st.works.iter_mut().find(|w| w.process == process) {
                keep(&mut w.said, &data);
            }
        });
    }
    unit(Ok(()))
}

#[export(name = "theater:simple/process-client.on-exit")]
fn on_exit(process: String, status: Value) -> Value {
    let code = exit_code(Some(&status));
    if STATE.is_set() {
        STATE.with_mut(|st| {
            if let Some(f) = st.follower.as_mut().filter(|f| f.process == process) {
                let said = String::from_utf8_lossy(&f.said).into_owned();
                f.fault = Some(ticket::why(&said).map_or(format!("it ended, exit {}", code), |why| why.to_string()));
            } else if let Some(w) = st.works.iter_mut().find(|w| w.process == process) {
                w.code = Some(code);
                st.ended.push(process);
            }
        });
    }
    unit(Ok(()))
}

#[export(name = "theater:simple/process-client.handle-process-transfer")]
fn handle_process_transfer(_process_id: String) -> Value {
    unit(Ok(()))
}
