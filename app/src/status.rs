//! What a runner's or a controller's app leaves in its home for `ntwk-agents runner status` and `controller status`
//! (src/status.rs), in `<home>/status`:
//!
//! - `up`: written when it's up: its name, its key as a runner (or ""), and where it syncs
//! - `last`: what it did last, of a controller
//! - `failing`: "yes" since it began to fail, "no" since it's over
//! - `error`: what the last that went wrong was
//!
//! An actor has no clock, so when each was is its file's time. Whether it's up now isn't here: that's the lock on its home.
//! It's the root that writes this, as it has the home, its host may be ntwk-agents or a keeper, and it's there when
//! another of its actors isn't.

use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec::Vec;
use packr_guest::{import, Value};

use crate::log;

#[import(module = "theater:simple/filesystem", name = "read-file")]
fn fs_read(path: String) -> Value;
#[import(module = "theater:simple/filesystem", name = "exists")]
fn fs_exists(path: String) -> Value;
#[import(module = "theater:simple/filesystem", name = "create-dir")]
fn fs_create_dir(path: String) -> Value;
#[import(module = "theater:simple/filesystem", name = "write-file")]
fn fs_write(path: String, content: Vec<u8>) -> Value;

fn said(answer: Value) -> Result<Value, String> {
    match answer {
        Value::Result { value: Ok(v), .. } => Ok(*v),
        Value::Result { value: Err(e), .. } => Err(format!("{:?}", e)),
        other => Err(format!("{:?}", other)),
    }
}

#[derive(Clone, Default)]
pub struct Status {
    /// its folder, from the one this actor was granted. "": it keeps none
    dir: String,
    last: String,
    /// what's going wrong, if something is
    wrong: Option<String>,
}

impl Status {
    /// The one of this home (a full path), with what it said when it was last up
    pub fn of(home: &str) -> Status {
        // a path is from the folder that was granted, which this isn't told: the home, or one that it's in. The home has
        // its host's lock in it, so it's found by that
        let from = |i: usize| home.get(i + 1..).filter(|p| !p.is_empty()).map(|p| format!("{p}/")).unwrap_or_default();
        let all = home.match_indices('/').map(|(i, _)| from(i)).chain([String::new()]);
        let there = |p: &String| matches!(said(fs_exists(format!("{p}lock"))), Ok(Value::Bool(true)));
        let Some(home) = all.into_iter().find(there) else {
            log("agents-app: its home isn't in what it was granted, so it has no status".to_string());
            return Status::default();
        };
        let mut st = Status { dir: format!("{home}status"), ..Status::default() };
        if st.read("failing").as_deref() == Some("yes") {
            st.wrong = st.read("error");
        }
        st
    }

    fn read(&self, name: &str) -> Option<String> {
        let v = said(fs_read(format!("{}/{name}", self.dir))).ok()?;
        String::from_utf8(v.as_bytes()?.into_owned()).ok()
    }

    fn write(&self, name: &str, says: &str) {
        if self.dir.is_empty() {
            return;
        }
        let r = said(fs_create_dir(self.dir.clone())).and_then(|_| said(fs_write(format!("{}/{name}", self.dir), says.as_bytes().to_vec())));
        if let Err(e) = r {
            log(format!("agents-app: its status, {name}: {e}"));
        }
    }

    pub fn up(&self, name: &str, key: &str, sync: &str) {
        self.write("up", &format!("{name}\n{key}\n{sync}\n"));
    }

    pub fn did(&mut self, what: &str) {
        if !what.is_empty() && self.last != what {
            self.last = what.to_string();
            self.write("last", what);
        }
    }

    /// What's wrong now, if anything. Only news is written, so the times are of when it began, and when it was over.
    /// Answers whether it's news
    pub fn stands(&mut self, wrong: Option<&str>) -> bool {
        if self.wrong.as_deref() == wrong {
            return false;
        }
        if let Some(e) = wrong {
            self.write("error", e);
        }
        if self.wrong.is_some() != wrong.is_some() {
            self.write("failing", if wrong.is_some() { "yes" } else { "no" });
        }
        self.wrong = wrong.map(|e| e.to_string());
        true
    }
}
