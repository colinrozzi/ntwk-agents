//! One-shot commands, for scripts and other agents: `ntwk-agents ls`, `start`, `stop`, ...
//!
//! Each starts an app of its own, in a home no other process is using, unlisted and without its
//! actors' logs; catches up with the cores on this machine; does the one thing; and waits until the
//! runner has acted on it. stdout is the answer (a table or JSON, an attach line, why it ended),
//! stderr is everything else.

use std::cell::RefCell;
use std::process::ExitCode;
use std::time::Duration;

use ntwk_agents::{Agent, App, Options, Start, UNLISTED};

use crate::ticket::Tickets;
use crate::{attach, describe, failing, failing_controllers, home, named, pick_runner, repos_and_base, spares, there, where_, USAGE};

pub const COMMANDS: [&str; 8] = ["runners", "ls", "start", "run", "work", "resume", "stop", "clean"];

/// Where `work` works, as the usage has it
const REPOS: &str = "<repo>[,<repo>...][@<base>]";

const DEFAULT_TIMEOUT: Duration = Duration::from_secs(60);

/// Asked wrongly, and timed out (as timeout(1) says it)
const MISUSED: u8 = 2;
const TIMED_OUT: u8 = 124;

/// How often the app is asked again while waiting
const POLL: Duration = Duration::from_millis(100);

#[derive(Debug, PartialEq)]
struct Args {
    runner: Option<String>,
    ticket: Option<String>,
    /// signed by the agent that coordinates the others for you, not by you
    as_coordinator: bool,
    json: bool,
    /// start it in a container, where it may read these too
    container: bool,
    reads: Vec<String>,
    /// not in a container, though its kind may say so
    no_container: bool,
    /// its defaults and the start of its brief are from a folder of this name on the runner
    kind: Option<String>,
    model: Option<String>,
    timeout: Duration,
    /// the command's arguments; for start, run and work the third on is the prompt or command
    words: Vec<String>,
}

/// Options come before a prompt or command, which is taken as it is: `run x . cargo test --json`
/// is cargo's --json. `--` ends them, for a prompt that starts with one
fn parse(command: &str, args: &[&str]) -> Result<Args, String> {
    let starts = matches!(command, "start" | "run" | "work");
    let mut a = Args { runner: None, ticket: None, as_coordinator: false, json: false, container: false, reads: Vec::new(), no_container: false, kind: None, model: None, timeout: DEFAULT_TIMEOUT, words: Vec::new() };
    let mut it = args.iter();
    let mut options = true;
    while let Some(&arg) = it.next() {
        if !options || !arg.starts_with("--") {
            a.words.push(arg.to_string());
            options &= !(starts && a.words.len() > 2);
            continue;
        }
        let mut value = || match it.next() {
            Some(v) if v.starts_with("--") => Err(format!("{arg} wants a value, not the option {v}")),
            Some(v) => Ok(v.to_string()),
            None => Err(format!("{arg} wants a value")),
        };
        match arg {
            "--" => options = false,
            "--json" if matches!(command, "runners" | "ls") => a.json = true,
            "--runner" if starts => a.runner = Some(value()?),
            "--container" if starts => a.container = true,
            "--no-container" if command == "work" => a.no_container = true,
            "--kind" if command == "work" => a.kind = Some(value()?),
            "--model" if matches!(command, "start" | "work") => a.model = Some(value()?),
            "--read" if starts => a.reads.push(there(&value()?)?.to_string()),
            "--ticket" if command == "work" => a.ticket = Some(value()?),
            "--as" => match value()?.as_str() {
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
    let n = a.words.len();
    if let Some(wrong) = wrong_words(command, &a.words) {
        return Err(format!("{command}: {wrong}"));
    }
    if a.no_container && a.container {
        return Err("--container or --no-container, not both".to_string());
    }
    // a kind may have it in one
    if !a.reads.is_empty() && !a.container && (a.kind.is_none() || a.no_container) {
        return Err("--read is for an agent in a container (--container): elsewhere it can read what you can".to_string());
    }
    match command {
        // with what each word was taken for: one too many before these makes the name the place
        "work" => drop(repos_and_base(&a.words[1]).map_err(|e| format!("work: with the name {}, {REPOS} is {}: {e}", a.words[0], a.words[1]))?),
        "start" | "run" => drop(there(&a.words[1]).map_err(|e| format!("{command}: with the name {}, <dir> is {}: {e}", a.words[0], a.words[1]))?),
        _ => {}
    }
    // the runner splits a command on spaces, with no shell: say so rather than run something else
    if command == "run" && n > 3 && a.words[2..].iter().any(|w| w.is_empty() || w.contains(char::is_whitespace)) {
        return Err("run: a command is split on spaces, so an argument can't hold one: put it in a script".to_string());
    }
    Ok(a)
}

/// What's wrong with how many words a command was given, or which
fn wrong_words(command: &str, words: &[String]) -> Option<String> {
    let place = if command == "work" { REPOS } else { "<dir>" };
    match (command, words) {
        ("runners" | "ls", []) => None,
        ("runners" | "ls", _) => Some(format!("it takes no words, and not {}", words.join(" "))),
        (_, []) => Some("no <name>".to_string()),
        ("start" | "run" | "work", [name]) => Some(format!("no {place} after the name {name}")),
        ("run", [name, dir]) => Some(format!("no <command...> after {name} {dir}")),
        ("start" | "run" | "work", _) | (_, [_]) => None,
        ("clean", [_, force]) if force == "force" => None,
        ("clean", [_, rest @ ..]) => Some(format!("after the name, only force, not {}", rest.join(" "))),
        (_, [_, rest @ ..]) => Some(format!("only <name>, and not {}", rest.join(" "))),
    }
}

/// How a command is used: its own lines of the usage
fn usage(command: &str) -> String {
    let own: Vec<String> = USAGE.lines().map(str::trim).filter(|l| l.split(' ').next() == Some(command)).map(|l| format!("  ntwk-agents {l}")).collect();
    format!("usage:\n{}\noptions go before the name, in any order; `ntwk-agents help` lists them", own.join("\n"))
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
    match tokio::time::timeout(args.timeout, run(command, &args, &waiting)).await {
        Ok(Ok(())) => ExitCode::SUCCESS,
        Ok(Err(e)) => {
            eprintln!("ntwk-agents: {e}");
            ExitCode::FAILURE
        }
        Err(_) => {
            eprintln!("ntwk-agents: timed out after {}s: {}", args.timeout.as_secs(), waiting.borrow());
            ExitCode::from(TIMED_OUT)
        }
    }
}

async fn run(command: &str, args: &Args, waiting: &RefCell<String>) -> Result<(), String> {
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
    let mut opts = Options::new(home("cli"), UNLISTED.to_string());
    opts.as_coordinator = args.as_coordinator;
    let app = App::run_spare(opts, false, &spares(), false).await?;
    if matches!(command, "runners" | "ls") {
        now("catching up with the others".to_string());
        match app.caught_up().await? {
            Some(true) => {}
            Some(false) => eprintln!("ntwk-agents: the others here didn't answer in time: there may be more than this"),
            None => eprintln!("ntwk-agents: no runner or terminal is up here: this is what was known last"),
        }
        return if command == "ls" { ls(&app, args.json).await } else { runners(&app, args.json).await };
    }

    // nothing is written until someone is there to take it: else it would wait in this home, and
    // happen whenever a later command took that up
    now("no runner is up here (`ntwk-agents runner`), so nothing was asked for".to_string());
    while app.caught_up().await?.is_none() {
        tokio::time::sleep(POLL).await;
    }

    let name = args.words[0].as_str();
    match command {
        "stop" => {
            let a = match find(&app.agents().await?, name, |a| a.status != "ended")? {
                Found::Fit(a) => a,
                Found::Unfit(a) => {
                    println!("{}", describe(&a));
                    return Ok(());
                }
            };
            now(format!("{} was asked to stop, and its runner hasn't said it has", a.name));
            if a.status != "stopping" {
                if let Err(e) = app.stop(&a.id).await {
                    // it may have ended just now, which is what was wanted
                    if !agent(&app, &a.id).await?.is_some_and(|a| a.status == "ended") {
                        return Err(e);
                    }
                }
            }
            let a = until(&app, &a.id, |a| a.status == "ended").await?;
            println!("{}", describe(&a));
            Ok(())
        }
        "resume" => {
            let a = match find(&app.agents().await?, name, |a| a.status == "crashed")? {
                Found::Fit(a) => a,
                Found::Unfit(a) => return Err(format!("{} hasn't crashed: {}", a.name, describe(&a))),
            };
            now(format!("{} was asked to go on, and its runner hasn't resumed it", a.name));
            if !a.resume {
                if let Err(e) = app.resume(&a.id).await {
                    // its runner may have, just now
                    if !agent(&app, &a.id).await?.is_some_and(|a| a.status == "running") {
                        return Err(e);
                    }
                }
            }
            // running, or over again already
            let before = a.crashes;
            let a = until(&app, &a.id, |a| a.status != "crashed" || a.crashes > before).await?;
            if a.status != "running" {
                return Err(format!("{} {}", a.name, describe(&a)));
            }
            println!("{}", attach(&a));
            Ok(())
        }
        "clean" => {
            // what there is to remove: its workspace, or its container's folder
            let empty = |a: &Agent| a.repos.is_empty() && !a.container;
            let a = match find(&app.agents().await?, name, |a| a.status == "ended" && !empty(a) && a.clean != "done")? {
                Found::Fit(a) => a,
                Found::Unfit(a) if a.clean == "done" => {
                    println!("workspace removed");
                    return Ok(());
                }
                Found::Unfit(a) if empty(&a) => return Err(format!("{} has no workspace", a.name)),
                Found::Unfit(a) => return Err(format!("{} is {}: stop it first", a.name, a.status)),
            };
            now(format!("{}'s runner was asked to remove its workspace, and hasn't answered", a.name));
            app.clean(&a.id, args.words.len() == 2).await?;
            // answered: not by what it said the last time it was asked
            let before = a.cleans;
            let a = until(&app, &a.id, |a| a.cleans > before && !a.clean.starts_with("asked")).await?;
            if a.clean != "done" {
                return Err(format!("{}'s workspace {}", a.name, a.clean));
            }
            println!("workspace removed");
            Ok(())
        }
        _ => {
            let runner = pick_runner(&app.runners().await?, args.runner.as_deref()).map_err(|e| format!("{e} (`ntwk-agents runners` lists them, --runner picks one)"))?;
            let (place, prompt) = (args.words[1].as_str(), args.words[2..].join(" "));
            let new = Start { name: name.into(), runner: runner.clone(), run: "claude-code".into(), prompt: prompt.clone(), container: args.container, reads: args.reads.clone(), no_container: args.no_container, kind: args.kind.clone().unwrap_or_default(), model: args.model.clone().unwrap_or_default(), ..Start::default() };
            let id = match command {
                "work" => {
                    let (repos, base) = repos_and_base(place)?;
                    let new = Start { repos, base: base.into(), ..new };
                    match &ticket {
                        Some(t) => {
                            // all that could stop it from being handed over, before there's an agent
                            t.run_by(app.writer())?;
                            now("adding the runner to the ticket's project; no agent was asked for".to_string());
                            if tickets.admit(t, &runner).await? {
                                eprintln!("ntwk-agents: the runner's key is now a member of {}, to sign for its agents", t.project);
                            }
                            app.start_agent(&Start { r#for: t.id.clone(), prompt: t.brief(&prompt, args.kind.is_some()), ..new }).await?
                        }
                        None => app.start_agent(&new).await?,
                    }
                }
                "run" => app.start_agent(&Start { run: "command".into(), dir: there(place)?.into(), ..new }).await?,
                _ => app.start_agent(&Start { dir: there(place)?.into(), ..new }).await?,
            };
            now(format!("{name} was asked for, and its runner hasn't started it. It still may, and one in a container waits while there's no memory for it: `ntwk-agents stop {}` calls it off", &id[..12]));
            let a = until(&app, &id, |a| a.status == "running" || a.status == "ended").await?;
            match a.why.as_str() {
                _ if a.status == "running" && !a.kind.is_empty() && a.brief.is_empty() => {
                    return Err(format!("{name} is running, but without its kind, {}: its runner is from before there were any. `ntwk-agents stop {}` stops it", a.kind, &id[..12]));
                }
                _ if a.status == "running" => println!("{}", attach(&a)),
                // a command that was over before this looked
                "exited 0" => println!("{}", describe(&a)),
                _ => return Err(format!("{name} {}", describe(&a))),
            }
            // only now, so a ticket never says an agent has it that didn't start
            let writes = ticket.map(|t| t.handing_over(&id, &runner, args.as_coordinator)).unwrap_or_default();
            for (i, w) in writes.iter().enumerate() {
                let left: Vec<String> = writes[i..].iter().map(|w| format!("  {w}")).collect();
                let left = format!("{name} was started, but the ticket doesn't say all of it. Still to run:\n{}", left.join("\n"));
                now(left.clone());
                tickets.write(w).await.map_err(|e| format!("{e}\n{left}"))?;
            }
            Ok(())
        }
    }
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

/// What `ls --json` lists
#[derive(serde::Serialize)]
#[serde(untagged)]
enum Row<'a> {
    Agent(&'a Agent),
    Failing(&'a failing::Failing),
}

async fn ls(app: &App, json: bool) -> Result<(), String> {
    let agents = app.agents().await?;
    let failing = failing_controllers();
    if json {
        // after the agents, as an element with no `id`: what reads the list goes on working
        return print_json(&agents.iter().map(Row::Agent).chain(failing.iter().map(Row::Failing)).collect::<Vec<_>>());
    }
    for f in &failing {
        println!("{}", failing::describe(f));
    }
    for a in agents {
        println!("{}  {:<16} {:<11} {}  {}", &a.id[..12], a.name, a.run, where_(&a), describe(&a));
    }
    Ok(())
}

fn print_json(v: &impl serde::Serialize) -> Result<(), String> {
    println!("{}", serde_json::to_string_pretty(v).map_err(|e| e.to_string())?);
    Ok(())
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
/// more than one fits, this doesn't guess which to stop or clean
fn find(agents: &[Agent], name: &str, fits: impl Fn(&Agent) -> bool) -> Result<Found, String> {
    let these: Vec<&Agent> = agents.iter().filter(|a| named(a, name)).collect();
    let fit: Vec<&Agent> = these.iter().copied().filter(|a| fits(a)).collect();
    match (fit.as_slice(), these.as_slice()) {
        ([a], _) => Ok(Found::Fit((*a).clone())),
        ([], []) => Err(format!("no agent {name}")),
        // the likeliest to be meant: one that isn't over
        ([], _) => Ok(Found::Unfit((*these.iter().find(|a| a.status != "ended").unwrap_or(&these[0])).clone())),
        _ => {
            let ids: Vec<&str> = fit.iter().map(|a| &a.id[..12]).collect();
            Err(format!("more than one agent {name}: name it by its id, one of {}", ids.join(", ")))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn words(a: &Args) -> Vec<&str> {
        a.words.iter().map(|w| w.as_str()).collect()
    }

    #[test]
    fn options_go_before_a_prompt_or_command_which_keeps_its_own() {
        let a = parse("run", &["--runner", "r", "x", "--timeout", "5", "/w", "cargo", "test", "--json", "--timeout"]).unwrap();
        assert_eq!((a.runner.as_deref(), a.timeout, a.json), (Some("r"), Duration::from_secs(5), false));
        assert_eq!(words(&a), ["x", "/w", "cargo", "test", "--json", "--timeout"]);
        assert_eq!(words(&parse("start", &["x", "/w", "--", "--runner is broken"]).unwrap()), ["x", "/w", "--runner is broken"]);
        assert!(parse("ls", &["--json"]).unwrap().json);
        let a = parse("start", &["--container", "--read", "/data", "--read", "~/x", "x", "/w", "see", "--read", "it"]).unwrap();
        assert_eq!((a.container, a.reads.join(" ")), (true, "/data ~/x".to_string()));
        assert_eq!(words(&a), ["x", "/w", "see", "--read", "it"]);
        let a = parse("work", &["--ticket", "t-3f9a2c", "x", "~/r", "see", "--ticket"]).unwrap();
        assert_eq!((a.ticket.as_deref(), words(&a)), (Some("t-3f9a2c"), vec!["x", "~/r", "see", "--ticket"]));
        let a = parse("work", &["--kind", "reviewer", "--read", "/data", "--model", "opus", "x", "~/r", "review"]).unwrap();
        assert_eq!((a.kind.as_deref(), a.model.as_deref(), a.reads.join(" "), a.container), (Some("reviewer"), Some("opus"), "/data".to_string(), false), "its kind may have it in a container");
        for (command, args) in [("ls", vec![]), ("stop", vec!["x"]), ("clean", vec!["x", "force"]), ("work", vec!["x", "~/r", "see", "--as", "it is"])] {
            let all = [vec!["--as", "coordinator"], args.clone()].concat();
            let a = parse(command, &all).unwrap();
            assert_eq!((a.as_coordinator, words(&a)), (true, args), "{command}");
        }
    }

    #[test]
    fn options_go_before_the_name_in_any_order() {
        let options = [&["--container"][..], &["--read", "/data"], &["--ticket", "t-3f9a2c"], &["--runner", "r"], &["--timeout", "5"], &["--as", "coordinator"]];
        // each order: the last of `left` put at each place of the orders of the others
        fn orders<'a>(left: &[&'a [&'a str]]) -> Vec<Vec<&'a [&'a str]>> {
            let Some((last, others)) = left.split_last() else { return vec![Vec::new()] };
            orders(others).iter().flat_map(|o| (0..=o.len()).map(|at| { let mut o = o.clone(); o.insert(at, *last); o })).collect()
        }
        let all = orders(&options);
        assert_eq!(all.len(), 720);
        for o in all {
            let args = [o.concat(), vec!["x", "~/r@main", "mind", "--read", "it"]].concat();
            let a = parse("work", &args).unwrap_or_else(|e| panic!("{args:?}: {e}"));
            assert_eq!((a.container, a.reads.join(" ").as_str(), a.ticket.as_deref(), a.runner.as_deref(), a.timeout, a.as_coordinator), (true, "/data", Some("t-3f9a2c"), Some("r"), Duration::from_secs(5), true), "{args:?}");
            assert_eq!(words(&a), ["x", "~/r@main", "mind", "--read", "it"], "{args:?}");
        }
    }

    #[test]
    fn what_is_wrong_is_said() {
        for (command, args, says) in [
            ("work", vec!["--container", "--read", "/data", "--runner", "r"], "work: no <name>"),
            ("work", vec!["--container", "--read", "/data", "x"], "work: no <repo>[,<repo>...][@<base>] after the name x"),
            ("start", vec!["x"], "start: no <dir> after the name x"),
            ("run", vec!["x", "/w"], "run: no <command...> after x /w"),
            ("stop", vec![], "stop: no <name>"),
            ("stop", vec!["x", "y", "z"], "stop: only <name>, and not y z"),
            ("ls", vec!["x"], "ls: it takes no words, and not x"),
            ("clean", vec!["x", "farce"], "clean: after the name, only force, not farce"),
            // an option in the place of another's value: that one's is what's missing
            ("work", vec!["--container", "--read", "--ticket", "t-3f9a2c", "x", "~/r"], "--read wants a value, not the option --ticket"),
            ("work", vec!["--runner", "--timeout", "5", "x", "~/r"], "--runner wants a value, not the option --timeout"),
            ("stop", vec!["x", "--timeout"], "--timeout wants a value"),
            // two folders for one --read: the second is the name, so the name is the repo
            ("work", vec!["--container", "--read", "/a", "/b", "--runner", "r", "x", "~/r"], "work: with the name /b, <repo>[,<repo>...][@<base>] is x: x is a relative path"),
            ("start", vec!["x", "w"], "start: with the name x, <dir> is w: w is a relative path"),
        ] {
            let e = parse(command, &args).unwrap_err();
            assert!(e.starts_with(says), "{command} {args:?}: {e}");
        }
    }

    #[test]
    fn what_a_command_cannot_mean_is_refused() {
        for (command, args) in [
            ("ls", vec!["x"]),
            ("ls", vec!["--runner", "r"]),
            ("start", vec!["x"]),
            ("start", vec!["x", "/w", "--jsn", "hello"]),
            ("run", vec!["x", "/w"]),
            ("run", vec!["x", "/w", "sh", "-c", "echo hi"]),
            ("start", vec!["--ticket", "t-3f9a2c", "x", "/w"]),
            ("work", vec!["--ticket", "t-3f9a2c", "x"]),
            ("stop", vec![]),
            ("stop", vec!["x", "--timeout"]),
            ("stop", vec!["x", "--timeout", "0"]),
            ("clean", vec!["x", "farce"]),
            ("start", vec!["--read", "/data", "x", "/w"]),
            ("start", vec!["--container", "--read", "data", "x", "/w"]),
            ("start", vec!["--kind", "builder", "x", "/w"]),
            ("run", vec!["--model", "opus", "x", "/w", "true"]),
            ("work", vec!["--container", "--no-container", "x", "~/r"]),
            ("work", vec!["--kind", "builder", "--no-container", "--read", "/data", "x", "~/r"]),
            ("stop", vec!["--container", "x"]),
            ("resume", vec![]),
            ("start", vec!["--as", "runner", "x", "/w"]),
            ("stop", vec!["x", "--as"]),
        ] {
            assert!(parse(command, &args).is_err(), "{command} {args:?}");
        }
        assert!(parse("run", &["x", "/w", "cargo test"]).is_ok(), "a whole command in one argument");
    }
}
