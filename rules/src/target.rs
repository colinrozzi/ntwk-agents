//! What an agent is to work on: a target, as `work` takes it and as the event that starts an agent has it. One file
//! for the command, the rules and the runner, so they can't come to differ:
//!
//!   theater            a repo's name, which the runner finds among its own
//!   ~/work/theater     or its path there: a full one, or one from the runner's home
//!   theater@main       from a base: a branch, a tag or a commit
//!   theater#12         a PR's head

use alloc::format;
use alloc::string::{String, ToString};

pub struct Target<'a> {
    /// a name, or a path
    pub repo: &'a str,
    pub at: At<'a>,
}

/// Where its worktree starts
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum At<'a> {
    /// where the repo is
    Head,
    Base(&'a str),
    /// the number of a PR
    Pull(&'a str),
}

/// Whether a path means the same whatever machine it's written on: a full one, or one from the
/// runner's home
pub fn is_full(path: &str) -> bool {
    path.starts_with('/') || path == "~" || path.starts_with("~/")
}

impl<'a> Target<'a> {
    pub fn parse(target: &'a str) -> Result<Target<'a>, String> {
        let (repo, at) = match target.find(['@', '#']) {
            None => (target, At::Head),
            Some(i) if target[i..].starts_with('@') => (&target[..i], At::Base(&target[i + 1..])),
            Some(i) => (&target[..i], At::Pull(&target[i + 1..])),
        };
        let t = Target { repo, at };
        if target.contains(|c: char| c.is_whitespace() || c.is_control()) || target.len() > 1024 {
            return Err(format!("a repo is one word: {target:?}"));
        }
        if target.contains(',') {
            return Err(format!("{target} has a comma in it: each repo is an argument of its own"));
        }
        if !t.is_path() {
            if repo.contains('/') || matches!(repo, "." | "..") {
                return Err(format!("{repo} is a relative path, and the runner may be on another machine: give the repo's name, or the path it has there, from / or ~/"));
            }
            if repo.is_empty() || repo.starts_with('-') || !repo.bytes().all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b)) {
                return Err(format!("{target:?} is no repo's name, of letters, digits, -, _ and ."));
            }
        }
        // a worktree is named as its repo
        if matches!(t.name(), "" | "." | ".." | "~") {
            return Err(format!("{repo} doesn't end in a repo's name"));
        }
        match at {
            At::Base(b) if b.is_empty() || b.starts_with('-') => Err(format!("{target}: after the @ goes a branch, a tag or a commit")),
            At::Pull(n) if n.parse::<u32>().map_or(true, |x| x == 0 || x.to_string() != n) => Err(format!("{target}: after the # goes a PR's number")),
            _ => Ok(t),
        }
    }

    pub fn is_path(&self) -> bool {
        is_full(self.repo)
    }

    /// The repo's own name
    pub fn name(&self) -> &'a str {
        let path = self.repo.trim_end_matches('/');
        path.rsplit('/').next().unwrap_or(path)
    }
}
