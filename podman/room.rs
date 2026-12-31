//! Heavy steps of agents' builds wait while there's no room in memory for them, whichever container
//! they're in. Room is what's left before the kernel has to kill something, so nothing here is a number
//! of agents or of builds.
//!
//!   ntwk-agents-room <rustc> <args...>    cargo's RUSTC_WRAPPER: wait, then $NTWK_ROOM_THEN <rustc> <args...>
//!   ntwk-agents-room -- <command...>      cargo's runner, for tests: wait, then run it
//!   ntwk-agents-room --wait <words>       wait until there's room for an agent more, then exit; if it has
//!                                         to wait, say the words first
//!
//! `NTWK_ROOM_CGROUP` is the folder of the cgroup all agents are in, `NTWK_ROOM_STEPS` one they all
//! write in, and `NTWK_ROOM_AGENT` the bytes one agent may have. Without them, or if they can't be read,
//! nothing waits: the limits on memory are the kernel's, and this only keeps from running into them.
//!
//! A step takes a while to use what it will. So each holds a file in the shared folder locked while it runs,
//! and what it's expected to need counts as used until it has had time to use it: after that it's in what
//! the kernel says. The lock is the process's, so the kernel gives it up however that ends.
//!
//! No wait is for good, but for a new agent's: a step goes on when no other is running, or after PATIENCE.

use std::fs::{File, OpenOptions};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{exit, Command};
use std::time::{Duration, Instant};

/// How long a step takes to use the memory it will
const RAMP: Duration = Duration::from_secs(8);
/// The longest a step waits
const PATIENCE: Duration = Duration::from_secs(120);
const POLL: Duration = Duration::from_millis(200);
/// More steps at once than this aren't counted
const MOST: usize = 512;

fn main() {
    let args: Vec<String> = std::env::args_os().skip(1).map(|a| a.to_string_lossy().into_owned()).collect();
    let room = Room::from_env();
    match args.first().map(String::as_str) {
        Some("--wait") => {
            if let Some(room) = room {
                room.wait_for_an_agent(&args[1..].join(" "));
            }
        }
        // a test may use all an agent has, and sometimes does; a compiler or linker seldom a quarter
        Some("--") if args.len() > 1 => {
            let _step = room.and_then(|r| r.step(r.agent / 2));
            run(std::env::args_os().skip(2).collect())
        }
        Some(rustc) if !rustc.starts_with('-') => {
            // cargo also asks it what it is, which takes nothing
            let compiles = args.iter().any(|a| a == "--crate-name") && !args.iter().any(|a| a == "___" || a.starts_with("--print"));
            let _step = room.filter(|_| compiles).and_then(|r| r.step(r.agent / 8));
            let then = std::env::var_os("NTWK_ROOM_THEN").filter(|t| !t.is_empty());
            run(then.into_iter().chain(std::env::args_os().skip(1)).collect())
        }
        _ => {
            eprintln!("usage: ntwk-agents-room <rustc> <args...> | -- <command...> | --wait <words>");
            exit(2);
        }
    }
}

/// Be this command from here on: its signals, its status
fn run(command: Vec<std::ffi::OsString>) -> ! {
    let e = Command::new(&command[0]).args(&command[1..]).exec();
    eprintln!("ntwk-agents-room: {}: {e}", command[0].to_string_lossy());
    exit(127);
}

struct Room {
    cgroup: PathBuf,
    steps: PathBuf,
    agent: u64,
    meminfo: PathBuf,
}

impl Room {
    fn from_env() -> Option<Room> {
        let var = |name: &str| std::env::var(name).ok().filter(|v| !v.is_empty());
        Some(Room {
            cgroup: var("NTWK_ROOM_CGROUP")?.into(),
            steps: var("NTWK_ROOM_STEPS")?.into(),
            agent: var("NTWK_ROOM_AGENT")?.parse().ok()?,
            // (a test has one of its own)
            meminfo: var("NTWK_ROOM_MEMINFO").unwrap_or("/proc/meminfo".into()).into(),
        })
    }

    fn number(&self, file: &str) -> Option<u64> {
        std::fs::read_to_string(self.cgroup.join(file)).ok()?.trim().parse().ok()
    }

    /// The bytes agents can use before the kernel has to kill one's process: under their own limit, and
    /// on the machine, whoever else uses that. Files in memory are given up first, so they don't count.
    /// Swap isn't in it: it's what there is for a step that uses more than was thought
    fn left(&self) -> Option<u64> {
        let stat = std::fs::read_to_string(self.cgroup.join("memory.stat")).ok()?;
        let stat = |name: &str| fields(&stat).find(|(n, _)| *n == name).map_or(0, |(_, v)| v);
        let used = self.number("memory.current")?.saturating_sub(stat("active_file") + stat("inactive_file") + stat("slab_reclaimable"));
        let meminfo = std::fs::read_to_string(&self.meminfo).ok()?;
        let available = fields(&meminfo).find(|(n, _)| *n == "MemAvailable")?.1 << 10;
        // "max", for one without a limit, isn't a number
        Some(self.number("memory.max").unwrap_or(u64::MAX).saturating_sub(used).min(available))
    }

    /// What agents that wait could make way with: half the swap that's left to them, as the rest is for
    /// what they do when they work, and zram's is in the same memory, compressed
    fn swap_left(&self) -> u64 {
        let meminfo = std::fs::read_to_string(&self.meminfo).unwrap_or_default();
        let free = fields(&meminfo).find(|(n, _)| *n == "SwapFree").map_or(0, |(_, v)| v << 10);
        self.number("memory.swap.max").unwrap_or(u64::MAX).saturating_sub(self.number("memory.swap.current").unwrap_or(0)).min(free) / 2
    }

    /// One at a time looks for room, or two would find the same
    fn turn(&self) -> Option<File> {
        std::fs::create_dir_all(&self.steps).ok()?;
        let f = open(&self.steps.join("turn"))?;
        f.lock().ok()?;
        Some(f)
    }

    /// The steps running now: how many, what the ones that began just now will use, and a free file.
    /// A file has what its step needs in it, written when that began
    fn running(&self) -> (usize, u64, Option<File>) {
        let (mut n, mut soon, mut free) = (0, 0, None);
        for i in 0..MOST {
            let at = self.steps.join(i.to_string());
            let there = at.exists();
            if !there && free.is_some() {
                break;
            }
            let Some(f) = open(&at) else { break };
            if f.try_lock().is_ok() {
                free.get_or_insert(f);
                continue;
            }
            n += 1;
            let age = f.metadata().and_then(|m| m.modified()).ok().and_then(|m| m.elapsed().ok()).unwrap_or_default();
            if age < RAMP {
                soon += std::fs::read_to_string(&at).ok().and_then(|t| t.trim().parse::<u64>().ok()).unwrap_or(0);
            }
        }
        (n, soon, free)
    }

    /// Wait until there's room for a step that needs this much, and say it's running for as long as
    /// this process has the file
    fn step(&self, need: u64) -> Option<File> {
        let begun = Instant::now();
        loop {
            let turn = self.turn()?;
            let (running, soon, free) = self.running();
            if running == 0 || self.left()? >= soon.saturating_add(need) || begun.elapsed() >= PATIENCE {
                let f = free?;
                f.set_len(0).ok()?;
                std::io::Write::write_all(&mut &f, need.to_string().as_bytes()).ok()?;
                keep(&f);
                return Some(f);
            }
            drop(turn);
            std::thread::sleep(POLL);
        }
    }

    /// The same for an agent more, which stays: so for as long as it takes. It mostly waits, and what waits
    /// can be in swap
    fn wait_for_an_agent(&self, words: &str) {
        let mut said = false;
        loop {
            let Some(turn) = self.turn() else { return };
            let (_, soon, _) = self.running();
            match self.left() {
                Some(left) if left.saturating_add(self.swap_left()) < soon.saturating_add(self.agent / 4) => {
                    if !said {
                        println!("{words}");
                        said = true;
                    }
                }
                _ => return,
            }
            drop(turn);
            std::thread::sleep(POLL * 5);
        }
    }
}

/// `name value` or `name: value kB`, a line each
fn fields(text: &str) -> impl Iterator<Item = (&str, u64)> {
    text.lines().filter_map(|l| {
        let mut words = l.split_whitespace();
        Some((words.next()?.trim_end_matches(':'), words.next()?.parse().ok()?))
    })
}

fn open(at: &Path) -> Option<File> {
    OpenOptions::new().read(true).write(true).create(true).truncate(false).open(at).ok()
}

/// Leave the file open, and so locked, in the command this becomes
fn keep(f: &File) {
    use std::os::fd::AsRawFd;
    extern "C" {
        fn fcntl(fd: i32, cmd: i32, ...) -> i32;
    }
    const F_SETFD: i32 = 2;
    // safe: it only clears close-on-exec of a file that's open
    unsafe { fcntl(f.as_raw_fd(), F_SETFD, 0) };
}
