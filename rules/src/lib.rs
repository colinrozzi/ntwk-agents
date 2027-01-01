//! The fleet's rules, as a packr package: see rules.pact for the events, which of them count, and
//! their order.
//!
//! It keeps every event of the fleet this node holds. ntwk-causal hands it each once its parents have
//! been, so it judges each once, by the accepted events it descends from (`Fleet::deliver`). It learns
//! of events from the node's watch only (the agent core passes each notification to `noted`), so an
//! event this node writes counts when the node has stored it, like any other. What it accepts it has
//! ntwk-accepting write, as a ntwk of this node's own.
//!
//! Ids and keys are bare hex in here, as in all this exports. They're named with their algorithm in
//! bodies, and by the node.

#![no_std]

extern crate alloc;

mod agent;

use agent::{bare, is_hex, Agent, CONTAINER, HOST};
use alloc::boxed::Box;
use alloc::collections::{BTreeMap, BTreeSet};
use alloc::format;
use alloc::rc::Rc;
use alloc::string::{String, ToString};
use alloc::vec;
use alloc::vec::Vec;
use packr_guest::{export, import, pack_types, Value, ValueType};
use theater_guest::StateCell;

packr_guest::setup_guest!();

pack_types!(file = "rules.pact");

#[import(module = "theater:simple/self", name = "log")]
fn log(msg: String);
#[import(module = "theater:simple/keys", name = "sign")]
fn key_sign(name: String, data: Vec<u8>) -> Result<String, String>;
#[import(module = "theater:simple/random", name = "random-u64")]
fn random_u64() -> u64;

#[import(module = "theater:simple/rpc", name = "call")]
fn rpc_call(actor_id: String, function: String, params: Value, options: Value) -> Value;

#[import(module = "ntwk:client/node", name = "use")]
fn node_use(node: String) -> Result<(), String>;
#[import(module = "ntwk:client/node", name = "key")]
fn node_key(name: String) -> Result<String, String>;
#[import(module = "ntwk:client/node", name = "publish")]
fn node_publish(key: String, sm: Value, parents: Vec<String>, body: Vec<u8>) -> Result<String, String>;
#[import(module = "ntwk:client/node", name = "admit")]
fn node_admit(file: Vec<u8>) -> Result<String, String>;
#[import(module = "ntwk:client/node", name = "files")]
fn node_files(ids: Vec<String>) -> Value;
#[import(module = "ntwk:client/node", name = "events")]
fn node_events(ids: Vec<String>) -> Value;
#[import(module = "ntwk:client/node", name = "watch")]
fn node_watch(watcher: String, sms: Value, since: Value) -> Result<String, String>;
#[import(module = "ntwk:client/identity", name = "vouch")]
fn node_vouch(person: String) -> Result<Vec<u8>, String>;
#[import(module = "ntwk:accepting/output", name = "accept")]
fn write_accepts(input: String, rules: String, events: Value) -> Result<String, String>;
#[import(module = "ntwk:client/events", name = "read")]
fn read_event(text: Vec<u8>) -> Value;
#[import(module = "ntwk:client/events", name = "notification")]
fn notification(message: Vec<u8>) -> Value;
#[import(module = "ntwk:causal/delivery", name = "take")]
fn causal_take(ntwk: String, events: Value) -> Value;

/// The key I write with, and my nodes prove themselves with: the fleet's owner's
const KEY: &str = "ntwk-me";
/// A runner's own key: what it writes with
const RUNNER_KEY: &str = "ntwk-runner";
/// The key of the agent that coordinates the others for me: what it writes with
const COORDINATOR_KEY: &str = "ntwk-coordinator";
/// These rules, as their output names them. **What counts changed? Then so must this number:** the output of
/// the old rules stays what it was, and the new ones write another
const RULES: &str = "agents 2";
/// What an agent can be doing
const ACTIVITIES: [&str; 6] = ["working", "idle", "waiting", "done", "blocked", "silent"];
/// The fleet's genesis. Nothing in it varies, so every node of its owner's makes the same one
const GENESIS: &str = "kind fleet\n";

// ── state ───────────────────────────────────────────────────────────────────

struct Ev {
    id: String,
    author: String,
    kind: String,
    /// its head's lines, by their first word
    fields: BTreeMap<String, String>,
    /// what follows its head
    rest: String,
    parents: Vec<String>,
    /// once delivered: the accepted events it follows, its parents or, for one that doesn't count,
    /// what that follows. If it's accepted, its accept's parents are it and these ones' accepts
    follows: BTreeSet<String>,
    /// once accepted: where it is in the order
    depth: Option<u32>,
    /// once accepted: what its author had seen that rights come from, and what it adds to that: the
    /// agents, by id, and who was added, as the line that says so. Shared, as few events add to it
    saw: Rc<BTreeSet<String>>,
}

impl Ev {
    fn get(&self, name: &str) -> &str {
        self.fields.get(name).map_or("", |v| v)
    }

    /// Who an add adds, and as what: `coordinator <key>` or `runner <key>`
    fn adds(&self) -> Option<String> {
        ["coordinator", "runner"].into_iter().map(|role| (role, bare(self.get(role)))).find(|(_, key)| !key.is_empty()).map(|(role, key)| member(role, key))
    }
}

fn member(role: &str, key: &str) -> String {
    format!("{} {}", role, key)
}

/// An agent, and the events that made it so after its start, in order
struct Held {
    now: Agent,
    changes: BTreeSet<(u32, String)>,
}

/// The fleet: a ntwk, and what these rules accept of it
struct Fleet {
    id: String,
    owner: String,
    /// every event of it this node holds, delivered or not: what syncs
    ids: BTreeSet<String>,
    events: BTreeMap<String, Ev>,
    /// the accepted events nothing accepted follows
    heads: BTreeSet<String>,
    /// key and name: one that was renamed is here by each
    runners: BTreeSet<(String, String)>,
    agents: BTreeMap<String, Held>,
}

impl Fleet {
    /// Judge an event whose parents have all been: ntwk-causal's order. It's judged by what it follows,
    /// so once is enough
    fn deliver(&mut self, id: &str) {
        let Some(e) = self.events.get(id) else { return };
        let mut follows = BTreeSet::new();
        for p in e.parents.iter().filter_map(|p| self.events.get(p)) {
            match p.depth {
                Some(_) => follows.extend([p.id.clone()]),
                None => follows.extend(p.follows.iter().cloned()),
            }
        }
        let mut saw = self.saw(&follows);
        // the genesis is the one this wrote itself, or its id would be another
        if id != self.id && !self.judge(e, &saw) {
            self.events.get_mut(id).unwrap().follows = follows;
            return;
        }
        let depth = follows.iter().filter_map(|f| self.events[f].depth).max().map_or(0, |d| d + 1);
        for f in &follows {
            self.heads.remove(f);
        }
        self.heads.insert(id.to_string());
        match e.kind.as_str() {
            "add" => {
                Rc::make_mut(&mut saw).extend(e.adds());
                if !bare(e.get("runner")).is_empty() {
                    self.runners.insert((bare(e.get("runner")).to_string(), e.get("name").to_string()));
                }
            }
            "agent" => {
                Rc::make_mut(&mut saw).insert(id.to_string());
                self.agents.insert(id.to_string(), Held { now: started(e), changes: BTreeSet::new() });
            }
            _ => {}
        }
        if let Some(held) = self.agents.get_mut(bare(e.get("agent"))) {
            let place = (depth, id.to_string());
            let last = held.changes.last().map_or(true, |l| *l < place);
            held.changes.insert(place);
            if last {
                held.now.apply(&e.kind, |line| e.get(line), &e.rest);
            } else {
                // it comes before others: from the start again
                held.now = started(&self.events[bare(e.get("agent"))]);
                for (_, c) in &held.changes {
                    let c = &self.events[c];
                    held.now.apply(&c.kind, |line| c.get(line), &c.rest);
                }
            }
        }
        let e = self.events.get_mut(id).unwrap();
        (e.depth, e.follows, e.saw) = (Some(depth), follows, saw);
    }

    /// An accepted event as ntwk-accepting writes its accept; none for one that was rejected
    fn accept(&self, id: &str) -> Option<Value> {
        let e = self.events.get(id).filter(|e| e.depth.is_some())?;
        let follows: Vec<String> = e.follows.iter().map(|f| id_of(f)).collect();
        Some(rec("accepted", vec![("event", s(&id_of(id))), ("follows", strings(&follows))]))
    }

    /// What an author had seen who follows these, as in `Ev`
    fn saw(&self, follows: &BTreeSet<String>) -> Rc<BTreeSet<String>> {
        let mut each = follows.iter().map(|f| &self.events[f].saw);
        let mut saw = each.next().cloned().unwrap_or_default();
        for more in each {
            if !Rc::ptr_eq(&saw, more) && !more.is_subset(&saw) {
                Rc::make_mut(&mut saw).extend(more.iter().cloned());
            }
        }
        saw
    }

    /// Whether an event counts, by what its author had seen
    fn judge(&self, e: &Ev, saw: &BTreeSet<String>) -> bool {
        match e.kind.as_str() {
            "add" => e.author == self.owner && e.adds().is_some() && (e.get("runner").is_empty() || !e.get("name").is_empty()),
            "agent" => (e.author == self.owner || saw.contains(&member("coordinator", &e.author))) && !e.get("name").is_empty() && saw.contains(&member("runner", bare(e.get("runner")))),
            kind => {
                let id = bare(e.get("agent"));
                let Some(Held { now: a, .. }) = self.agents.get(id).filter(|_| saw.contains(id)) else { return false };
                match kind {
                    "stop" | "resume" | "clean" => e.author == a.author,
                    "activity" => e.author == a.runner && ACTIVITIES.contains(&e.get("is")),
                    "briefed" | "running" | "crashed" | "resumed" | "ended" | "cleaned" => e.author == a.runner,
                    _ => false,
                }
            }
        }
    }
}

fn started(e: &Ev) -> Agent {
    Agent::start(&e.author, |line| e.get(line), &e.rest)
}

struct State {
    /// my key: my nodes know each other by it, whoever signs
    me: String,
    /// the coordinator's key, if what I'd write here is signed with that
    coordinator: Option<String>,
    /// my runner key, once announced as a runner
    runner: String,
    fleet: Fleet,
    /// this node has its key, to sign what counts with
    produces: bool,
    node: String,
    /// where the node's log ended at setup: none once all of the fleet up to there has been noted
    held: Option<u64>,
    /// where in that log the last event noted is
    noted: u64,
    /// events of a peer's the node took, and hasn't told of yet
    unseen: BTreeSet<String>,
    /// how many it took from peers, and how many times one said it has the genesis (see heard)
    admitted: u32,
    answers: u32,
}

static STATE: StateCell<State> = StateCell::new();

// ── values ──────────────────────────────────────────────────────────────────

fn s(x: &str) -> Value {
    Value::String(x.to_string())
}

fn strings(v: &[String]) -> Value {
    Value::List { elem_type: ValueType::String, items: v.iter().map(|x| s(x)).collect() }
}

fn rec(name: &str, fields: Vec<(&str, Value)>) -> Value {
    Value::Record { type_name: name.to_string(), fields: fields.into_iter().map(|(n, v)| (n.to_string(), v)).collect() }
}

fn list(t: &str, items: Vec<Value>) -> Value {
    Value::List { elem_type: ValueType::Record(t.to_string()), items }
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

fn texts(v: Option<&Value>) -> Vec<String> {
    v.map(|l| items(l).iter().map(|x| text(Some(x))).collect()).unwrap_or_default()
}

fn as_bytes(v: Option<&Value>) -> Vec<u8> {
    v.map(|l| items(l).iter().filter_map(|x| if let Value::U8(b) = x { Some(*b) } else { None }).collect()).unwrap_or_default()
}

/// The ok of a result value
fn ok(v: Value) -> Result<Value, String> {
    match v {
        Value::Result { value: Ok(v), .. } => Ok(*v),
        Value::Result { value: Err(e), .. } => Err(text(Some(&e))),
        other => Err(format!("{:?}", other)),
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

/// Ask the node what ntwk-client doesn't
fn ask_node(f: &str, args: Vec<Value>) -> Result<Value, String> {
    let node = STATE.with(|st| st.node.clone());
    let opts = Value::Option { inner_type: ValueType::U64, value: None };
    match rpc_call(node, format!("ntwk:core/ntwk-node.{}", f), Value::Tuple(args), opts) {
        Value::Result { value: Ok(v), .. } => Ok(*v),
        other => Err(format!("{}: {:?}", f, other)),
    }
}

/// A position in the node's log
fn position(v: &Value) -> Result<u64, String> {
    match v {
        Value::U64(p) => Ok(*p),
        other => Err(format!("not a position: {:?}", other)),
    }
}

/// An id as the node and bodies have it
fn id_of(hex: &str) -> String {
    format!("sha256:{}", hex)
}

/// And a key
fn key_of(hex: &str) -> String {
    format!("ed25519:{}", hex)
}

fn unhex(h: &str) -> Option<Vec<u8>> {
    if h.len() % 2 != 0 {
        return None;
    }
    let n = |c: u8| match c {
        b'0'..=b'9' => Some(c - b'0'),
        b'a'..=b'f' => Some(c - b'a' + 10),
        _ => None,
    };
    h.as_bytes().chunks(2).map(|p| Some(n(p[0])? << 4 | n(p[1])?)).collect()
}

fn set_up() -> Result<(), String> {
    if STATE.is_set() {
        Ok(())
    } else {
        Err("agent rules: not set up".to_string())
    }
}

/// A head line's value: one line, nothing that would read as another line
fn one_line(what: &str, x: &str) -> Result<String, String> {
    let x = x.trim();
    if x.is_empty() || x.len() > 1024 || x.contains('\n') || x.contains('\r') {
        return Err(format!("{} is one line, at most 1024 bytes", what));
    }
    Ok(x.to_string())
}

/// An event as ntwk-client read it, as these rules see it: its kind, its head's lines, and the rest
fn read(e: &Value) -> Ev {
    let body = as_bytes(field(e, "body"));
    let body = String::from_utf8_lossy(&body);
    let (head, rest) = body.split_once("\n\n").unwrap_or((&body, ""));
    let mut fields = BTreeMap::new();
    for line in head.lines() {
        if let Some((k, v)) = line.split_once(' ') {
            fields.entry(k.to_string()).or_insert_with(|| v.to_string());
        }
    }
    Ev {
        id: bare(&text(field(e, "id"))).to_string(),
        author: bare(&text(field(e, "author"))).to_string(),
        kind: fields.get("kind").cloned().unwrap_or_default(),
        fields,
        rest: rest.to_string(),
        parents: texts(field(e, "parents")).iter().map(|p| bare(p).to_string()).collect(),
        follows: BTreeSet::new(),
        depth: None,
        saw: Rc::default(),
    }
}

fn agent_value(id: &str, a: &Agent) -> Value {
    rec(
        "agent",
        vec![
            ("id", s(id)),
            ("was", s(&a.was)),
            ("name", s(&a.name)),
            ("author", s(&a.author)),
            ("runner", s(&a.runner)),
            ("run", s(&a.run)),
            ("dir", s(&a.dir)),
            ("prompt", s(&a.prompt)),
            ("status", s(a.status())),
            ("session", s(&a.session)),
            ("why", s(a.why.as_deref().unwrap_or(""))),
            ("activity", s(&a.activity)),
            ("note", s(&a.note)),
            ("since", s(&a.since)),
            ("repos", s(&a.repos)),
            ("base", s(&a.base)),
            ("workspace", s(&a.workspace)),
            ("branch", s(&a.branch)),
            ("for", s(&a.what_for)),
            ("clean", s(a.clean())),
            ("cleans", Value::U32(a.clean_asked)),
            ("cleaned", Value::U32(a.clean_done)),
            ("within", s(&a.within)),
            ("reads", s(&a.reads)),
            ("model", s(&a.model)),
            ("kind", s(&a.of_kind)),
            ("brief", s(&a.brief)),
            ("brief-id", s(&a.brief_id)),
            ("socket", s(&a.socket)),
            ("crashes", Value::U32(a.crashes)),
            ("crash", s(&a.crash)),
            ("resume", Value::Bool(a.resume)),
        ],
    )
}

/// Write an event of the fleet, or, with no fleet, its genesis: answers its id
fn publish(key: &str, fleet: Option<&str>, parents: Vec<String>, body: String) -> Result<String, String> {
    let sm = Value::Option { inner_type: ValueType::String, value: fleet.map(|f| Box::new(Value::String(id_of(f)))) };
    node_publish(key.to_string(), sm, parents.iter().map(|p| id_of(p)).collect(), body.into_bytes()).map(|id| bare(&id).to_string())
}

/// Write an event with the fleet's heads as parents, and these too
fn write(key: &str, more: Option<String>, body: String) -> Result<String, String> {
    set_up()?;
    let (fleet, mut parents) = STATE.with(|st| (st.fleet.id.clone(), st.fleet.heads.clone()));
    parents.extend(more);
    if parents.is_empty() {
        // the node hasn't told of the genesis yet
        parents.insert(fleet.clone());
    }
    publish(key, Some(&fleet), parents.into_iter().collect(), body)
}

/// Add a runner or the coordinator, as the owner: its key is one the owner's app holds. Nothing in the
/// event varies and it follows only the genesis, so adding again is the same event: this needn't know
/// whether it was done before, here or on another machine
fn add(line: String) -> Result<String, String> {
    let fleet = STATE.with(|st| st.fleet.id.clone());
    publish(KEY, Some(&fleet), vec![fleet.clone()], format!("kind add\n{}", line))
}

/// Write an event about an agent, if it may be
fn write_on(agent: &str, kind: &str, rest: String) -> Result<String, String> {
    set_up()?;
    let by_starter = matches!(kind, "stop" | "clean" | "resume");
    STATE.with(|st| {
        let a = &st.fleet.agents.get(agent).ok_or("no such agent")?.now;
        match kind {
            "clean" if a.why.is_none() => return Err("it hasn't ended: stop it first"),
            "clean" if a.repos.is_empty() && a.within.is_empty() => return Err("it has no workspace"),
            "clean" | "cleaned" => {}
            _ if a.why.is_some() => return Err("it has ended"),
            "briefed" if a.of_kind.is_empty() => return Err("it has no kind"),
            "briefed" if !a.brief_id.is_empty() => return Err("it has been briefed already"),
            "resume" | "resumed" if a.crashes == a.resumes => return Err("it hasn't crashed"),
            "crashed" if a.crashes > a.resumes => return Err("it has crashed already"),
            _ => {}
        }
        let allowed = if by_starter { a.author == *st.coordinator.as_ref().unwrap_or(&st.me) } else { !st.runner.is_empty() && a.runner == st.runner };
        match (allowed, by_starter, &st.coordinator) {
            (true, ..) => Ok(()),
            (_, true, None) => Err("you didn't start it (if the coordinator did, it's for `--as coordinator`)"),
            (_, true, Some(_)) => Err("the coordinator didn't start it"),
            (_, false, _) => Err("it isn't this runner's"),
        }
    })?;
    write(if by_starter { signer() } else { RUNNER_KEY }, None, format!("kind {}\nagent {}\n{}", kind, id_of(agent), rest))
}

// ── ntwk:agents/rules ───────────────────────────────────────────────────────

#[export(name = "ntwk:agents/rules.setup")]
fn setup(node: String, watcher: String) -> Value {
    string((|| {
        node_use(node.clone())?;
        let me = bare(&node_key(KEY.to_string())?).to_string();
        let id = publish(KEY, None, Vec::new(), GENESIS.to_string())?;
        let fleet = Fleet { id: id.clone(), owner: me.clone(), ids: BTreeSet::new(), events: BTreeMap::new(), heads: BTreeSet::new(), runners: BTreeSet::new(), agents: BTreeMap::new() };
        // This node is mine, whoever signs: so what it writes of its own is my node's word. One whose key
        // isn't here is still a store, for me to read and write; what counts is written once the key is back
        let produces = match node_vouch(KEY.to_string()) {
            Ok(_) => true,
            Err(e) => {
                log(format!("agent-rules: not writing what counts: {}", e));
                false
            }
        };
        STATE.set(State { me: me.clone(), coordinator: None, runner: String::new(), fleet, produces, node, held: Some(0), noted: 0, unseen: BTreeSet::new(), admitted: 0, answers: 0 });
        // every event of the fleet from the first, and the ones still to come
        let fleet = Value::Option { inner_type: ValueType::List(Box::new(ValueType::String)), value: Some(Box::new(strings(&[id_of(&id)]))) };
        let since = Value::Option { inner_type: ValueType::U64, value: Some(Box::new(Value::U64(0))) };
        node_watch(watcher, fleet, since)?;
        let held = position(&ask_node("head", Vec::new())?)?;
        STATE.with_mut(|st| st.held = Some(held));
        Ok(me)
    })())
}

fn my_key() -> String {
    if STATE.is_set() {
        STATE.with(|st| st.me.clone())
    } else {
        String::new()
    }
}

#[export(name = "ntwk:agents/rules.me")]
fn me() -> String {
    my_key()
}

fn fleet_id() -> String {
    if STATE.is_set() {
        STATE.with(|st| st.fleet.id.clone())
    } else {
        String::new()
    }
}

#[export(name = "ntwk:agents/rules.fleet")]
fn fleet() -> String {
    fleet_id()
}

/// Sign what I'd write with the coordinator's key from now on, made if there's none yet
#[export(name = "ntwk:agents/rules.as-coordinator")]
fn as_coordinator() -> Value {
    string((|| {
        set_up()?;
        let key = bare(&node_key(COORDINATOR_KEY.to_string())?).to_string();
        STATE.with_mut(|st| st.coordinator = Some(key.clone()));
        Ok(key)
    })())
}

/// Who writes: the coordinator, if it signs, or me
#[export(name = "ntwk:agents/rules.writer")]
fn writer() -> String {
    if STATE.is_set() {
        STATE.with(|st| st.coordinator.clone().unwrap_or_else(|| st.me.clone()))
    } else {
        String::new()
    }
}

/// The key it's signed with, by name
fn signer() -> &'static str {
    if STATE.is_set() && STATE.with(|st| st.coordinator.is_some()) {
        COORDINATOR_KEY
    } else {
        KEY
    }
}

#[export(name = "ntwk:agents/rules.agents")]
fn agents() -> Value {
    let items = if STATE.is_set() { STATE.with(|st| st.fleet.agents.iter().map(|(id, a)| agent_value(id, &a.now)).collect()) } else { Vec::new() };
    list("agent", items)
}

#[export(name = "ntwk:agents/rules.runners")]
fn runners() -> Value {
    let items = if STATE.is_set() { STATE.with(|st| st.fleet.runners.iter().map(|(key, name)| rec("runner", vec![("key", s(key)), ("name", s(name))])).collect()) } else { Vec::new() };
    list("runner", items)
}

/// Whether a path means the same whatever machine it's written on: a full one, or one from the
/// runner's home
fn is_full(path: &str) -> bool {
    path.starts_with('/') || path == "~" || path.starts_with("~/")
}

/// The line for the folders an agent in a container may read, if any
fn reads_line(reads: &[String]) -> Result<String, String> {
    if reads.is_empty() {
        return Ok(String::new());
    }
    for r in reads {
        // a colon or comma would end the path in a container's mounts
        if !is_full(r) || r.contains(|c: char| c.is_whitespace() || c == ':' || c == ',') {
            return Err(format!("a folder to read is a full path, or one from the runner's home (~/), without spaces, colons or commas: {}", r));
        }
    }
    Ok(format!("reads {}\n", one_line("the folders to read", &reads.join(" "))?))
}

/// The line for the model Claude Code is to use, if one is named
fn model_line(model: &str) -> Result<String, String> {
    if model.is_empty() {
        return Ok(String::new());
    }
    let model = one_line("a model", model)?;
    if model.contains(char::is_whitespace) || model.starts_with('-') {
        return Err(format!("a model is one word, as `claude --model` takes it: {}", model));
    }
    Ok(format!("model {}\n", model))
}

#[export(name = "ntwk:agents/rules.start")]
fn start(name: String, runner: String, run: String, dir: String, prompt: String, repos: Vec<String>, base: String, what_for: String, within: String, reads: Vec<String>, kind: String, model: String) -> Value {
    string((|| {
        set_up()?;
        let name = one_line("a name", &name)?;
        if name.len() > 64 || name.contains(' ') {
            return Err("a name is one word, at most 64 bytes".to_string());
        }
        if !STATE.with(|st| st.fleet.runners.iter().any(|(key, _)| *key == runner)) {
            return Err(format!("no runner has the key {}", runner));
        }
        if run != "claude-code" && run != "command" {
            return Err("an agent runs as claude-code or command".to_string());
        }
        let what_for = match what_for.as_str() {
            "" => String::new(),
            x if is_hex(x) => format!("for {}\n", id_of(x)),
            _ => return Err("what an agent is for is an id: 64 hex".to_string()),
        };
        let mut isolation = match within.as_str() {
            // its kind may say
            "" if reads.is_empty() || !kind.is_empty() => String::new(),
            HOST if reads.is_empty() && !kind.is_empty() => format!("in {}\n", HOST),
            "" | HOST => return Err("folders to read are for an agent in a container: elsewhere it can read what you can".to_string()),
            CONTAINER => format!("in {}\n", CONTAINER),
            _ => return Err("an agent runs in a container, or as its runner runs them".to_string()),
        };
        isolation.push_str(&reads_line(&reads)?);
        if run != "claude-code" && !(kind.is_empty() && model.is_empty()) {
            return Err("a kind and a model are for Claude Code, not a command".to_string());
        }
        let mut claude = model_line(&model)?;
        if !kind.is_empty() {
            if !agent::is_kind(&kind) {
                return Err(format!("a kind is a folder's name, of letters, digits, - and _: {}", kind));
            }
            claude.push_str(&format!("of-kind {}\n", kind));
        }
        // with repos, the runner makes its directory: the workspace
        let mut workspace = String::new();
        let dir = if repos.is_empty() {
            let dir = one_line("a directory", &dir)?;
            if !is_full(&dir) {
                return Err("the directory is a full path, or one from the runner's home (~/)".to_string());
            }
            dir
        } else {
            for r in &repos {
                if !is_full(r) || r.contains(char::is_whitespace) || r.len() > 1024 {
                    return Err(format!("a repo is a full path, or one from the runner's home (~/), without spaces: {}", r));
                }
            }
            let base = if base.trim().is_empty() { "HEAD".to_string() } else { one_line("a base", &base)? };
            if base.contains(char::is_whitespace) || base.starts_with('-') {
                return Err("a base is one word: a branch, tag or commit".to_string());
            }
            workspace = format!("repos {}\nbase {}\n", repos.join(" "), base);
            String::new()
        };
        if run == "command" && prompt.trim().is_empty() {
            return Err("a command agent needs its command".to_string());
        }
        // the coordinator starts agents once it's been added
        let coordinator = STATE.with(|st| st.coordinator.clone());
        let added = coordinator.map(|key| add(format!("coordinator {}\n", key_of(&key)))).transpose()?;
        write(signer(), added, format!("kind agent\nname {}\nrunner {}\nrun {}\ndir {}\n{}{}{}{}nonce {:016x}\n\n{}", name, key_of(&runner), run, dir, workspace, what_for, isolation, claude, random_u64(), prompt))
    })())
}

#[export(name = "ntwk:agents/rules.stop")]
fn stop(agent: String) -> Value {
    string(write_on(&agent, "stop", String::new()))
}

#[export(name = "ntwk:agents/rules.resume")]
fn resume(agent: String) -> Value {
    string(write_on(&agent, "resume", String::new()))
}

#[export(name = "ntwk:agents/rules.clean")]
fn clean(agent: String, force: bool) -> Value {
    string(write_on(&agent, "clean", format!("force {}\n", if force { "yes" } else { "no" })))
}

#[export(name = "ntwk:agents/rules.announce")]
fn announce(name: String) -> Value {
    string((|| {
        set_up()?;
        let name = one_line("a runner's name", &name)?;
        let key = bare(&node_key(RUNNER_KEY.to_string())?).to_string();
        add(format!("runner {}\nname {}\n", key_of(&key), name))?;
        STATE.with_mut(|st| st.runner = key.clone());
        Ok(key)
    })())
}

/// What an agent got from its kind, with what its start said over that
#[export(name = "ntwk:agents/rules.briefed")]
fn briefed(agent: String, brief_id: String, brief: String, within: String, reads: Vec<String>, model: String) -> Value {
    string((|| {
        if !is_hex(&brief_id) {
            return Err("a brief goes by its sha256: 64 hex".to_string());
        }
        let isolation = match within.as_str() {
            "" if reads.is_empty() => String::new(),
            CONTAINER => format!("in {}\n{}", CONTAINER, reads_line(&reads)?),
            _ => return Err("an agent runs in a container, where it may read folders, or as its runner runs them".to_string()),
        };
        write_on(&agent, "briefed", format!("brief {}\n{}{}\n{}", id_of(&brief_id), isolation, model_line(&model)?, brief))
    })())
}

#[export(name = "ntwk:agents/rules.running")]
fn running(agent: String, session: String, workspace: String, branch: String, socket: String) -> Value {
    string((|| {
        let mut said = format!("session {}\n", one_line("a session", &session)?);
        if !workspace.is_empty() {
            said.push_str(&format!("workspace {}\nbranch {}\n", one_line("a workspace", &workspace)?, one_line("a branch", &branch)?));
        }
        if !socket.is_empty() {
            said.push_str(&format!("socket {}\n", one_line("a socket", &socket)?));
        }
        write_on(&agent, "running", said)
    })())
}

#[export(name = "ntwk:agents/rules.activity")]
fn activity(agent: String, activity: String, note: String, since: String) -> Value {
    string((|| {
        if !ACTIVITIES.contains(&activity.as_str()) {
            return Err(format!("what an agent is doing is one of {}", ACTIVITIES.join(", ")));
        }
        let mut said = format!("is {}\n", activity);
        if !note.trim().is_empty() {
            said.push_str(&format!("note {}\n", one_line("a note", &note)?));
        }
        if !since.is_empty() {
            since.parse::<u64>().map_err(|_| "since is a time in seconds".to_string())?;
            said.push_str(&format!("since {}\n", since));
        }
        write_on(&agent, "activity", said)
    })())
}

/// Say what became of an agent, and why
fn became(agent: &str, kind: &str, why: &str) -> Value {
    string(one_line("why", why).and_then(|why| write_on(agent, kind, format!("why {}\n", why))))
}

#[export(name = "ntwk:agents/rules.ended")]
fn ended(agent: String, why: String) -> Value {
    became(&agent, "ended", &why)
}

#[export(name = "ntwk:agents/rules.crashed")]
fn crashed(agent: String, why: String) -> Value {
    became(&agent, "crashed", &why)
}

#[export(name = "ntwk:agents/rules.resumed")]
fn resumed(agent: String) -> Value {
    string(write_on(&agent, "resumed", String::new()))
}

#[export(name = "ntwk:agents/rules.cleaned")]
fn cleaned(agent: String, why: String) -> Value {
    became(&agent, "cleaned", &why)
}

/// An event as ntwk-causal takes it. It waits for every parent: see rules.pact
fn given(e: &Ev, fleet: &str) -> Value {
    let all = Value::Option { inner_type: ValueType::List(Box::new(ValueType::String)), value: None };
    rec("given", vec![("id", s(&e.id)), ("ntwk", s(fleet)), ("parents", strings(&e.parents)), ("waits-for", all)])
}

#[export(name = "ntwk:agents/rules.noted")]
fn noted(msg: Vec<u8>) -> Value {
    let none = || list("stored-event", Vec::new());
    if !STATE.is_set() {
        return none();
    }
    let Value::Option { value: Some(n), .. } = notification(msg) else { return none() };
    let ids: Vec<String> = items(field(&n, "stored").unwrap_or(&Value::Bool(false))).iter().map(|e| text(field(e, "id"))).collect();
    if ids.is_empty() {
        return none();
    }
    let last = items(field(&n, "stored").unwrap_or(&Value::Bool(false))).last().and_then(|e| position(field(e, "pos")?).ok());
    let got = match ok(node_events(ids)) {
        Ok(got) => got,
        Err(e) => {
            log(format!("agent-rules: reading what the node told of: {}", e));
            return none();
        }
    };
    let events: Vec<Ev> = items(&got).iter().map(read).collect();
    let fleet = fleet_id();
    let new = causal_take(fleet.clone(), list("given", events.iter().map(|e| given(e, &fleet)).collect()));
    let stored = events.iter().map(|e| rec("stored-event", vec![("id", s(&e.id)), ("scopes", strings(&[fleet.clone()]))])).collect();
    let accepts = STATE.with_mut(|st| {
        for e in events {
            st.unseen.remove(&e.id);
            st.fleet.ids.insert(e.id.clone());
            st.fleet.events.entry(e.id.clone()).or_insert(e);
        }
        st.noted = last.unwrap_or(st.noted);
        let mut accepts = Vec::new();
        for place in items(&new) {
            let id = text(field(place, "id"));
            st.fleet.deliver(&id);
            accepts.extend(st.fleet.accept(&id));
        }
        accepts
    });
    if !accepts.is_empty() && STATE.with(|st| st.produces) {
        // what the node couldn't take goes with the next ones, or at the next start
        if let Err(e) = write_accepts(id_of(&fleet), RULES.to_string(), list("accepted", accepts)) {
            log(format!("agent-rules: writing what counts: {}", e));
        }
    }
    list("stored-event", stored)
}

#[export(name = "ntwk:agents/rules.has-read")]
fn has_read() -> Value {
    let r = (|| {
        set_up()?;
        let (held, noted, fleet) = STATE.with(|st| (st.held, st.noted, st.fleet.id.clone()));
        let Some(held) = held else { return Ok(true) };
        // the next of the fleet's in the log, which has others' too: what the rules accept
        let after = Value::Option { inner_type: ValueType::U64, value: Some(Box::new(Value::U64(noted))) };
        let page = ask_node("list", vec![s(&id_of(&fleet)), after, Value::U32(1)])?;
        let entries = field(&page, "entries").ok_or("list: no entries")?;
        let read = match items(entries).first() {
            Some(e) => position(field(e, "pos").ok_or("list: no position")?)? > held,
            None => true,
        };
        if read {
            STATE.with_mut(|st| st.held = None);
        }
        Ok(read)
    })();
    answer(r.map(Value::Bool), ValueType::Bool)
}

#[export(name = "ntwk:agents/rules.heard")]
fn heard() -> Value {
    let (events, unseen, admitted, answers) = if STATE.is_set() { STATE.with(|st| (st.fleet.ids.len() as u32, st.unseen.len() as u32, st.admitted, st.answers)) } else { (0, 0, 0, 0) };
    rec("heard", vec![("events", Value::U32(events)), ("unseen", Value::U32(unseen)), ("admitted", Value::U32(admitted)), ("answers", Value::U32(answers))])
}

// ── ntwk:sync/app: the fleet syncs with my own nodes ────────────────────────

#[export(name = "ntwk:sync/app.key")]
fn app_key() -> String {
    my_key()
}

#[export(name = "ntwk:sync/app.sign")]
fn app_sign(data: Vec<u8>) -> Result<Vec<u8>, String> {
    let sig = key_sign(KEY.to_string(), data)?;
    unhex(&sig).filter(|b| b.len() == 64).ok_or_else(|| "sign: not 64 bytes".to_string())
}

#[export(name = "ntwk:sync/app.nonce")]
fn app_nonce() -> String {
    format!("{:016x}{:016x}", random_u64(), random_u64())
}

fn mine(key: &str) -> bool {
    STATE.is_set() && key == my_key()
}

#[export(name = "ntwk:sync/app.knows")]
fn app_knows(key: String) -> bool {
    mine(&key)
}

#[export(name = "ntwk:sync/app.offer")]
fn app_offer(key: String) -> Vec<String> {
    if mine(&key) {
        vec![fleet_id()]
    } else {
        Vec::new()
    }
}

/// Only the fleet, which every node of mine offers: whatever else a peer has isn't this app's
#[export(name = "ntwk:sync/app.take-up")]
fn app_take_up(_key: String, _scope: String) -> bool {
    false
}

fn under<'a>(ids: &'a BTreeSet<String>, prefix: &str) -> Vec<&'a String> {
    ids.range(prefix.to_string()..).take_while(|i| i.starts_with(prefix)).collect()
}

#[export(name = "ntwk:sync/app.ids")]
fn app_ids(scope: String, prefix: String) -> Vec<String> {
    if scope.is_empty() || scope != fleet_id() {
        return Vec::new();
    }
    STATE.with_mut(|st| {
        // listed by its whole id: a peer said it has it (see heard)
        if prefix == st.fleet.id {
            st.answers += 1;
        }
        under(&st.fleet.ids, &prefix).into_iter().cloned().collect()
    })
}

/// The sum mod 2^256 of ids, as 64 hex
fn sum(ids: &[&String]) -> String {
    let mut acc = [0u64; 4];
    for id in ids {
        let mut carry = 0u128;
        for limb in (0..4).rev() {
            let part = id.get(limb * 16..limb * 16 + 16).and_then(|p| u64::from_str_radix(p, 16).ok()).unwrap_or(0);
            let t = acc[limb] as u128 + part as u128 + carry;
            acc[limb] = t as u64;
            carry = t >> 64;
        }
    }
    acc.iter().map(|l| format!("{:016x}", l)).collect()
}

#[export(name = "ntwk:sync/app.fingerprints")]
fn app_fingerprints(scope: String, prefixes: Vec<String>) -> Value {
    let of = |ids: &BTreeSet<String>| {
        prefixes
            .iter()
            .map(|p| {
                let these = under(ids, p);
                rec("fingerprint", vec![("sum", s(&sum(&these))), ("count", Value::U64(these.len() as u64))])
            })
            .collect()
    };
    let fleets = !scope.is_empty() && scope == fleet_id();
    list("fingerprint", if fleets { STATE.with(|st| of(&st.fleet.ids)) } else { of(&BTreeSet::new()) })
}

#[export(name = "ntwk:sync/app.in-scopes")]
fn app_in_scopes(scopes: Vec<String>, ids: Vec<String>) -> Vec<String> {
    if !scopes.contains(&fleet_id()) || !STATE.is_set() {
        return Vec::new();
    }
    STATE.with(|st| ids.into_iter().filter(|i| st.fleet.ids.contains(i)).collect())
}

#[export(name = "ntwk:sync/app.scopes-of")]
fn app_scopes_of(t: Vec<u8>) -> Vec<String> {
    match ok(read_event(t)) {
        Ok(e) => vec![bare(&text(field(&e, "sm"))).to_string()],
        Err(_) => Vec::new(),
    }
}

#[export(name = "ntwk:sync/app.get")]
fn app_get(ids: Vec<String>) -> Value {
    let mut files = ok(node_files(ids.iter().map(|id| id_of(id)).collect())).unwrap_or_else(|_| list("event-file", Vec::new()));
    // named as the protocol asked for them
    if let Value::List { items, .. } = &mut files {
        for (n, v) in items.iter_mut().filter_map(|f| if let Value::Record { fields, .. } = f { Some(fields) } else { None }).flatten() {
            if n == "id" {
                *v = s(bare(&text(Some(v))));
            }
        }
    }
    files
}

#[export(name = "ntwk:sync/app.admit")]
fn app_admit(file: Vec<u8>) -> Result<String, String> {
    let id = bare(&node_admit(file)?).to_string();
    STATE.with_mut(|st| {
        st.admitted += 1;
        if !st.fleet.ids.contains(&id) {
            st.unseen.insert(id.clone());
        }
    });
    Ok(id)
}
