//! The agent core's entry: see core.pact. It holds no agent state of its own (agent-rules does);
//! it owns the connections and the order things happen in:
//!
//! - a watch notification goes to the rules, and the new events are pushed.
//! - bytes from a peer go to the protocol, and what it answers goes back out.
//!
//! The protocol calls into the rules (ntwk:sync/app) while it runs: nothing here holds state
//! across a call into another package.

#![no_std]

extern crate alloc;

use alloc::boxed::Box;
use alloc::collections::BTreeMap;
use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec;
use alloc::vec::Vec;
use packr_guest::{export, import, pack_types, Value, ValueType};
use theater_guest::StateCell;

packr_guest::setup_guest!();

pack_types!(file = "core.pact");

#[import(module = "theater:simple/self", name = "log")]
fn log(msg: String);
#[import(module = "theater:simple/self", name = "self")]
fn self_id() -> String;

#[import(module = "theater:simple/tcp", name = "connect")]
fn tcp_connect(address: String) -> Result<String, String>;
#[import(module = "theater:simple/tcp", name = "listen")]
fn tcp_listen(address: String) -> Result<String, String>;
#[import(module = "theater:simple/tcp", name = "activate")]
fn tcp_activate(conn: String) -> Result<(), String>;
#[import(module = "theater:simple/tcp", name = "set-active")]
fn tcp_set_active(conn: String, mode: String) -> Result<(), String>;
#[import(module = "theater:simple/tcp", name = "set-write-timeout")]
fn tcp_set_write_timeout(ms: u64) -> Result<(), String>;
#[import(module = "theater:simple/tcp", name = "send")]
fn tcp_send(conn: String, data: Vec<u8>) -> Result<u64, String>;
#[import(module = "theater:simple/tcp", name = "close")]
fn tcp_close(conn: String) -> Result<(), String>;

#[import(module = "theater:simple/message-server-host", name = "register")]
fn register() -> Result<(), String>;
#[import(module = "ntwk:agents/rules", name = "setup")]
fn rules_setup(node: String, watcher: String) -> Result<String, String>;
#[import(module = "ntwk:agents/rules", name = "me")]
fn rules_me() -> String;
#[import(module = "ntwk:agents/rules", name = "fleet")]
fn rules_fleet() -> String;
#[import(module = "ntwk:agents/rules", name = "as-coordinator")]
fn rules_as_coordinator() -> Result<String, String>;
#[import(module = "ntwk:agents/rules", name = "writer")]
fn rules_writer() -> String;
#[import(module = "ntwk:agents/rules", name = "agents")]
fn rules_agents() -> Value;
#[import(module = "ntwk:agents/rules", name = "runners")]
fn rules_runners() -> Value;
#[import(module = "ntwk:agents/rules", name = "start")]
fn rules_start(name: String, runner: String, run: String, dir: String, prompt: String, repos: Vec<String>, base: String, what_for: String, within: String, reads: Vec<String>, kind: String, model: String) -> Result<String, String>;
#[import(module = "ntwk:agents/rules", name = "clean")]
fn rules_clean(agent: String, force: bool) -> Result<String, String>;
#[import(module = "ntwk:agents/rules", name = "cleaned")]
fn rules_cleaned(agent: String, why: String) -> Result<String, String>;
#[import(module = "ntwk:agents/rules", name = "stop")]
fn rules_stop(agent: String) -> Result<String, String>;
#[import(module = "ntwk:agents/rules", name = "announce")]
fn rules_announce(name: String) -> Result<String, String>;
#[import(module = "ntwk:agents/rules", name = "briefed")]
fn rules_briefed(agent: String, brief_id: String, brief: String, within: String, reads: Vec<String>, model: String) -> Result<String, String>;
#[import(module = "ntwk:agents/rules", name = "running")]
fn rules_running(agent: String, session: String, workspace: String, branch: String, socket: String) -> Result<String, String>;
#[import(module = "ntwk:agents/rules", name = "activity")]
fn rules_activity(agent: String, activity: String, note: String, since: String) -> Result<String, String>;
#[import(module = "ntwk:agents/rules", name = "ended")]
fn rules_ended(agent: String, why: String) -> Result<String, String>;
#[import(module = "ntwk:agents/rules", name = "crashed")]
fn rules_crashed(agent: String, why: String) -> Result<String, String>;
#[import(module = "ntwk:agents/rules", name = "resume")]
fn rules_resume(agent: String) -> Result<String, String>;
#[import(module = "ntwk:agents/rules", name = "resumed")]
fn rules_resumed(agent: String) -> Result<String, String>;
#[import(module = "ntwk:agents/rules", name = "noted")]
fn rules_noted(message: Vec<u8>) -> Value;
#[import(module = "ntwk:agents/rules", name = "heard")]
fn rules_heard() -> Value;

#[import(module = "ntwk:agents/rules", name = "has-read")]
fn rules_has_read() -> Result<bool, String>;

#[import(module = "ntwk:sync/protocol", name = "open")]
fn sync_open(conn: String, initiator: bool) -> Value;
#[import(module = "ntwk:sync/protocol", name = "closed")]
fn sync_closed(conn: String) -> bool;
#[import(module = "ntwk:sync/protocol", name = "receive")]
fn sync_receive(conn: String, data: Vec<u8>) -> Value;
#[import(module = "ntwk:sync/protocol", name = "stored")]
fn sync_stored(events: Value) -> Value;
#[import(module = "ntwk:sync/protocol", name = "peers")]
fn sync_peers() -> Value;

/// How long a send may take. The protocol sends a peer only what it says it takes, which the sockets
/// hold, so only one that doesn't say (its ntwk is older) and isn't reading gets here: while it does,
/// every other peer waits, so it's soon dropped. Well under the 30 s a caller of this actor waits
const SEND_MS: u64 = 10_000;

struct Peer {
    address: String,
    conn: Option<String>,
}

/// Where a connection is with being in step (see in_step)
#[derive(Default)]
struct Round {
    /// the peer was asked, and hasn't answered
    asked: bool,
    /// nothing was sent for what it said since, and none of its events came
    quiet: bool,
    /// it answered, and all was quiet: there's nothing more to come of what was said before
    whole: bool,
    /// how many times in_step has looked since it was asked
    looked: u32,
}

struct State {
    peers: Vec<Peer>,
    /// by connection, once in_step was asked for
    rounds: BTreeMap<String, Round>,
}

/// How many times in_step looks for a peer's answer before it's asked again
const PATIENCE: u32 = 20;

static STATE: StateCell<State> = StateCell::new();

// ── values ──────────────────────────────────────────────────────────────────

fn field<'a>(v: &'a Value, name: &str) -> Option<&'a Value> {
    match v {
        Value::Record { fields, .. } => fields.iter().find(|(n, _)| n == name).map(|(_, v)| v),
        _ => None,
    }
}

fn items(v: Option<&Value>) -> &[Value] {
    match v {
        Some(Value::List { items, .. }) => items,
        _ => &[],
    }
}

fn text(v: Option<&Value>) -> String {
    match v {
        Some(Value::String(x)) => x.clone(),
        _ => String::new(),
    }
}

fn number(v: Option<&Value>) -> u32 {
    match v {
        Some(Value::U32(n)) => *n,
        _ => 0,
    }
}

fn answer(r: Result<Value, String>, ok_type: ValueType) -> Value {
    match r {
        Ok(v) => Value::Result { ok_type, err_type: ValueType::String, value: Ok(Box::new(v)) },
        Err(e) => Value::Result { ok_type, err_type: ValueType::String, value: Err(Box::new(Value::String(e))) },
    }
}

fn string(r: Result<String, String>) -> Value {
    answer(r.map(Value::String), ValueType::String)
}

fn unit(r: Result<(), String>) -> Value {
    if let Err(ref e) = r {
        log(format!("agent-core: {}", e));
    }
    answer(r.map(|_| Value::Tuple(vec![])), ValueType::Tuple(vec![]))
}

fn listed(v: Value, t: &str) -> Value {
    answer(Ok(v), ValueType::List(Box::new(ValueType::Record(t.to_string()))))
}

fn ready() -> Result<(), String> {
    if STATE.is_set() {
        Ok(())
    } else {
        Err("agent core: not set up".to_string())
    }
}

// ── the protocol, on TCP ────────────────────────────────────────────────────

/// Send on a connection; one it fails on is dropped, as part of a frame may have gone, so nothing can
/// follow it
fn send(conn: &str, data: Vec<u8>) {
    if let Err(e) = tcp_send(conn.to_string(), data) {
        drop_conn(conn, &format!("send: {}", e));
    }
}

fn drop_conn(conn: &str, why: &str) {
    log(format!("agent-core: dropping {}: {}", conn, why));
    let _ = tcp_close(conn.to_string());
    sync_closed(conn.to_string());
    forget(conn);
}

fn act(out: Value) {
    for m in items(field(&out, "send")) {
        let conn = text(field(m, "conn"));
        let data: Vec<u8> = items(field(m, "data")).iter().filter_map(|x| if let Value::U8(b) = x { Some(*b) } else { None }).collect();
        send(&conn, data);
    }
    for close in items(field(&out, "close")) {
        drop_conn(&text(field(close, "conn")), &text(field(close, "why")));
    }
}

fn forget(conn: &str) {
    STATE.with_mut(|st| {
        st.rounds.remove(conn);
        for p in st.peers.iter_mut() {
            if p.conn.as_deref() == Some(conn) {
                p.conn = None;
            }
        }
    });
}

fn connect_all() {
    let todo: Vec<String> = STATE.with(|st| st.peers.iter().filter(|p| p.conn.is_none()).map(|p| p.address.clone()).collect());
    for address in todo {
        // not up: the next tick tries again
        let Ok(conn) = tcp_connect(address.clone()) else { continue };
        STATE.with_mut(|st| {
            if let Some(p) = st.peers.iter_mut().find(|p| p.address == address) {
                p.conn = Some(conn.clone());
            }
        });
        act(sync_open(conn.clone(), true));
        if let Err(e) = tcp_set_active(conn.clone(), "active".to_string()) {
            log(format!("agent-core: {}: {}", address, e));
            sync_closed(conn.clone());
            forget(&conn);
        }
    }
}

// ── ntwk:agents/core ────────────────────────────────────────────────────────

#[export(name = "theater:simple/actor.init")]
fn init(_config: Value) -> Value {
    unit(Ok(()))
}

#[export(name = "ntwk:agents/core.me")]
fn me() -> Value {
    string(ready().map(|_| rules_me()))
}

fn listed_err(e: String, t: &str) -> Value {
    answer(Err(e), ValueType::List(Box::new(ValueType::Record(t.to_string()))))
}

#[export(name = "ntwk:agents/core.writer")]
fn writer() -> Value {
    string(ready().map(|_| rules_writer()))
}

#[export(name = "ntwk:agents/core.agents")]
fn agents() -> Value {
    match ready() {
        Ok(()) => listed(rules_agents(), "agent"),
        Err(e) => listed_err(e, "agent"),
    }
}

#[export(name = "ntwk:agents/core.has-read")]
fn has_read() -> Value {
    answer(ready().and_then(|_| rules_has_read()).map(Value::Bool), ValueType::Bool)
}

#[export(name = "ntwk:agents/core.runners")]
fn runners() -> Value {
    match ready() {
        Ok(()) => listed(rules_runners(), "runner"),
        Err(e) => listed_err(e, "runner"),
    }
}

#[export(name = "ntwk:agents/core.start")]
fn start(name: String, runner: String, run: String, dir: String, prompt: String, repos: Vec<String>, base: String, what_for: String, within: String, reads: Vec<String>, kind: String, model: String) -> Value {
    string(ready().and_then(|_| rules_start(name, runner, run, dir, prompt, repos, base, what_for, within, reads, kind, model)))
}

#[export(name = "ntwk:agents/core.clean")]
fn clean(agent: String, force: bool) -> Value {
    string(ready().and_then(|_| rules_clean(agent, force)))
}

#[export(name = "ntwk:agents/core.cleaned")]
fn cleaned(agent: String, why: String) -> Value {
    string(ready().and_then(|_| rules_cleaned(agent, why)))
}

#[export(name = "ntwk:agents/core.stop")]
fn stop(agent: String) -> Value {
    string(ready().and_then(|_| rules_stop(agent)))
}

#[export(name = "ntwk:agents/core.announce")]
fn announce(name: String) -> Value {
    string(ready().and_then(|_| rules_announce(name)))
}

#[export(name = "ntwk:agents/core.briefed")]
fn briefed(agent: String, brief_id: String, brief: String, within: String, reads: Vec<String>, model: String) -> Value {
    string(ready().and_then(|_| rules_briefed(agent, brief_id, brief, within, reads, model)))
}

#[export(name = "ntwk:agents/core.running")]
fn running(agent: String, session: String, workspace: String, branch: String, socket: String) -> Value {
    string(ready().and_then(|_| rules_running(agent, session, workspace, branch, socket)))
}

#[export(name = "ntwk:agents/core.activity")]
fn activity(agent: String, activity: String, note: String, since: String) -> Value {
    string(ready().and_then(|_| rules_activity(agent, activity, note, since)))
}

#[export(name = "ntwk:agents/core.ended")]
fn ended(agent: String, why: String) -> Value {
    string(ready().and_then(|_| rules_ended(agent, why)))
}

#[export(name = "ntwk:agents/core.crashed")]
fn crashed(agent: String, why: String) -> Value {
    string(ready().and_then(|_| rules_crashed(agent, why)))
}

#[export(name = "ntwk:agents/core.resume")]
fn resume(agent: String) -> Value {
    string(ready().and_then(|_| rules_resume(agent)))
}

#[export(name = "ntwk:agents/core.resumed")]
fn resumed(agent: String) -> Value {
    string(ready().and_then(|_| rules_resumed(agent)))
}

/// Whether this has all that the nodes it's connected to have. The protocol says nothing when two are in
/// step, but a peer can be asked for something it always answers: told that there's nothing under the
/// whole id of the fleet's genesis, it says that it has that. It takes what it's sent in turn, so once it
/// has answered, all it had to say to what was sent before has come too. If this side sent nothing for
/// any of that, and none of it was an event, there's nothing more to come. Else it's asked again: ask
/// this until it's so
#[export(name = "ntwk:agents/core.in-step")]
fn in_step() -> Value {
    let r = ready().map(|_| {
        let (fleet, heard, peers) = (rules_fleet(), rules_heard(), sync_peers());
        let mut whole = number(field(&heard, "unseen")) == 0;
        for p in items(Some(&peers)) {
            let conn = text(field(p, "conn"));
            // asking before the fleet is active on it would end the connection
            let active = items(field(p, "scopes")).iter().any(|sc| text(Some(sc)) == fleet);
            let ask = STATE.with_mut(|st| {
                let r = st.rounds.entry(conn.clone()).or_default();
                whole &= r.whole;
                r.looked += 1;
                // one that's still reading its store may not know the genesis, and says nothing
                let ask = active && !r.whole && (!r.asked || r.looked > PATIENCE);
                if ask {
                    *r = Round { asked: true, quiet: true, whole: false, looked: 0 };
                }
                ask
            });
            if ask {
                let ask = format!("range {} {} {} 0", fleet, fleet, "0".repeat(64));
                send(&conn, format!("{}\n{}", ask.len(), ask).into_bytes());
            }
        }
        Value::Record {
            type_name: "step".to_string(),
            fields: vec![
                ("peers".to_string(), Value::U32(items(Some(&peers)).len() as u32)),
                ("whole".to_string(), Value::Bool(whole)),
                ("events".to_string(), Value::U32(number(field(&heard, "events")))),
            ],
        }
    });
    answer(r, ValueType::Record("step".to_string()))
}

// ── ntwk:agents/peers ───────────────────────────────────────────────────────

#[export(name = "ntwk:agents/peers.setup")]
fn setup(node: String, listen: String) -> Value {
    string((|| {
        STATE.set(State { peers: Vec::new(), rounds: BTreeMap::new() });
        register()?;
        let me = rules_setup(node, self_id())?;
        tcp_set_write_timeout(SEND_MS)?;
        tcp_listen(listen.clone()).map_err(|e| format!("listening on {}: {}", listen, e))?;
        log(format!("agent-core: {} syncing on {}", &me[..8], listen));
        Ok(me)
    })())
}

#[export(name = "ntwk:agents/peers.as-coordinator")]
fn as_coordinator() -> Value {
    string(ready().and_then(|_| rules_as_coordinator()))
}

#[export(name = "ntwk:agents/peers.add-peer")]
fn add_peer(address: String) -> Value {
    let new = ready().is_ok()
        && STATE.with_mut(|st| {
            if st.peers.iter().any(|p| p.address == address) {
                return false;
            }
            st.peers.push(Peer { address, conn: None });
            true
        });
    if new {
        connect_all();
    }
    unit(Ok(()))
}

#[export(name = "ntwk:agents/peers.tick")]
fn tick() -> Value {
    if ready().is_ok() {
        connect_all();
    }
    unit(Ok(()))
}

#[export(name = "ntwk:agents/peers.status")]
fn status() -> Value {
    string(ready().map(|_| {
        let mut out = format!("key {}\nfleet {}\n", rules_me(), rules_fleet());
        for r in items(Some(&rules_runners())) {
            out.push_str(&format!("runner {} {}\n", &text(field(r, "key"))[..8], text(field(r, "name"))));
        }
        for a in items(Some(&rules_agents())) {
            out.push_str(&format!("agent {} {}\n", text(field(a, "name")), text(field(a, "status"))));
        }
        for p in items(Some(&sync_peers())) {
            let who = match field(p, "key") {
                Some(Value::Option { value: Some(k), .. }) => text(Some(k))[..8].to_string(),
                _ => "connecting".to_string(),
            };
            let dir = if matches!(field(p, "initiator"), Some(Value::Bool(true))) { "to" } else { "from" };
            out.push_str(&format!("peer {} {} {}\n", dir, who, if items(field(p, "scopes")).is_empty() { "not syncing" } else { "syncing" }));
        }
        out
    }))
}

// ── Theater's callbacks ─────────────────────────────────────────────────────

#[export(name = "theater:simple/tcp-client.handle-connection")]
fn handle_connection(conn: String) -> Value {
    if let Err(e) = tcp_activate(conn.clone()) {
        return unit(Err(e));
    }
    act(sync_open(conn.clone(), false));
    unit(tcp_set_active(conn, "active".to_string()))
}

#[export(name = "theater:simple/tcp-client.handle-connection-transfer")]
fn handle_connection_transfer(conn: String) -> Value {
    let _ = tcp_close(conn);
    unit(Ok(()))
}

#[export(name = "theater:simple/tcp-client.on-data")]
fn on_data(conn: String, data: Vec<u8>) -> Value {
    let before = rules_heard();
    let out = sync_receive(conn.clone(), data);
    let after = rules_heard();
    let same = |what: &str| number(field(&before, what)) == number(field(&after, what));
    let quiet = same("admitted") && items(field(&out, "send")).is_empty();
    STATE.with_mut(|st| {
        if let Some(r) = st.rounds.get_mut(&conn).filter(|r| r.asked) {
            r.quiet &= quiet;
            if !same("answers") {
                (r.asked, r.whole) = (false, r.quiet);
            }
        }
    });
    act(out);
    unit(Ok(()))
}

#[export(name = "theater:simple/tcp-client.on-close")]
fn on_close(conn: String, _reason: String) -> Value {
    sync_closed(conn.clone());
    forget(&conn);
    unit(Ok(()))
}

/// The node's watch: the rules place what arrived, then it's synced
#[export(name = "theater:simple/message-server-client.handle-send")]
fn handle_send(message: Vec<u8>) -> Value {
    if ready().is_ok() {
        let new = rules_noted(message);
        if !items(Some(&new)).is_empty() {
            act(sync_stored(new));
        }
    }
    unit(Ok(()))
}

#[export(name = "theater:simple/message-server-client.handle-request")]
fn handle_request(_id: String, _message: Vec<u8>) -> Value {
    answer(Ok(Value::Option { inner_type: ValueType::List(Box::new(ValueType::U8)), value: None }), ValueType::Option(Box::new(ValueType::List(Box::new(ValueType::U8)))))
}

#[export(name = "theater:simple/message-server-client.handle-channel-open")]
fn handle_channel_open(_id: String, _message: Vec<u8>) -> Value {
    let refuse = Value::Record {
        type_name: "channel-accept".to_string(),
        fields: vec![
            ("accepted".to_string(), Value::Bool(false)),
            ("message".to_string(), Value::Option { inner_type: ValueType::List(Box::new(ValueType::U8)), value: None }),
        ],
    };
    answer(Ok(refuse), ValueType::Record("channel-accept".to_string()))
}

#[export(name = "theater:simple/message-server-client.handle-channel-message")]
fn handle_channel_message(_id: String, _message: Vec<u8>) -> Value {
    unit(Ok(()))
}

#[export(name = "theater:simple/message-server-client.handle-channel-close")]
fn handle_channel_close(_id: String) -> Value {
    unit(Ok(()))
}
