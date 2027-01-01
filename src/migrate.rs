//! `migrate`: moves the agents of a store from before the fleet was a ntwk (`ntwk 1`, a state machine per
//! agent and per runner) to this format (rules/rules.pact), each event signed again by the key that
//! signed it.
//!
//! **What a new event is follows from the old one and its past**, and from who the runners are: not from
//! what else is in the store, or where it's done. So every machine works out the same ids for the same
//! events, also of ones it can't sign. It writes the ones whose keys it has, and the rest come from the
//! machines that have theirs, which wrote them with these ids too.
//!
//! - Only what counted, by the rules there were then, is moved.
//! - An event follows what it did, and an agent's start follows its runner's being added (and the
//!   coordinator's, if that started it), as whoever started it had seen those. Agents don't follow each
//!   other: what order they were in was never written down.
//! - A runner said itself what it's called. Now the owner says it, with the event its app would write.
//! - An agent keeps its old id on a line of its own, `was`: its session, branch, workspace and
//!   conversation are named by it, and so do links on tickets.
//!
//! Nothing is written before the rules themselves have read all of it, signed here or not, in a folder of
//! its own, and made the same runners and agents of it as there were.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::time::Duration;

use ed25519_dalek::{Signature, Signer, SigningKey, VerifyingKey};
use ntwk_event::{encode, hex_of_id, hex_of_key, id_from_hex, id_of, key_bytes, key_from_hex, to_sign};

use crate::{Agent, App, Options, Runner, UNLISTED};

/// What the rules make of an agent's events, which were the same before
#[allow(dead_code)]
#[path = "../rules/src/agent.rs"]
mod rules;

/// The owner's key, by name, and the others an event may be signed again with
const OWNER: &str = "ntwk-me";
const KEYS: [&str; 3] = [OWNER, "ntwk-runner", "ntwk-coordinator"];
const ACTIVITIES: [&str; 3] = ["working", "idle", "waiting"];
/// How long what the rules make of it may stay the same, and wrong, before that's their answer
const SETTLED: Duration = Duration::from_secs(5);

// ── the old stores ──────────────────────────────────────────────────────────

/// An event of the old format. Ids and keys are bare hex
struct Old {
    id: String,
    /// its runner's or agent's
    sm: String,
    author: String,
    parents: Vec<String>,
    kind: String,
    head: String,
    rest: String,
}

impl Old {
    fn get(&self, name: &str) -> &str {
        self.head.lines().find_map(|l| l.strip_prefix(name)?.strip_prefix(' ')).unwrap_or("")
    }

    fn genesis(&self) -> bool {
        self.sm == self.id
    }
}

fn is_hex(x: &str) -> bool {
    hex_of_id(&id_from_hex(x)).is_some()
}

fn read_old(id: &str, file: &[u8]) -> Result<Old, String> {
    let bad = |why: &str| format!("the event {id}: {why}");
    let (sig, text) = file.split_at_checked(64).ok_or(bad("cut off"))?;
    if id_of(text) != id_from_hex(id) {
        return Err(bad("isn't what its id says"));
    }
    let text = std::str::from_utf8(text).map_err(|_| bad("not UTF-8"))?;
    let mut rest = text.strip_prefix("ntwk 1\n").ok_or(bad("not of the old format"))?;
    let (mut author, mut sm, mut parents) = ("", id, Vec::new());
    let body = loop {
        let (line, after) = rest.split_once('\n').ok_or(bad("cut off"))?;
        rest = after;
        match line.split_once(' ') {
            Some(("author", a)) => author = a,
            Some(("sm", s)) => sm = s,
            Some(("parent", p)) => parents.push(p.to_string()),
            Some(("body", n)) if n.parse() == Ok(rest.len()) => break rest,
            _ => return Err(bad("malformed")),
        }
    };
    let key = key_bytes(&key_from_hex(author)).and_then(|k| VerifyingKey::from_bytes(&k).ok());
    if !key.zip(Signature::from_slice(sig).ok()).is_some_and(|(k, sig)| k.verify_strict(id.as_bytes(), &sig).is_ok()) {
        return Err(bad("isn't signed by its author"));
    }
    // everything follows the genesis, also what doesn't say so
    if parents.is_empty() && sm != id {
        parents.push(sm.to_string());
    }
    let (head, rest) = body.split_once("\n\n").unwrap_or((body, ""));
    let mut old = Old { id: id.into(), sm: sm.into(), author: author.into(), parents, kind: String::new(), head: head.into(), rest: rest.into() };
    old.kind = old.get("kind").to_string();
    Ok(old)
}

/// The node stores in a folder: it, a home's, or those of all the homes of a machine
fn stores(at: &Path) -> Result<Vec<PathBuf>, String> {
    let mut all: Vec<PathBuf> = ["", "node", "runner/node", "cli/node"].iter().map(|d| at.join(d)).collect();
    all.extend(std::fs::read_dir(at.join("spare")).into_iter().flatten().flatten().map(|d| d.path().join("node")));
    all.retain(|d| d.join("log").exists());
    if all.is_empty() {
        return Err(format!("{}: no store there", at.display()));
    }
    Ok(all)
}

fn read(from: &[PathBuf]) -> Result<BTreeMap<String, Old>, String> {
    let mut old = BTreeMap::new();
    for dir in from.iter().map(|f| stores(f)).collect::<Result<Vec<_>, _>>()?.concat() {
        // the log first: a node that's up writes an event's file before its line
        let log = std::fs::read_to_string(dir.join("log")).map_err(|e| format!("{}: {e}", dir.join("log").display()))?;
        for id in log.lines().filter_map(|l| l.split(' ').next()) {
            if is_hex(id) && !old.contains_key(id) {
                let path = dir.join("events").join(id);
                let file = std::fs::read(&path).map_err(|e| format!("{}: {e}", path.display()))?;
                old.insert(id.to_string(), read_old(id, &file)?);
            }
        }
    }
    Ok(old)
}

// ── the old rules ───────────────────────────────────────────────────────────

/// What the old rules made of the events
struct Judged<'a> {
    all: &'a BTreeMap<String, Old>,
    /// of each event whose whole past is here: its depth in its machine
    depth: BTreeMap<&'a str, u32>,
    counts: BTreeSet<&'a str>,
}

impl<'a> Judged<'a> {
    fn new(all: &'a BTreeMap<String, Old>) -> Self {
        let mut j = Judged { all, depth: BTreeMap::new(), counts: BTreeSet::new() };
        let mut left: Vec<&Old> = all.values().collect();
        loop {
            let before = left.len();
            left.retain(|e| {
                let depth = if e.genesis() { Some(0) } else { e.parents.iter().map(|p| j.depth.get(p.as_str())).collect::<Option<Vec<_>>>().and_then(|d| Some(**d.iter().max()? + 1)) };
                depth.map(|d| j.depth.insert(&e.id, d)).is_none()
            });
            if left.len() == before {
                break;
            }
        }
        j.counts = j.depth.keys().copied().filter(|id| j.judge(&all[*id])).collect();
        j
    }

    fn judge(&self, e: &Old) -> bool {
        let Some(start) = self.all.get(&e.sm) else { return false };
        match e.kind.as_str() {
            "runner" | "agent" => e.genesis(),
            _ if start.kind != "agent" => false,
            "stop" | "resume" | "clean" => e.author == start.author,
            "activity" => e.author == start.get("runner") && ACTIVITIES.contains(&e.get("is")),
            "running" | "crashed" | "resumed" | "ended" | "cleaned" => e.author == start.get("runner"),
            _ => false,
        }
    }

    /// The nearest events before this one that count
    fn follows(&self, e: &'a Old) -> BTreeSet<&'a str> {
        let mut follows = BTreeSet::new();
        for p in e.parents.iter().filter_map(|p| self.all.get(p)) {
            if self.counts.contains(p.id.as_str()) {
                follows.insert(p.id.as_str());
            } else {
                follows.extend(self.follows(p));
            }
        }
        follows
    }

    fn these(&self, kind: &'a str) -> impl Iterator<Item = &'a Old> + '_ {
        self.counts.iter().map(|id| &self.all[*id]).filter(move |e| e.kind == kind)
    }

    /// The names of a runner. One that was renamed has more
    fn names(&self, key: &str) -> BTreeSet<&'a str> {
        self.these("runner").filter(|r| r.author == key).map(|r| r.get("name")).collect()
    }

    /// What its events made of an agent, in the order of these places
    fn agent<K: Ord>(&self, start: &'a Old, place: impl Fn(&Old) -> K) -> rules::Agent {
        let mut order: Vec<&Old> = self.counts.iter().map(|id| &self.all[*id]).filter(|e| e.sm == start.id && !e.genesis()).collect();
        order.sort_by_key(|e| place(e));
        let mut a = rules::Agent::start(&start.author, |line| start.get(line), &start.rest);
        order.iter().for_each(|e| a.apply(&e.kind, |line| e.get(line), &e.rest));
        a
    }
}

// ── the new events ──────────────────────────────────────────────────────────

struct New {
    id: String,
    author: String,
    ntwk: Option<String>,
    parents: Vec<String>,
    depth: u32,
    text: Vec<u8>,
}

struct Moving<'a> {
    old: &'a Judged<'a>,
    owner: String,
    fleet: String,
    /// in a store's order: what an event follows before it
    new: Vec<New>,
    /// the new ids, by old id
    ids: BTreeMap<&'a str, String>,
}

impl<'a> Moving<'a> {
    fn new(old: &'a Judged<'a>, owner: &str) -> Result<Self, String> {
        let mut m = Moving { old, owner: owner.to_string(), fleet: String::new(), new: Vec::new(), ids: BTreeMap::new() };
        m.fleet = m.push(&m.owner.clone(), Vec::new(), "kind fleet\n".to_string())?;
        for r in old.these("runner").filter(|r| !r.get("name").is_empty()) {
            m.add_runner(&r.author, r.get("name"))?;
        }
        for id in &old.counts {
            m.write(id)?;
        }
        Ok(m)
    }

    fn push(&mut self, author: &str, mut parents: Vec<String>, body: String) -> Result<String, String> {
        parents.sort();
        let ntwk = Some(self.fleet.clone()).filter(|f| !f.is_empty());
        let author = key_from_hex(author);
        let text = encode(ntwk.as_deref(), &author, &parents, body.as_bytes()).map_err(|why| format!("an event of the new format: {why}"))?;
        let id = id_of(&text);
        if !self.new.iter().any(|n| n.id == id) {
            let depth = self.new.iter().filter(|n| parents.contains(&n.id)).map(|n| n.depth + 1).max().unwrap_or(0);
            self.new.push(New { id: id.clone(), author, ntwk, parents, depth, text });
        }
        Ok(id)
    }

    fn add_runner(&mut self, key: &str, name: &str) -> Result<String, String> {
        self.push(&self.owner.clone(), vec![self.fleet.clone()], format!("kind add\nrunner {}\nname {name}\n", key_from_hex(key)))
    }

    /// The new id of an event that counts, once it's been written
    fn write(&mut self, id: &'a str) -> Result<Option<String>, String> {
        if let Some(new) = self.ids.get(id) {
            return Ok(Some(new.clone()));
        }
        let e = &self.old.all[id];
        let (mut parents, mut body) = (Vec::new(), format!("kind {}\n", e.kind));
        match e.kind.as_str() {
            "runner" => return Ok(None),
            "agent" => {
                // by the first of its names, which it's the same runner under
                let name = *self.old.names(e.get("runner")).first().ok_or(format!("the agent {id}: its runner, {}, isn't in these stores: give migrate one that has it", e.get("runner")))?;
                parents.push(self.add_runner(e.get("runner"), name)?);
                if e.author != self.owner {
                    // the only other key that starts agents
                    parents.push(self.push(&self.owner.clone(), vec![self.fleet.clone()], format!("kind add\ncoordinator {}\n", key_from_hex(&e.author)))?);
                }
                for line in e.head.lines().skip(1) {
                    match line.split_once(' ') {
                        Some(("runner", key)) => body += &format!("runner {}\n", key_from_hex(key)),
                        Some(("for", id)) => body += &format!("for {}\n", id_from_hex(id)),
                        _ => body += &format!("{line}\n"),
                    }
                }
                body += &format!("was {}\n\n{}", id_from_hex(id), e.rest);
            }
            _ => {
                for f in self.old.follows(e) {
                    parents.extend(self.write(f)?);
                }
                body += &format!("agent {}\n", self.write(self.old.counts.get(e.sm.as_str()).ok_or("an event of no agent")?)?.unwrap_or_default());
                body.extend(e.head.lines().skip(1).map(|l| format!("{l}\n")));
            }
        }
        let new = self.push(&e.author, parents, body)?;
        self.ids.insert(id, new.clone());
        Ok(Some(new))
    }
}

/// The keys here, by their public halves
fn keys(dir: &Path) -> Result<BTreeMap<String, (&'static str, SigningKey)>, String> {
    let mut keys = BTreeMap::new();
    for name in KEYS {
        let path = dir.join(format!("{name}.key"));
        let hex = match std::fs::read_to_string(&path) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
            r => r.map_err(|e| format!("{}: {e}", path.display()))?,
        };
        // a key file is its seed's hex, which reads as a key's does
        let seed = key_bytes(&key_from_hex(hex.trim())).ok_or(format!("{}: not a key", path.display()))?;
        let key = SigningKey::from_bytes(&seed);
        keys.insert(key.verifying_key().as_bytes().iter().map(|b| format!("{b:02x}")).collect(), (name, key));
    }
    Ok(keys)
}

// ── what there is, to compare ───────────────────────────────────────────────

/// The runners, by key and name, and the agents, by id
#[derive(Debug, PartialEq)]
struct Is {
    runners: BTreeSet<(String, String)>,
    agents: BTreeMap<String, Agent>,
}

/// What there was, by the old rules; and the agents of which that was only by the ids of events that had
/// followed neither each other: their order is by the new ids now, so what they last said may be another of
/// the things they had. Anything else that would change is an error
fn was(m: &Moving) -> Result<(Is, Vec<String>), String> {
    let places: BTreeMap<&str, (u32, &str)> = m.new.iter().map(|n| (n.id.as_str(), (n.depth, n.id.as_str()))).collect();
    let (mut agents, mut ties) = (BTreeMap::new(), Vec::new());
    let words = |x: &str| x.split_whitespace().map(String::from).collect();
    for e in m.old.these("agent") {
        let before = m.old.agent(e, |e| (m.old.depth[e.id.as_str()], e.id.clone()));
        let a = m.old.agent(e, |e| places[m.ids[e.id.as_str()].as_str()]);
        if a != before {
            let said = |a: &rules::Agent| format!("{} {}", a.activity, a.note.chars().take(40).collect::<String>()).trim().to_string();
            if a != (rules::Agent { activity: a.activity.clone(), note: a.note.clone(), ..before.clone() }) {
                return Err(format!("the agent {} ({}): events of it that followed neither each other would come out otherwise, so nothing was written", a.name, &e.id[..12]));
            }
            ties.push(format!("the agent {} ({}) said two things at once last: `{}`, and now the other is last, `{}`", a.name, &e.id[..12], said(&before), said(&a)));
        }
        let id = hex_of_id(&m.ids[e.id.as_str()]).unwrap_or_default().to_string();
        let agent = Agent {
            id: id.clone(),
            was: e.id.clone(),
            status: a.status().to_string(),
            clean: a.clean().to_string(),
            repos: words(&a.repos),
            reads: words(&a.reads),
            container: a.within == rules::CONTAINER,
            model: a.model,
            kind: a.of_kind,
            brief: a.brief_id,
            why: a.why.unwrap_or_default(),
            name: a.name,
            author: a.author,
            runner: a.runner,
            run: a.run,
            dir: a.dir,
            prompt: a.prompt,
            session: a.session,
            activity: a.activity,
            note: a.note,
            since: None,
            base: a.base,
            workspace: a.workspace,
            branch: a.branch,
            r#for: a.what_for,
            cleans: a.clean_asked,
            socket: a.socket,
            crashes: a.crashes,
            crash: a.crash,
            resume: a.resume,
        };
        agents.insert(id, agent);
    }
    Ok((Is { runners: m.old.these("runner").map(|r| (r.author.clone(), r.get("name").to_string())).collect(), agents }, ties))
}

async fn is(app: &App) -> Result<Is, String> {
    let runners = app.runners().await?.into_iter().map(|Runner { key, name }| (key, name)).collect();
    Ok(Is { runners, agents: app.agents().await?.into_iter().map(|a| (a.id.clone(), a)).collect() })
}

/// Have the rules read a store of these, and compare
async fn check(files: &[(&New, Option<Vec<u8>>)], owner: &SigningKey, want: &Is) -> Result<(), String> {
    let dir = tempfile::tempdir().map_err(|e| e.to_string())?;
    let (home, keys) = (dir.path().join("home"), dir.path().join("keys"));
    // the fleet is its owner's, so the app reading it has to be too
    let seed: String = owner.to_bytes().iter().map(|b| format!("{b:02x}")).collect();
    std::fs::create_dir(&keys).and_then(|_| std::fs::write(keys.join(format!("{OWNER}.key")), seed)).map_err(|e| e.to_string())?;
    // a node doesn't check what's in its own store, so it takes ones not signed here too
    write_store(&home.join("node"), files.iter().map(|(n, f)| (*n, f.clone().unwrap_or_else(|| [&[0; 64], n.text.as_slice()].concat()))))?;
    let opts = Options { home, keys, sync: UNLISTED.to_string(), runner: None, peers_dir: None, as_coordinator: false, controller: None };
    let app = App::run_spare(opts, true, &dir.path().join("spare"), false).await?;
    let (mut last, mut since) = (is(&app).await?, tokio::time::Instant::now());
    loop {
        let got = is(&app).await?;
        if got == *want {
            return Ok(());
        }
        if got != last {
            (last, since) = (got, tokio::time::Instant::now());
        } else if since.elapsed() > SETTLED {
            let mut wrong: Vec<String> = want.runners.symmetric_difference(&got.runners).map(|(key, name)| format!("the runner {name} ({})", &key[..8])).collect();
            wrong.extend(want.agents.iter().filter(|(id, a)| got.agents.get(*id) != Some(a)).map(|(id, a)| match got.agents.get(id) {
                Some(g) => format!("the agent {} ({}): {a:?}, now {g:?}", a.name, &a.was[..12]),
                None => format!("the agent {} ({}): gone", a.name, &a.was[..12]),
            }));
            return Err(format!("the new rules make something else of these, so nothing was written:\n  {}", wrong.join("\n  ")));
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

/// A node's store, as the node writes it
fn write_store<'a>(node: &Path, files: impl Iterator<Item = (&'a New, Vec<u8>)>) -> Result<(), String> {
    let failed = |e: std::io::Error| format!("{}: {e}", node.display());
    std::fs::create_dir_all(node.join("events")).map_err(failed)?;
    let mut log = String::new();
    for (n, file) in files {
        std::fs::write(node.join("events").join(&n.id), file).map_err(failed)?;
        let parents = if n.parents.is_empty() { "-".to_string() } else { n.parents.join(",") };
        log += &format!("{} {} {} {parents}\n", n.id, n.ntwk.as_deref().unwrap_or("-"), n.author);
    }
    std::fs::write(node.join("log"), log).map_err(failed)
}

// ── migrate ─────────────────────────────────────────────────────────────────

/// Move what's in the stores at `from` to `home`, signed with the keys in `keys`: answers what it did,
/// in words. With `dry`, it does all but write
pub async fn migrate(from: &[PathBuf], home: &Path, keys_dir: &Path, dry: bool) -> Result<String, String> {
    let node = home.join("node");
    // held until it's written: no runner starts in it meanwhile
    let _lock = if dry { None } else { Some(crate::lock(home)?.ok_or(format!("{} is in use", home.display()))?) };
    if !dry && node.exists() {
        return Err(format!("{} is there already: move it away", node.display()));
    }
    let old = read(from)?;
    let judged = Judged::new(&old);
    let keys = keys(keys_dir)?;
    let (owner, (_, owner_key)) = keys.iter().find(|(_, (name, _))| *name == OWNER).ok_or(format!("{}: no {OWNER}.key: the fleet is its owner's", keys_dir.display()))?;
    let moving = Moving::new(&judged, owner)?;

    let mut said = format!("read {} events of the old format\n", old.len());
    for (id, e) in old.iter().filter(|(id, _)| !judged.counts.contains(id.as_str())) {
        let why = if judged.depth.contains_key(id.as_str()) { "it didn't count" } else { "what it followed isn't here" };
        said += &format!("  left: {} {}, by {}: {why}\n", e.kind, &id[..12], &e.author[..8]);
    }
    let mut by: BTreeMap<String, usize> = BTreeMap::new();
    let mut files = Vec::new();
    for n in &moving.new {
        let author = hex_of_key(&n.author).unwrap_or_default();
        let (who, file) = match keys.get(author) {
            Some((name, key)) => (format!("signed with {name}, {}", &author[..8]), Some([key.sign(to_sign(&n.id).as_bytes()).to_bytes().as_slice(), &n.text].concat())),
            None => (format!("NOT HERE: the key {author} is on another machine"), None),
        };
        *by.entry(who).or_default() += 1;
        files.push((n, file));
    }
    let (want, ties) = was(&moving)?;
    check(&files, owner_key, &want).await?;

    let ids: BTreeSet<&str> = moving.new.iter().map(|n| n.id.as_str()).collect();
    // two machines that say the same here have the same events
    let ids = id_of(ids.into_iter().collect::<Vec<_>>().join("\n").as_bytes());
    said += &format!("made {} events, ids {}, of the fleet {}:\n", files.len(), &ids[7..19], &moving.fleet[7..19]);
    for (who, n) in &by {
        said += &format!("  {n} {who}\n");
    }
    for (key, name) in &want.runners {
        let of: Vec<&Agent> = want.agents.values().filter(|a| a.runner == *key).collect();
        let mut statuses: BTreeMap<&str, usize> = BTreeMap::new();
        of.iter().for_each(|a| *statuses.entry(&a.status).or_default() += 1);
        let statuses: Vec<String> = statuses.iter().map(|(s, n)| format!("{n} {s}")).collect();
        said += &format!("runner {name}, {}: {} agents ({})\n", &key[..8], of.len(), statuses.join(", "));
    }
    said += "the new rules make the same of them: every runner, and every agent, all that's known of it\n";
    said.extend(ties.iter().map(|t| format!("  but {t}\n")));
    if dry {
        return Ok(said + "a dry run: nothing was written\n");
    }
    // whole or not at all
    let making = home.join("node.moving");
    if making.exists() {
        return Err(format!("{} is there, of one that was stopped: remove it", making.display()));
    }
    let signed = files.iter().filter(|(_, f)| f.is_some()).count();
    write_store(&making, files.into_iter().filter_map(|(n, f)| Some((n, f?))))?;
    std::fs::rename(&making, &node).map_err(|e| format!("{}: {e}", node.display()))?;
    Ok(said + &format!("wrote {signed} events to {}\n", node.display()))
}
