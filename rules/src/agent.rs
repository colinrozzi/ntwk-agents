//! What an agent's events make of it: a fold over the ones that count, in order. Apart from the rest of
//! the rules, and with nothing of the actor's.

use alloc::string::{String, ToString};

/// Where an agent may run, but for its runner's own way
pub const CONTAINER: &str = "container";
/// Its runner's own way, said of one whose kind may have it in a container
pub const HOST: &str = "host";

#[derive(Clone, Default, PartialEq)]
pub struct Agent {
    pub name: String,
    pub author: String,
    pub runner: String,
    pub run: String,
    pub dir: String,
    pub prompt: String,
    pub repos: String,
    pub base: String,
    /// what it's for, by id: a ticket
    pub what_for: String,
    /// the id it had before it was moved to this format
    pub was: String,
    /// container, or "" for its runner's own way; of one with a kind, until it's briefed, what its start
    /// says over that: container, host, or "" for nothing. So with reads and model
    pub within: String,
    pub reads: String,
    pub model: String,
    /// the folder on its runner its defaults and its brief are from
    pub of_kind: String,
    /// the brief it got from that, and its sha256
    pub brief: String,
    pub brief_id: String,

    pub session: String,
    pub socket: String,
    pub workspace: String,
    pub branch: String,
    /// what there is to know of it: that a PR's has no branch to push to
    pub workspace_note: String,
    pub stop: bool,
    pub why: Option<String>,
    pub activity: String,
    pub note: String,
    pub since: String,
    /// clean events asked for (and whether the last was forced), and cleaned events since
    pub clean_asked: u32,
    pub clean_force: bool,
    pub clean_done: u32,
    pub clean_why: String,
    /// crashed events, and resumed events since: one more of the first while it's crashed
    pub crashes: u32,
    pub resumes: u32,
    pub crash: String,
    /// it's crashed, and has been asked to be resumed
    pub resume: bool,
}

pub fn is_hex(x: &str) -> bool {
    x.len() == 64 && x.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

/// Whether this can be a kind's name: a folder's, and nothing that leads elsewhere
pub fn is_kind(x: &str) -> bool {
    !x.is_empty() && x.len() <= 64 && x.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

/// An id or a key without its algorithm's name, or "" if it isn't one
pub fn bare(x: &str) -> &str {
    let hex = x.strip_prefix("sha256:").or(x.strip_prefix("ed25519:")).unwrap_or(x);
    if is_hex(hex) {
        hex
    } else {
        ""
    }
}

impl Agent {
    /// As it's started, by the lines of the event that did (`f`: a line's value, or "")
    pub fn start<'a>(author: &str, f: impl Fn(&str) -> &'a str, prompt: &str) -> Agent {
        let own = |line: &str| f(line).to_string();
        Agent {
            name: own("name"),
            author: author.to_string(),
            runner: bare(f("runner")).to_string(),
            run: own("run"),
            dir: own("dir"),
            prompt: prompt.to_string(),
            repos: own("repos"),
            base: own("base"),
            what_for: bare(f("for")).to_string(),
            was: bare(f("was")).to_string(),
            within: if f("in") == CONTAINER || (f("in") == HOST && !f("of-kind").is_empty()) { own("in") } else { String::new() },
            reads: own("reads"),
            model: own("model"),
            of_kind: own("of-kind"),
            ..Agent::default()
        }
    }

    /// The next event about it that counts, in order. One that comes to nothing by then (it had ended,
    /// say) changes nothing. `rest` is what follows its lines
    pub fn apply<'a>(&mut self, kind: &str, f: impl Fn(&str) -> &'a str, rest: &str) {
        let own = |line: &str| f(line).to_string();
        match kind {
            // once, and before it runs
            "briefed" if !self.of_kind.is_empty() && self.brief_id.is_empty() && self.session.is_empty() && self.why.is_none() => {
                self.brief_id = bare(f("brief")).to_string();
                self.brief = rest.to_string();
                self.within = if f("in") == CONTAINER { own("in") } else { String::new() };
                self.reads = own("reads");
                self.model = own("model");
            }
            "running" if self.why.is_none() => {
                self.session = own("session");
                self.workspace = own("workspace");
                self.branch = own("branch");
                self.workspace_note = own("note");
                self.socket = own("socket");
            }
            "activity" if self.why.is_none() => {
                self.activity = own("is");
                self.note = own("note");
                self.since = own("since");
            }
            "stop" => self.stop = true,
            "crashed" if self.why.is_none() && self.crashes == self.resumes => {
                self.crashes += 1;
                self.crash = own("why");
                self.resume = false;
            }
            "resume" if self.crashes > self.resumes => self.resume = true,
            "resumed" if self.crashes > self.resumes => {
                self.resumes += 1;
                self.resume = false;
            }
            "ended" if self.why.is_none() => self.why = Some(own("why")),
            "clean" => {
                self.clean_asked += 1;
                self.clean_force = f("force") == "yes";
            }
            "cleaned" if self.clean_done < self.clean_asked => {
                self.clean_done += 1;
                self.clean_why = own("why");
            }
            _ => {}
        }
    }

    pub fn clean(&self) -> &str {
        if self.clean_asked == self.clean_done {
            &self.clean_why
        } else if self.clean_force {
            "asked force"
        } else {
            "asked"
        }
    }

    pub fn status(&self) -> &str {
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
