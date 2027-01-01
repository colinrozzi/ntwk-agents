//! `ntwk-agents`: start and manage coding agents on ntwk. The runtime and what runs in it:
//! src/runtime.rs.
//!
//!   ntwk-agents runner [--name <name>] [--workspaces <dir>] [--socket <path>]
//!                                         run the agents started on this runner, in tmux; their
//!                                         workspaces go in <dir>, else beside their repos, in .agents
//!   ntwk-agents controller [--cleanup on|off] [--as coordinator] [--give-up <failures>]
//!                                         do what follows from an event, by rules: an agent whose ticket is done is
//!                                         stopped, and its workspace cleaned. If it can't, `ls` says so, and it
//!                                         ends after a while (failing.rs)
//!   ntwk-agents                           start, list and stop agents, in this terminal
//!   ntwk-agents <command> ...             do one thing, and exit once a runner has (oneshot.rs)
//!   ntwk-agents migrate <old home>...     move agents from the format before this one (migrate.rs)
//!
//! Each keeps its node in `$NTWK_AGENTS_HOME`, or `~/.local/share/ntwk-agents/<runner|controller|cli>`. A home
//! is one process's at a time (it's locked), so each command, and a second terminal, takes a free
//! one in `spare/` there. Each signs with your key (`$NTWK_KEYS`, or `~/.local/share/ntwk/keys`);
//! a runner writes what became of its agents with its own key there, `ntwk-runner`. The cores on
//! this machine list themselves in `$NTWK_PEERS/agents` and find each other there, and as they hold
//! the same key they sync every agent: one started here shows up at the runner, and its status back
//! here.

mod failing;
mod oneshot;
mod ticket;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::Duration;

use ntwk_agents::{Agent, App, ControllerOptions, Options, Runner, RunnerOptions, Standing, Start, UNLISTED};
use tokio::io::{AsyncBufReadExt, BufReader};

const USAGE: &str = "usage: ntwk-agents runner [--name <name>] [--workspaces <dir>] [--socket <path>]
                                             --socket: tmux's, else $XDG_RUNTIME_DIR/tmux-<uid>/default.
                                             What it makes containers with: ~/.config/ntwk-agents/runner.toml
       ntwk-agents controller [--cleanup on|off] [--as coordinator] [--give-up <failures>]
                                             stops an agent once its ticket is done, and cleans its
                                             workspace (kept, and said on the ticket, if that loses work);
                                             --cleanup off: doesn't (on); --as coordinator: for the agents
                                             the coordinator started, not yours; --give-up: if it can't
                                             do that, it exits 1 after this many times in a row, half a
                                             minute apart (10)
       ntwk-agents                         the terminal
       ntwk-agents migrate [--dry-run] <old home>...
                                           move agents of the old format to this one
       ntwk-agents <command> [options]     one command, waiting until a runner has done it:
         runners [--json]
         ls [--json]
         start [--runner <runner>] <name> <dir> [prompt...]
         run [--runner <runner>] <name> <dir> <command...>
         work [--runner <runner>] [--kind <kind>] <name> <repo>[,<repo>...][@<base>] [prompt...]
         work --ticket <ticket> [--runner <runner>] [--kind <kind>] <name> <repo>[,<repo>...][@<base>] [prompt...]
                                             a ticket of ntwk-tickets as its brief, with the prompt
         resume <name>                       one that crashed: the first time its runner does it
         stop <name>
         clean <name> [force]
       with [--kind <kind>], work goes by ~/.config/ntwk-agents/kinds/<kind>/ on the runner's machine: its
       brief.md comes before the ticket and the prompt, and its kind.toml has defaults for --container
       (or [--no-container]), --read and --model
       with [--model <model>], start and work have Claude Code use that, as its own --model does
       start, run and work with [--container] run it in a container of its own, with limits, and there
       with [--read <dir>], any number of times, it may read that folder too
       each with [--as coordinator]: signed by the agent that coordinates the others for you, with
       a key of its own; only whoever started an agent stops or cleans it
       each with [--timeout <seconds>] (60). Options go before the name, in any order. <name> may
       also be an agent's session, or the start of its id. <dir> and <repo> are paths on the
       runner's machine: from / or, for its home, ~/. Exits 0 when done, 1 if it failed,
       2 if it was asked wrongly, 124 if it timed out";

fn home(front: &str) -> PathBuf {
    if let Some(h) = std::env::var_os("NTWK_AGENTS_HOME") {
        return PathBuf::from(h);
    }
    let base = std::env::var_os("HOME").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("."));
    base.join(".local/share/ntwk-agents").join(front)
}

/// Where the homes are for front ends that find theirs in use, and for one-shot commands
fn spares() -> PathBuf {
    match std::env::var_os("NTWK_AGENTS_HOME") {
        Some(h) => PathBuf::from(h).join("spare"),
        None => home("spare"),
    }
}

/// This machine's short name
fn hostname() -> String {
    std::process::Command::new("hostname")
        .arg("-s")
        .output()
        .ok()
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .filter(|h| !h.is_empty())
        .unwrap_or_else(|| "runner".to_string())
}

#[tokio::main]
async fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let args: Vec<&str> = args.iter().map(|a| a.as_str()).collect();
    let r = match args.as_slice() {
        [] | ["cli"] => cli().await,
        ["runner", rest @ ..] => match runner_args(rest) {
            Ok(options) => runner(options).await,
            Err(e) => Err(e),
        },
        ["controller", rest @ ..] => match controller_args(rest) {
            Ok((options, as_coordinator, give_up)) => controller(options, as_coordinator, give_up).await,
            Err(e) => Err(e),
        },
        ["migrate", rest @ ..] => migrate(rest).await,
        [command, rest @ ..] if oneshot::COMMANDS.contains(command) => return oneshot::main(command, rest).await,
        ["help" | "--help" | "-h", ..] => {
            println!("{USAGE}");
            Ok(())
        }
        [other, ..] => {
            eprintln!("ntwk-agents: no command {other}\n{USAGE}");
            return ExitCode::FAILURE;
        }
    };
    match r {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("ntwk-agents: {e}");
            ExitCode::FAILURE
        }
    }
}

// ── the runner ──────────────────────────────────────────────────────────────

async fn runner(options: RunnerOptions) -> Result<(), String> {
    let name = options.name.clone();
    let mut opts = Options::new(home("runner"), ntwk_syncer::free_address()?);
    opts.runner = Some(options);
    let app = App::run(opts).await?;
    println!("ntwk-agents runner {name}: running the agents started on it, in tmux (`tmux ls`)");
    println!("  data in {}; ctrl-c to stop (its agents keep running)", home("runner").display());
    tokio::signal::ctrl_c().await.map_err(|e| e.to_string())?;
    println!();
    drop(app);
    Ok(())
}

// ── the controller ──────────────────────────────────────────────────────────

/// How many times in a row it may fail, half a minute apart, before it gives up: about five minutes
const GIVE_UP: u32 = 10;

/// Its options, whether it signs as the coordinator, and when it gives up
fn controller_args(args: &[&str]) -> Result<(ControllerOptions, bool, u32), String> {
    let mut give_up = GIVE_UP;
    let (mut o, mut as_coordinator) = (ControllerOptions { tickets: ticket::program().to_string_lossy().into_owned(), cleanup: true }, false);
    for pair in args.chunks(2) {
        match pair {
            ["--cleanup", on @ ("on" | "off")] => o.cleanup = *on == "on",
            ["--cleanup", ..] => return Err(format!("--cleanup is on or off\n{USAGE}")),
            ["--as", "coordinator"] => as_coordinator = true,
            ["--give-up", n] => give_up = n.parse().ok().filter(|n| *n > 0).ok_or(format!("--give-up is a number of failures, not {n}\n{USAGE}"))?,
            _ => return Err(format!("controller has no option {}\n{USAGE}", pair.join(" "))),
        }
    }
    Ok((o, as_coordinator, give_up))
}

/// The controllers, by their homes' names: one for each that agents are started by, as both may be up
const CONTROLLERS: [&str; 2] = ["controller", "controller-coordinator"];

/// The controllers of this machine that can't do their job
fn failing_controllers() -> Vec<failing::Failing> {
    let mut homes = CONTROLLERS.map(home).to_vec();
    // $NTWK_AGENTS_HOME is either's
    homes.dedup();
    homes.iter().filter_map(|h| failing::read(h)).collect()
}

async fn controller(options: ControllerOptions, as_coordinator: bool, give_up: u32) -> Result<(), String> {
    let name = CONTROLLERS[as_coordinator as usize];
    let home = home(name);
    match run_controller(options, as_coordinator, give_up, name, &home).await {
        Ok(None) => Ok(()),
        Ok(Some(why)) => Err(why),
        // there's no controller to ask how it stands, when its node doesn't start, say. If that's because another
        // has this home, that one puts it right within a second
        Err(e) => {
            note_standing(&home, name, &Standing { works: false, failures: 1, error: e.clone() });
            Err(e)
        }
    }
}

/// Have `ls` tell how a controller stands
fn note_standing(home: &Path, name: &str, is: &Standing) {
    if let Err(e) = failing::write(home, name, now(), is) {
        eprintln!("ntwk-agents controller: `ls` can't tell how it stands: {e}");
    }
}

/// Run it until ctrl-c (none), or until it gives up: why, which `ls` has by then. An error: the app didn't start, or
/// has stopped
async fn run_controller(options: ControllerOptions, as_coordinator: bool, give_up: u32, name: &str, home: &Path) -> Result<Option<String>, String> {
    // unlisted: a command that finds only this up should say that no runner is
    let app = App::run(Options { controller: Some(options), as_coordinator, ..Options::new(home, UNLISTED.to_string()) }).await?;
    println!("ntwk-agents controller: for the agents that {} started", &app.writer()[..16]);
    println!("  data in {}; ctrl-c to stop", home.display());
    let over = async {
        // the root starts its actors again if they end: it's over only if it can't
        let mut misses = 0;
        while misses < 5 {
            tokio::time::sleep(Duration::from_secs(1)).await;
            misses = if app.core().await.is_ok() { 0 } else { misses + 1 };
            // no answer: it's being started again
            let Ok(is) = app.controller_standing().await else { continue };
            note_standing(home, name, &is);
            if is.failures >= give_up {
                return Ok(Some(format!("the controller gives up, as it failed {} times in a row: {}", is.failures, is.error)));
            }
        }
        Err("the app has stopped".to_string())
    };
    tokio::select! {
        r = tokio::signal::ctrl_c() => r.map(|()| None).map_err(|e| e.to_string()),
        // whoever keeps it up can start it again
        r = over => r,
    }
}

/// Move the agents of old homes to this machine's: the runner's, or the terminal's if this machine has never
/// been a runner
async fn migrate(args: &[&str]) -> Result<(), String> {
    let (dry, from): (Vec<&str>, Vec<&str>) = args.iter().partition(|a| **a == "--dry-run");
    if let Some(o) = from.iter().find(|f| f.starts_with('-')) {
        return Err(format!("migrate has no option {o}\n{USAGE}"));
    }
    if from.is_empty() {
        return Err(format!("migrate: no <old home>\n{USAGE}"));
    }
    let from: Vec<PathBuf> = from.iter().map(PathBuf::from).collect();
    let keys = Options::new("", String::new()).keys;
    let to = home(if keys.join("ntwk-runner.key").exists() { "runner" } else { "cli" });
    print!("{}", ntwk_agents::migrate::migrate(&from, &to, &keys, !dry.is_empty()).await?);
    Ok(())
}

// ── the terminal ────────────────────────────────────────────────────────────

const HELP: &str = "  /runners                          the runners you have
  /use <runner>                     start agents on this runner
  /start <name> <dir> [prompt...]   start Claude Code in <dir>, with a first message
  /run <name> <dir> <command...>    start any command in <dir>
  /work <name> <repo>[,<repo>...][@<base>] [prompt...]
                                    start Claude Code in a workspace of its own: a worktree of
                                    each repo from <base> (else its HEAD), on branch agent/...
  /ls                               your agents
                                    /start, /run and /work with --container before the name run it
                                    in a container of its own, with limits, and there with
                                    --read <dir> it may read that folder too
  /resume <name>                    go on with an agent that crashed
  /attach <name>                    how to get into an agent
  /stop <name>                      stop an agent
  /clean <name> [force]             remove a stopped agent's workspace (kept if that would lose
                                    work, unless forced)
  /status                           runners, agents and peers
  /quit
<dir> and <repo> are on the runner's machine: full paths, or from its home, ~/";

struct Cli {
    app: App,
    runner: Option<String>,
    seen: BTreeMap<String, String>,
}

async fn cli() -> Result<(), String> {
    let app = run_cli().await?;
    println!("ntwk agents. You are {}. /help for commands.", &app.key()[..16]);
    let mut cli = Cli { app, runner: None, seen: BTreeMap::new() };
    let mut lines = BufReader::new(tokio::io::stdin()).lines();
    let mut every = tokio::time::interval(Duration::from_secs(1));
    loop {
        tokio::select! {
            _ = every.tick() => cli.changes().await,
            input = lines.next_line() => {
                let Ok(Some(input)) = input else { break };
                let input = input.trim();
                if input.is_empty() {
                    continue;
                }
                match cli.command(input).await {
                    Ok(true) => break,
                    Ok(false) => {}
                    Err(e) => println!("  ! {e}"),
                }
            }
        }
    }
    Ok(())
}

async fn run_cli() -> Result<App, String> {
    App::run_spare(Options::new(home("cli"), ntwk_syncer::free_address()?), true, &spares(), true).await
}

fn attach(a: &Agent) -> String {
    // where its runner said: tmux here may take another socket by itself
    let socket = if a.socket.is_empty() { String::new() } else { format!("-S {} ", a.socket) };
    format!("tmux {socket}attach -t {}", a.session)
}

fn now() -> u64 {
    std::time::SystemTime::UNIX_EPOCH.elapsed().map_or(0, |d| d.as_secs())
}

/// Whether a name is this agent's: its name, its session, or the start of an id it has or had
fn named(a: &Agent, name: &str) -> bool {
    a.name == name || (!name.is_empty() && a.session == name) || (name.len() >= 6 && (a.id.starts_with(name) || a.was.starts_with(name)))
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
    if !a.workspace.is_empty() {
        d.push_str(&match a.clean.as_str() {
            "done" => "; workspace removed".to_string(),
            "" => format!("; in {} on {}", a.workspace, a.branch),
            c if c.starts_with("asked") => "; removing its workspace".to_string(),
            c => format!("; workspace {}", c),
        });
    }
    d
}

/// Where it works, and what for
fn where_(a: &Agent) -> String {
    let what_for = if a.r#for.is_empty() { String::new() } else { format!(" for {}", &a.r#for[..12]) };
    let place = if a.repos.is_empty() {
        a.dir.clone()
    } else {
        let names: Vec<&str> = a.repos.iter().map(|r| r.rsplit('/').next().unwrap_or(r)).collect();
        format!("{}@{}", names.join(","), if a.base.is_empty() { "HEAD" } else { &a.base })
    };
    let kind = match (a.kind.as_str(), a.brief.get(..12)) {
        ("", _) => String::new(),
        (kind, None) => format!(" as {kind}"),
        (kind, Some(brief)) => format!(" as {kind} (brief {brief})"),
    };
    place + if a.container { " in a container" } else { "" } + &kind + &what_for
}

fn runner_args(args: &[&str]) -> Result<RunnerOptions, String> {
    let mut o = RunnerOptions { name: hostname(), home: std::env::var_os("HOME").map(PathBuf::from), ..RunnerOptions::default() };
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match (*a, it.next()) {
            ("--name", Some(n)) => o.name = n.to_string(),
            ("--workspaces", Some(w)) => o.workspaces = Some(PathBuf::from(full(w)?)),
            ("--socket", Some(s)) => o.socket = Some(full(s)?),
            ("--github-token", _) => return Err("--github-token is now github-token in ~/.config/ntwk-agents/runner.toml: README.md, Containers".to_string()),
            (o @ ("--name" | "--workspaces" | "--socket"), None) => return Err(format!("{o} wants a value\n{USAGE}")),
            (o, _) => return Err(format!("runner has no option {o}\n{USAGE}")),
        }
    }
    Ok(o)
}

/// A path on the runner's machine, which may not be this one: a full path, or one from its home,
/// `~/`, which the runner expands. A relative one would be from a folder here, so it's refused
fn there(path: &str) -> Result<&str, String> {
    if path.starts_with('/') || path == "~" || path.starts_with("~/") {
        return Ok(path);
    }
    let here = full(path)?;
    Err(format!("{path} is a relative path, and the runner may be on another machine: give the path it has there, from / or ~/ (here it's {here})"))
}

/// A directory on this machine, as a full path
fn full(dir: &str) -> Result<String, String> {
    let p = match (dir.strip_prefix("~/"), std::env::var_os("HOME")) {
        (Some(rest), Some(home)) => PathBuf::from(home).join(rest),
        _ => PathBuf::from(dir),
    };
    let p = if p.is_absolute() { p } else { std::env::current_dir().map_err(|e| e.to_string())?.join(p) };
    Ok(std::fs::canonicalize(&p).unwrap_or(p).to_string_lossy().into_owned())
}

/// Whether an agent is to be in a container, and what it may read there, from the options before the
/// rest of a terminal's /start, /run or /work
fn container(mut rest: &str) -> Result<(Start, &str), String> {
    let mut a = Start::default();
    loop {
        let (word, more) = rest.split_once(' ').map_or((rest, ""), |(w, m)| (w, m.trim_start()));
        match word {
            "--container" => (a.container, rest) = (true, more),
            "--read" => {
                let (dir, more) = more.split_once(' ').ok_or("--read <dir>, then the rest")?;
                a.reads.push(there(dir)?.to_string());
                rest = more.trim_start();
            }
            w if w.starts_with("--") => return Err(format!("no option {w}: --container, and --read <dir>")),
            _ => return Ok((a, rest)),
        }
    }
}

/// `/work`'s repos (paths on the runner's machine) and base: `<repo>[,<repo>...][@<base>]`
fn repos_and_base(spec: &str) -> Result<(Vec<String>, &str), String> {
    let (repos, base) = spec.split_once('@').unwrap_or((spec, ""));
    let repos = repos.split(',').filter(|r| !r.is_empty()).map(|r| {
        // a worktree is named as its repo
        match r.trim_end_matches('/').rsplit('/').next() {
            Some("" | "." | ".." | "~") | None if there(r).is_ok() => Err(format!("{r} doesn't end in a repo's name")),
            _ => there(r).map(String::from),
        }
    });
    Ok((repos.collect::<Result<Vec<_>, _>>()?, base))
}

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
        (0, None) => Err("no runner yet: start one with `ntwk-agents runner`".to_string()),
        (_, Some(n)) => Err(format!("more than one runner {n}: name it by its key")),
        (_, None) => Err("more than one runner".to_string()),
    }
}

impl Cli {
    /// Print each agent whose status changed since last time
    async fn changes(&mut self) {
        let Ok(agents) = self.app.agents().await else { return };
        let first = self.seen.is_empty();
        for a in agents {
            // the minutes of a silence aren't news
            let now = describe(&Agent { since: None, ..a.clone() });
            if self.seen.get(&a.id) != Some(&now) {
                if !first || a.status != "ended" {
                    println!("  * {}: {}", a.name, describe(&a));
                }
                self.seen.insert(a.id.clone(), now);
            }
        }
    }

    /// The newest agent of a name, preferring one that hasn't ended
    async fn agent(&self, name: &str) -> Result<Agent, String> {
        let agents = self.app.agents().await?;
        let named: Vec<&Agent> = agents.iter().filter(|a| named(a, name)).collect();
        named.iter().find(|a| a.status != "ended").or(named.last()).map(|a| (*a).clone()).ok_or_else(|| format!("no agent {name}: /ls lists them"))
    }

    async fn runner(&self) -> Result<String, String> {
        pick_runner(&self.app.runners().await?, self.runner.as_deref()).map_err(|e| format!("{e} (/runners lists them, /use <runner> picks one)"))
    }

    /// Do a line; answers whether to quit
    async fn command(&mut self, input: &str) -> Result<bool, String> {
        let (word, rest) = input.split_once(' ').map(|(w, r)| (w, r.trim())).unwrap_or((input, ""));
        match word {
            "/quit" | "/exit" => return Ok(true),
            "/help" => println!("{HELP}"),
            "/status" => print!("{}", self.app.status().await?),
            "/runners" => {
                for r in self.app.runners().await? {
                    println!("  {}  {}", r.name, &r.key[..16]);
                }
            }
            "/use" => {
                self.runner = Some(rest.to_string());
                self.runner().await?;
                println!("  starting agents on {rest}");
            }
            "/ls" => {
                for f in failing_controllers() {
                    println!("  {}", failing::describe(&f));
                }
                for a in self.app.agents().await? {
                    println!("  {:<16} {:<11} {}  {}", a.name, a.run, where_(&a), describe(&a));
                }
            }
            "/start" | "/run" => {
                let (a, rest) = container(rest)?;
                let mut words = rest.splitn(3, ' ');
                let (name, dir, prompt) = (words.next().unwrap_or(""), words.next().unwrap_or(""), words.next().unwrap_or("").trim());
                if name.is_empty() || dir.is_empty() {
                    return Err(format!("{word} <name> <dir> {}", if word == "/run" { "<command...>" } else { "[prompt...]" }));
                }
                let run = if word == "/run" { "command" } else { "claude-code" };
                let runner = self.runner().await?;
                self.app.start_agent(&Start { name: name.into(), runner, run: run.into(), dir: there(dir)?.into(), prompt: prompt.into(), ..a }).await?;
                println!("  starting {name}");
            }
            "/work" => {
                let (a, rest) = container(rest)?;
                let mut words = rest.splitn(3, ' ');
                let (name, spec, prompt) = (words.next().unwrap_or(""), words.next().unwrap_or(""), words.next().unwrap_or("").trim());
                if name.is_empty() || spec.is_empty() {
                    return Err("/work <name> <repo>[,<repo>...][@<base>] [prompt...]".to_string());
                }
                let (repos, base) = repos_and_base(spec)?;
                let runner = self.runner().await?;
                let of = repos.join(", ");
                self.app.start_agent(&Start { name: name.into(), runner, run: "claude-code".into(), repos, base: base.into(), prompt: prompt.into(), ..a }).await?;
                println!("  starting {name}, in a workspace of {of}");
            }
            "/clean" => {
                let (name, force) = match rest.strip_suffix(" force") {
                    Some(n) => (n.trim(), true),
                    None => (rest, false),
                };
                let a = self.agent(name).await?;
                self.app.clean(&a.id, force).await?;
                println!("  removing {}'s workspace", a.name);
            }
            "/attach" => {
                let a = self.agent(rest).await?;
                match a.status.as_str() {
                    "running" => println!("  {}", attach(&a)),
                    s => println!("  {} is {s}", a.name),
                }
            }
            "/resume" => {
                let a = self.agent(rest).await?;
                self.app.resume(&a.id).await?;
                println!("  resuming {}", a.name);
            }
            "/stop" => {
                let a = self.agent(rest).await?;
                self.app.stop(&a.id).await?;
                println!("  stopping {}", a.name);
            }
            w if w.starts_with('/') => return Err(format!("no command {w}: /help")),
            _ => return Err("/help for commands".to_string()),
        }
        Ok(false)
    }
}
