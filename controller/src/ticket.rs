//! What `ntwk-tickets --json` prints, as much of it as the controller goes by. Apart from the actor, so that the
//! tests can take it (tests/controller.rs).

use alloc::collections::BTreeSet;
use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec::Vec;

use serde_json::Value;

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

/// The ids of the tickets `ls` listed
pub fn ids(printed: &str) -> Result<BTreeSet<String>, String> {
    let all = json(printed)?;
    let all = all.as_array().ok_or("ntwk-tickets ls printed no list")?;
    Ok(all.iter().map(|t| text(t, "id")).collect())
}

struct Change {
    author: String,
    kind: String,
    text: String,
}

/// What happened to a ticket, in order
pub struct Ticket(Vec<Change>);

/// The ticket `show` showed
pub fn read(printed: &str) -> Result<Ticket, String> {
    let t = json(printed)?;
    let changes = t["changes"].as_array().ok_or("ntwk-tickets show printed no changes")?;
    Ok(Ticket(changes.iter().map(|c| Change { author: text(c, "author"), kind: text(c, "kind"), text: text(c, "text") }).collect()))
}

impl Ticket {
    /// Who made it done after it was given to this agent (by any of its ids), if it's still done; else why not
    pub fn done_since_given(&self, agent: &[&str]) -> Result<String, &'static str> {
        let links: Vec<String> = agent.iter().filter(|id| !id.is_empty()).map(|id| format!("agent:{}", id)).collect();
        let given = self.0.iter().rposition(|c| c.kind == "link" && links.contains(&c.text)).ok_or("doesn't say it was given to it")?;
        let last = self.0.iter().rposition(|c| c.kind == "status").ok_or("isn't done")?;
        match &self.0[last] {
            c if c.text != "done" => Err("isn't done"),
            _ if last < given => Err("was done before it was given to it"),
            c => Ok(c.author.clone()),
        }
    }

    /// Whether a comment on it begins like this
    pub fn says(&self, start: &str) -> bool {
        self.0.iter().any(|c| c.kind == "comment" && c.text.starts_with(start))
    }
}
