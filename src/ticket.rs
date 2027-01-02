//! `work --ticket`: an agent whose brief is a ticket of ntwk-tickets.
//!
//! The two apps don't know each other: this runs `ntwk-tickets` as anyone would, to read the ticket
//! and to write on it, and the agent does too, to report back. What's written here (the runner added
//! to the project, the agent linked, `in-progress`, the runner assigned) is by the person handing the
//! ticket over, so with their key (or the coordinator's, for `work --as coordinator`): only a ticket's
//! reporter, owner (whose runner opened it) or assignee may set the last two, and a
//! runner's key is only on its own machine. What the agent then says is signed by its runner.

use std::cell::RefCell;
use std::collections::BTreeSet;
use std::ffi::OsString;
use std::io::ErrorKind;
use std::time::Duration;

use tokio::time::Instant;

/// The most of a prompt, in bytes. The runner hands it to tmux, whose whole command is at most 16K,
/// with about 3K of its own in it
const MOST: usize = 12_000;
/// The most of it for the ticket, if its kind's brief comes before it: that's on the runner, so how long it
/// is isn't known here
const MOST_WITH_KIND: usize = MOST / 2;

/// ntwk-tickets, as a command
pub struct Tickets {
    program: OsString,
    /// when each of its commands should have ended
    until: Instant,
    /// what's written is signed by the coordinator
    as_coordinator: bool,
    /// what they warned of so far: each is passed on once
    warned: RefCell<BTreeSet<String>>,
}

/// The option that has ntwk-tickets sign as the coordinator
const AS_COORDINATOR: [&str; 2] = ["--as", "coordinator"];

/// What `ntwk-tickets show --json` says of one, as much of it as matters here
#[derive(serde::Deserialize)]
pub struct Ticket {
    pub id: String,
    pub project: String,
    pub project_id: String,
    title: String,
    body: String,
    reporter: String,
    /// whose runner opened it, if one did (ntwk-tickets from before that says nothing of it)
    #[serde(default)]
    owner: Option<String>,
    assignee: Option<String>,
    /// the last of its plans, by id, and how that one stands, as ntwk-tickets works it out (one from before plans
    /// says nothing of it)
    #[serde(default)]
    plan: Option<String>,
    #[serde(default)]
    verdict: Option<String>,
    changes: Vec<Change>,
}

#[derive(serde::Deserialize)]
struct Change {
    #[serde(default)]
    id: String,
    author: String,
    kind: String,
    text: String,
    /// a plan's: the repos it changes
    #[serde(default)]
    targets: Vec<String>,
    /// a plan-review's: which plan, and what it says of it
    #[serde(default)]
    plan: Option<String>,
    #[serde(default)]
    verdict: Option<String>,
}

impl Change {
    fn by(&self) -> &str {
        self.author.get(..8).unwrap_or(&self.author)
    }
}

#[derive(serde::Deserialize)]
struct Project {
    id: String,
    members: Vec<String>,
}

/// ntwk-tickets: `$NTWK_TICKETS`, or the one on PATH
pub fn program() -> OsString {
    std::env::var_os("NTWK_TICKETS").filter(|p| !p.is_empty()).unwrap_or_else(|| "ntwk-tickets".into())
}

/// Why a command failed, by what it said on stderr: the last it said as itself. Before that it may have warned, as
/// that it hasn't caught up with the other nodes, and after it there may be its usage. (controller/src/ticket.rs has the same)
/// If it warned and then crashed, or was killed, this is the warning: it said nothing of its end as itself
fn why(said: &str) -> Option<&str> {
    let itself = said.lines().rev().find_map(|l| l.strip_prefix("ntwk-tickets: "));
    itself.or_else(|| said.lines().find(|l| !l.trim().is_empty()))
}

impl Tickets {
    pub fn new(timeout: Duration, as_coordinator: bool) -> Tickets {
        Tickets { program: program(), until: Instant::now() + timeout, as_coordinator, warned: RefCell::default() }
    }

    /// Run one of its commands: its stdout
    async fn run(&self, command: &str, args: &[&str]) -> Result<String, String> {
        let left = self.until.saturating_duration_since(Instant::now()).as_secs().max(1).to_string();
        let out = tokio::process::Command::new(&self.program).args([command, "--timeout", &left]).args(args).stdin(std::process::Stdio::null()).output().await.map_err(|e| {
            let p = self.program.to_string_lossy();
            match e.kind() {
                ErrorKind::NotFound => format!("--ticket needs ntwk-tickets, and there's no {p}: put it on PATH, or say where it is in $NTWK_TICKETS"),
                _ => format!("{p}: {e}"),
            }
        })?;
        let said = String::from_utf8_lossy(&out.stderr);
        if out.status.success() {
            // it did it, but what it went by may be old, say
            for l in said.lines().filter(|l| !l.trim().is_empty()) {
                if self.warned.borrow_mut().insert(l.to_string()) {
                    eprintln!("{l}");
                }
            }
            return Ok(String::from_utf8_lossy(&out.stdout).into_owned());
        }
        Err(format!("ntwk-tickets {command}: {}", why(&said).map_or(out.status.to_string(), String::from)))
    }

    async fn json<T: serde::de::DeserializeOwned>(&self, command: &str, args: &[&str]) -> Result<T, String> {
        let mut all = vec!["--json"];
        all.extend(args);
        serde_json::from_str(&self.run(command, &all).await?).map_err(|e| format!("ntwk-tickets {command} --json said something else than expected: {e}"))
    }

    pub async fn show(&self, name: &str) -> Result<Ticket, String> {
        self.json("show", &[name]).await
    }

    /// Make a runner's key a member of the ticket's project, if it isn't: it signs what its agents
    /// say there. Answers whether it was added
    pub async fn admit(&self, t: &Ticket, runner: &str) -> Result<bool, String> {
        let projects: Vec<Project> = self.json("projects", &[]).await?;
        if projects.iter().any(|p| p.id == t.project_id && p.members.iter().any(|m| m == runner)) {
            return Ok(false);
        }
        self.sign("project", &["add", &t.project_id, runner]).await.map(|_| true)
    }

    pub async fn write(&self, w: &Write) -> Result<(), String> {
        self.sign(w.command, &[&w.ticket, &w.what]).await.map(|_| ())
    }

    /// Run a command that writes, signed by whoever hands the ticket over
    async fn sign(&self, command: &str, args: &[&str]) -> Result<String, String> {
        let mut all = if self.as_coordinator { AS_COORDINATOR.to_vec() } else { Vec::new() };
        all.extend(args);
        self.run(command, &all).await
    }
}

/// A change to a ticket: a command, the ticket, and what it's given
pub struct Write {
    command: &'static str,
    ticket: String,
    what: String,
    as_coordinator: bool,
}

impl std::fmt::Display for Write {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        let signed = if self.as_coordinator { format!(" {}", AS_COORDINATOR.join(" ")) } else { String::new() };
        write!(f, "ntwk-tickets {}{signed} {} {}", self.command, self.ticket, self.what)
    }
}

impl Ticket {
    /// What to call it: longer than `show` does, so it's still its own when there are more tickets
    fn name(&self) -> String {
        format!("t-{}", self.id.get(..12).unwrap_or(&self.id))
    }

    /// Whether this key may hand it to someone (ntwk-tickets' rule for a status and an assignee)
    pub fn run_by(&self, key: &str) -> Result<(), String> {
        if self.reporter == key || self.owner.as_deref() == Some(key) || self.assignee.as_deref() == Some(key) {
            return Ok(());
        }
        Err(format!("{} isn't yours to hand to an agent: only its reporter, its owner and its assignee may", self.name()))
    }

    /// What to write on it once an agent has it. The assignment is last: whoever is its assignee,
    /// and not its reporter, may write no status after that
    pub fn handing_over(&self, agent: &str, runner: &str, as_coordinator: bool) -> Vec<Write> {
        let w = |command, what: &str| Write { command, ticket: self.name(), what: what.to_string(), as_coordinator };
        vec![w("link", &format!("agent:{agent}")), w("status", "in-progress"), w("assign", runner)]
    }

    /// An agent's first message: the ticket, what else it was given, and how to report back. With
    /// `has_kind`, what its runner puts a brief before; and that says what's its to do, and when it's finished: a reviewer's
    /// ticket isn't done once it has reviewed. A long ticket is cut at its end, so how its plan stands is first, and then the
    /// plan's reviews: what's cut is then the end of the body or the plan, and not what to change in it
    pub fn brief(&self, more: &str, has_kind: bool) -> String {
        let most = if has_kind { MOST_WITH_KIND } else { MOST };
        let name = self.name();
        // by its id: a name may have anything in it, and this is for a shell
        let project = self.project_id.get(..12).unwrap_or(&self.project_id);
        let mut ticket = format!("# {}\n\nThis is ticket {name}, of the project {}.{}\n", self.title, self.project, if has_kind { "" } else { " It's yours to do." });
        let plan = self.plan.as_ref().and_then(|id| self.changes.iter().find(|c| c.kind == "plan" && c.id == *id));
        if let Some(p) = plan {
            let verdict = self.verdict.as_deref().unwrap_or("not reviewed yet");
            ticket += &format!("\nIts plan is {}, for {}. How that stands: {verdict}.\n", p.id.get(..12).unwrap_or(&p.id), p.targets.join(", "));
        }
        if plan.is_some() {
            let reviews: Vec<&Change> = self.changes.iter().filter(|c| c.kind == "plan-review" && c.plan == self.plan).collect();
            if !reviews.is_empty() {
                ticket += "\n## Reviews of its plan, the last one last\n";
            }
            for r in reviews {
                ticket += &format!("\n{} said {}{}\n", r.by(), r.verdict.as_deref().unwrap_or("nothing"), if r.text.trim().is_empty() { ".".to_string() } else { format!(":\n\n{}", r.text.trim()) });
            }
        }
        if !self.body.trim().is_empty() {
            ticket += &format!("{}\n{}\n", if plan.is_some() { "\n## What it asks for\n" } else { "" }, self.body.trim());
        }
        if let Some(p) = plan {
            ticket += &format!("\n## Its plan, by {}\n\n{}\n", p.by(), p.text.trim());
        }
        let comments: Vec<&Change> = self.changes.iter().filter(|c| c.kind == "comment").collect();
        if !comments.is_empty() {
            ticket += "\n## Comments on it\n";
        }
        for c in comments {
            ticket += &format!("\n{} said:\n\n{}\n", c.by(), c.text.trim());
        }
        let mut rest = String::new();
        if !more.trim().is_empty() {
            rest += &format!("\n## And\n\n{}\n", more.trim());
        }
        rest += &format!(
            "
## Reporting back

When you're done, or can't go on without a person, say so on the ticket: what you did, how you checked it, and what's left open. Link each PR, or the branch if there's none.

    ntwk-tickets comment --as runner {name} 'what you have to say'
    ntwk-tickets link --as runner {name} <the PR's URL, or repo@branch>

`--as runner` signs it as the runner you're on, not as the person whose machine it is: never leave it out. If there's no ntwk-tickets on your PATH, $NTWK_TICKETS may say where it is. If you can't report there, say so in your last message.

Begin the last message of each turn with how you stand, as others only see that: `Done:`, `Blocked:` and by what, or `Waiting on` and whom or what.

Found something else that needs doing? Leave it, and open a ticket for it, as part of this one:

    ntwk-tickets new --as runner --parent {name} {project} 'its title' 'what you found, and how to see it'
"
        );
        if !has_kind {
            rest += &format!(
                "
## When it's finished

Whether the work is finished is yours to judge, and you end by saying so. Once it is, and not while something of it is still yours to see to, make the ticket done:

    ntwk-tickets status --as runner {name} done

Push and report before that: it's the last thing you do. Once it's done and your turn is over, you're stopped, and your workspace is removed (it's kept if something in it isn't committed or pushed). If you can't finish it, leave the ticket as it is, and say on it why. Leave its assignee alone.
"
            );
        }
        let cut = format!("\n[It goes on: `ntwk-tickets show {name}` has all of it.]\n");
        if ticket.len() + rest.len() > most {
            let mut end = most.saturating_sub(rest.len() + cut.len()).min(ticket.len());
            while !ticket.is_char_boundary(end) {
                end -= 1;
            }
            ticket.truncate(end);
            ticket += &cut;
        }
        // an argument can't hold a NUL, and a terminal shouldn't get the rest
        (ticket + &rest).chars().filter(|c| !c.is_control() || matches!(c, '\n' | '\t')).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ticket(body: &str, comments: &[&str]) -> Ticket {
        let change = |kind: &str, text: &str| Change { id: String::new(), author: "ab".repeat(32), kind: kind.into(), text: text.into(), targets: vec![], plan: None, verdict: None };
        let mut changes = vec![change("status", "open"), change("link", "https://example.com")];
        changes.extend(comments.iter().map(|c| change("comment", c)));
        Ticket { id: "3f9a2c".repeat(11)[..64].into(), project: "ntwk".into(), project_id: "cd".repeat(32), title: "Fix it".into(), body: body.into(), reporter: "aa".repeat(32), owner: None, assignee: None, plan: None, verdict: None, changes }
    }

    #[test]
    fn a_brief_is_the_ticket_then_the_prompt_then_how_to_report() {
        let b = ticket("It's broken.", &["on Mondays", "\0and\x1b Tuesdays"]).brief("Mind the tests.", false);
        let at = |x: &str| b.find(x).unwrap_or_else(|| panic!("no {x:?} in {b}"));
        let order = ["# Fix it", "It's broken.", "abababab said:\n\non Mondays", "and Tuesdays", "Mind the tests.", "ntwk-tickets comment --as runner t-3f9a2c3f9a2c ", "ntwk-tickets status --as runner t-3f9a2c3f9a2c done\n"].map(at);
        assert!(order.is_sorted(), "{b}");
        assert!(!b.contains("example.com") && !b.contains("It goes on"), "{b}");
        let bare = ticket("", &[]).brief("", false);
        assert!(!bare.contains("## Comments") && !bare.contains("## And"), "{bare}");

        // one of a kind has that from its brief: a reviewer's ticket isn't done when it is
        let b = ticket("It's broken.", &[]).brief("Mind the tests.", true);
        assert!(b.contains("ntwk-tickets comment --as runner") && b.contains("Mind the tests."), "{b}");
        assert!(!b.contains(" done\n") && !b.contains("finished") && !b.contains("yours to do"), "{b}");
    }

    /// Give it a plan, with these reviews of it
    fn planned(t: &mut Ticket, id: &str, text: &str, reviews: &[(&str, &str)]) {
        let change = |kind: &str, text: &str| Change { id: String::new(), author: "cd".repeat(32), kind: kind.into(), text: text.into(), targets: vec![], plan: None, verdict: None };
        t.changes.push(Change { id: id.repeat(64), targets: vec!["ntwk".into(), "ntwk-chat".into()], ..change("plan", text) });
        for (verdict, text) in reviews {
            t.changes.push(Change { plan: Some(id.repeat(64)), verdict: Some(verdict.to_string()), ..change("plan-review", text) });
        }
        t.plan = Some(id.repeat(64));
        t.verdict = reviews.last().map(|(v, _)| v.to_string());
    }

    #[test]
    fn a_brief_has_the_last_plan_and_its_reviews_before_the_comments() {
        let mut t = ticket("It's broken.", &["on Mondays"]);
        planned(&mut t, "1", "the first plan", &[("approve", "the first review")]);
        planned(&mut t, "2", "the second plan", &[("changes", "mind the clock"), ("approve", ""), ("ask", "the other clock too?")]);
        // an approval stands, whatever is said after it
        t.verdict = Some("approve".into());
        let b = t.brief("", false);
        let at = |x: &str| b.find(x).unwrap_or_else(|| panic!("no {x:?} in {b}"));
        let order = ["Its plan is 222222222222, for ntwk, ntwk-chat. How that stands: approve.", "cdcdcdcd said changes:\n\nmind the clock", "cdcdcdcd said approve.\n", "the other clock too?", "## What it asks for\n\nIt's broken.", "the second plan", "on Mondays"].map(at);
        assert!(order.is_sorted(), "{b}");
        assert!(!b.contains("the first"), "{b}");

        planned(&mut t, "3", "the third plan", &[]);
        let b = t.brief("", false);
        assert!(b.contains("Its plan is 333333333333, for ntwk, ntwk-chat. How that stands: not reviewed yet.") && b.contains("the third plan"), "{b}");
        assert!(!b.contains("## Reviews") && !b.contains("the second"), "{b}");
    }

    #[test]
    fn a_long_plan_is_cut_and_its_reviews_are_not() {
        for (has_kind, most) in [(false, MOST), (true, MOST_WITH_KIND)] {
            let mut t = ticket("It's broken.", &["the end"]);
            planned(&mut t, "2", &"é".repeat(10_000), &[("changes", "mind the clock"), ("approve", "with the clock minded")]);
            let b = t.brief("Mind the tests.", has_kind);
            assert!(b.len() <= most, "{}", b.len());
            for x in ["How that stands: approve.", "said changes:\n\nmind the clock", "said approve:\n\nwith the clock minded", "éé", "has all of it", "Mind the tests."] {
                assert!(b.contains(x), "no {x:?} in {b}");
            }
            // nor are they by a long body
            t.body = "é".repeat(10_000);
            let b = t.brief("Mind the tests.", has_kind);
            for x in ["How that stands: approve.", "said changes:\n\nmind the clock", "said approve:\n\nwith the clock minded", "has all of it"] {
                assert!(b.contains(x), "no {x:?} in {b}");
            }
        }
    }

    #[test]
    fn a_ticket_of_before_there_were_plans_is_read_too() {
        let old = r#"{"id": "3f", "project": "p", "project_id": "cd", "title": "t", "body": "", "reporter": "aa", "assignee": null, "changes": [{"id": "1", "author": "aa", "kind": "comment", "text": "hm", "parents": [], "depth": 1}]}"#;
        let b = serde_json::from_str::<Ticket>(old).unwrap().brief("", false);
        assert!(b.contains("hm") && !b.contains("Its plan"), "{b}");
    }

    #[test]
    fn a_long_ticket_is_cut_to_what_tmux_takes_and_says_so() {
        for (has_kind, most) in [(false, MOST), (true, MOST_WITH_KIND)] {
            let b = ticket(&"é".repeat(20_000), &["the end"]).brief("Mind the tests.", has_kind);
            assert!(b.len() <= most && b.len() > most - 10, "{}", b.len());
            assert!(b.contains("`ntwk-tickets show t-3f9a2c3f9a2c` has all of it") && b.contains("Mind the tests.") && b.contains("--as runner"));
        }
    }

    #[test]
    fn why_a_command_failed_is_what_it_said_after_its_warnings() {
        let warned = "ntwk-tickets: this home hasn't caught up with the other nodes: this goes by what's here so far, which may be old\n";
        assert_eq!(why(&format!("{warned}ntwk-tickets: no ticket t-3f9a2c (this home hasn't caught up with the other nodes: it may not have come yet)\n")), Some("no ticket t-3f9a2c (this home hasn't caught up with the other nodes: it may not have come yet)"));
        assert_eq!(why("ntwk-tickets: there's no option --x\nusage: ntwk-tickets ls\n  ntwk-tickets show <ticket>\n"), Some("there's no option --x"));
        assert_eq!(why("\nsh: not found\nat all\n"), Some("sh: not found"));
        assert_eq!(why("\n"), None);
    }

    #[test]
    fn only_who_runs_a_ticket_hands_it_over() {
        let mut t = ticket("", &[]);
        assert!(t.run_by(&"aa".repeat(32)).is_ok() && t.run_by(&"bb".repeat(32)).is_err());
        t.owner = Some("cc".repeat(32));
        assert!(t.run_by(&"cc".repeat(32)).is_ok() && t.run_by(&"bb".repeat(32)).is_err());
        t.assignee = Some("bb".repeat(32));
        assert!(t.run_by(&"aa".repeat(32)).is_ok() && t.run_by(&"bb".repeat(32)).is_ok());
    }
}
