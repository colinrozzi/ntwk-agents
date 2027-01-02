//! `ntwk-agents`: start and manage coding agents on ntwk. The runtime and what runs in it:
//! src/runtime.rs.
//!
//!   ntwk-agents runner start [--name <name>] [--workspaces <dir>] [--socket <path>]
//!                                         run the agents started on this runner, in tmux; their
//!                                         workspaces go in <dir>, else beside their repos, in .agents
//!   ntwk-agents controller start [--cleanup on|off] [--handoffs on|off] [--as coordinator] [--give-up <failures>]
//!                                         do what follows from an event, by rules: an agent whose ticket is done is
//!                                         stopped, and its workspace cleaned; and the next agent of a ticket is started.
//!                                         If it can't, `ls` says so, and it ends after a while (failing.rs)
//!   ntwk-agents runner status              how this machine's stands, and `controller status` (status.rs)
//!   ntwk-agents <command> ...             do one thing, and exit once a runner has (oneshot.rs)
//!
//! Each keeps its node in `$NTWK_AGENTS_HOME`, or `~/.local/share/ntwk-agents/<runner|controller>`. A home
//! is one process's at a time (it's locked), so each command takes a free one in `spare/` there. Each
//! signs with your key (`$NTWK_KEYS`, or `~/.local/share/ntwk/keys`);
//! a runner writes what became of its agents with its own key there, `ntwk-runner`. The cores on
//! this machine list themselves in `$NTWK_PEERS/agents` and find each other there, and as they hold
//! the same key they sync every agent: one started here shows up at the runner, and its status back
//! here.

mod failing;
mod oneshot;
mod status;
mod ticket;

use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::Duration;

use ntwk_agents::{App, ControllerOptions, Options, RunnerOptions, Standing, UNLISTED};

const USAGE: &str = "usage: ntwk-agents <command>: one of these, which waits until a runner has done it
         work [--kind <kind>] [--ticket <ticket>] [--name <name>] [--runner <runner>] [--read <dir>]... [--host] [--model <model>] <target>... [\"<prompt>\"]
                                             start Claude Code on that, in a workspace and a container of its own
         ls [--json]                         your agents
         stop [--force] <name>               stop an agent, and remove its workspace, unless that loses work
                                             (--force: also then)
         resume <name>                       go on with one that crashed: the first time its runner does it
         runners [--json]
         runner status [--json]              this machine's runner: whether it's up, since when, its agents, and its last
                                             error. Exits 0 if it's up and nothing is wrong, else 1
         controller status [--as coordinator] [--json]
                                             the same of its controller, with what it did last
       or, to leave running (there's no stop: that's for what keeps it up, or ctrl-c):
         runner start [--name <name>] [--workspaces <dir>] [--socket <path>]
                                             run the agents started on this machine.
                                             --socket: tmux's, else $XDG_RUNTIME_DIR/tmux-<uid>/default.
                                             Where repos are, and what containers are made with:
                                             ~/.config/ntwk-agents/runner.toml
         controller start [--cleanup on|off] [--handoffs on|off] [--as coordinator] [--give-up <failures>]
                                             stop an agent once its ticket is done, and clean its
                                             workspace (kept, and said on the ticket, if that loses work);
                                             --cleanup off: doesn't (on); --handoffs on: starts a plan-reviewer
                                             for a ticket's plan, and a builder once that's approved (off);
                                             --as coordinator: for the agents
                                             the coordinator started, not yours; --give-up: if it can't
                                             follow the tickets, or do that, it exits 1 after this many
                                             times in a row, half a minute or more apart (10)
       work:
         <target>   a repo, by its name on the runner (theater) or its path there, from / or ~/
                    (~/work/theater); from a base, theater@main; or at a PR's head, theater#12
         <prompt>   the last argument, if it has a space in it; or all that's after --
         --kind     go by ~/.config/ntwk-agents/kinds/<kind>/ on the runner's machine: its brief.md comes
                    before the ticket and the prompt, and its kind.toml has defaults for the options
         --ticket   a ticket of ntwk-tickets, as its brief, with the prompt
         --name     what it's called, else by its kind and ticket, or the first repo
         --read     a folder it may read too: in a container it has its workspace, and not your home
         --host     not in a container
         --model    what Claude Code is to use, as its own --model takes it
       each with [--as coordinator]: signed by the agent that coordinates the others for you, with
       a key of its own; only whoever started an agent stops it
       and with [--timeout <seconds>] (60). <name> may also be an agent's session, or the start of its
       id. Exits 0 when done, 1 if it failed, 2 if it was asked wrongly, 124 if it timed out";

fn home(front: &str) -> PathBuf {
    if let Some(h) = std::env::var_os("NTWK_AGENTS_HOME") {
        return PathBuf::from(h);
    }
    let base = std::env::var_os("HOME").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("."));
    base.join(".local/share/ntwk-agents").join(front)
}

/// Where the homes of commands are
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
        ["runner", "start", rest @ ..] => match runner_args(rest) {
            Ok(options) => runner(options).await,
            Err(e) => Err(e),
        },
        ["controller", "start", rest @ ..] => match controller_args(rest) {
            Ok((options, as_coordinator, give_up)) => controller(options, as_coordinator, give_up).await,
            Err(e) => Err(e),
        },
        [service @ ("runner" | "controller"), rest @ ..] => return oneshot::service(service, rest).await,
        [command, rest @ ..] if oneshot::COMMANDS.contains(command) => return oneshot::main(command, rest).await,
        [] | ["help" | "--help" | "-h", ..] => {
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
    println!("ntwk-agents: runner {name}: running the agents started on it, in tmux (`tmux ls`)");
    println!("  data in {}; ctrl-c to stop (its agents keep running)", home("runner").display());
    tokio::signal::ctrl_c().await.map_err(|e| e.to_string())?;
    println!();
    drop(app);
    Ok(())
}

// ── the controller ──────────────────────────────────────────────────────────

/// How many times in a row it may fail, half a minute or more apart, before it gives up: in five minutes at the least
const GIVE_UP: u32 = 10;

/// Its options, whether it signs as the coordinator, and when it gives up
fn controller_args(args: &[&str]) -> Result<(ControllerOptions, bool, u32), String> {
    let mut give_up = GIVE_UP;
    let (mut o, mut as_coordinator) = (ControllerOptions { tickets: ticket::program().to_string_lossy().into_owned(), cleanup: true, handoffs: None }, false);
    for pair in args.chunks(2) {
        match pair {
            ["--cleanup", on @ ("on" | "off")] => o.cleanup = *on == "on",
            ["--cleanup", ..] => return Err(format!("--cleanup is on or off\n{USAGE}")),
            ["--handoffs", "on"] => o.handoffs = Some(std::env::current_exe().map_err(|e| format!("where ntwk-agents is: {e}"))?.to_string_lossy().into_owned()),
            ["--handoffs", "off"] => o.handoffs = None,
            ["--handoffs", ..] => return Err(format!("--handoffs is on or off\n{USAGE}")),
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
    if let Err(e) = failing::write(home, name, oneshot::now(), is) {
        eprintln!("ntwk-agents: controller: `ls` can't tell how it stands: {e}");
    }
}

/// Run it until ctrl-c (none), or until it gives up: why, which `ls` has by then. An error: the app didn't start, or
/// has stopped
async fn run_controller(options: ControllerOptions, as_coordinator: bool, give_up: u32, name: &str, home: &Path) -> Result<Option<String>, String> {
    // unlisted: a command that finds only this up should say that no runner is
    let app = App::run(Options { controller: Some(options), as_coordinator, ..Options::new(home, UNLISTED.to_string()) }).await?;
    println!("ntwk-agents: controller: for the agents that {} started", &app.writer()[..16]);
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
