//! A controller that can't do its job says so in a file in its home, `failing.json`, where `ls` finds it: since when,
//! and why. It's there until a controller works again, so also while none runs.

use std::path::{Path, PathBuf};

use ntwk_agents::{Agent, Standing};
use serde::{Deserialize, Serialize};

const FILE: &str = "failing.json";

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Failing {
    /// which: `controller`, or `controller-coordinator`, the one for the agents that the coordinator started
    pub controller: String,
    /// in seconds of Unix time
    pub since: u64,
    /// how many times in a row, since it was last started
    pub failures: u32,
    pub error: String,
}

/// What the controller with this home says, if it's failing
pub fn read(home: &Path) -> Option<Failing> {
    serde_json::from_slice(&std::fs::read(home.join(FILE)).ok()?).ok()
}

/// Have the file say how a controller stands. One that's started again, and fails still, has done since it first did
pub fn write(home: &Path, controller: &str, now: u64, is: &Standing) -> Result<(), String> {
    let path = home.join(FILE);
    let failed = |e: std::io::Error| format!("{}: {e}", path.display());
    if is.works {
        return match std::fs::remove_file(&path) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(failed(e)),
            _ => Ok(()),
        };
    }
    if is.failures == 0 {
        // not known yet
        return Ok(());
    }
    let was = read(home);
    let since = was.as_ref().map_or(now, |f| f.since);
    let f = Failing { controller: controller.into(), since, failures: is.failures, error: is.error.clone() };
    if was.as_ref() == Some(&f) {
        return Ok(());
    }
    // whole at once: `ls` may be reading it
    let new: PathBuf = home.join(format!("{FILE}.new"));
    std::fs::write(&new, serde_json::to_vec(&f).map_err(|e| e.to_string())?).and_then(|()| std::fs::rename(&new, &path)).map_err(failed)
}

/// As `ls --json` has it: in an agent's fields, for who takes each in that list for an agent
pub fn as_agent(f: Failing) -> Agent {
    Agent { name: f.controller, status: "failing".into(), activity: "failing".into(), note: f.error, since: Some(f.since), ..Agent::default() }
}

/// As `ls` has it
pub fn describe(f: &Failing) -> String {
    format!("{}: failing since {}: {}", f.controller, when(f.since), f.error)
}

/// A time (in seconds of Unix time), as this machine's, with the day if that isn't today
pub fn when(at: u64) -> String {
    use chrono::{Local, TimeZone};
    match Local.timestamp_opt(at as i64, 0).single() {
        Some(t) if t.date_naive() == Local::now().date_naive() => t.format("%H:%M").to_string(),
        Some(t) => t.format("%Y-%m-%d %H:%M").to_string(),
        None => at.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_says_since_when_until_it_works_again() {
        let dir = tempfile::tempdir().unwrap();
        let is = |works, failures, error: &str| Standing { works, failures, error: error.into() };
        let after = |now, s: Standing| {
            write(dir.path(), "controller", now, &s).unwrap();
            read(dir.path()).map(|f| (f.since, f.failures, f.error))
        };
        assert_eq!(after(1, is(false, 0, "")), None);
        assert_eq!(after(2, is(false, 1, "gone")), Some((2, 1, "gone".into())));
        assert_eq!(after(3, is(false, 2, "lost")), Some((2, 2, "lost".into())));
        // started again: it isn't known yet to work, and then it still doesn't
        assert_eq!(after(4, is(false, 0, "")), Some((2, 2, "lost".into())));
        assert_eq!(after(5, is(false, 1, "lost")), Some((2, 1, "lost".into())));
        assert_eq!(after(6, is(true, 0, "lost")), None);
        assert_eq!(after(7, is(false, 1, "gone")), Some((7, 1, "gone".into())));
    }

    #[test]
    fn a_failure_of_another_day_has_its_date() {
        let f = |since| describe(&Failing { controller: "controller".into(), since, failures: 1, error: "gone".into() });
        assert!(f(1_000_000_000).starts_with("controller: failing since 2001-09-"), "{}", f(1_000_000_000));
        let now = chrono::Local::now();
        assert_eq!(f(now.timestamp() as u64), format!("controller: failing since {}: gone", now.format("%H:%M")));
    }
}
