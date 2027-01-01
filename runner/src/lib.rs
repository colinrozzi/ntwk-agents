//! The runner: see runner.pact.

#![no_std]

extern crate alloc;

mod activity;
mod container;
mod files;
mod kind;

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
    /// tmux's option for the socket sessions are on (-S or -L), and that
    socket: [String; 2],
    /// other sockets agents may have been started on: what tmux takes without that option
    elsewhere: Vec<String>,
    /// session -> which of those it's on
    found: BTreeMap<String, String>,
    /// your home, whose kinds and runner.toml it goes by: "" for neither
    home: String,
    /// the sessions whose containers were kept, the last time the others were removed
    kept: Option<BTreeSet<String>>,
    /// this tick: whether it has made a container, and the sessions whose containers it asks what they say
    made: bool,
    asks: BTreeSet<String>,
    /// the last it asked, for whose turn is next
    asked: String,
    /// agent -> why there was no container for it to go on in
    unmade: BTreeMap<String, String>,
    /// where workspaces go: "" for beside an agent's first repo, in `.agents`
    workspaces: String,
    /// (agent, what) published, until the core shows it: not published again meanwhile
    done: BTreeSet<(String, String)>,
    /// agent -> what it was last published to be doing, which the core may not show yet
    told: BTreeMap<String, Doing>,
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
    v.and_then(Value::as_bytes).unwrap_or_default().into_owned()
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
    // (its setup expands one before there's a state)
    let home = if STATE.is_set() { STATE.with(|st| st.home.clone()) } else { String::new() };
    if !home.is_empty() {
        match path.strip_prefix('~') {
            Some(rest) if rest.is_empty() || rest.starts_with('/') => return format!("{home}{rest}"),
            _ => {}
        }
    }
    match git("/", &["-c", &format!("ntwk.path={}", path), "config", "--type=path", "--get", "ntwk.path"]) {
        Ok((0, out, _)) => out.trim_end_matches('\n').to_string(),
        _ => path.to_string(),
    }
}

fn is_dir(dir: &str) -> bool {
    matches!(run("test", strs(&["-d", dir])), Ok((0, _)))
}

/// The sockets tmux may have had agents on: first where it's to be if the setup doesn't say, a path
/// that doesn't depend on TMUX_TMPDIR, its folder made; then what tmux takes by itself, with
/// TMUX_TMPDIR and without. An actor can't read the environment, but git runs an alias in its own
fn usual_sockets() -> Result<Vec<String>, String> {
    let ask = r#"alias.sockets=!at=tmux-$(id -u)/default; own=${XDG_RUNTIME_DIR:-/tmp}/$at
        mkdir -p -m 700 "${own%/*}"; printf '%s\n' "$own" "${TMUX_TMPDIR:-/tmp}/$at" "/tmp/$at"; :"#;
    match git("/", &["-c", ask, "sockets"])? {
        (0, out, _) if out.starts_with('/') => Ok(out.lines().map(|l| l.to_string()).collect()),
        (code, _, e) => Err(format!("couldn't tell where tmux's socket goes: git exit {}: {}", code, e)),
    }
}

/// tmux, on the runner's socket: where new sessions go
fn tmux(args: &[&str]) -> Result<(i32, String, String), String> {
    let mut all = STATE.with(|st| st.socket.to_vec());
    all.extend(strs(args));
    run_all("tmux", all)
}

/// tmux, on the socket a session is on
fn tmux_of(session: &str, args: &[&str]) -> Result<(i32, String), String> {
    let mut all = match STATE.with(|st| st.found.get(session).cloned()) {
        Some(path) => vec!["-S".to_string(), path],
        None => STATE.with(|st| st.socket.to_vec()),
    };
    all.extend(strs(args));
    run("tmux", all)
}

/// Whether a session is there, on the runner's socket or else on another it may have been started on
fn has(session: &str) -> bool {
    let target = format!("={}", session);
    let ask = ["has-session", "-t", &target];
    STATE.with_mut(|st| st.found.remove(session));
    if matches!(tmux(&ask), Ok((0, ..))) {
        return true;
    }
    for path in STATE.with(|st| st.elsewhere.clone()) {
        let mut all = strs(&["-S", &path]);
        all.extend(strs(&ask));
        if matches!(run("tmux", all), Ok((0, _))) {
            STATE.with_mut(|st| st.found.insert(session.to_string(), path));
            return true;
        }
    }
    false
}

/// The full path of the socket a session is on, for whoever attaches to it; "" for one with a name
fn socket_of(session: &str) -> String {
    STATE.with(|st| match st.found.get(session) {
        Some(path) => path.clone(),
        None if st.socket[0] == "-S" => st.socket[1].clone(),
        None => String::new(),
    })
}

fn kill(session: &str) {
    let _ = tmux_of(session, &["kill-session", "-t", &format!("={}", session)]);
}

/// What an agent is doing, a few words with that, and, if it's silent, since when
type Doing = (String, String, String);

/// What a session's pane says of its agent
struct Said {
    doing: Option<Doing>,
    /// in a container: that's been made, and the agent started in it
    up: bool,
    /// how it ended, in a container: its status alone doesn't say
    why: String,
    /// in a container: the runner asks that what it says (container.rs)
    asked: bool,
    /// the option with what it's doing, as it was set
    raw: String,
}

/// A session's pane
enum Pane {
    Alive(Said),
    /// exited, with its status
    Dead(String, Said),
    Gone,
}

/// The pane of a session, as tmux names it: `=name:` (exactly that session, its current window);
/// set-option, respawn-pane and display-message take a pane, so `=name` alone would be a window
fn pane_of(session: &str) -> String {
    format!("={}:", session)
}

fn pane(session: &str) -> Pane {
    // has-session first: display-message on a session that isn't there answers nothing, and exit 0
    if !has(session) {
        return Pane::Gone;
    }
    // -u: else, without a UTF-8 locale, tmux answers _ for anything not ASCII (and for newlines).
    // The activity is last, as it may be more than a line
    let ask = format!("#{{pane_dead}} #{{pane_dead_status}}\n%s #{{session_created}} #{{{}}}\n{}\n#{{{}}}|#{{{}}}|#{{{}}}\n#{{{}}}", activity::HOOKED, activity::HEARD, activity::ASKED, activity::UP, activity::WHY, activity::OPTION);
    match tmux_of(session, &["-u", "display-message", "-p", "-t", &pane_of(session), &ask]) {
        Ok((0, out)) => {
            let mut parts = out.splitn(5, '\n');
            let mut next = || parts.next().unwrap_or("");
            let (pane, times, heard, box_, said) = (next(), next(), next(), next(), next());
            // (an option set with a space at its end keeps it)
            let mut box_ = box_.splitn(3, '|').map(|x| x.trim());
            let (asked, up, why) = (box_.next() == Some("yes"), box_.next() == Some("yes"), box_.next().unwrap_or("").to_string());
            let doing = activity::read(said).or_else(|| activity::unheard(times)).map(|(is, note)| match activity::silent(&is, times, heard) {
                Some(since) => ("silent".to_string(), String::new(), since),
                None => (is, note, String::new()),
            });
            let said = Said { doing, up, why, asked, raw: said.trim_end().to_string() };
            match pane.trim().split_once(' ') {
                Some(("1", status)) => Pane::Dead(status.to_string(), said),
                _ if pane.trim() == "1" => Pane::Dead(String::new(), said),
                _ => Pane::Alive(said),
            }
        }
        _ => Pane::Gone,
    }
}

/// The pane of an agent. One in a container has no way to tmux, so first it's asked there what it says and, once it's
/// over, how it ended; and that's set on its session, as an agent outside one does itself. So it's there for the next
/// runner too
fn look(session: &str) -> Pane {
    let p = pane(session);
    let (said, status) = match &p {
        Pane::Alive(said) if said.asked && STATE.with(|st| st.asks.contains(session)) => (said, None),
        // (how it ended is set once, and last)
        Pane::Dead(status, said) if said.asked && said.why.is_empty() => (said, Some(status)),
        _ => return p,
    };
    let set = |option: &str, to: &str| {
        // the space keeps tmux from reading a last ; as its own
        let _ = tmux_of(session, &["set-option", "-t", &pane_of(session), option, &format!("{} ", to)]);
    };
    if let Some((up, doing)) = container::said(session) {
        let doing = doing.trim_end();
        if doing != said.raw && !doing.is_empty() {
            set(activity::OPTION, doing);
        }
        if up && !said.up {
            set(activity::UP, "yes");
        }
    }
    if let Some(status) = status {
        match container::ended(session, status) {
            Some(why) => set(activity::WHY, &why),
            // the next tick asks again
            None => log(format!("agent-runner: {}: couldn't tell yet how it ended", session)),
        }
    }
    pane(session)
}

/// A tmux session name of an agent: its name (what tmux allows of it) and the start of its id
fn session_name(name: &str, id: &str) -> String {
    let clean: String = name.chars().map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' { c } else { '-' }).collect();
    format!("{}-{}", clean, &id[..6.min(id.len())])
}

/// The id an agent had when it was started. Its session, workspace and conversation are named by it, so
/// one that was moved from the format before this keeps them
fn first_id(a: &Value) -> String {
    let was = text(field(a, "was"));
    if was.is_empty() {
        text(field(a, "id"))
    } else {
        was
    }
}

/// An agent's session
fn session_for(a: &Value) -> String {
    session_name(&text(field(a, "name")), &first_id(a))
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

/// Whether an agent runs in a container
fn contained(a: &Value) -> bool {
    text(field(a, "within")) == "container"
}

fn is_claude(a: &Value) -> bool {
    text(field(a, "run")) == "claude-code"
}

/// How many times an agent has crashed
fn crashes(a: &Value) -> u32 {
    match field(a, "crashes") {
        Some(Value::U32(n)) => *n,
        _ => 0,
    }
}

/// Whether a crashed agent is to go on: by itself the first time, after that when it's asked for
fn goes_on(a: &Value) -> bool {
    crashes(a) == 1 || matches!(field(a, "resume"), Some(Value::Bool(true)))
}

/// Whether a status says it was killed, as a shell gives a signal: by the kernel, for memory (9),
/// or for a fault of its own. Not by one that asks it to end. None at all: what ran it was killed
fn killed(status: &str) -> bool {
    matches!(status.trim(), "" | "132" | "134" | "135" | "136" | "137" | "139")
}

/// What an agent runs, as tmux's command: its words, no shell. One that crashed goes on with its
/// conversation, told why it stopped
fn command(a: &Value, again: bool) -> Vec<String> {
    let prompt = if again {
        format!("You were stopped: {}. This is a new container, with your conversation, your workspace and your home as they were. What you had running is gone. See where you were, and go on; if it was memory, use less at a time.", text(field(a, "crash")))
    } else {
        // its kind's brief first
        match (text(field(a, "brief")).trim(), text(field(a, "prompt"))) {
            ("", prompt) => prompt,
            (brief, prompt) => format!("{}\n\n{}", brief, prompt),
        }
    };
    match text(field(a, "run")).as_str() {
        "claude-code" => {
            // named as the agent, so other sessions can message it by that name
            let mut c = vec!["claude".to_string(), if again { "--resume" } else { "--session-id" }.to_string(), uuid(&first_id(a)), "--name".to_string(), text(field(a, "name")), "--settings".to_string(), activity::claude_settings(contained(a))];
            let model = text(field(a, "model"));
            if !model.is_empty() {
                c.extend(["--model".to_string(), model]);
            }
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
            call("running", vec![s(id), s(detail), s(&w), s(&b), s(&socket_of(detail))])
        }
        "crashed" => call("crashed", vec![s(id), s(detail)]),
        "resumed" => call("resumed", vec![s(id)]),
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
fn tell_activity(a: &Value, id: &str, doing: Option<Doing>) -> bool {
    let shown = (text(field(a, "activity")), text(field(a, "note")), text(field(a, "since")));
    if STATE.with(|st| st.told.get(id).map_or(false, |t| *t != shown)) {
        return false;
    }
    let Some(doing) = doing.filter(|d| *d != shown) else { return true };
    match call("activity", vec![s(id), s(&doing.0), s(&doing.1), s(&doing.2)]) {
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
        // commits that only its branch has, or another it has gone over to: on no other branch, and on no remote
        let own = format!("--exclude={}", w.branch.trim_start_matches("refs/heads/"));
        let at = match git(tree, &["symbolic-ref", "--quiet", "--short", "HEAD"]) {
            Ok((0, out, _)) => format!("--exclude={}", out.trim()),
            // on no branch
            _ => own.clone(),
        };
        if let Ok((0, out, _)) = git(tree, &["log", "--oneline", "HEAD", "--not", &own, &at, "--branches", "--remotes"]) {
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

// ── containers (container.rs) ───────────────────────────────────────────────

/// The most containers it asks in a tick what they say. Each takes about a tenth of a second, and may take seconds
const ASKS: usize = 4;

/// Whose containers to ask this tick: the next of them, in turn
fn take_turns(mine: &[&Value]) {
    let all: BTreeSet<String> = mine.iter().filter(|a| contained(a) && matches!(text(field(a, "status")).as_str(), "starting" | "running" | "crashed")).map(|a| session_for(a)).collect();
    STATE.with_mut(|st| {
        st.asks = all.iter().filter(|s| **s > st.asked).chain(all.iter()).take(ASKS).cloned().collect();
        if let Some(last) = all.iter().filter(|s| **s > st.asked).chain(all.iter()).take(ASKS.min(all.len())).last() {
            st.asked = last.clone();
        }
    });
}

/// Whether a container may be made now: one in each tick, which has half a minute
fn may_make(a: &Value) -> bool {
    !contained(a) || !STATE.with(|st| st.made)
}

/// Remove this runner's containers that no agent of its has: ones whose agent ended, or crashed and
/// waits, with no runner up to see it. Done when it starts, and when who has one changes
fn reap(mine: &[&Value]) {
    // a machine where none ever was may have no podman
    if !mine.iter().any(|a| contained(a)) {
        return;
    }
    let live: BTreeSet<String> = mine
        .iter()
        .filter(|a| contained(a))
        .filter(|a| match text(field(a, "status")).as_str() {
            "ended" => false,
            "crashed" => goes_on(a),
            _ => true,
        })
        .map(|a| session_for(a))
        .collect();
    if STATE.with(|st| st.kept.as_ref() == Some(&live)) {
        return;
    }
    if let Err(e) = container::reap(&live) {
        log(format!("agent-runner: containers may be left over: {}", e));
    }
    STATE.with_mut(|st| st.kept = Some(live));
}

/// An agent's end, or a crash, leaves nothing running, and no container
fn remove_container(a: &Value, session: &str) {
    if contained(a) {
        if let Err(e) = container::remove(session) {
            log(format!("agent-runner: {}'s container may be left over: {}", session, e));
        }
    }
}

/// An agent's end: its container goes, and its build output, and then it's told, so one whose runner stops in between
/// is still running to the next, which does both
fn end(a: &Value, id: &str, session: &str, why: &str) {
    if STATE.with(|st| st.done.contains(&(id.to_string(), "ended".to_string()))) {
        return;
    }
    remove_container(a, session);
    if let Some(w) = workspace(a, session) {
        sweep(&w);
    }
    tell(id, "ended", why);
}

fn clean(a: &Value, id: &str, session: &str) {
    // once for each time it's asked: two asks may arrive together, and each is owed an answer
    let once = format!("cleaned {:?} of {:?}", field(a, "cleaned"), field(a, "cleans"));
    let tell = |_: &str, _: &str, why: &str| tell_as(id, &once, "cleaned", why, None);
    let ws = workspace(a, session);
    if ws.is_none() && !contained(a) {
        return tell(id, "cleaned", "kept: it has no workspace");
    }
    let force = text(field(a, "clean")) == "asked force";
    if !force {
        if let Some(why) = ws.as_ref().and_then(would_lose) {
            return tell(id, "cleaned", &format!("kept: {} (/clean force removes it anyway)", why));
        }
    }
    let removed = ws.map_or(Ok(()), |w| remove(&w, force)).and_then(|_| if contained(a) { container::clean(session) } else { Ok(()) });
    match removed {
        Ok(()) => tell(id, "cleaned", "done"),
        Err(e) => tell(id, "cleaned", &format!("kept: {}", e)),
    }
}

/// Whether an agent still has to be given what its kind says: that's published, and what the core then
/// shows is what it's started with, so its record is what it got
fn unbriefed(a: &Value) -> bool {
    !text(field(a, "kind")).is_empty() && text(field(a, "brief-id")).is_empty()
}

fn brief(a: &Value, id: &str) {
    let once = (id.to_string(), "briefed".to_string());
    if STATE.with(|st| st.done.contains(&once)) {
        return;
    }
    match kind::brief(a, id) {
        Ok(()) => STATE.with_mut(|st| {
            st.done.insert(once);
        }),
        Err(e) => tell(id, "ended", &e),
    }
}

/// Start an agent; or, `again`, one that crashed
fn start(a: &Value, id: &str, session: &str, again: bool) {
    let boxed = contained(a);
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
    let mut cmd = command(a, again);
    if cmd.is_empty() {
        return tell(id, "ended", "nothing to run");
    }
    if boxed {
        let reads: Vec<String> = text(field(a, "reads")).split_whitespace().map(here).collect();
        if let Some(r) = reads.iter().find(|r| !is_dir(r)) {
            return tell(id, "ended", &format!("no such directory: {}", r));
        }
        STATE.with_mut(|st| st.made = true);
        cmd = match container::make(session, &dir, ws.as_ref(), &reads, cmd) {
            Ok(c) => c,
            Err(e) => {
                let why = format!("couldn't make its container: {}", e);
                // one that's to go on has crashed again, and waits
                if again {
                    log(format!("agent-runner: {} {}", &id[..8], why));
                    STATE.with_mut(|st| st.unmade.insert(id.to_string(), why));
                    return;
                }
                return end(a, id, session, &why);
            }
        };
    }
    let target = pane_of(session);
    // the session first, holding a placeholder; then keep its end (remain-on-exit); then the
    // agent in place of the placeholder. So even an agent that exits at once leaves its status
    let mut args: Vec<&str> = vec!["new-session", "-d", "-s", session, "-c", &dir, "cat"];
    args.extend([";", "set-option", "-t", &target, "remain-on-exit", "on"]);
    if is_claude(a) {
        args.extend([";", "set-option", "-t", &target, activity::HOOKED, "yes"]);
    }
    if boxed {
        args.extend([";", "set-option", "-t", &target, activity::ASKED, "yes"]);
    }
    args.extend([";", "respawn-pane", "-k", "-t", &target, "-c", &dir]);
    args.extend(cmd.iter().map(|c| c.as_str()));
    match tmux(&args) {
        // it's running once it has begun in there, which may be a while: it waits for memory
        Ok((0, ..)) if boxed => {}
        Ok((0, ..)) => tell_with(id, "running", session, ws.as_ref()),
        Ok((code, _, e)) => match pane(session) {
            Pane::Gone => end(a, id, session, &format!("couldn't start it (tmux exit {}: {})", code, e.trim().replace('\n', " "))),
            _ if boxed => {}
            _ => tell_with(id, "running", session, ws.as_ref()),
        },
        Err(e) => end(a, id, session, &format!("couldn't start it: {}", e)),
    }
}

/// Whether an agent can go on after a crash: it has a conversation to go back to, and in a new
/// container nothing of what died
fn resumable(a: &Value) -> bool {
    contained(a) && is_claude(a)
}

fn crash(a: &Value, id: &str, session: &str, why: &str) {
    let once = format!("crashed {}", crashes(a) + 1);
    if !STATE.with(|st| st.done.contains(&(id.to_string(), once.clone()))) {
        remove_container(a, session);
        tell_as(id, &once, "crashed", why, None);
    }
}

fn reconcile() -> Result<(), String> {
    // at a start, the core has a part of what its node holds: agents it doesn't know of yet, whose
    // containers would be removed, and ones that ended, which would be started again
    if !matches!(call("has-read", vec![])?, Value::Bool(true)) {
        return Ok(());
    }
    let (me, agents) = (STATE.with(|st| st.key.clone()), call("agents", vec![])?);
    let mine: Vec<&Value> = items(&agents).iter().filter(|a| text(field(a, "runner")) == me).collect();
    reap(&mine);
    take_turns(&mine);
    STATE.with_mut(|st| st.made = false);
    for a in mine {
        let id = text(field(a, "id"));
        let session = session_for(a);
        match text(field(a, "status")).as_str() {
            "starting" => match look(&session) {
                // it waits for memory
                Pane::Alive(ref said) if contained(a) && !said.up => {}
                Pane::Dead(_, ref said) if said.asked && said.why.is_empty() => {}
                Pane::Dead(_, ref said) if contained(a) && !said.up => {
                    end(a, &id, &session, &format!("couldn't start it in its container: {}", said.why));
                    kill(&session);
                }
                // it's up, or a runner before this one started it
                Pane::Alive(_) | Pane::Dead(..) => tell_with(&id, "running", &session, workspace(a, &session).as_ref()),
                // one that was moved here ran before that: what became of it may still be on its way, from
                // where that was signed. It isn't started again
                Pane::Gone if !text(field(a, "was")).is_empty() => {}
                Pane::Gone if unbriefed(a) => brief(a, &id),
                Pane::Gone if !STATE.with(|st| st.done.contains(&(id.clone(), "running".to_string()))) && may_make(a) => start(a, &id, &session, false),
                Pane::Gone => {}
            },
            "running" => match look(&session) {
                Pane::Alive(said) => {
                    tell_activity(a, &id, said.doing);
                }
                // the last it said first (its result, perhaps), and its end once that's shown
                Pane::Dead(_, ref said) if !tell_activity(a, &id, said.doing.clone()) => {}
                // how it ended can't be told yet
                Pane::Dead(_, ref said) if said.asked && said.why.is_empty() => {}
                Pane::Dead(status, said) => {
                    let why = if said.why.is_empty() { format!("exited {}", status) } else { said.why };
                    if resumable(a) && (killed(&status) || why == container::KILLED) {
                        // its pane stays, to be looked at, until it goes on
                        crash(a, &id, &session, &why);
                    } else {
                        end(a, &id, &session, &why);
                        kill(&session);
                    }
                }
                Pane::Gone if resumable(a) => {
                    let unmade = STATE.with(|st| st.unmade.get(&id).cloned());
                    crash(a, &id, &session, unmade.as_deref().unwrap_or("its session is gone"));
                }
                Pane::Gone => end(a, &id, &session, "its session is gone"),
            },
            "crashed" if goes_on(a) => {
                let n = crashes(a);
                let trying = (id.clone(), format!("trying {}", n));
                match look(&session) {
                    Pane::Alive(ref said) if !said.up => {}
                    Pane::Dead(..) | Pane::Gone if !STATE.with(|st| st.done.contains(&trying)) => {
                        if !may_make(a) {
                            continue;
                        }
                        STATE.with_mut(|st| st.unmade.remove(&id));
                        kill(&session);
                        STATE.with_mut(|st| st.done.insert(trying));
                        start(a, &id, &session, true);
                    }
                    // and if that's over already, it's crashed again, or ended
                    _ => tell_as(&id, &format!("resumed {}", n), "resumed", "", None),
                }
            }
            // it waits to be asked for, or stopped
            "crashed" => {}
            "stopping" => {
                let had = !text(field(a, "session")).is_empty();
                if !matches!(pane(&session), Pane::Gone) {
                    kill(&session);
                }
                end(a, &id, &session, if had { "stopped" } else { "stopped before it started" });
            }
            "ended" if text(field(a, "clean")).starts_with("asked") => clean(a, &id, &session),
            // ended: the core shows it, so forget what was published
            _ => STATE.with_mut(|st| {
                st.done.retain(|(i, _)| *i != id);
                st.told.remove(&id);
                st.unmade.remove(&id);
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
fn setup(core: String, name: String, socket: String, workspaces: String, home: String) -> Value {
    // one with a name is a test's, or for someone who keeps it apart: nothing's elsewhere
    let named = !socket.is_empty() && !socket.starts_with(|c| c == '/' || c == '~');
    let (socket, elsewhere) = if named {
        (strs(&["-L", &socket]), Vec::new())
    } else {
        let usual = match usual_sockets() {
            Ok(u) => u,
            Err(e) => return answer(Err(e), ValueType::String),
        };
        let own = if socket.is_empty() { usual[0].clone() } else { here(&socket) };
        let mut others: Vec<String> = Vec::new();
        for u in usual {
            if u != own && !others.contains(&u) {
                others.push(u);
            }
        }
        (vec!["-S".to_string(), own], others)
    };
    let socket = [socket[0].clone(), socket[1].clone()];
    STATE.set(State { core, key: String::new(), socket, elsewhere, found: BTreeMap::new(), home: home.trim_end_matches('/').to_string(), kept: None, made: false, asks: BTreeSet::new(), asked: String::new(), unmade: BTreeMap::new(), workspaces, done: BTreeSet::new(), told: BTreeMap::new() });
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
