//! The agents' rules, as a packr package: see rules.pact for the events and who may write each.
//!
//! It keeps every machine this node holds: runners, and agents with their events as a graph, the
//! ones placed (all their parents here) by depth then id, and the ones waiting on a parent. It
//! learns of events from the node's watch only (the agent core passes each notification to
//! `noted`), so an event this node writes counts when the node has stored it, like any other.

#![no_std]

extern crate alloc;

use alloc::boxed::Box;
use alloc::collections::{BTreeMap, BTreeSet};
use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec;
use alloc::vec::Vec;
use packr_guest::{export, import, pack_types, Value, ValueType};
use theater_guest::StateCell;

packr_guest::setup_guest!();

pack_types!(file = "rules.pact");

#[import(module = "theater:simple/keys", name = "sign")]
fn key_sign(name: String, data: Vec<u8>) -> Result<String, String>;
#[import(module = "theater:simple/random", name = "random-u64")]
fn random_u64() -> u64;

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
#[import(module = "ntwk:client/events", name = "read")]
fn read_event(text: Vec<u8>) -> Value;
#[import(module = "ntwk:client/events", name = "notification")]
fn notification(message: Vec<u8>) -> Value;

/// The key I write with, and my nodes prove themselves with
const KEY: &str = "ntwk-me";
/// A runner's own key: what it writes with
const RUNNER_KEY: &str = "ntwk-runner";
/// The key of the agent that coordinates the others for me: what it writes with
const COORDINATOR_KEY: &str = "ntwk-coordinator";
/// The most parents an event names
const MAX_PARENTS: usize = 16;
/// Where an agent may run, but for its runner's own way
const CONTAINER: &str = "container";
/// What an agent can be doing
const ACTIVITIES: [&str; 3] = ["working", "idle", "waiting"];

// ── state ───────────────────────────────────────────────────────────────────

struct Ev {
    id: String,
    author: String,
    kind: String,
    /// the head's lines, `name value`
    fields: BTreeMap<String, String>,
    /// after the blank line
    rest: String,
    parents: Vec<String>,
    /// once placed
    depth: Option<u32>,
}

#[derive(Default)]
struct Agent {
    name: String,
    author: String,
    runner: String,
    run: String,
    dir: String,
    prompt: String,
    session: String,
    stop: bool,
    why: Option<String>,
    activity: String,
    note: String,
    repos: String,
    base: String,
    /// what it's for, by id: a ticket
    what_for: String,
    workspace: String,
    branch: String,
    /// clean events asked for (and whether the last was forced), and cleaned events since
    clean_asked: u32,
    clean_force: bool,
    clean_done: u32,
    clean_why: String,
    /// container, or "" for its runner's own way
    within: String,
    reads: String,
    socket: String,
    /// crashed events, and resumed events since: one more of the first while it's crashed
    crashes: u32,
    resumes: u32,
    crash: String,
    /// it's crashed, and has been asked to be resumed
    resume: bool,
}

impl Agent {
    fn clean(&self) -> String {
        if self.clean_asked > self.clean_done {
            if self.clean_force { "asked force".to_string() } else { "asked".to_string() }
        } else {
            self.clean_why.clone()
        }
    }

    fn status(&self) -> &str {
        if self.why.is_some() {
            "ended"
        } else if self.stop {
            "stopping"
        } else if self.crashes > self.resumes {
            "crashed"
        } else if !self.session.is_empty() {
            "running"
        } else {
            "starting"
        }
    }
}

/// A state machine: a runner's or an agent's
struct Machine {
    id: String,
    /// its genesis is here
    here: bool,
    /// runner or agent, once its genesis is here
    kind: String,
    /// a runner's
    name: String,
    runner_key: String,
    /// an agent's
    agent: Agent,
    /// every event of it this node holds, placed or not: what syncs
    ids: BTreeSet<String>,
    events: BTreeMap<String, Ev>,
    /// a parent not placed yet, and the events waiting on it
    waiting: BTreeMap<String, Vec<String>>,
    /// the placed events nothing placed follows
    heads: BTreeSet<String>,
}

impl Machine {
    fn new(id: &str) -> Self {
        Machine {
            id: id.to_string(),
            here: false,
            kind: String::new(),
            name: String::new(),
            runner_key: String::new(),
            agent: Agent::default(),
            ids: BTreeSet::new(),
            events: BTreeMap::new(),
            waiting: BTreeMap::new(),
            heads: BTreeSet::new(),
        }
    }

    fn placed(&self, id: &str) -> Option<u32> {
        self.events.get(id).and_then(|e| e.depth)
    }

    /// Take an event in, and place it and whatever waited on it, if its parents are here.
    /// Answers whether anything was placed
    fn take(&mut self, ev: Ev) -> bool {
        if self.events.contains_key(&ev.id) {
            return false;
        }
        let id = ev.id.clone();
        self.ids.insert(id.clone());
        self.events.insert(id.clone(), ev);
        // placed in the agreed order (depth, then id), so every node applies them alike
        let mut ready: BTreeSet<(u32, String)> = BTreeSet::new();
        let mut todo = vec![id];
        while let Some(id) = todo.pop() {
            if self.placed(&id).is_some() {
                continue;
            }
            let parents = self.events[&id].parents.clone();
            let missing: Vec<&String> = parents.iter().filter(|p| self.placed(p).is_none()).collect();
            if !missing.is_empty() {
                for p in missing {
                    let w = self.waiting.entry(p.clone()).or_default();
                    if !w.contains(&id) {
                        w.push(id.clone());
                    }
                }
                continue;
            }
            let depth = parents.iter().filter_map(|p| self.placed(p)).max().map_or(0, |d| d + 1);
            self.events.get_mut(&id).unwrap().depth = Some(depth);
            for p in &parents {
                self.heads.remove(p);
            }
            self.heads.insert(id.clone());
            ready.insert((depth, id.clone()));
            if let Some(next) = self.waiting.remove(&id) {
                todo.extend(next);
            }
        }
        for (_, id) in &ready {
            self.apply(id);
        }
        !ready.is_empty()
    }

    /// A placed event: what it does, if its author may
    fn apply(&mut self, id: &str) {
        let e = &self.events[id];
        let genesis = e.parents.is_empty() && e.id == self.id;
        let f = |k: &str| e.fields.get(k).cloned().unwrap_or_default();
        match e.kind.as_str() {
            "runner" if genesis => {
                self.here = true;
                self.kind = "runner".to_string();
                self.name = f("name");
                self.runner_key = e.author.clone();
            }
            "agent" if genesis => {
                self.here = true;
                self.kind = "agent".to_string();
                self.agent = Agent { name: f("name"), author: e.author.clone(), runner: f("runner"), run: f("run"), dir: f("dir"), prompt: e.rest.clone(), repos: f("repos"), base: f("base"), what_for: Some(f("for")).filter(|x| is_id(x)).unwrap_or_default(), within: Some(f("in")).filter(|x| x == CONTAINER).unwrap_or_default(), reads: f("reads"), ..Agent::default() };
            }
            "running" if self.kind == "agent" && e.author == self.agent.runner && self.agent.why.is_none() => {
                self.agent.session = f("session");
                self.agent.workspace = f("workspace");
                self.agent.branch = f("branch");
                self.agent.socket = f("socket");
            }
            "activity" if self.kind == "agent" && e.author == self.agent.runner && self.agent.why.is_none() && ACTIVITIES.contains(&f("is").as_str()) => {
                self.agent.activity = f("is");
                self.agent.note = f("note");
            }
            "clean" if self.kind == "agent" && e.author == self.agent.author => {
                self.agent.clean_asked += 1;
                self.agent.clean_force = f("force") == "yes";
            }
            "cleaned" if self.kind == "agent" && e.author == self.agent.runner && self.agent.clean_done < self.agent.clean_asked => {
                self.agent.clean_done += 1;
                self.agent.clean_why = f("why");
            }
            "stop" if self.kind == "agent" && e.author == self.agent.author => self.agent.stop = true,
            "crashed" if self.kind == "agent" && e.author == self.agent.runner && self.agent.why.is_none() && self.agent.crashes == self.agent.resumes => {
                self.agent.crashes += 1;
                self.agent.crash = f("why");
                self.agent.resume = false;
            }
            "resume" if self.kind == "agent" && e.author == self.agent.author && self.agent.crashes > self.agent.resumes => self.agent.resume = true,
            "resumed" if self.kind == "agent" && e.author == self.agent.runner && self.agent.crashes > self.agent.resumes => {
                self.agent.resumes += 1;
                self.agent.resume = false;
            }
            "ended" if self.kind == "agent" && e.author == self.agent.runner && self.agent.why.is_none() => {
                self.agent.why = Some(f("why"));
            }
            _ => {}
        }
    }
}

struct State {
    /// my key: my nodes know each other by it, whoever signs
    me: String,
    /// the coordinator's key, if what I'd write here is signed with that
    coordinator: Option<String>,
    /// my runner key, once announced as a runner
    runner: String,
    machines: BTreeMap<String, Machine>,
    /// the events of machines whose genesis hasn't come yet, by machine: a node that syncs from
    /// nothing may store a machine's events before its genesis, and lists them in that order
    early: BTreeMap<String, Vec<String>>,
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

fn is_id(x: &str) -> bool {
    x.len() == 64 && x.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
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

/// An event as ntwk-client read it, as an agent sees it: its kind, its head's lines, and the rest
fn agent_event(e: &Value) -> Ev {
    let body = as_bytes(field(e, "body"));
    let body = String::from_utf8_lossy(&body);
    let (head, rest) = body.split_once("\n\n").unwrap_or((&body, ""));
    let mut fields = BTreeMap::new();
    for line in head.lines() {
        if let Some((k, v)) = line.split_once(' ') {
            fields.entry(k.to_string()).or_insert_with(|| v.to_string());
        }
    }
    let kind = fields.get("kind").cloned().unwrap_or_default();
    Ev { id: text(field(e, "id")), author: text(field(e, "author")), kind, fields, rest: rest.to_string(), parents: texts(field(e, "parents")), depth: None }
}

fn agent_value(m: &Machine) -> Value {
    let a = &m.agent;
    rec(
        "agent",
        vec![
            ("id", s(&m.id)),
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
            ("repos", s(&a.repos)),
            ("base", s(&a.base)),
            ("workspace", s(&a.workspace)),
            ("branch", s(&a.branch)),
            ("for", s(&a.what_for)),
            ("clean", s(&a.clean())),
            ("cleans", Value::U32(a.clean_asked)),
            ("cleaned", Value::U32(a.clean_done)),
            ("within", s(&a.within)),
            ("reads", s(&a.reads)),
            ("socket", s(&a.socket)),
            ("crashes", Value::U32(a.crashes)),
            ("crash", s(&a.crash)),
            ("resume", Value::Bool(a.resume)),
        ],
    )
}

fn publish(key: &str, sm: Option<&str>, parents: Vec<String>, body: String) -> Result<String, String> {
    let sm = Value::Option { inner_type: ValueType::String, value: sm.map(|x| Box::new(s(x))) };
    node_publish(key.to_string(), sm, parents, body.into_bytes())
}

/// An agent's heads, to be a new event's parents, if `who` may write `what` in it
fn heads(agent: &str, what: &str) -> Result<Vec<String>, String> {
    set_up()?;
    STATE.with(|st| {
        let m = st.machines.get(agent).filter(|m| m.kind == "agent").ok_or("no such agent")?;
        let a = &m.agent;
        let by_author = matches!(what, "stop" | "clean" | "resume");
        match what {
            "clean" if a.why.is_none() => return Err("it hasn't ended: stop it first".to_string()),
            "clean" if a.repos.is_empty() && a.within.is_empty() => return Err("it has no workspace".to_string()),
            "clean" | "cleaned" => {}
            _ if a.why.is_some() => return Err("it has ended".to_string()),
            "resume" | "resumed" if a.crashes == a.resumes => return Err("it hasn't crashed".to_string()),
            "crashed" if a.crashes > a.resumes => return Err("it has crashed already".to_string()),
            _ => {}
        }
        let writer = st.coordinator.as_ref().unwrap_or(&st.me);
        let allowed = if by_author { a.author == *writer } else { !st.runner.is_empty() && a.runner == st.runner };
        if !allowed {
            return Err(match (by_author, &st.coordinator) {
                (true, None) => "you didn't start it (if the coordinator did, it's for `--as coordinator`)",
                (true, Some(_)) => "the coordinator didn't start it",
                (false, _) => "it isn't this runner's",
            }
            .to_string());
        }
        Ok(m.heads.iter().take(MAX_PARENTS).cloned().collect())
    })
}

// ── ntwk:agents/rules ───────────────────────────────────────────────────────

#[export(name = "ntwk:agents/rules.setup")]
fn setup(node: String, watcher: String) -> Value {
    string((|| {
        node_use(node)?;
        let me = node_key(KEY.to_string())?;
        STATE.set(State { me: me.clone(), coordinator: None, runner: String::new(), machines: BTreeMap::new(), early: BTreeMap::new() });
        // every event from the first: the machines, and the ones still to come
        let every = Value::Option { inner_type: ValueType::List(Box::new(ValueType::String)), value: None };
        let since = Value::Option { inner_type: ValueType::U64, value: Some(Box::new(Value::U64(0))) };
        node_watch(watcher, every, since)?;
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

/// Sign what I'd write with the coordinator's key from now on, made if there's none yet
#[export(name = "ntwk:agents/rules.as-coordinator")]
fn as_coordinator() -> Value {
    string((|| {
        set_up()?;
        let key = node_key(COORDINATOR_KEY.to_string())?;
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
    let items = if STATE.is_set() { STATE.with(|st| st.machines.values().filter(|m| m.kind == "agent").map(agent_value).collect()) } else { Vec::new() };
    list("agent", items)
}

#[export(name = "ntwk:agents/rules.runners")]
fn runners() -> Value {
    let items = if STATE.is_set() {
        STATE.with(|st| st.machines.values().filter(|m| m.kind == "runner").map(|m| rec("runner", vec![("key", s(&m.runner_key)), ("name", s(&m.name))])).collect())
    } else {
        Vec::new()
    };
    list("runner", items)
}

/// Whether a path means the same whatever machine it's written on: a full one, or one from the
/// runner's home
fn is_full(path: &str) -> bool {
    path.starts_with('/') || path == "~" || path.starts_with("~/")
}

#[export(name = "ntwk:agents/rules.start")]
fn start(name: String, runner: String, run: String, dir: String, prompt: String, repos: Vec<String>, base: String, what_for: String, within: String, reads: Vec<String>) -> Value {
    string((|| {
        set_up()?;
        let name = one_line("a name", &name)?;
        if name.len() > 64 || name.contains(' ') {
            return Err("a name is one word, at most 64 bytes".to_string());
        }
        if !is_id(&runner) {
            return Err("a runner is a key: 64 hex".to_string());
        }
        if run != "claude-code" && run != "command" {
            return Err("an agent runs as claude-code or command".to_string());
        }
        let what_for = match what_for.as_str() {
            "" => String::new(),
            x if is_id(x) => format!("for {}\n", x),
            _ => return Err("what an agent is for is an id: 64 hex".to_string()),
        };
        let mut isolation = match within.as_str() {
            "" if reads.is_empty() => String::new(),
            "" => return Err("folders to read are for an agent in a container: elsewhere it can read what you can".to_string()),
            CONTAINER => format!("in {}\n", CONTAINER),
            _ => return Err("an agent runs in a container, or as its runner runs them".to_string()),
        };
        if !reads.is_empty() {
            for r in &reads {
                // a colon or comma would end the path in a container's mounts
                if !is_full(r) || r.contains(|c: char| c.is_whitespace() || c == ':' || c == ',') {
                    return Err(format!("a folder to read is a full path, or one from the runner's home (~/), without spaces, colons or commas: {}", r));
                }
            }
            isolation.push_str(&format!("reads {}\n", one_line("the folders to read", &reads.join(" "))?));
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
        publish(signer(), None, Vec::new(), format!("kind agent\nname {}\nrunner {}\nrun {}\ndir {}\n{}{}{}nonce {:016x}\n\n{}", name, runner, run, dir, workspace, what_for, isolation, random_u64(), prompt))
    })())
}

#[export(name = "ntwk:agents/rules.stop")]
fn stop(agent: String) -> Value {
    string((|| {
        let parents = heads(&agent, "stop")?;
        publish(signer(), Some(&agent), parents, "kind stop\n".to_string())
    })())
}

#[export(name = "ntwk:agents/rules.clean")]
fn clean(agent: String, force: bool) -> Value {
    string((|| {
        let parents = heads(&agent, "clean")?;
        publish(signer(), Some(&agent), parents, format!("kind clean\nforce {}\n", if force { "yes" } else { "no" }))
    })())
}

#[export(name = "ntwk:agents/rules.cleaned")]
fn cleaned(agent: String, why: String) -> Value {
    string((|| {
        let why = one_line("what became of it", &why)?;
        let parents = heads(&agent, "cleaned")?;
        publish(RUNNER_KEY, Some(&agent), parents, format!("kind cleaned\nwhy {}\n", why))
    })())
}

#[export(name = "ntwk:agents/rules.announce")]
fn announce(name: String) -> Value {
    string((|| {
        set_up()?;
        let name = one_line("a runner's name", &name)?;
        let key = node_key(RUNNER_KEY.to_string())?;
        STATE.with_mut(|st| st.runner = key.clone());
        // the same each time (no nonce), so it's one machine: a second publish is the same event
        let known = STATE.with(|st| st.machines.values().any(|m| m.kind == "runner" && m.runner_key == key && m.name == name));
        if !known {
            if let Err(e) = publish(RUNNER_KEY, None, Vec::new(), format!("kind runner\nname {}\n", name)) {
                if !e.contains("exist") {
                    return Err(e);
                }
            }
        }
        Ok(key)
    })())
}

#[export(name = "ntwk:agents/rules.running")]
fn running(agent: String, session: String, workspace: String, branch: String, socket: String) -> Value {
    string((|| {
        let session = one_line("a session", &session)?;
        let mut body = format!("kind running\nsession {}\n", session);
        if !workspace.is_empty() {
            body.push_str(&format!("workspace {}\nbranch {}\n", one_line("a workspace", &workspace)?, one_line("a branch", &branch)?));
        }
        if !socket.is_empty() {
            body.push_str(&format!("socket {}\n", one_line("a socket", &socket)?));
        }
        let parents = heads(&agent, "running")?;
        publish(RUNNER_KEY, Some(&agent), parents, body)
    })())
}

#[export(name = "ntwk:agents/rules.activity")]
fn activity(agent: String, activity: String, note: String) -> Value {
    string((|| {
        if !ACTIVITIES.contains(&activity.as_str()) {
            return Err("an agent is working, idle or waiting".to_string());
        }
        let note = if note.trim().is_empty() { String::new() } else { format!("note {}\n", one_line("a note", &note)?) };
        let parents = heads(&agent, "activity")?;
        publish(RUNNER_KEY, Some(&agent), parents, format!("kind activity\nis {}\n{}", activity, note))
    })())
}

#[export(name = "ntwk:agents/rules.ended")]
fn ended(agent: String, why: String) -> Value {
    string((|| {
        let why = one_line("why it ended", &why)?;
        let parents = heads(&agent, "ended")?;
        publish(RUNNER_KEY, Some(&agent), parents, format!("kind ended\nwhy {}\n", why))
    })())
}

#[export(name = "ntwk:agents/rules.crashed")]
fn crashed(agent: String, why: String) -> Value {
    string((|| {
        let why = one_line("why it crashed", &why)?;
        let parents = heads(&agent, "crashed")?;
        publish(RUNNER_KEY, Some(&agent), parents, format!("kind crashed\nwhy {}\n", why))
    })())
}

#[export(name = "ntwk:agents/rules.resume")]
fn resume(agent: String) -> Value {
    string((|| {
        let parents = heads(&agent, "resume")?;
        publish(signer(), Some(&agent), parents, "kind resume\n".to_string())
    })())
}

#[export(name = "ntwk:agents/rules.resumed")]
fn resumed(agent: String) -> Value {
    string((|| {
        let parents = heads(&agent, "resumed")?;
        publish(RUNNER_KEY, Some(&agent), parents, "kind resumed\n".to_string())
    })())
}

#[export(name = "ntwk:agents/rules.noted")]
fn noted(msg: Vec<u8>) -> Value {
    let empty = || rec("noted", vec![("events", list("stored-event", Vec::new())), ("policy", Value::Bool(false))]);
    if !STATE.is_set() {
        return empty();
    }
    let Value::Option { value: Some(n), .. } = notification(msg) else { return empty() };
    // the events of machines held, the geneses (which may start one), and the events of those:
    // in the same notification, or come before it (kept aside until it does)
    let stored = items(field(&n, "stored").unwrap_or(&Value::Bool(false)));
    let geneses: BTreeSet<String> = stored
        .iter()
        .filter_map(|e| {
            let (id, sm) = (text(field(e, "id")), text(field(e, "sm")));
            (id == sm).then_some(id)
        })
        .collect();
    let wanted: Vec<String> = STATE.with_mut(|st| {
        let mut wanted = Vec::new();
        for e in stored {
            let (id, sm) = (text(field(e, "id")), text(field(e, "sm")));
            if geneses.contains(&sm) || st.machines.contains_key(&sm) {
                wanted.push(id);
            } else if !sm.is_empty() {
                let early = st.early.entry(sm).or_default();
                if !early.contains(&id) {
                    early.push(id);
                }
            }
        }
        for g in &geneses {
            wanted.extend(st.early.remove(g).unwrap_or_default());
        }
        wanted
    });
    if wanted.is_empty() {
        return empty();
    }
    let got = match ok(node_events(wanted)) {
        Ok(v) => v,
        Err(_) => return empty(),
    };
    let (mut events, mut policy) = (Vec::new(), false);
    // geneses first, so a machine is there for its events whatever order they came in
    let mut got: Vec<&Value> = items(&got).iter().collect();
    got.sort_by_key(|e| !matches!(field(e, "genesis"), Some(Value::Bool(true))));
    STATE.with_mut(|st| {
        for e in got {
            let sm = text(field(e, "sm"));
            let genesis = matches!(field(e, "genesis"), Some(Value::Bool(true)));
            let ev = agent_event(e);
            if genesis && ev.kind != "agent" && ev.kind != "runner" {
                continue;
            }
            if genesis && !st.machines.contains_key(&sm) {
                st.machines.insert(sm.clone(), Machine::new(&sm));
                policy = true;
            }
            let Some(m) = st.machines.get_mut(&sm) else { continue };
            events.push(rec("stored-event", vec![("id", s(&ev.id)), ("scopes", strings(&[sm.clone()]))]));
            let was_here = m.here;
            m.take(ev);
            policy |= m.here && !was_here;
        }
    });
    rec("noted", vec![("events", list("stored-event", events)), ("policy", Value::Bool(policy))])
}

// ── ntwk:sync/app: every machine syncs with my own nodes ────────────────────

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

#[export(name = "ntwk:sync/app.knows")]
fn app_knows(key: String) -> bool {
    STATE.is_set() && STATE.with(|st| key == st.me)
}

#[export(name = "ntwk:sync/app.offer")]
fn app_offer(key: String) -> Vec<String> {
    if !STATE.is_set() {
        return Vec::new();
    }
    STATE.with(|st| if key == st.me { st.machines.keys().cloned().collect() } else { Vec::new() })
}

#[export(name = "ntwk:sync/app.take-up")]
fn app_take_up(key: String, scope: String) -> bool {
    // another node of mine has a machine: so do I
    STATE.is_set()
        && is_id(&scope)
        && STATE.with_mut(|st| {
            if key != st.me {
                return false;
            }
            st.machines.entry(scope.clone()).or_insert_with(|| Machine::new(&scope));
            true
        })
}

fn under<'a>(ids: &'a BTreeSet<String>, prefix: &str) -> Vec<&'a String> {
    ids.range(prefix.to_string()..).take_while(|i| i.starts_with(prefix)).collect()
}

#[export(name = "ntwk:sync/app.ids")]
fn app_ids(scope: String, prefix: String) -> Vec<String> {
    if !STATE.is_set() {
        return Vec::new();
    }
    STATE.with(|st| st.machines.get(&scope).map(|m| under(&m.ids, &prefix).into_iter().cloned().collect()).unwrap_or_default())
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
    let empty = BTreeSet::new();
    let items = if !STATE.is_set() {
        Vec::new()
    } else {
        STATE.with(|st| {
            let ids = st.machines.get(&scope).map(|m| &m.ids).unwrap_or(&empty);
            prefixes
                .iter()
                .map(|p| {
                    let these = under(ids, p);
                    rec("fingerprint", vec![("sum", s(&sum(&these))), ("count", Value::U64(these.len() as u64))])
                })
                .collect()
        })
    };
    list("fingerprint", items)
}

#[export(name = "ntwk:sync/app.in-scopes")]
fn app_in_scopes(scopes: Vec<String>, ids: Vec<String>) -> Vec<String> {
    if !STATE.is_set() {
        return Vec::new();
    }
    STATE.with(|st| ids.into_iter().filter(|i| scopes.iter().any(|sc| st.machines.get(sc).map_or(false, |m| m.ids.contains(i)))).collect())
}

#[export(name = "ntwk:sync/app.scopes-of")]
fn app_scopes_of(t: Vec<u8>) -> Vec<String> {
    match ok(read_event(t)) {
        Ok(e) => vec![text(field(&e, "sm"))],
        Err(_) => Vec::new(),
    }
}

#[export(name = "ntwk:sync/app.get")]
fn app_get(ids: Vec<String>) -> Value {
    ok(node_files(ids)).unwrap_or_else(|_| list("event-file", Vec::new()))
}

#[export(name = "ntwk:sync/app.admit")]
fn app_admit(file: Vec<u8>) -> Result<String, String> {
    node_admit(file)
}
