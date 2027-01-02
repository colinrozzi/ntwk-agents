//! What `ntwk-tickets show --follow --json` prints, as much of it as the controller goes by, and what follows from it.
//! Apart from the actor, so that the tests can take it (tests/controller.rs).

use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec::Vec;

use serde_json::Value;

use crate::target::Target;

fn json(printed: &str) -> Result<Value, String> {
    serde_json::from_str(printed).map_err(|e| format!("ntwk-tickets printed something else than expected: {}", e))
}

/// Why a command failed, by what it said on stderr: the last it said as itself. Before that it may have warned, as
/// that it hasn't caught up with the other nodes, and after it there may be its usage. (src/ticket.rs has the same)
/// If it warned and then crashed, or was killed, this is the warning: it said nothing of its end as itself
pub fn why(said: &str) -> Option<&str> {
    let itself = said.lines().rev().find_map(|l| l.strip_prefix("ntwk-tickets: "));
    itself.or_else(|| said.lines().find(|l| !l.trim().is_empty()))
}

fn text(v: &Value, name: &str) -> String {
    v[name].as_str().unwrap_or("").to_string()
}

struct Change {
    id: String,
    author: String,
    kind: String,
    /// not a plan's or a review's: no rule goes by what those say
    text: String,
    /// a plan's: the repos it changes
    targets: Vec<String>,
}

/// A ticket, and what happened to it, in order
#[derive(Default)]
pub struct Ticket {
    pub id: String,
    pub status: String,
    reporter: String,
    owner: String,
    assignee: String,
    /// the last of its plans, by id, and how that one stands: "" for neither
    plan: String,
    verdict: String,
    changes: Vec<Change>,
}

/// A line that `show --follow` prints
pub enum Line {
    /// it has caught up with the other nodes, and has told of every ticket; or it hasn't
    InStep(bool),
    Ticket(Ticket),
}

pub fn line(printed: &str) -> Result<Line, String> {
    let t = json(printed)?;
    if let Some(is) = t["in_step"].as_bool() {
        return Ok(Line::InStep(is));
    }
    let changes = t["changes"].as_array().ok_or("ntwk-tickets show printed no changes")?;
    let change = |c: &Value| {
        let kind = text(c, "kind");
        let said = if kind.starts_with("plan") { String::new() } else { text(c, "text") };
        let targets = c["targets"].as_array().map(|all| all.iter().filter_map(|t| t.as_str().map(String::from)).collect()).unwrap_or_default();
        Change { id: text(c, "id"), author: text(c, "author"), text: said, targets, kind }
    };
    Ok(Line::Ticket(Ticket {
        id: text(&t, "id"),
        status: text(&t, "status"),
        reporter: text(&t, "reporter"),
        owner: text(&t, "owner"),
        assignee: text(&t, "assignee"),
        plan: text(&t, "plan"),
        verdict: text(&t, "verdict"),
        changes: changes.iter().map(change).collect(),
    }))
}

/// An agent, as the fleet has it: what the handoff goes by
#[derive(Clone, Default)]
pub struct Agent {
    pub id: String,
    /// the id it had before it was moved
    pub was: String,
    pub name: String,
    pub kind: String,
    /// its ticket, by id
    pub ticket: String,
    pub author: String,
    pub runner: String,
    pub status: String,
    pub repos: String,
}

/// An agent to start
#[derive(Debug, PartialEq)]
pub struct Start {
    pub kind: &'static str,
    pub runner: String,
    pub targets: Vec<String>,
    pub prompt: String,
}

/// What's next for a ticket's plan
#[derive(Debug, PartialEq)]
pub enum Next {
    Start(Start),
    /// the agent is there, and the ticket doesn't say so: its id
    Link(String),
    /// it can't be started, and why. That stays so until a person does something
    Refuse(String),
}

fn short(id: &str, n: usize) -> &str {
    id.get(..n).unwrap_or(id)
}

/// How a comment begins that says that an agent of this name wasn't started. Once it's there, no controller tries again
pub fn not_started(name: &str) -> String {
    format!("{} wasn't started", name)
}

impl Ticket {
    pub fn name(&self) -> String {
        format!("t-{}", short(&self.id, 12))
    }

    /// Where it says that this agent has it, the last time
    fn linked(&self, a: &Agent) -> Option<usize> {
        self.changes.iter().rposition(|c| c.kind == "link" && c.text.strip_prefix("agent:").is_some_and(|id| !id.is_empty() && (id == a.id || id == a.was)))
    }

    /// What the handoff rule has to do for this ticket, for whoever has this key, and the name of the agent it's about
    /// (controller.pact says the rule): none, if nothing
    pub fn next(&self, agents: &[Agent], writer: &str) -> Option<(String, Next)> {
        if !matches!(self.status.as_str(), "open" | "in-progress") {
            return None;
        }
        let planned = self.changes.iter().position(|c| c.kind == "plan" && c.id == self.plan)?;
        let kind = match self.verdict.as_str() {
            "" => "plan-reviewer",
            "approve" => "builder",
            _ => return None,
        };
        let theirs: Vec<&Agent> = agents.iter().filter(|a| a.ticket == self.id).collect();
        // whose turn it was: of two controllers, only the one that started that agent goes on
        let last = self.changes.iter().rev().find(|c| c.kind == "link" && c.text.starts_with("agent:"))?;
        let last = theirs.iter().find(|a| last.text == format!("agent:{}", a.id) || (!a.was.is_empty() && last.text == format!("agent:{}", a.was)))?;
        if last.author != writer {
            return None;
        }

        // one for each plan: a newer one has another id, and so another name
        let name = format!("{}-{}-{}", kind, short(&self.id, 6), short(&self.plan, 6));
        if let Some(a) = theirs.iter().find(|a| a.name == name) {
            let up = matches!(a.status.as_str(), "running" | "crashed");
            return (up && self.linked(a).is_none()).then(|| (name, Next::Link(a.id.clone())));
        }
        // one that a person started: for this plan, or about to be linked
        let has = |a: &&Agent| a.kind == kind && self.linked(a).map_or(a.status != "ended", |at| at > planned);
        if theirs.iter().any(has) || self.says(&not_started(&name)) {
            return None;
        }
        // ntwk-agents' `work` refuses this (src/ticket.rs), each time alike
        if ![&self.reporter, &self.owner, &self.assignee].iter().any(|k| *k == writer) {
            let why = format!("this ticket isn't {}'s to hand to an agent: only its reporter, its owner and its assignee may", short(writer, 8));
            return Some((name, Next::Refuse(why)));
        }

        let (t, plan) = (self.name(), short(&self.plan, 12));
        let planned = &self.changes[planned].targets;
        let (targets, prompt) = if kind == "builder" {
            let prompt = format!("Build plan {plan}, which is approved, with what its reviews say. If the ticket above lacks that plan, or a review that approves it, run `ntwk-tickets show {t}` again until it has both: a `show` may be behind.");
            (planned.clone(), prompt)
        } else {
            // it has to read more than what changes: what its author had, too
            let mut targets: Vec<String> = last.repos.split_whitespace().map(String::from).collect();
            let called = |x: &str| Target::parse(x).map_or(x.to_string(), |t| t.name().to_string());
            for p in planned {
                if !targets.iter().any(|x| called(x) == *p) {
                    targets.push(p.clone());
                }
            }
            (targets, format!("Review plan {plan}. If the ticket above lacks that plan, or has another as its last, run `ntwk-tickets show {t}` again until it has it: a `show` may be behind."))
        };
        Some((name, Next::Start(Start { kind, runner: last.runner.clone(), targets, prompt })))
    }

    /// Who made it done after it was given to this agent (by any of its ids), if it's still done; else why not
    pub fn done_since_given(&self, agent: &[&str]) -> Result<String, &'static str> {
        let links: Vec<String> = agent.iter().filter(|id| !id.is_empty()).map(|id| format!("agent:{}", id)).collect();
        let given = self.changes.iter().rposition(|c| c.kind == "link" && links.contains(&c.text)).ok_or("doesn't say it was given to it")?;
        let last = self.changes.iter().rposition(|c| c.kind == "status").ok_or("isn't done")?;
        match &self.changes[last] {
            c if c.text != "done" => Err("isn't done"),
            _ if last < given => Err("was done before it was given to it"),
            c => Ok(c.author.clone()),
        }
    }

    /// Whether a comment on it begins like this
    pub fn says(&self, start: &str) -> bool {
        self.changes.iter().any(|c| c.kind == "comment" && c.text.starts_with(start))
    }
}
