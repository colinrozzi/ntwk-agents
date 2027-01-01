//! ntwk-agents-room: the heavy steps of agents' builds wait while there's no room in memory. The
//! kernel's side is a folder of files here, as its cgroups have them. With a real kernel, and many
//! agents: podman/memory-test.nix.
#![cfg(target_os = "linux")]

use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

const GB: u64 = 1 << 30;

/// All agents may have 18 GB here, and one 8: so a compiler needs 1, a test 4, another agent 2
struct Box_(tempfile::TempDir);

impl Box_ {
    fn new(used: u64) -> Box_ {
        let b = Box_(tempfile::tempdir().unwrap());
        b.set("memory.max", 18 * GB);
        b.set("memory.swap.max", 0);
        b.set("memory.swap.current", 0);
        b.machine(20 * GB, 0);
        b.used(used, 0);
        b
    }

    fn at(&self) -> &Path {
        self.0.path()
    }

    fn set(&self, file: &str, to: u64) {
        // whole at once, as the kernel's are
        std::fs::write(self.at().join("new"), format!("{to}\n")).unwrap();
        std::fs::rename(self.at().join("new"), self.at().join(file)).unwrap();
    }

    /// What agents hold, and what of files is in memory besides
    fn used(&self, anon: u64, files: u64) {
        std::fs::write(self.at().join("memory.stat"), format!("anon {anon}\nfile {files}\ninactive_file {files}\nactive_file 0\nslab_reclaimable 0\n")).unwrap();
        self.set("memory.current", anon + files);
    }

    fn machine(&self, available: u64, swap: u64) {
        std::fs::write(self.at().join("meminfo"), format!("MemTotal: 1 kB\nMemAvailable: {} kB\nSwapFree: {} kB\n", available >> 10, swap >> 10)).unwrap();
    }

    fn room(&self, args: &[&str]) -> Command {
        let mut c = Command::new(env!("CARGO_BIN_EXE_ntwk-agents-room"));
        c.args(args).env("NTWK_ROOM_CGROUP", self.at()).env("NTWK_ROOM_STEPS", self.at().join("steps")).env("NTWK_ROOM_AGENT", (8 * GB).to_string());
        c.env("NTWK_ROOM_MEMINFO", self.at().join("meminfo")).env("NTWK_ROOM_THEN", "").env("HOME", self.at()).stdout(Stdio::piped());
        c
    }

    /// A step that says when it has begun, and runs until it's ended
    fn step(&self, name: &str, args: &[&str]) -> Step {
        let begun = self.at().join(name);
        let script = format!("touch {}; exec sleep 60", begun.display());
        let mut all: Vec<&str> = args.to_vec();
        all.extend(["sh", "-c", &script, "sh"]);
        if args.is_empty() {
            all.extend(["--crate-name", name]);
        }
        Step { process: self.room(&all).spawn().unwrap(), begun }
    }
}

struct Step {
    process: Child,
    begun: std::path::PathBuf,
}

impl Step {
    fn begins(&self) -> bool {
        let since = Instant::now();
        while since.elapsed() < Duration::from_secs(5) {
            if self.begun.exists() {
                return true;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        false
    }

    /// It hasn't begun, a few of its looks later
    fn waits(&self) -> bool {
        std::thread::sleep(Duration::from_secs(1));
        !self.begun.exists()
    }
}

impl Drop for Step {
    fn drop(&mut self) {
        let _ = self.process.kill();
        let _ = self.process.wait();
    }
}

#[test]
fn steps_that_begin_together_dont_all_take_the_same_room() {
    // 3 GB left, and nothing the steps will use shows yet
    let b = Box_::new(15 * GB);
    let first: Vec<Step> = (0..3).map(|i| b.step(&format!("a{i}"), &[])).collect();
    assert!(first.iter().all(Step::begins), "there's room for three");
    let mut fourth = b.step("a3", &[]);
    assert!(fourth.waits(), "and not for a fourth");
    // (cargo stops one that waits, as any)
    drop(first);
    assert!(fourth.begins(), "until one is over, however it ended");
    assert!(fourth.process.try_wait().unwrap().is_none());
}

#[test]
fn a_test_waits_for_what_agents_hold_and_not_for_files_in_memory() {
    let b = Box_::new(GB);
    let one = b.step("one", &["--"]);
    assert!(one.begins());
    b.used(17 * GB, 0);
    let two = b.step("two", &["--"]);
    assert!(two.waits());
    b.used(3 * GB, 14 * GB);
    assert!(two.begins());
}

#[test]
fn the_rest_of_the_machine_counts_and_swap_only_for_a_new_agent() {
    let b = Box_::new(4 * GB);
    let _one = b.step("one", &[]);
    assert!(_one.begins());
    b.machine(GB, 0);
    let two = b.step("two", &[]);
    assert!(two.waits(), "someone else uses the memory");
    b.set("memory.swap.max", 8 * GB);
    b.machine(GB / 2, 8 * GB);
    assert!(two.waits(), "what works can't be in swap");
    let o = b.room(&["--agent", "echo", "begun"]).output().unwrap();
    assert!(o.status.success() && o.stdout == b"begun\n", "what waits can");
    b.machine(4 * GB, 0);
    assert!(two.begins());
}

#[test]
fn with_no_other_step_running_one_never_waits() {
    let b = Box_::new(18 * GB);
    let only = b.step("only", &[]);
    assert!(only.begins());
}

#[test]
fn a_new_agent_waits_and_says_so() {
    let b = Box_::new(17 * GB);
    let mut wait = b.room(&["--agent", "echo", "begun"]).spawn().unwrap();
    std::thread::sleep(Duration::from_secs(2));
    assert!(wait.try_wait().unwrap().is_none(), "it waits, though no step is running");
    b.used(10 * GB, 0);
    let o = wait.wait_with_output().unwrap();
    assert!(o.status.success());
    let says = String::from_utf8_lossy(&o.stdout).into_owned();
    assert!(says.starts_with("waiting for memory: ") && says.ends_with("\nbegun\n"), "{says}");
    let o = b.room(&["--agent", "echo", "begun"]).output().unwrap();
    assert!(o.status.success() && o.stdout == b"begun\n", "with room it says nothing");
}

#[test]
fn a_command_is_run_as_it_would_be_without_it() {
    let b = Box_::new(18 * GB);
    let _busy = b.step("busy", &[]);
    assert!(_busy.begins());
    // what cargo asks a compiler isn't a step
    let quick = |mut c: Command| {
        let since = Instant::now();
        let o = c.output().unwrap();
        assert!(since.elapsed() < Duration::from_secs(5), "{c:?} waited");
        (o.status.code(), String::from_utf8_lossy(&o.stdout).trim().to_string())
    };
    assert_eq!(quick(b.room(&["echo", "-vV"])), (Some(0), "-vV".into()));
    assert_eq!(quick(b.room(&["echo", "--crate-name", "___", "--print=cfg"])), (Some(0), "--crate-name ___ --print=cfg".into()));
    let mut then = b.room(&["rustc", "-vV"]);
    then.env("NTWK_ROOM_THEN", "echo");
    assert_eq!(quick(then), (Some(0), "rustc -vV".into()));
    // and where memory can't be told, nothing waits
    let mut blind = b.room(&["--", "sh", "-c", "exit 7"]);
    blind.env("NTWK_ROOM_CGROUP", "/no/such/cgroup");
    assert_eq!(quick(blind).0, Some(7));
}

/// What the runner is told of an agent, which may have made anything of the file it says it in
#[test]
fn what_an_agent_says_is_only_read_from_a_plain_file() {
    let b = Box_::new(GB);
    let file = b.at().join(".ntwk-activity");
    let said = || {
        let since = Instant::now();
        let o = b.room(&["--said"]).output().unwrap();
        assert!(o.status.success() && since.elapsed() < Duration::from_secs(2), "{o:?}");
        String::from_utf8_lossy(&o.stdout).into_owned()
    };
    assert_eq!(said(), "\n", "it hasn't begun, and says nothing");

    std::fs::write(&file, "working on it\n").unwrap();
    std::fs::write(b.at().join("token"), "ghp_test\n").unwrap();
    let o = b.room(&["--agent", "sh", "-c", "echo $GH_TOKEN; exit 7"]).env("NTWK_AGENT_TOKEN", b.at().join("token")).output().unwrap();
    assert_eq!((o.status.code(), &o.stdout[..]), (Some(7), &b"ghp_test\n"[..]));
    assert_eq!(said(), "up\nworking on it\n");

    std::fs::write(&file, "idle ".repeat(1 << 20)).unwrap();
    assert_eq!(said().len(), 3 + 2000, "the start of it");
    for make in ["ln -sf token .ntwk-activity", "rm .ntwk-activity; mkfifo .ntwk-activity", "rm .ntwk-activity; mkdir .ntwk-activity"] {
        assert!(Command::new("sh").args(["-c", make]).current_dir(b.at()).status().unwrap().success());
        assert_eq!(said(), "up\n", "{make}");
    }
}
