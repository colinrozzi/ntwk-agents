//! One-shot commands, for you, scripts and other agents: `ntwk-agents ls`, `work`, `stop`, ...
//!
//! Each starts an app of its own, in a home no other process is using, unlisted and without its
//! actors' logs; catches up with the cores on this machine; does the one thing; and waits until the
//! runner has acted on it. stdout is the answer (a table or JSON, an attach line, why it ended),
//! stderr is everything else.

use std::cell::{Cell, RefCell};
use std::process::ExitCode;
use std::time::Duration;

use ntwk_agents::target::{At, Target};
use ntwk_agents::{Agent, App, Options, Runner, Start, UNLISTED};

use crate::ticket::{Tickets, Write};
use crate::{failing, failing_controllers, home, spares, status, there, CONTROLLERS, USAGE};

pub const COMMANDS: [&str; 5] = ["runners", "ls", "work", "resume", "stop"];

const DEFAULT_TIMEOUT: Duration = Duration::from_secs(60);

/// It failed; it was asked wrongly; the agent runs, but its ticket wasn't all written, so asking again would start another; and timed out
/// before that (as timeout(1) says it)
const FAILED: u8 = 1;
const MISUSED: u8 = 2;
const STARTED: u8 = 4;
const TIMED_OUT: u8 = 124;

/// How often the app is asked again while waiting
const POLL: Duration = Duration::from_millis(100);

#[derive(Debug, PartialEq)]
struct Args {
    /// signed by the agent that coordinates the others for you, not by you
    as_coordinator: bool,
    timeout: Duration,
    json: bool,
    /// stop: remove its workspace though that loses work
    force: bool,
    /// stop, resume: the agent's name
    name: Option<String>,
    // the rest is work's
    kind: Option<String>,
    ticket: Option<String>,
    runner: Option<String>,
    /// folders it may read, in its container
    reads: Vec<String>,
    /// not in a container
    host: bool,
    model: Option<String>,
    targets: Vec<String>,
    prompt: String,
}

/// Options and other words, in any order, until a `--`. Of work's words each is a target, but the last if it has a space
/// in it: that's the prompt, and so is all after a `--`. So a prompt that wasn't quoted isn't taken for something
/// else: its words are no repos
fn parse(command: &str, args: &[&str]) -> Result<Args, String> {
    let work = command == "work";
    let mut a = Args { as_coordinator: false, timeout: DEFAULT_TIMEOUT, json: false, force: false, name: None, kind: None, ticket: None, runner: None, reads: Vec::new(), host: false, model: None, targets: Vec::new(), prompt: String::new() };
    let has_space = |x: &str| x.contains(char::is_whitespace);
    let (before, after) = match args.iter().position(|x| *x == "--") {
        Some(i) => (&args[..i], Some(args[i + 1..].join(" "))),
        None => (args, None),
    };
    let mut words: Vec<&str> = Vec::new();
    let mut it = before.iter();
    while let Some(&arg) = it.next() {
        // (a prompt may begin with one)
        if !arg.starts_with("--") || has_space(arg) {
            words.push(arg);
            continue;
        }
        let mut value = || match it.next() {
            Some(v) if v.starts_with("--") => Err(format!("{arg} wants a value, not the option {v}")),
            Some(v) => Ok(v.to_string()),
            None => Err(format!("{arg} wants a value")),
        };
        match arg {
            "--json" if matches!(command, "runners" | "ls" | "runner status" | "controller status") => a.json = true,
            "--force" if command == "stop" => a.force = true,
            "--kind" if work => a.kind = Some(value()?),
            "--ticket" if work => a.ticket = Some(value()?),
            "--name" if work => a.name = Some(value()?),
            "--runner" if work => a.runner = Some(value()?),
            "--read" if work => a.reads.push(there(&value()?)?.to_string()),
            "--host" if work => a.host = true,
            "--model" if work => a.model = Some(value()?),
            "--as" if command != "runner status" => match value()?.as_str() {
                "coordinator" => a.as_coordinator = true,
                who => return Err(format!("--as is coordinator, not {who}")),
            },
            "--timeout" => {
                let v = value()?;
                a.timeout = v.parse().ok().filter(|n| *n > 0).map(Duration::from_secs).ok_or(format!("--timeout is a number of seconds, not {v}"))?;
            }
            _ => return Err(format!("{command} has no option {arg}")),
        }
    }
    if !work {
        words.extend(after.as_deref().filter(|w| !w.is_empty()));
        match (command, &words[..]) {
            ("runners" | "ls" | "runner status" | "controller status", []) => {}
            ("runners" | "ls" | "runner status" | "controller status", _) => return Err(format!("{command}: it takes no words, and not {}", words.join(" "))),
            (_, []) => return Err(format!("{command}: no <name>")),
            (_, [name]) => a.name = Some(name.to_string()),
            (_, [_, rest @ ..]) => return Err(format!("{command}: only <name>, and not {}", rest.join(" "))),
        }
        return Ok(a);
    }
    a.prompt = match after {
        Some(p) => p,
        None if words.last().is_some_and(|w| has_space(w)) => words.pop().unwrap_or_default().to_string(),
        None => String::new(),
    };
    if words.is_empty() {
        return Err("work: no <target>: a repo to work on".to_string());
    }
    for w in &words {
        if has_space(w) {
            return Err(format!("work: {w:?} is no target, as it has a space in it, and no prompt, as there's more after it"));
        }
        Target::parse(w).map_err(|e| format!("work: {e}"))?;
    }
    a.targets = words.iter().map(|w| w.to_string()).collect();
    if a.host && !a.reads.is_empty() {
        return Err("--read is for an agent in a container, and not with --host: there it can read what you can".to_string());
    }
    Ok(a)
}

/// What an agent is called that wasn't named: by its kind and its ticket, or else what it works on
fn name_for(kind: Option<&str>, ticket: Option<&str>, target: &str) -> String {
    let ticket = ticket.map(|id| id.get(..6).unwrap_or(id));
    match (kind, ticket) {
        (Some(k), Some(t)) => format!("{k}-{t}"),
        (Some(k), None) => k.to_string(),
        (None, Some(t)) => format!("t-{t}"),
        (None, None) => Target::parse(target).map_or(target, |t| t.name()).to_string(),
    }
}

/// How a command is used: its own line of the usage
fn usage(command: &str) -> String {
    let own: Vec<String> = USAGE.lines().map(str::trim).filter(|l| l.split(' ').next() == Some(command)).map(|l| format!("  ntwk-agents {l}")).collect();
    format!("usage:\n{}\n`ntwk-agents help` says more", own.join("\n"))
}

pub async fn main(command: &str, args: &[&str]) -> ExitCode {
    let args = match parse(command, args) {
        Ok(a) => a,
        Err(e) => {
            eprintln!("ntwk-agents: {e}\n{}", usage(command));
            return ExitCode::from(MISUSED);
        }
    };
    let waiting = RefCell::new("starting up".to_string());
    let started = Cell::new(false);
    let failed = |code| ExitCode::from(if started.get() { STARTED } else { code });
    match tokio::time::timeout(args.timeout, run(command, &args, &waiting, &started)).await {
        Ok(Ok(())) => ExitCode::SUCCESS,
        Ok(Err(e)) => {
            eprintln!("ntwk-agents: {e}");
            failed(FAILED)
        }
        Err(_) => {
            eprintln!("ntwk-agents: timed out after {}s: {}", args.timeout.as_secs(), waiting.borrow());
            failed(TIMED_OUT)
        }
    }
}

/// `runner status` and `controller status`; `start` is main.rs's. Exits 0 if it's up, and nothing is wrong
pub async fn service(which: &str, args: &[&str]) -> ExitCode {
    let misused = |e: String| {
        eprintln!("ntwk-agents: {e}\n{}", usage(which));
        ExitCode::from(MISUSED)
    };
    let ["status", rest @ ..] = args else {
        return misused(match args {
            ["stop", ..] => format!("{which}: there's no stop: it's stopped by what keeps it up (systemd, or a keeper), or with ctrl-c"),
            _ => format!("{which}: start or status"),
        });
    };
    let args = match parse(&format!("{which} status"), rest) {
        Ok(a) => a,
        Err(e) => return misused(e),
    };
    let name = if which == "runner" { which } else { CONTROLLERS[args.as_coordinator as usize] };
    let mut st = match status::of(&home(name), name) {
        Ok(st) => st,
        Err(e) => {
            eprintln!("ntwk-agents: {e}");
            return ExitCode::FAILURE;
        }
    };
    if st.up && !st.key.is_empty() {
        // what's known here is said all the same
        let asked = tokio::time::timeout(args.timeout, agents_on(&st.key, &st.sync)).await.unwrap_or_else(|_| Err(format!("timed out after {}s", args.timeout.as_secs())));
        st.answers = Some(asked.is_ok());
        st.agents = asked.map_err(|e| eprintln!("ntwk-agents: its agents aren't known: {e}")).ok();
    }
    if args.json {
        if let Err(e) = print_json(&st) {
            eprintln!("ntwk-agents: {e}");
            return ExitCode::FAILURE;
        }
    } else {
        println!("{}", st.describe());
        if let Some(agents) = &st.agents {
            println!("  {} agent{}{}", agents.len(), if agents.len() == 1 { "" } else { "s" }, if agents.is_empty() { "" } else { ":" });
            for a in agents {
                println!("  {}", row(a));
            }
        }
    }
    if st.is_well() { ExitCode::SUCCESS } else { ExitCode::FAILURE }
}

/// The agents of the runner with this key that haven't ended, as it has them itself: only it is asked, where it syncs, as
/// another one here may answer when it doesn't, or the other way round
async fn agents_on(key: &str, sync: &str) -> Result<Vec<Agent>, String> {
    let app = App::run_spare(Options { peers_dir: None, ..Options::new(spares(), UNLISTED.to_string()) }, &spares()).await?;
    app.add_peer(sync).await?;
    for _ in 0..10 {
        match app.caught_up().await? {
            Some(true) => return Ok(app.agents().await?.into_iter().filter(|a| a.runner == key && a.status != "ended").collect()),
            Some(false) => break,
            // not connected yet
            None => {}
        }
    }
    Err("it doesn't answer".to_string())
}

/// `waiting`: what it's at; `started`: whether an agent runs, and only its ticket is still to be written
async fn run(command: &str, args: &Args, waiting: &RefCell<String>, started: &Cell<bool>) -> Result<(), String> {
    let now = |what: String| *waiting.borrow_mut() = what;
    let tickets = Tickets::new(args.timeout, args.as_coordinator);
    let ticket = match &args.ticket {
        Some(t) => {
            now("reading the ticket".to_string());
            Some(tickets.show(t).await?)
        }
        None => None,
    };
    now("starting up".to_string());
    let mut opts = Options::new(spares(), UNLISTED.to_string());
    opts.as_coordinator = args.as_coordinator;
    let app = App::run_spare(opts, &spares()).await?;
    if matches!(command, "runners" | "ls") {
        now("catching up with the others".to_string());
        match app.caught_up().await? {
            Some(true) => {}
            Some(false) => eprintln!("ntwk-agents: the others here didn't answer in time: there may be more than this"),
            None => eprintln!("ntwk-agents: no runner is up here: this is what was known last"),
        }
        return if command == "ls" { ls(&app, args.json).await } else { runners(&app, args.json).await };
    }

    // nothing is written until someone is there to take it: else it would wait in this home, and
    // happen whenever a later command took that up
    now("no runner is up here (`ntwk-agents runner start`), so nothing was asked for".to_string());
    while app.caught_up().await?.is_none() {
        tokio::time::sleep(POLL).await;
    }

    match (command, args.name.as_deref()) {
        ("stop", Some(name)) => stop(&app, name, args, now).await,
        ("resume", Some(name)) => resume(&app, name, now).await,
        _ => {
            let runner = pick_runner(&app.runners().await?, args.runner.as_deref()).map_err(|e| format!("{e} (`ntwk-agents runners` lists them, --runner picks one)"))?;
            let name = args.name.clone().unwrap_or_else(|| name_for(args.kind.as_deref(), ticket.as_ref().map(|t| t.id.as_str()), &args.targets[0]));
            let mut new = Start {
                name: name.clone(),
                runner: runner.clone(),
                run: "claude-code".into(),
                repos: args.targets.clone(),
                prompt: args.prompt.clone(),
                // with a kind, that says, unless this does
                container: !args.host && args.kind.is_none(),
                no_container: args.host,
                reads: args.reads.clone(),
                kind: args.kind.clone().unwrap_or_default(),
                model: args.model.clone().unwrap_or_default(),
                ..Start::default()
            };
            if let Some(t) = &ticket {
                // all that could stop it from being handed over, before there's an agent
                t.run_by(app.writer())?;
                now("adding the runner to the ticket's project; no agent was asked for".to_string());
                if tickets.admit(t, &runner).await? {
                    eprintln!("ntwk-agents: the runner's key is now a member of {}, to sign for its agents", t.project);
                }
                (new.r#for, new.prompt) = (t.id.clone(), t.brief(&args.prompt, args.kind.is_some()));
            }
            let id = app.start_agent(&new).await?;
            now(format!("{name} was asked for, and its runner hasn't started it. It still may, and one in a container waits while there's no memory for it: `ntwk-agents stop {}` calls it off", &id[..12]));
            let a = until(&app, &id, |a| a.status == "running" || a.status == "ended").await?;
            match a.why.as_str() {
                _ if a.status == "running" && !a.kind.is_empty() && a.brief.is_empty() => {
                    return Err(format!("{name} is running, but without its kind, {}: its runner is from before there were any. `ntwk-agents stop {}` stops it", a.kind, &id[..12]));
                }
                _ if a.status == "running" => println!("{}", attach(&a)),
                // one that was over before this looked
                "exited 0" => println!("{}", describe(&a)),
                why => {
                    // the likeliest way to ask for a repo there isn't
                    let prompt = if why.contains(": no repo ") { ". (A prompt is one argument, in quotes, or goes after --)" } else { "" };
                    return Err(format!("{name} {}{prompt}", describe(&a)));
                }
            }
            if !a.workspace_note.is_empty() {
                eprintln!("ntwk-agents: {}", a.workspace_note);
            }
            // only now, so a ticket never says an agent has it that didn't start
            let writes = ticket.map(|t| t.handing_over(&id, &runner, args.as_coordinator)).unwrap_or_default();
            let left = |writes: &[&Write]| {
                let them: Vec<String> = writes.iter().map(|w| format!("  {w}")).collect();
                format!("{name} was started and runs, so don't ask for it again. But the ticket doesn't say all of it. Still to run:\n{}", them.join("\n"))
            };
            // one that fails doesn't keep the others from being written
            started.set(!writes.is_empty());
            let (mut unwritten, mut why) = (Vec::new(), Vec::new());
            for (i, w) in writes.iter().enumerate() {
                now(left(&unwritten.iter().copied().chain(&writes[i..]).collect::<Vec<_>>()));
                if let Err(e) = tickets.write(w).await {
                    unwritten.push(w);
                    why.push(e);
                }
            }
            if unwritten.is_empty() {
                return Ok(());
            }
            Err(format!("{}\n{}", why.join("\n"), left(&unwritten)))
        }
    }
}

/// Stop an agent, if it hasn't ended, and have its runner remove what it keeps of it. Work that would be lost stays, and
/// that's no failure: this can be asked again once it's pushed
async fn stop(app: &App, name: &str, args: &Args, now: impl Fn(String)) -> Result<(), String> {
    let mut a = to_stop(&app.agents().await?, name, args.force)?;
    if a.status != "ended" {
        now(format!("{} was asked to stop, and its runner hasn't said it has", a.name));
        if a.status != "stopping" {
            if let Err(e) = app.stop(&a.id).await {
                // it may have ended just now, which is what was wanted
                if !agent(app, &a.id).await?.is_some_and(|a| a.status == "ended") {
                    return Err(e);
                }
            }
        }
        a = until(app, &a.id, |a| a.status == "ended").await?;
    }
    if has_kept(&a) {
        now(format!("{} has ended ({}), and its runner was asked to remove its workspace, and hasn't answered", a.name, a.why));
        // answered: not by what it said the last time it was asked
        let before = a.cleans;
        app.clean(&a.id, args.force).await?;
        a = until(app, &a.id, |a| a.cleans > before && !a.clean.starts_with("asked")).await?;
    }
    println!("{}", describe(&a));
    if a.clean.starts_with("kept: couldn't") {
        return Err(format!("{}'s workspace wasn't removed", a.name));
    }
    if a.clean.starts_with("kept") {
        let signed = if args.as_coordinator { " --as coordinator" } else { "" };
        eprintln!("ntwk-agents: once that's pushed, `ntwk-agents stop{signed} {0}` removes it; `ntwk-agents stop{signed} --force {0}` does as it is", a.session);
    }
    Ok(())
}

async fn resume(app: &App, name: &str, now: impl Fn(String)) -> Result<(), String> {
    let a = match find(&app.agents().await?, name, |a| a.status == "crashed")? {
        Found::Fit(a) => a,
        Found::Unfit(a) => return Err(format!("{} hasn't crashed: {}", a.name, describe(&a))),
    };
    now(format!("{} was asked to go on, and its runner hasn't resumed it", a.name));
    if !a.resume {
        if let Err(e) = app.resume(&a.id).await {
            // its runner may have, just now
            if !agent(app, &a.id).await?.is_some_and(|a| a.status == "running") {
                return Err(e);
            }
        }
    }
    // running, or over again already
    let before = a.crashes;
    let a = until(app, &a.id, |a| a.status != "crashed" || a.crashes > before).await?;
    if a.status != "running" {
        return Err(format!("{} {}", a.name, describe(&a)));
    }
    println!("{}", attach(&a));
    Ok(())
}

async fn runners(app: &App, json: bool) -> Result<(), String> {
    let runners = app.runners().await?;
    if json {
        return print_json(&runners);
    }
    for r in runners {
        println!("{}  {}", r.name, &r.key[..16]);
    }
    Ok(())
}

/// An agent, as `ls` has it
fn row(a: &Agent) -> String {
    format!("{}  {:<16} {:<11} {}  {}", &a.id[..12], a.name, a.run, where_(a), describe(a))
}

async fn ls(app: &App, json: bool) -> Result<(), String> {
    let mut agents = app.agents().await?;
    let failing = failing_controllers();
    if json {
        agents.extend(failing.into_iter().map(failing::as_agent));
        return print_json(&agents);
    }
    for f in &failing {
        println!("{}", failing::describe(f));
    }
    for a in agents {
        println!("{}", row(&a));
    }
    Ok(())
}

fn print_json(v: &impl serde::Serialize) -> Result<(), String> {
    println!("{}", serde_json::to_string_pretty(v).map_err(|e| e.to_string())?);
    Ok(())
}

// ── what it says of an agent ────────────────────────────────────────────────

fn attach(a: &Agent) -> String {
    // where its runner said: tmux here may take another socket by itself
    let socket = if a.socket.is_empty() { String::new() } else { format!("-S {} ", a.socket) };
    format!("tmux {socket}attach -t {}", a.session)
}

pub fn now() -> u64 {
    std::time::SystemTime::UNIX_EPOCH.elapsed().map_or(0, |d| d.as_secs())
}

fn describe(a: &Agent) -> String {
    let mut d = match a.status.as_str() {
        "running" => {
            let doing = match a.activity.as_str() {
                "" => "running".to_string(),
                // on something else, if it says so
                "waiting" if a.note.starts_with("on ") => "waiting".to_string(),
                "waiting" => "waiting for you".to_string(),
                "silent" => format!("silent for {}m", (now().saturating_sub(a.since.unwrap_or(now()))) / 60),
                doing => doing.to_string(),
            };
            let note = if a.note.is_empty() { String::new() } else { format!("; {}", a.note) };
            let crashed = match a.crashes {
                0 => String::new(),
                n => format!("; crashed {n} time{}, last: {}", if n == 1 { "" } else { "s" }, a.crash),
            };
            format!("{doing}: {}{note}{crashed}", attach(a))
        }
        // its runner goes on with it by itself the first time
        "crashed" if a.crashes == 1 || a.resume => format!("crashed: {}; resuming", a.crash),
        "crashed" => format!("crashed {} times: {}; it waits for you to resume or stop it", a.crashes, a.crash),
        "ended" => format!("ended: {}", a.why),
        s => s.to_string(),
    };
    let place = if a.workspace.is_empty() { String::new() } else { format!("in {} on {}", a.workspace, a.branch) };
    match a.clean.as_str() {
        "" if place.is_empty() => {}
        "" => d.push_str(&format!("; {place}")),
        // (one that never began had none)
        "done" if place.is_empty() => {}
        "done" => d.push_str("; workspace removed"),
        c if c.starts_with("asked") => d.push_str("; removing its workspace"),
        c if place.is_empty() => d.push_str(&format!("; workspace {c}")),
        // (a runner from before this said with it how to force it)
        c => d.push_str(&format!("; workspace {}, {place}", c.split(" (/clean").next().unwrap_or(c))),
    }
    d
}

/// Where it works, and what for
fn where_(a: &Agent) -> String {
    let what_for = if a.r#for.is_empty() { String::new() } else { format!(" for {}", &a.r#for[..12]) };
    let names = a.repos.iter().map(|r| match Target::parse(r) {
        Ok(t) => {
            let from = match t.at {
                At::Base(b) => format!("@{b}"),
                At::Pull(n) => format!("#{n}"),
                At::Head if matches!(a.base.as_str(), "" | "HEAD") => String::new(),
                At::Head => format!("@{}", a.base),
            };
            t.name().to_string() + &from
        }
        Err(_) => r.clone(),
    });
    let place = if a.repos.is_empty() { a.dir.clone() } else { names.collect::<Vec<_>>().join(",") };
    let kind = match (a.kind.as_str(), a.brief.get(..12)) {
        ("", _) => String::new(),
        (kind, None) => format!(" as {kind}"),
        (kind, Some(brief)) => format!(" as {kind} (brief {brief})"),
    };
    place + if a.container { " in a container" } else { "" } + &kind + &what_for
}

// ── which one is meant ──────────────────────────────────────────────────────

/// The key of the runner of this name (or whose key starts so); with none asked for, the only one
fn pick_runner(runners: &[Runner], name: Option<&str>) -> Result<String, String> {
    let named: Vec<&Runner> = match name {
        Some(n) if runners.iter().any(|r| r.name == n) => runners.iter().filter(|r| r.name == n).collect(),
        Some(n) => runners.iter().filter(|r| !n.is_empty() && r.key.starts_with(n)).collect(),
        None => runners.iter().collect(),
    };
    // a runner that was renamed is there under each name, with one key
    let keys: std::collections::BTreeSet<&str> = named.iter().map(|r| r.key.as_str()).collect();
    match (keys.len(), name) {
        (1, _) => Ok(named[0].key.clone()),
        (0, Some(n)) => Err(format!("no runner {n}")),
        (0, None) => Err("no runner yet: start one with `ntwk-agents runner start`".to_string()),
        (_, Some(n)) => Err(format!("more than one runner {n}: name it by its key")),
        (_, None) => Err("more than one runner".to_string()),
    }
}

/// Whether a name is this agent's: its name, its session, or the start of an id it has or had
fn named(a: &Agent, name: &str) -> bool {
    a.name == name || (!name.is_empty() && a.session == name) || (name.len() >= 6 && (a.id.starts_with(name) || a.was.starts_with(name)))
}

async fn agent(app: &App, id: &str) -> Result<Option<Agent>, String> {
    Ok(app.agents().await?.into_iter().find(|a| a.id == id))
}

/// Wait until an agent is as wanted (the command's timeout ends it otherwise)
async fn until(app: &App, id: &str, wanted: impl Fn(&Agent) -> bool) -> Result<Agent, String> {
    loop {
        if let Some(a) = agent(app, id).await?.filter(&wanted) {
            return Ok(a);
        }
        tokio::time::sleep(POLL).await;
    }
}

#[derive(Debug)]
enum Found {
    /// the one the command can act on
    Fit(Agent),
    /// none it can act on, but this one has the name
    Unfit(Agent),
}

/// The agent a command means: by name, session, or the start of its id. Names may repeat, so if
/// more than one fits, this doesn't guess which to stop or resume
fn find(agents: &[Agent], name: &str, fits: impl Fn(&Agent) -> bool) -> Result<Found, String> {
    let these: Vec<&Agent> = agents.iter().filter(|a| named(a, name)).collect();
    let fit: Vec<&Agent> = these.iter().copied().filter(|a| fits(a)).collect();
    match (fit.as_slice(), these.as_slice()) {
        ([a], _) => Ok(Found::Fit((*a).clone())),
        ([], []) => Err(format!("no agent {name}")),
        // the likeliest to be meant: one that isn't over
        ([], _) => Ok(Found::Unfit((*these.iter().find(|a| a.status != "ended").unwrap_or(&these[0])).clone())),
        _ => Err(several(name, &fit)),
    }
}

fn several(name: &str, these: &[&Agent]) -> String {
    let ids: Vec<String> = these.iter().map(|a| format!("{} ({})", &a.id[..12], a.status)).collect();
    format!("more than one agent {name}: name it by its id, one of {}", ids.join(", "))
}

/// Whether an ended agent's runner has something of it still: its workspace, or its container's folder
fn has_kept(a: &Agent) -> bool {
    (!a.repos.is_empty() || a.container) && a.clean != "done"
}

/// The agent to stop: the one of that name that hasn't ended; else the one that has something left to remove. To lose its
/// work, it has to be the only one there ever was of that name: asked twice, a second `--force` would else take
/// what was kept of another
fn to_stop(agents: &[Agent], name: &str, force: bool) -> Result<Agent, String> {
    let all: Vec<&Agent> = agents.iter().filter(|a| named(a, name)).collect();
    if force && all.len() > 1 {
        return Err(several(name, &all));
    }
    match find(agents, name, |a| a.status != "ended")? {
        Found::Fit(a) => Ok(a),
        Found::Unfit(_) => find(agents, name, has_kept).map(|(Found::Fit(a) | Found::Unfit(a))| a),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn of_works_words_the_last_is_the_prompt_if_it_has_a_space_in_it() {
        for (args, targets, prompt) in [
            (&["theater"][..], &["theater"][..], ""),
            (&["theater", "fix the flake"], &["theater"], "fix the flake"),
            (&["theater@main", "~/src/wisp#12", "fix it"], &["theater@main", "~/src/wisp#12"], "fix it"),
            // not quoted: each is a target, and the runner has no such repo
            (&["theater", "fix", "it"], &["theater", "fix", "it"], ""),
            // after --, whatever it is
            (&["theater", "--", "fix"], &["theater"], "fix"),
            (&["theater", "--", "mind", "the", "--tests"], &["theater"], "mind the --tests"),
            (&["theater", "--tests are slow"], &["theater"], "--tests are slow"),
            (&["theater", "one\ntwo"], &["theater"], "one\ntwo"),
        ] {
            let a = parse("work", args).unwrap_or_else(|e| panic!("{args:?}: {e}"));
            assert_eq!((a.targets, a.prompt.as_str()), (targets.iter().map(|t| t.to_string()).collect(), prompt), "{args:?}");
        }
    }

    #[test]
    fn options_go_anywhere_before_the_end_of_them() {
        let options = [&["--read", "/data"][..], &["--read", "~/x"], &["--ticket", "t-3f9a2c"], &["--name", "x"], &["--runner", "r"], &["--kind", "builder"], &["--model", "opus"], &["--timeout", "5"], &["--as", "coordinator"]];
        for at in 0..=options.len() {
            let args = [options[..at].concat(), vec!["~/r@main"], options[at..].concat(), vec!["mind --read it"]].concat();
            let a = parse("work", &args).unwrap_or_else(|e| panic!("{args:?}: {e}"));
            let want = Args { as_coordinator: true, timeout: Duration::from_secs(5), json: false, force: false, name: Some("x".into()), kind: Some("builder".into()), ticket: Some("t-3f9a2c".into()), runner: Some("r".into()), reads: vec!["/data".into(), "~/x".into()], host: false, model: Some("opus".into()), targets: vec!["~/r@main".into()], prompt: "mind --read it".into() };
            assert_eq!(a, want, "{args:?}");
        }
        assert!(parse("work", &["--host", "r"]).unwrap().host);
        assert!(parse("ls", &["--json"]).unwrap().json);
        let a = parse("stop", &["x", "--force", "--as", "coordinator"]).unwrap();
        assert_eq!((a.name.as_deref(), a.force, a.as_coordinator), (Some("x"), true, true));
    }

    #[test]
    fn what_a_command_cannot_mean_is_refused_and_why_is_said() {
        for (command, args, says) in [
            ("work", &["--read", "/data", "--runner", "r"][..], "work: no <target>"),
            ("work", &["fix it"], "work: no <target>"),
            ("work", &["fix it", "theater"], "work: \"fix it\" is no target"),
            ("work", &["theater", "fix it", "--", "now"], "work: \"fix it\" is no target"),
            ("work", &[""], "work: \"\" is no repo's name"),
            ("work", &["src/one"], "work: src/one is a relative path, and the runner"),
            ("work", &["."], "work: . is a relative path"),
            ("work", &["~"], "work: ~ doesn't end in a repo's name"),
            ("work", &["~/a,~/b@main"], "work: ~/a,~/b@main has a comma in it"),
            ("work", &["theater@"], "work: theater@: after the @"),
            ("work", &["theater@-b"], "work: theater@-b: after the @"),
            ("work", &["theater#x"], "work: theater#x: after the #"),
            ("work", &["theater#0"], "work: theater#0: after the #"),
            ("work", &["-h"], "work: \"-h\" is no repo's name"),
            ("work", &["--read", "data", "r"], "data is a relative path"),
            ("work", &["--host", "--read", "/data", "r"], "--read is for an agent in a container"),
            ("work", &["--container", "r"], "work has no option --container"),
            ("work", &["--force", "r"], "work has no option --force"),
            // an option in the place of another's value: that one's is what's missing
            ("work", &["--read", "--ticket", "t-3f9a2c", "r"], "--read wants a value, not the option --ticket"),
            ("work", &["--as", "runner", "r"], "--as is coordinator, not runner"),
            ("stop", &[], "stop: no <name>"),
            ("stop", &["x", "y", "z"], "stop: only <name>, and not y z"),
            ("stop", &["x", "--timeout"], "--timeout wants a value"),
            ("stop", &["x", "--timeout", "0"], "--timeout is a number of seconds"),
            ("stop", &["x", "--host"], "stop has no option --host"),
            ("resume", &[], "resume: no <name>"),
            ("ls", &["x"], "ls: it takes no words, and not x"),
            ("ls", &["--runner", "r"], "ls has no option --runner"),
        ] {
            let e = parse(command, args).unwrap_err();
            assert!(e.starts_with(says), "{command} {args:?}: {e}");
        }
    }

    #[test]
    fn an_agent_that_is_not_named_is_called_by_its_kind_and_ticket_or_its_repo() {
        let t = Some("3f9a2c3f9a2c");
        assert_eq!(name_for(Some("builder"), t, "theater"), "builder-3f9a2c");
        assert_eq!(name_for(Some("builder"), None, "theater"), "builder");
        assert_eq!(name_for(None, t, "theater"), "t-3f9a2c");
        for target in ["theater", "theater@feature/x", "~/work/theater#12", "/src/theater/"] {
            assert_eq!(name_for(None, None, target), "theater", "{target}");
        }
    }

    #[test]
    fn an_agent_to_stop_is_the_one_still_there_and_one_to_lose_work_is_the_only_one() {
        let agent = |id: &str, status: &str, clean: &str| Agent { id: id.repeat(64), name: "x".into(), status: status.into(), clean: clean.into(), repos: vec!["r".into()], ..EMPTY };
        let (live, kept, gone) = (agent("a", "running", ""), agent("b", "ended", "kept: why"), agent("c", "ended", "done"));
        let id = |agents: &[&Agent], name: &str, force| to_stop(&agents.iter().map(|a| (*a).clone()).collect::<Vec<_>>(), name, force).map(|a| a.id[..1].to_string());
        assert_eq!(id(&[&kept, &live, &gone], "x", false).unwrap(), "a");
        assert_eq!(id(&[&gone, &kept], "x", false).unwrap(), "b");
        assert_eq!(id(&[&gone], "x", false).unwrap(), "c");
        assert!(id(&[&kept, &agent("d", "ended", "")], "x", false).unwrap_err().contains("more than one agent x"));
        for others in [&live, &gone] {
            let e = id(&[&kept, others], "x", true).unwrap_err();
            assert!(e.contains("bbbbbbbbbbbb (ended)"), "{e}");
            assert_eq!(id(&[&kept, others], "bbbbbb", true).unwrap(), "b");
        }
        assert_eq!(id(&[&kept], "x", true).unwrap(), "b");
    }

    const EMPTY: Agent = Agent {
        id: String::new(), was: String::new(), name: String::new(), author: String::new(), runner: String::new(), run: String::new(), dir: String::new(),
        prompt: String::new(), status: String::new(), session: String::new(), why: String::new(), activity: String::new(), note: String::new(), since: None,
        repos: Vec::new(), base: String::new(), workspace: String::new(), branch: String::new(), workspace_note: String::new(), r#for: String::new(),
        clean: String::new(), cleans: 0, container: false, reads: Vec::new(), model: String::new(), kind: String::new(), brief: String::new(),
        socket: String::new(), crashes: 0, crash: String::new(), resume: false,
    };
}
