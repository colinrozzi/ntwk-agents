//! An agent's workspace: a worktree of each repo it's to work on, side by side as the repos are (so a path from one to
//! another, like ../ntwk, still works), on a branch of the agent's own.
//!
//! What it's to work on is resolved once, before it starts (`make`): which repo a name is, and which commit a PR's head.
//! After that the workspace is where its `running` event says, and a worktree's repo is the one it's a worktree of,
//! whatever a name would lead to by then.

use alloc::collections::BTreeSet;
use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec;
use alloc::vec::Vec;
use packr_guest::Value;

use crate::target::{At, Target};
use crate::{container, field, git, here, is_dir, log, parent, run, run_within, strs, text, tmux_of, STATE};

/// What the runner sets on an agent's session, for itself or the runner after it: where its workspace is, and its note
pub const WORKSPACE: &str = "@ntwk-workspace";
pub const NOTE: &str = "@ntwk-note";

/// The longest note, in bytes: the rules take 1024, and why a workspace was kept has a word or two before it
const NOTE_MAX: usize = 1000;
/// The longest fetching a PR may take, in milliseconds
const FETCH: u64 = 20_000;
/// The longest it takes over an agent's build output
const SWEEP: u64 = 30_000;

pub struct Workspace {
    pub dir: String,
    pub branch: String,
    /// what its agent is told of it, and whoever started that: where a push goes of a PR's. Or ""
    pub note: String,
    pub trees: Vec<Tree>,
}

pub struct Tree {
    pub path: String,
    /// of a PR: the ref its head is kept at. It's among the remotes', as origin has that commit whether or not a
    /// branch there does; and the agent's own, so it stays when the PR is fetched again
    pull: Option<String>,
}

fn targets(repos: &str) -> Result<Vec<Target<'_>>, String> {
    repos.split_whitespace().map(Target::parse).collect()
}

/// Whether a start has to ask origin for something
pub fn is_remote(a: &Value) -> bool {
    targets(&text(field(a, "repos"))).is_ok_and(|all| all.iter().any(|t| matches!(t.at, At::Pull(_))))
}

/// What the rules take for a note, or for why: with a longer one, its agent could be neither running nor stopped
fn cut(mut note: String) -> String {
    const MORE: &str = " ... (cut: there is more)";
    if note.len() > NOTE_MAX {
        let to = (0..=NOTE_MAX - MORE.len()).rev().find(|i| note.is_char_boundary(*i)).unwrap_or(0);
        note.truncate(to);
        note.push_str(MORE);
    }
    note
}

fn at(dir: String, note: String, targets: &[Target], session: &str) -> Workspace {
    let tree = |t: &Target| Tree { path: format!("{dir}/{}", t.name()), pull: if let At::Pull(n) = t.at { Some(format!("refs/remotes/pull/{n}/{session}")) } else { None } };
    Workspace { trees: targets.iter().map(tree).collect(), branch: format!("agent/{session}"), dir, note: cut(note) }
}

/// The repo a target names, on this machine
fn find(t: &Target) -> Result<String, String> {
    if t.is_path() {
        return Ok(here(t.repo));
    }
    let (name, runner) = (t.repo, STATE.with(|st| st.name.clone()));
    let folders = container::repo_folders().map_err(|e| format!("no repo {name} on {runner}: {e}"))?;
    let is_repo = |path: &String| matches!(run("test", strs(&["-e", &format!("{path}/.git")])), Ok((0, _)));
    let there: BTreeSet<String> = folders.iter().map(|f| format!("{}/{name}", f.trim_end_matches('/'))).filter(is_repo).collect();
    match there.len() {
        1 => Ok(there.into_iter().next().unwrap_or_default()),
        0 => Err(format!("no repo {name} on {runner}, in {}", folders.join(" or "))),
        _ => Err(format!("more than one repo {name} on {runner}: give the path of one, {}", there.into_iter().collect::<Vec<_>>().join(" or "))),
    }
}

/// Where a workspace goes, and the repo of each target
fn place(targets: &[Target], session: &str) -> Result<(String, Vec<String>), String> {
    let repos = targets.iter().map(find).collect::<Result<Vec<_>, _>>()?;
    let root = STATE.with(|st| st.workspaces.clone());
    let root = if root.is_empty() { format!("{}/.agents", parent(repos.first().ok_or("it has no repos")?)) } else { root };
    Ok((format!("{}/{session}", root.trim_end_matches('/')), repos))
}

/// An agent's workspace, if it has one: by its `running` event; before that, by its session; and if that's gone too, it
/// hasn't begun, and is where it would be made
pub fn of(a: &Value, session: &str) -> Option<Workspace> {
    let repos = text(field(a, "repos"));
    let targets = targets(&repos).ok().filter(|t| !t.is_empty())?;
    let said = text(field(a, "workspace"));
    if !said.is_empty() {
        return Some(at(said, text(field(a, "workspace-note")), &targets, session));
    }
    let option = |name: &str| match tmux_of(session, &["-u", "display-message", "-p", "-t", &crate::pane_of(session), &format!("#{{{name}}}")]) {
        Ok((0, out)) => out.trim().to_string(),
        _ => String::new(),
    };
    let set = option(WORKSPACE);
    if !set.is_empty() {
        return Some(at(set, option(NOTE), &targets, session));
    }
    let (dir, _) = place(&targets, session).ok()?;
    is_dir(&dir).then(|| at(dir, String::new(), &targets, session))
}

/// Make an agent's workspace (keeping any worktree already there: a runner before this one's). None: it's to have none.
/// If that fails, nothing of it is left
pub fn make(a: &Value, session: &str) -> Result<Option<Workspace>, String> {
    let (repos, base) = (text(field(a, "repos")), text(field(a, "base")));
    let targets = targets(&repos)?;
    if targets.is_empty() {
        return Ok(None);
    }
    let mut names = BTreeSet::new();
    if let Some(t) = targets.iter().find(|t| !names.insert(t.name())) {
        return Err(format!("two repos named {}", t.name()));
    }
    let (dir, repos) = place(&targets, session)?;
    let mut w = at(dir, String::new(), &targets, session);
    let mut notes = Vec::new();
    for (i, (t, repo)) in targets.iter().zip(&repos).enumerate() {
        match add(t, repo, &w.trees[i], &w.branch, if base.is_empty() { "HEAD" } else { &base }) {
            Ok(note) => notes.extend(note),
            Err(e) => {
                if let Some(pull) = &w.trees[i].pull {
                    let _ = git(repo, &["update-ref", "-d", pull]);
                }
                let left = w.give_up().err().map(|e| format!("; what was made is left in {}: {e}", w.dir)).unwrap_or_default();
                return Err(format!("{}: {e}{left}", t.name()));
            }
        }
    }
    w.note = cut(notes.join(" "));
    Ok(Some(w))
}

/// git, which has to do it
fn must(dir: &str, args: &[&str]) -> Result<(), String> {
    match git(dir, args)? {
        (0, ..) => Ok(()),
        (code, _, e) if e.is_empty() => Err(format!("git {}: exit {code}", args[0])),
        (_, _, e) => Err(e),
    }
}

/// Add a worktree. Answers what there is to know of it, if anything
fn add(t: &Target, repo: &str, tree: &Tree, branch: &str, base: &str) -> Result<Option<String>, String> {
    let (from, pushes) = match (t.at, &tree.pull) {
        (At::Pull(n), Some(at)) => (at.as_str(), Some(fetch(repo, n, at)?)),
        (At::Base(b), _) => (b, None),
        _ => (base, None),
    };
    if !is_dir(&tree.path) {
        let mut args = vec!["worktree", "add", "-b", branch, &tree.path, from];
        if pushes.is_some() {
            args.insert(2, "--no-track");
        }
        if let Err(e) = must(repo, &args) {
            // the branch is there from an attempt before: use it
            if must(repo, &["worktree", "add", &tree.path, branch]).is_err() {
                return Err(e);
            }
        }
    }
    let Some(branches) = pushes else { return Ok(None) };
    let At::Pull(n) = t.at else { return Ok(None) };
    let none = match &branches[..] {
        // that it's the PR's is a guess: origin only says what commit each is at
        [to] if pushes_to(repo, &tree.path, branch, to)? => {
            return Ok(Some(format!("{}#{n}: a plain `git push` there goes to origin's branch {to}. It's taken for the PR's, as the only one at its commit: if it isn't, name the branch it's for.", t.repo)));
        }
        [to] => format!("its branch is {to}, and this repo is set up so that it can't be made where a push goes"),
        [] => "origin has no branch of its own for it (it's a fork's, or its branch is gone)".to_string(),
        many => format!("{} branches of origin are at its commit ({})", many.len(), many.iter().take(5).map(|b| b.as_str()).collect::<Vec<_>>().join(", ")),
    };
    Ok(Some(format!("{}#{n}: {none}, so a plain `git push` there goes nowhere: name the branch it's for.", t.repo)))
}

/// Have a plain `git push` in this worktree go to a branch of origin's, the PR's. Its own can't have that name: git has a
/// branch in one worktree only, and whoever made the PR may have it in theirs. So this worktree, and no other, pushes to
/// what its branch follows. Answers whether that can be
fn pushes_to(repo: &str, tree: &str, branch: &str, to: &str) -> Result<bool, String> {
    let is = |args: &[&str]| matches!(git(repo, &[&["config"], args].concat()), Ok((0, out, _)) if out.trim() != "false");
    // a worktree's own config is an extension, under which these two would hold for every worktree: git has whoever turns
    // it on move them (git-worktree(1)). An ordinary clone has neither
    if !is(&["--type=bool", "--get", "extensions.worktreeConfig"]) {
        if is(&["--type=bool", "--get", "core.bare"]) || is(&["--get", "core.worktree"]) {
            return Ok(false);
        }
        must(repo, &["config", "extensions.worktreeConfig", "true"])?;
    }
    must(repo, &["config", &format!("branch.{branch}.remote"), "origin"])?;
    must(repo, &["config", &format!("branch.{branch}.merge"), &format!("refs/heads/{to}")])?;
    must(tree, &["config", "--worktree", "push.default", "upstream"])?;
    Ok(true)
}

/// Fetch a PR's head to a ref. Answers the branches of origin that are at that commit: one is the PR's own, more can't be
/// told apart. Origin's default one alone is none: a PR that was merged, its branch gone, may be where that is
fn fetch(repo: &str, n: &str, to: &str) -> Result<Vec<String>, String> {
    let head = format!("refs/pull/{n}/head");
    let (code, out, e) = git(repo, &["ls-remote", "--symref", "origin", "HEAD", &head, "refs/heads/*"])?;
    if code != 0 {
        return Err(format!("couldn't ask origin for PR {n}: {e}"));
    }
    let lines: Vec<(&str, &str)> = out.lines().filter_map(|l| l.split_once('\t')).collect();
    let commit = lines.iter().find(|(_, name)| *name == head).map(|(c, _)| *c).ok_or(format!("origin has no PR {n}"))?;
    let default = lines.iter().find_map(|(c, name)| c.strip_prefix("ref: refs/heads/").filter(|_| *name == "HEAD"));
    let there: Vec<&str> = lines.iter().filter(|(c, _)| *c == commit).filter_map(|(_, name)| name.strip_prefix("refs/heads/")).collect();
    let branches = if there.len() == 1 && there.first().copied() == default { Vec::new() } else { strs(&there) };
    let mut args = strs(&["-C", repo, "fetch", "--quiet", "--no-tags", "origin", &format!("+{head}:{to}")]);
    if let [b] = &branches[..] {
        args.push(format!("+refs/heads/{b}:refs/remotes/origin/{b}"));
    }
    match run_within(FETCH, "git", args)? {
        (0, ..) => Ok(branches),
        (_, _, e) => Err(format!("couldn't fetch PR {n}: {}", e.lines().find(|l| !l.trim().is_empty()).unwrap_or("").trim())),
    }
}

impl Workspace {
    /// Why removing it would lose work, if it would: changes not committed, or commits
    /// that no other branch or remote has
    pub fn would_lose(&self) -> Option<String> {
        for Tree { path: tree, .. } in &self.trees {
            if !is_dir(tree) {
                continue;
            }
            let name = crate::base_name(tree);
            // (what can't be told may be lost)
            let asked = |args: &[&str]| match git(tree, args) {
                Ok((0, out, _)) => Ok(out),
                Ok((_, _, e)) | Err(e) => Err(cut(format!("git can't tell what's in {name}: {}", e.trim().replace('\n', " ")))),
            };
            match asked(&["status", "--porcelain"]) {
                Ok(out) if out.trim().is_empty() => {}
                Ok(_) => return Some(format!("uncommitted changes in {}", name)),
                Err(e) => return Some(e),
            }
            // commits that only its branch has, or another it has gone over to: on no other branch, and on no remote
            let own = format!("--exclude={}", self.branch);
            let at = match git(tree, &["symbolic-ref", "--quiet", "--short", "HEAD"]) {
                Ok((0, out, _)) => format!("--exclude={}", out.trim()),
                // on no branch
                _ => own.clone(),
            };
            // from where it is, and from its own branch, which goes with the workspace: it may have left commits there.
            // (either may be of no commit: it can remove the one, and start anew on the other)
            let mine = format!("refs/heads/{}", self.branch);
            let from = ["HEAD", &mine].into_iter().filter(|r| matches!(git(tree, &["rev-parse", "--verify", "--quiet", r]), Ok((0, ..))));
            let mut args = vec!["log", "--oneline"];
            args.extend(from);
            if args.len() == 2 {
                continue;
            }
            args.extend(["--not", &own, &at, "--branches", "--remotes"]);
            let n = match asked(&args) {
                Ok(out) => out.lines().filter(|l| !l.trim().is_empty()).count(),
                Err(e) => return Some(e),
            };
            if n > 0 {
                return Some(format!("{} commit{} in {} on no remote", n, if n == 1 { "" } else { "s" }, name));
            }
        }
        None
    }

    /// Remove it: its worktrees, its branch, and its folder
    pub fn remove(&self, force: bool) -> Result<(), String> {
        for Tree { path: tree, pull } in &self.trees {
            if !is_dir(tree) {
                continue;
            }
            let wrong = |e: &str| format!("{}: {e}", crate::base_name(tree));
            let repo = container::common_dir(tree).ok_or(wrong("it's no worktree any more"))?;
            let mut args = vec!["worktree", "remove"];
            if force {
                args.push("--force");
            }
            args.push(tree);
            let (code, _, err) = git(&repo, &args)?;
            if code != 0 {
                return Err(wrong(&err));
            }
            let _ = git(&repo, &["branch", "-D", &self.branch]);
            if let Some(pull) = pull {
                let _ = git(&repo, &["update-ref", "-d", pull]);
            }
        }
        let _ = run("rmdir", strs(&[&self.dir]));
        Ok(())
    }

    /// Remove one whose agent never began, so nobody has worked in it. If somebody has after all, it stays
    pub fn give_up(&self) -> Result<(), String> {
        self.would_lose().map_or(Ok(()), Err).and_then(|_| self.remove(false))
    }

    /// Remove the build output from an ended agent's: what git ignores in folders named `target`, cargo's. It's
    /// gigabytes for each agent, and made again by a build; the rest stays until it's cleaned
    pub fn sweep(&self) {
        for Tree { path: tree, .. } in &self.trees {
            if !is_dir(tree) {
                continue;
            }
            // -ff: a build may have cloned repos in there
            let args = strs(&["-C", tree, "clean", "-ffdqX", "--", ":(glob)**/target"]);
            match run_within(SWEEP, "git", args) {
                Ok((0, ..)) => {}
                Ok((_, _, e)) => log(format!("agent-runner: build output left in {}: {}", tree, e.trim())),
                Err(e) => log(format!("agent-runner: build output left in {}: {}", tree, e)),
            }
        }
    }
}
