//! `ntwk-agents runner status` and `controller status`: how this machine's stands. It's up if its home is locked, by
//! `ntwk-agents runner start` or by a keeper, which takes the same lock. Since when, and what went wrong, its root leaves in
//! `<home>/status` (app/src/status.rs says what's in there; the files' times are the times); and a controller that
//! can't do its job has that in failing.json too, where `ls` finds it (failing.rs). A runner's agents are the fleet's.

use std::path::{Path, PathBuf};

use ntwk_agents::{in_use, Agent};
use serde::Serialize;

use crate::failing;

#[derive(Debug, PartialEq, Serialize)]
pub struct Status {
    /// the runner's name; `controller`, or `controller-coordinator`
    pub name: String,
    pub up: bool,
    /// when it was last started, in seconds of Unix time, as all of these. None: never, or by one from before this
    pub started: Option<u64>,
    /// it can't do its job, or not all of it
    pub failing: bool,
    /// what went wrong: now, or else the last time. Or ""
    pub error: String,
    /// since when, or if it's over, until when
    pub error_at: Option<u64>,
    /// what a controller last did, or ""
    pub last: String,
    pub last_at: Option<u64>,
    /// a runner's that haven't ended. None: a controller has none, and a runner that isn't up, or doesn't answer, can't say
    pub agents: Option<Vec<Agent>>,
    /// whether a runner that's up does answer: one that hangs can't say so itself. None: it wasn't asked
    pub answers: Option<bool>,
    /// a runner's key, and where it syncs
    #[serde(skip)]
    pub key: String,
    #[serde(skip)]
    pub sync: String,
}

/// A file's text and its time
fn read(path: PathBuf) -> Option<(String, u64)> {
    let at = std::fs::metadata(&path).and_then(|m| m.modified()).ok()?;
    let at = at.duration_since(std::time::UNIX_EPOCH).ok()?.as_secs();
    Some((String::from_utf8_lossy(&std::fs::read(&path).ok()?).trim_end().to_string(), at))
}

/// How the one with this home stands. `name`: what it's called if it never said
pub fn of(home: &Path, name: &str) -> Result<Status, String> {
    let file = |f: &str| read(home.join("status").join(f));
    let (up, failing, last) = (file("up"), file("failing"), file("last"));
    let said = up.as_ref().map(|(x, _)| x.lines().collect::<Vec<_>>()).unwrap_or_default();
    let line = |i: usize| said.get(i).filter(|l| !l.is_empty()).map(|l| l.to_string());
    let mut st = Status {
        name: line(0).unwrap_or_else(|| name.to_string()),
        up: in_use(home)?,
        started: up.as_ref().map(|(_, at)| *at),
        failing: failing.as_ref().is_some_and(|(x, _)| x == "yes"),
        error: failing.as_ref().and(file("error")).map(|(x, _)| x).unwrap_or_default(),
        error_at: failing.map(|(_, at)| at),
        last_at: last.as_ref().map(|(_, at)| *at),
        last: last.map(|(x, _)| x).unwrap_or_default(),
        agents: None,
        answers: None,
        key: line(1).unwrap_or_default(),
        sync: line(2).unwrap_or_default(),
    };
    // it may not have got as far as its root
    if let Some(f) = failing::read(home) {
        (st.failing, st.error, st.error_at) = (true, f.error, Some(f.since));
    }
    Ok(st)
}

impl Status {
    /// It's up, and nothing is wrong that's known
    pub fn is_well(&self) -> bool {
        self.up && !self.failing && self.answers != Some(false)
    }

    /// As it's printed, but for the agents
    pub fn describe(&self) -> String {
        let at = |t: Option<u64>| t.map(failing::when).unwrap_or_default();
        let mut d = format!("{}: ", self.name);
        d.push_str(&match (self.up, self.started) {
            (true, Some(t)) => format!("up since {}", failing::when(t)),
            (true, None) => "up".to_string(),
            (false, Some(t)) => format!("not up (last started {})", failing::when(t)),
            (false, None) => "not up".to_string(),
        });
        if self.answers == Some(false) {
            d.push_str("\n  it doesn't answer, so its agents aren't known");
        }
        if self.failing {
            d.push_str(&format!("\n  failing since {}: {}", at(self.error_at), self.error));
        }
        if !self.last.is_empty() {
            d.push_str(&format!("\n  last did, {}: {}", at(self.last_at), self.last));
        }
        if !self.failing && !self.error.is_empty() {
            d.push_str(&format!("\n  last error, over {}: {}", at(self.error_at), self.error));
        }
        d
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_says_what_its_files_do() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("home");
        // none ever was: and asking makes none
        let st = of(&home, "controller").unwrap();
        assert_eq!((st.describe().as_str(), home.exists()), ("controller: not up", false));

        std::fs::create_dir_all(home.join("status")).unwrap();
        let write = |f: &str, x: &str, at: u64| {
            let file = std::fs::File::create(home.join(f)).unwrap();
            std::io::Write::write_all(&mut &file, x.as_bytes()).unwrap();
            file.set_modified(std::time::UNIX_EPOCH + std::time::Duration::from_secs(at)).unwrap();
        };
        let lock = std::fs::File::create(home.join("lock")).unwrap();
        let when = failing::when;
        // one from before this, or that's starting
        lock.lock().unwrap();
        assert_eq!(of(&home, "nixos").unwrap().describe(), "nixos: up");
        // a controller has no name and no key, and still each line is what it is
        write("status/up", "\n\n127.0.0.1:1\n", 100);
        let st = of(&home, "controller").unwrap();
        assert_eq!((st.name.as_str(), st.key.as_str(), st.sync.as_str()), ("controller", "", "127.0.0.1:1"));
        write("status/up", "box\nabcd\n127.0.0.1:1\n", 100);
        write("status/error", "no tmux", 150);
        write("status/failing", "yes", 200);
        let st = of(&home, "nixos").unwrap();
        assert_eq!((st.describe(), st.key.as_str(), st.failing), (format!("box: up since {}\n  failing since {}: no tmux", when(100), when(200)), "abcd", true));
        write("status/failing", "no", 300);
        write("status/last", "cleanup: x", 250);
        drop(lock);
        let st = of(&home, "nixos").unwrap();
        assert_eq!(st.describe(), format!("box: not up (last started {})\n  last did, {}: cleanup: x\n  last error, over {}: no tmux", when(100), when(250), when(300)));
        // as `ls` has it
        write("failing.json", r#"{"controller":"controller","since":400,"failures":1,"error":"no node"}"#, 500);
        assert!(of(&home, "x").unwrap().describe().contains(&format!("failing since {}: no node", when(400))));
    }
}
