//! `ntwk-agents`: start and manage coding agents on ntwk. The runtime and what runs in it:
//! src/runtime.rs.
//!
//!   ntwk-agents runner [--name <name>]    run the agents started on this runner, in tmux
//!   ntwk-agents                           start, list and stop agents, in this terminal
//!
//! Each keeps its node in `$NTWK_AGENTS_HOME`, or `~/.local/share/ntwk-agents/<runner|cli>`, and
//! signs with your key (`$NTWK_KEYS`, or `~/.local/share/ntwk/keys`); a runner writes what became
//! of its agents with its own key there, `ntwk-runner`. The cores on this machine list themselves
//! in `$NTWK_PEERS/agents` and find each other there, and as they hold the same key they sync
//! every agent: one started here shows up at the runner, and its status back here.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::process::ExitCode;
use std::time::Duration;

use ntwk_agents::{Agent, App, Options, RunnerOptions};
use tokio::io::{AsyncBufReadExt, BufReader};

const USAGE: &str = "usage: ntwk-agents runner [--name <name>]
       ntwk-agents";

fn home(front: &str) -> PathBuf {
    if let Some(h) = std::env::var_os("NTWK_AGENTS_HOME") {
        return PathBuf::from(h);
    }
    let base = std::env::var_os("HOME").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("."));
    base.join(".local/share/ntwk-agents").join(front)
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
        ["runner"] => runner(hostname()).await,
        ["runner", "--name", name] => runner(name.to_string()).await,
        _ => {
            eprintln!("{USAGE}");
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

async fn runner(name: String) -> Result<(), String> {
    let mut opts = Options::new(home("runner"), ntwk_syncer::free_address()?);
    opts.runner = Some(RunnerOptions { name: name.clone(), socket: None });
    let app = App::run(opts).await?;
    println!("ntwk-agents runner {name}: running the agents started on it, in tmux (`tmux ls`)");
    println!("  data in {}; ctrl-c to stop (its agents keep running)", home("runner").display());
    tokio::signal::ctrl_c().await.map_err(|e| e.to_string())?;
    println!();
    drop(app);
    Ok(())
}

// ── the terminal ────────────────────────────────────────────────────────────

const HELP: &str = "  /runners                          the runners you have
  /use <runner>                     start agents on this runner
  /start <name> <dir> [prompt...]   start Claude Code in <dir>, with a first message
  /run <name> <dir> <command...>    start any command in <dir>
  /ls                               your agents
  /attach <name>                    how to get into an agent
  /stop <name>                      stop an agent
  /status                           runners, agents and peers
  /quit";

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
    App::run(Options::new(home("cli"), ntwk_syncer::free_address()?)).await
}

fn attach(a: &Agent) -> String {
    format!("tmux attach -t {}", a.session)
}

fn describe(a: &Agent) -> String {
    match a.status.as_str() {
        "running" => format!("running: {}", attach(a)),
        "ended" => format!("ended: {}", a.why),
        s => s.to_string(),
    }
}

/// A directory as the runner should get it: a full path
fn full(dir: &str) -> Result<String, String> {
    let p = PathBuf::from(dir);
    let p = if p.is_absolute() { p } else { std::env::current_dir().map_err(|e| e.to_string())?.join(p) };
    Ok(std::fs::canonicalize(&p).unwrap_or(p).to_string_lossy().into_owned())
}

impl Cli {
    /// Print each agent whose status changed since last time
    async fn changes(&mut self) {
        let Ok(agents) = self.app.agents().await else { return };
        let first = self.seen.is_empty();
        for a in agents {
            let now = describe(&a);
            if self.seen.get(&a.id) != Some(&now) {
                if !first || a.status != "ended" {
                    println!("  * {}: {now}", a.name);
                }
                self.seen.insert(a.id.clone(), now);
            }
        }
    }

    /// The newest agent of a name, preferring one that hasn't ended
    async fn agent(&self, name: &str) -> Result<Agent, String> {
        let agents = self.app.agents().await?;
        let named: Vec<&Agent> = agents.iter().filter(|a| a.name == name || (name.len() >= 6 && a.id.starts_with(name))).collect();
        named.iter().find(|a| a.status != "ended").or(named.last()).map(|a| (*a).clone()).ok_or_else(|| format!("no agent {name}: /ls lists them"))
    }

    async fn runner(&self) -> Result<String, String> {
        let runners = self.app.runners().await?;
        if let Some(name) = &self.runner {
            return runners.iter().find(|r| &r.name == name || r.key.starts_with(name.as_str())).map(|r| r.key.clone()).ok_or_else(|| format!("no runner {name}: /runners"));
        }
        match runners.as_slice() {
            [r] => Ok(r.key.clone()),
            [] => Err("no runner yet: start one with `ntwk-agents runner`".to_string()),
            _ => Err("more than one runner: /use <runner> to pick".to_string()),
        }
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
                for a in self.app.agents().await? {
                    println!("  {:<16} {:<11} {}  {}", a.name, a.run, a.dir, describe(&a));
                }
            }
            "/start" | "/run" => {
                let mut words = rest.splitn(3, ' ');
                let (name, dir, prompt) = (words.next().unwrap_or(""), words.next().unwrap_or(""), words.next().unwrap_or("").trim());
                if name.is_empty() || dir.is_empty() {
                    return Err(format!("{word} <name> <dir> {}", if word == "/run" { "<command...>" } else { "[prompt...]" }));
                }
                let run = if word == "/run" { "command" } else { "claude-code" };
                let runner = self.runner().await?;
                self.app.start(name, &runner, run, &full(dir)?, prompt).await?;
                println!("  starting {name}");
            }
            "/attach" => {
                let a = self.agent(rest).await?;
                match a.status.as_str() {
                    "running" => println!("  {}", attach(&a)),
                    s => println!("  {} is {s}", a.name),
                }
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
