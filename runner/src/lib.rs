//! The runner: see runner.pact.

#![no_std]

extern crate alloc;

mod activity;

use alloc::boxed::Box;
use alloc::collections::{BTreeMap, BTreeSet};
use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec;
use alloc::vec::Vec;
use packr_guest::{export, import, pack_types, Value, ValueType};
use theater_guest::StateCell;

packr_guest::setup_guest!();

pack_types!(file = "runner.pact");

#[import(module = "theater:simple/self", name = "log")]
fn log(msg: String);
#[import(module = "theater:simple/rpc", name = "call")]
fn rpc_call(actor_id: String, function: String, params: Value, options: Value) -> Value;
#[import(module = "theater:simple/process", name = "run")]
fn p_run(spec: Value, input: Vec<u8>, timeout_ms: Value) -> Value;

struct State {
    core: String,
    key: String,
    socket: String,
    /// where workspaces go: "" for beside an agent's first repo, in `.agents`
    workspaces: String,
    /// (agent, what) published, until the core shows it: not published again meanwhile
    done: BTreeSet<(String, String)>,
    /// agent -> the activity and note last published, which the core may not show yet
    told: BTreeMap<String, (String, String)>,
}

static STATE: StateCell<State> = StateCell::new();

// ── values ──────────────────────────────────────────────────────────────────

fn s(x: &str) -> Value {
    Value::String(x.to_string())
}

fn field<'a>(v: &'a Value, name: &str) -> Option<&'a Value> {
    match v {
        Value::Record { fields, .. } => fields.iter().find(|(n, _)| n == name).map(|(_, v)| v),
        _ => None,
    }
}

fn items(v: &Value) -> &[Value] {
    match v {
        Value::List { items, .. } => items,
        _ => &[],
    }
}

fn text(v: Option<&Value>) -> String {
    match v {
        Some(Value::String(x)) => x.clone(),
        _ => String::new(),
    }
}

fn bytes(v: Option<&Value>) -> Vec<u8> {
    v.map(|l| items(l).iter().filter_map(|x| if let Value::U8(b) = x { Some(*b) } else { None }).collect()).unwrap_or_default()
}

fn answer(r: Result<Value, String>, ok_type: ValueType) -> Value {
    if let Err(ref e) = r {
        log(format!("agent-runner: {}", e));
    }
    match r {
        Ok(v) => Value::Result { ok_type, err_type: ValueType::String, value: Ok(Box::new(v)) },
        Err(e) => Value::Result { ok_type, err_type: ValueType::String, value: Err(Box::new(Value::String(e))) },
    }
}

fn unit() -> Value {
    answer(Ok(Value::Tuple(vec![])), ValueType::Tuple(vec![]))
}

fn call(f: &str, args: Vec<Value>) -> Result<Value, String> {
    let core = STATE.with(|st| st.core.clone());
    let opts = Value::Option { inner_type: ValueType::U64, value: None };
    match rpc_call(core, format!("ntwk:agents/core.{}", f), Value::Tuple(args), opts) {
        Value::Result { value: Ok(v), .. } => Ok(*v),
        Value::Result { value: Err(e), .. } => Err(match *e {
            Value::String(m) => m,
            other => format!("{:?}", other),
        }),
        other => Ok(other),
    }
}

// ── processes ───────────────────────────────────────────────────────────────

/// Run a program to its end: its exit code and stdout
fn run(program: &str, args: Vec<String>) -> Result<(i32, String), String> {
    run_all(program, args).map(|(code, out, _)| (code, out))
}

/// Run a program to its end: its exit code, stdout and stderr
fn run_all(program: &str, args: Vec<String>) -> Result<(i32, String, String), String> {
    run_within(10_000, program, args)
}

/// The same, with its own limit, in milliseconds
fn run_within(limit: u64, program: &str, args: Vec<String>) -> Result<(i32, String, String), String> {
    let spec = Value::Record {
        type_name: "spawn-spec".to_string(),
        fields: vec![
            ("program".to_string(), s(program)),
            ("args".to_string(), Value::List { elem_type: ValueType::String, items: args.into_iter().map(Value::String).collect() }),
            ("cwd".to_string(), Value::Option { inner_type: ValueType::String, value: None }),
            ("env".to_string(), Value::List { elem_type: ValueType::Tuple(vec![ValueType::String, ValueType::String]), items: Vec::new() }),
            ("clear-env".to_string(), Value::Bool(false)),
            ("pty".to_string(), Value::Option { inner_type: ValueType::Tuple(vec![ValueType::U16, ValueType::U16]), value: None }),
            ("stdin".to_string(), s("null")),
            ("stdout".to_string(), s("")),
            ("stderr".to_string(), s("")),
        ],
    };
    let timeout = Value::Option { inner_type: ValueType::U64, value: Some(Box::new(Value::U64(limit))) };
    let out = match p_run(spec, Vec::new(), timeout) {
        Value::Result { value: Ok(v), .. } => *v,
        Value::Result { value: Err(e), .. } => return Err(format!("{}: {:?}", program, e)),
        other => other,
    };
    let status = field(&out, "status").cloned().unwrap_or(Value::Bool(false));
    let code = match field(&status, "exit-code") {
        Some(Value::Option { value: Some(c), .. }) => match **c {
            Value::S32(n) => n,
            _ => -1,
        },
        _ => -1,
    };
    Ok((code, String::from_utf8_lossy(&bytes(field(&out, "stdout"))).into_owned(), String::from_utf8_lossy(&bytes(field(&out, "stderr"))).into_owned()))
}

fn strs(args: &[&str]) -> Vec<String> {
    args.iter().map(|a| a.to_string()).collect()
}

/// git, in a repo or worktree: exit code, stdout, and the first line of stderr
fn git(dir: &str, args: &[&str]) -> Result<(i32, String, String), String> {
    let mut all = strs(&["-C", dir]);
    all.extend(strs(args));
    run_all("git", all).map(|(c, o, e)| (c, o, e.lines().find(|l| !l.trim().is_empty()).unwrap_or("").trim().to_string()))
}

/// A path as it is on this machine: `~` is the home here, not where the agent was asked for. An
/// actor has no $HOME to read, but git, which has this machine's, expands a path in its config
fn here(path: &str) -> String {
    if !path.starts_with('~') {
        return path.to_string();
    }
    match git("/", &["-c", &format!("ntwk.path={}", path), "config", "--type=path", "--get", "ntwk.path"]) {
        Ok((0, out, _)) => out.trim_end_matches('\n').to_string(),
        _ => path.to_string(),
    }
}

fn is_dir(dir: &str) -> bool {
    matches!(run("test", strs(&["-d", dir])), Ok((0, _)))
}

fn tmux(args: &[&str]) -> Result<(i32, String), String> {
    let socket = STATE.with(|st| st.socket.clone());
    let mut all: Vec<String> = Vec::new();
    if !socket.is_empty() {
        all.push("-L".to_string());
        all.push(socket);
    }
    all.extend(args.iter().map(|a| a.to_string()));
    run("tmux", all)
}

/// A session's pane, and what its agent says it's doing (activity and note), if it says
enum Pane {
    Alive(Option<(String, String)>),
    /// exited, with its status
    Dead(String, Option<(String, String)>),
    Gone,
}

/// The pane of a session, as tmux names it: `=name:` (exactly that session, its current window);
/// set-option, respawn-pane and display-message take a pane, so `=name` alone would be a window
fn pane_of(session: &str) -> String {
    format!("={}:", session)
}

fn pane(session: &str) -> Pane {
    // has-session first: display-message on a session that isn't there answers nothing, and exit 0
    if !matches!(tmux(&["has-session", "-t", &format!("={}", session)]), Ok((0, _))) {
        return Pane::Gone;
    }
    // -u: else, without a UTF-8 locale, tmux answers _ for anything not ASCII (and for newlines).
    // The activity is last, as it may be more than a line
    let ask = format!("#{{pane_dead}} #{{pane_dead_status}}\n%s #{{session_created}} #{{{}}}\n#{{{}}}", activity::HOOKED, activity::OPTION);
    match tmux(&["-u", "display-message", "-p", "-t", &pane_of(session), &ask]) {
        Ok((0, out)) => {
            let mut parts = out.splitn(3, '\n');
            let (pane, times, said) = (parts.next().unwrap_or(""), parts.next().unwrap_or(""), parts.next().unwrap_or(""));
            let doing = activity::read(said).or_else(|| activity::unheard(times));
            match pane.trim().split_once(' ') {
                Some(("1", status)) => Pane::Dead(status.to_string(), doing),
                _ if pane.trim() == "1" => Pane::Dead(String::new(), doing),
                _ => Pane::Alive(doing),
            }
        }
        _ => Pane::Gone,
    }
}

/// A tmux session name of an agent: its name (what tmux allows of it) and the start of its id
fn session_name(name: &str, id: &str) -> String {
    let clean: String = name.chars().map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' { c } else { '-' }).collect();
    format!("{}-{}", clean, &id[..6.min(id.len())])
}

/// A UUID made from an agent's id, for its Claude Code session (version 4, its variant bits set)
fn uuid(id: &str) -> String {
    let mut h: Vec<char> = id.chars().take(32).collect();
    h.resize(32, '0');
    h[12] = '4';
    let v = h[16].to_digit(16).unwrap_or(0);
    h[16] = core::char::from_digit((v & 3) | 8, 16).unwrap();
    let h: String = h.into_iter().collect();
    format!("{}-{}-{}-{}-{}", &h[..8], &h[8..12], &h[12..16], &h[16..20], &h[20..])
}

/// What an agent runs, as tmux's command: its words, no shell
fn command(a: &Value) -> Vec<String> {
    let prompt = text(field(a, "prompt"));
    match text(field(a, "run")).as_str() {
        "claude-code" => {
            // named as the agent, so other sessions can message it by that name
            let mut c = vec!["claude".to_string(), "--session-id".to_string(), uuid(&text(field(a, "id"))), "--name".to_string(), text(field(a, "name")), "--settings".to_string(), activity::claude_settings()];
            if !prompt.trim().is_empty() {
                c.push(prompt);
            }
            c
        }
        _ => prompt.split_whitespace().map(|w| w.to_string()).collect(),
    }
}

// ── reconciling ─────────────────────────────────────────────────────────────

/// Publish what became of an agent, once
fn tell(id: &str, what: &str, detail: &str) {
    tell_with(id, what, detail, None)
}

fn tell_with(id: &str, what: &str, detail: &str, ws: Option<&Workspace>) {
    tell_as(id, what, what, detail, ws)
}

/// Publish what became of an agent, once for each `once`: what, or which ask it answers
fn tell_as(id: &str, once: &str, what: &str, detail: &str, ws: Option<&Workspace>) {
    let k = (id.to_string(), once.to_string());
    if STATE.with(|st| st.done.contains(&k)) {
        return;
    }
    let r = match what {
        "running" => {
            let (w, b) = ws.map(|w| (w.dir.clone(), w.branch.clone())).unwrap_or_default();
            call("running", vec![s(id), s(detail), s(&w), s(&b)])
        }
        "cleaned" => call("cleaned", vec![s(id), s(detail)]),
        _ => call("ended", vec![s(id), s(detail)]),
    };
    match r {
        Ok(_) => {
            log(format!("agent-runner: {} {}: {}", &id[..8], what, detail));
            STATE.with_mut(|st| st.done.insert(k));
        }
        Err(e) => log(format!("agent-runner: {} {}: {}", &id[..8], what, e)),
    }
}

/// Publish what an agent is doing, if that's news. One at a time: the next waits until the core
/// shows the last, so each follows the one before. Answers whether there's nothing on its way
fn tell_activity(a: &Value, id: &str, doing: Option<(String, String)>) -> bool {
    let shown = (text(field(a, "activity")), text(field(a, "note")));
    if STATE.with(|st| st.told.get(id).map_or(false, |t| *t != shown)) {
        return false;
    }
    let Some(doing) = doing.filter(|d| *d != shown) else { return true };
    match call("activity", vec![s(id), s(&doing.0), s(&doing.1)]) {
        Ok(_) => {
            log(format!("agent-runner: {} {}: {}", &id[..8], doing.0, doing.1));
            STATE.with_mut(|st| st.told.insert(id.to_string(), doing));
            false
        }
        Err(e) => {
            log(format!("agent-runner: {} {}: {}", &id[..8], doing.0, e));
            true
        }
    }
}

// ── workspaces ──────────────────────────────────────────────────────────────

/// An agent's workspace: a worktree of each of its repos, side by side as the repos are (so a
/// path from one to another, like ../ntwk, still works), on a branch of the agent's own
struct Workspace {
    dir: String,
    branch: String,
    base: String,
    /// (repo, its worktree)
    trees: Vec<(String, String)>,
}

fn base_name(path: &str) -> &str {
    path.trim_end_matches('/').rsplit('/').next().unwrap_or(path)
}

fn parent(path: &str) -> &str {
    let p = path.trim_end_matches('/');
    match p.rfind('/') {
        Some(0) => "/",
        Some(i) => &p[..i],
        None => ".",
    }
}

/// An agent's workspace, if it has repos
fn workspace(a: &Value, session: &str) -> Option<Workspace> {
    let repos: Vec<String> = text(field(a, "repos")).split_whitespace().map(here).collect();
    if repos.is_empty() {
        return None;
    }
    let root = STATE.with(|st| st.workspaces.clone());
    let root = if root.is_empty() { format!("{}/.agents", parent(&repos[0])) } else { root };
    let dir = format!("{}/{}", root.trim_end_matches('/'), session);
    let trees = repos.iter().map(|r| (r.clone(), format!("{}/{}", dir, base_name(r)))).collect();
    Some(Workspace { dir, branch: format!("agent/{}", session), base: text(field(a, "base")), trees })
}

/// Make a workspace's worktrees (keeping any already there: a runner before this one's)
fn make(w: &Workspace) -> Result<(), String> {
    let mut names = BTreeSet::new();
    for (repo, _) in &w.trees {
        if !names.insert(base_name(repo).to_string()) {
            return Err(format!("two repos named {}", base_name(repo)));
        }
    }
    for (repo, tree) in &w.trees {
        if is_dir(tree) {
            continue;
        }
        let base = if w.base.is_empty() { "HEAD" } else { &w.base };
        let (code, _, err) = git(repo, &["worktree", "add", "-b", &w.branch, tree, base])?;
        if code != 0 {
            // the branch is there from an attempt before: use it
            let (code2, _, err2) = git(repo, &["worktree", "add", tree, &w.branch])?;
            if code2 != 0 {
                return Err(format!("{}: {}", base_name(repo), if err.is_empty() { err2 } else { err }));
            }
        }
    }
    Ok(())
}

/// Why removing a workspace would lose work, if it would: changes not committed, or commits
/// that no other branch or remote has
fn would_lose(w: &Workspace) -> Option<String> {
    for (_, tree) in &w.trees {
        if !is_dir(tree) {
            continue;
        }
        let name = base_name(tree);
        if let Ok((0, out, _)) = git(tree, &["status", "--porcelain"]) {
            if !out.trim().is_empty() {
                return Some(format!("uncommitted changes in {}", name));
            }
        }
        // commits that only its branch has: on no other branch, and on no remote
        let own = format!("--exclude={}", w.branch.trim_start_matches("refs/heads/"));
        if let Ok((0, out, _)) = git(tree, &["log", "--oneline", "HEAD", "--not", &own, "--branches", "--remotes"]) {
            let n = out.lines().filter(|l| !l.trim().is_empty()).count();
            if n > 0 {
                return Some(format!("{} commit{} in {} on no remote", n, if n == 1 { "" } else { "s" }, name));
            }
        }
    }
    None
}

/// Remove a workspace: its worktrees, its branch, and its folder
fn remove(w: &Workspace, force: bool) -> Result<(), String> {
    for (repo, tree) in &w.trees {
        if is_dir(tree) {
            let mut args = vec!["worktree", "remove"];
            if force {
                args.push("--force");
            }
            args.push(tree);
            let (code, _, err) = git(repo, &args)?;
            if code != 0 {
                return Err(format!("{}: {}", base_name(repo), err));
            }
        }
        let _ = git(repo, &["branch", "-D", &w.branch]);
    }
    let _ = run("rmdir", strs(&[&w.dir]));
    Ok(())
}

/// The longest it takes over an agent's build output, in milliseconds
const SWEEP: u64 = 30_000;

/// Remove the build output from an ended agent's workspace: what git ignores in folders named
/// `target`, cargo's. It's gigabytes for each agent, and made again by a build; the rest of the
/// workspace stays until it's cleaned
fn sweep(w: &Workspace) {
    for (_, tree) in &w.trees {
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

/// An agent's end: its build output goes, and then it's told, so one whose runner stops in between
/// is still running to the next, which does both
fn end(a: &Value, id: &str, session: &str, why: &str) {
    if STATE.with(|st| st.done.contains(&(id.to_string(), "ended".to_string()))) {
        return;
    }
    if let Some(w) = workspace(a, session) {
        sweep(&w);
    }
    tell(id, "ended", why);
}

fn clean(a: &Value, id: &str, session: &str) {
    // once for each time it's asked: two asks may arrive together, and each is owed an answer
    let once = format!("cleaned {:?} of {:?}", field(a, "cleaned"), field(a, "cleans"));
    let tell = |_: &str, _: &str, why: &str| tell_as(id, &once, "cleaned", why, None);
    let Some(w) = workspace(a, session) else { return tell(id, "cleaned", "kept: it has no workspace") };
    let force = text(field(a, "clean")) == "asked force";
    if !force {
        if let Some(why) = would_lose(&w) {
            return tell(id, "cleaned", &format!("kept: {} (/clean force removes it anyway)", why));
        }
    }
    match remove(&w, force) {
        Ok(()) => tell(id, "cleaned", "done"),
        Err(e) => tell(id, "cleaned", &format!("kept: {}", e)),
    }
}

fn start(a: &Value, id: &str, session: &str) {
    let ws = workspace(a, session);
    let dir = match &ws {
        Some(w) => {
            if let Err(e) = make(w) {
                return tell(id, "ended", &format!("couldn't make its workspace: {}", e));
            }
            w.trees[0].1.clone()
        }
        None => here(&text(field(a, "dir"))),
    };
    if !is_dir(&dir) {
        // tmux would start it in the home directory instead: don't
        return tell(id, "ended", &format!("no such directory: {}", dir));
    }
    let cmd = command(a);
    if cmd.is_empty() {
        return tell(id, "ended", "nothing to run");
    }
    let target = pane_of(session);
    // the session first, holding a placeholder; then keep its end (remain-on-exit); then the
    // agent in place of the placeholder. So even an agent that exits at once leaves its status
    let mut args: Vec<&str> = vec!["new-session", "-d", "-s", session, "-c", &dir, "cat"];
    args.extend([";", "set-option", "-t", &target, "remain-on-exit", "on"]);
    if text(field(a, "run")) == "claude-code" {
        args.extend([";", "set-option", "-t", &target, activity::HOOKED, "yes"]);
    }
    args.extend([";", "respawn-pane", "-k", "-t", &target, "-c", &dir]);
    args.extend(cmd.iter().map(|c| c.as_str()));
    match tmux(&args) {
        Ok((0, _)) => tell_with(id, "running", session, ws.as_ref()),
        Ok((code, _)) => match pane(session) {
            Pane::Gone => tell(id, "ended", &format!("couldn't start it (tmux exit {})", code)),
            _ => tell_with(id, "running", session, ws.as_ref()),
        },
        Err(e) => tell(id, "ended", &format!("couldn't start it: {}", e)),
    }
}

fn reconcile() -> Result<(), String> {
    let (me, agents) = (STATE.with(|st| st.key.clone()), call("agents", vec![])?);
    let mine: Vec<&Value> = items(&agents).iter().filter(|a| text(field(a, "runner")) == me).collect();
    for a in mine {
        let id = text(field(a, "id"));
        let session = session_name(&text(field(a, "name")), &id);
        match text(field(a, "status")).as_str() {
            "starting" => match pane(&session) {
                // a runner before this one started it
                Pane::Alive(_) | Pane::Dead(..) => tell_with(&id, "running", &session, workspace(a, &session).as_ref()),
                Pane::Gone if !STATE.with(|st| st.done.contains(&(id.clone(), "running".to_string()))) => start(a, &id, &session),
                Pane::Gone => {}
            },
            "running" => match pane(&session) {
                Pane::Alive(doing) => {
                    tell_activity(a, &id, doing);
                }
                // the last it said first (its result, perhaps), and its end once that's shown
                Pane::Dead(_, ref doing) if !tell_activity(a, &id, doing.clone()) => {}
                Pane::Dead(status, _) => {
                    end(a, &id, &session, &format!("exited {}", status));
                    let _ = tmux(&["kill-session", "-t", &format!("={}", session)]);
                }
                Pane::Gone => end(a, &id, &session, "its session is gone"),
            },
            "stopping" => {
                let had = !text(field(a, "session")).is_empty();
                if !matches!(pane(&session), Pane::Gone) {
                    let _ = tmux(&["kill-session", "-t", &format!("={}", session)]);
                }
                end(a, &id, &session, if had { "stopped" } else { "stopped before it started" });
            }
            "ended" if text(field(a, "clean")).starts_with("asked") => clean(a, &id, &session),
            // ended: the core shows it, so forget what was published
            _ => STATE.with_mut(|st| {
                st.done.retain(|(i, _)| *i != id);
                st.told.remove(&id);
            }),
        }
    }
    Ok(())
}

// ── exports ─────────────────────────────────────────────────────────────────

#[export(name = "theater:simple/actor.init")]
fn init(_config: Value) -> Value {
    unit()
}

#[export(name = "ntwk:agents/runner.setup")]
fn setup(core: String, name: String, socket: String, workspaces: String) -> Value {
    STATE.set(State { core, key: String::new(), socket, workspaces, done: BTreeSet::new(), told: BTreeMap::new() });
    let r = call("announce", vec![s(&name)]).and_then(|k| match k {
        Value::String(k) => Ok(k),
        other => Err(format!("announce: {:?}", other)),
    });
    if let Ok(ref k) = r {
        STATE.with_mut(|st| st.key = k.clone());
        log(format!("agent-runner: {} is runner {}", name, &k[..8]));
    }
    answer(r.map(Value::String), ValueType::String)
}

#[export(name = "ntwk:agents/runner.tick")]
fn tick() -> Value {
    if STATE.is_set() && !STATE.with(|st| st.key.is_empty()) {
        if let Err(e) = reconcile() {
            log(format!("agent-runner: {}", e));
        }
    }
    unit()
}

#[export(name = "theater:simple/process-client.on-output")]
fn on_output(_process_id: String, _stream: String, _data: Vec<u8>) -> Value {
    unit()
}

#[export(name = "theater:simple/process-client.on-exit")]
fn on_exit(_process_id: String, _status: Value) -> Value {
    unit()
}

#[export(name = "theater:simple/process-client.handle-process-transfer")]
fn handle_process_transfer(_process_id: String) -> Value {
    unit()
}
