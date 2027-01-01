//! Agents in containers: the runner makes one for each, with podman, has it run the agent, and removes it. The design,
//! and why each mount is what it is: docs/podman.md. What's this machine's is in `~/.config/ntwk-agents/runner.toml`
//! (README.md, Containers), which is read each time a container is made.
//!
//! A container runs nothing itself (`sleep`), so there can be a shell beside the agent (`podman exec -it
//! ntwk-<session> bash`), and the agent's end is told from its container's. The agent's pane in tmux is a `podman exec`
//! in it, of the image's ntwk-agents-room (podman/room.rs): that waits for room in memory, then becomes the agent.
//! Theater keeps all that a program is given and says in the runner's chain, so what's secret (the GitHub token,
//! ~/.claude.json) is only ever mounted, and read in there.

use alloc::collections::BTreeSet;
use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec;
use alloc::vec::Vec;
use toml::{Table, Value as Toml};

use crate::workspace::Workspace;
use crate::{base_name, files, git, here, is_dir, run, run_within, strs, STATE};

/// From your home: what this machine's containers are made with, and where its repos are
const SETTINGS: &str = ".config/ntwk-agents/runner.toml";
/// a folder for each agent, which stays until it's cleaned: its home, and its /tmp
const CONTAINERS: &str = ".local/share/ntwk-agents/containers";
/// the build caches they share
const CACHE: &str = ".cache/ntwk-agents";
/// what of ~/.claude is kept by process id, so each has its own
const BY_PROCESS: [&str; 3] = ["sessions", "daemon", "jobs"];

/// The systemd slice that all agents' containers are in
const SLICE: &str = "ntwkagents.slice";
/// In a container: what the agent is started by, and asked with; and where that finds things
const ROOM: &str = "/bin/ntwk-agents-room";
const CGROUP_THERE: &str = "/run/ntwk-agents/cgroup";
const TOKEN_THERE: &str = "/run/ntwk-agents/token";
const CLAUDE_JSON_THERE: &str = "/run/ntwk-agents/claude.json";

/// The longest making or removing one may take at each step, in milliseconds
const PATIENCE: u64 = 20_000;
/// And asking what an agent says it's doing
const HEARING: u64 = 3_000;

/// Why one ended that didn't by itself
pub const KILLED: &str = "its container was killed";

// ── what it's made with ─────────────────────────────────────────────────────

/// What runner.toml says
struct Settings {
    /// the agents' image, a file for `podman load`: the flake's `image` package
    image: String,
    /// programs of the host's that agents have too, full paths: Claude Code, the apps to report with
    programs: Vec<String>,
    /// the folders that repos are in, which agents are to work on by their names
    repos: Vec<String>,
    /// the file with the GitHub token they get
    github_token: String,
    /// each agent's limits, and all of them together
    memory: String,
    swap: String,
    cpus: String,
    pids: String,
    all_memory: String,
    all_swap: String,
}

/// None: there's no such file
fn settings() -> Result<Option<Settings>, String> {
    let wrong = |e: String| format!("~/{SETTINGS}: {e}");
    if STATE.with(|st| st.home.is_empty()) {
        return Err("its runner wasn't told where your home is".to_string());
    }
    if !files::is_there(SETTINGS).map_err(wrong)? {
        return Ok(None);
    }
    let says = String::from_utf8(files::read(SETTINGS).map_err(wrong)?).map_err(|_| wrong("it isn't text".to_string()))?;
    parse(&says).map(Some).map_err(wrong)
}

/// The folders that repos are in
pub fn repo_folders() -> Result<Vec<String>, String> {
    match settings()?.map(|s| s.repos) {
        Some(folders) if !folders.is_empty() => Ok(folders),
        _ => Err(format!("~/{SETTINGS} there doesn't say what folders they're in (repos = [\"~/work\"])")),
    }
}

fn parse(says: &str) -> Result<Settings, String> {
    let table: Table = says.parse().map_err(|e: toml::de::Error| e.to_string().split_whitespace().collect::<Vec<_>>().join(" "))?;
    let mut s = Settings {
        image: String::new(),
        programs: Vec::new(),
        repos: Vec::new(),
        github_token: here("~/.config/ntwk-agents/github-token"),
        memory: "8g".to_string(),
        // beyond that, for what agents that wait hold: a little for each, so a runaway can't take it all
        swap: "2g".to_string(),
        cpus: "4".to_string(),
        pids: "2048".to_string(),
        all_memory: "18g".to_string(),
        all_swap: "8g".to_string(),
    };
    let path = |name: &str, v: &Toml| match v.as_str() {
        Some(p) if p.starts_with('/') || p.starts_with("~/") => Ok(here(p)),
        _ => Err(format!("{name} wants a full path, or one from ~/")),
    };
    for (name, v) in &table {
        match name.as_str() {
            "image" => s.image = path(name, v)?,
            "github-token" => s.github_token = path(name, v)?,
            "programs" | "repos" => {
                let paths = v.as_array().ok_or(format!("{name} is a list of paths"))?.iter().map(|p| path(name, p)).collect::<Result<_, _>>()?;
                *(if name == "repos" { &mut s.repos } else { &mut s.programs }) = paths;
            }
            "limits" => {
                for (name, v) in v.as_table().ok_or("limits is a table")? {
                    let size = || v.as_str().filter(|x| bytes(x).is_some()).map(|x| x.to_string()).ok_or(format!("{name} is a size, as \"8g\""));
                    match name.as_str() {
                        "memory" => s.memory = size()?,
                        "swap" => s.swap = size()?,
                        "all-memory" => s.all_memory = size()?,
                        "all-swap" => s.all_swap = size()?,
                        "cpus" => s.cpus = v.as_integer().map(|n| n.to_string()).or(v.as_float().map(|n| n.to_string())).ok_or("cpus is a number")?,
                        "pids" => s.pids = v.as_integer().ok_or("pids is a number")?.to_string(),
                        _ => return Err(format!("there's no limit {name}: memory, swap, cpus, pids, all-memory and all-swap")),
                    }
                }
            }
            // one that was misspelled would go unnoticed
            _ => return Err(format!("there's no {name}: repos, image, programs, github-token and limits")),
        }
    }
    Ok(s)
}

/// 8g, as podman has it, in bytes
fn bytes(size: &str) -> Option<u64> {
    let (n, unit) = match size.char_indices().last()? {
        (at, unit) if unit.is_ascii_alphabetic() => (&size[..at], unit.to_ascii_lowercase()),
        _ => (size, 'b'),
    };
    let shift = match unit {
        'b' => 0,
        'k' => 10,
        'm' => 20,
        'g' => 30,
        't' => 40,
        _ => return None,
    };
    n.parse::<u64>().ok()?.checked_mul(1 << shift)
}

// ── its mounts ──────────────────────────────────────────────────────────────

/// An agent's mounts: what's at a path first stays
struct Mounts {
    /// your home
    home: String,
    /// the agent's folder, from there
    state: String,
    args: Vec<String>,
    at: BTreeSet<String>,
}

impl Mounts {
    fn add(&mut self, from: &str, to: &str, read_only: bool) -> Result<(), String> {
        if !self.at.insert(to.to_string()) {
            return Ok(());
        }
        self.args.extend(["-v".to_string(), format!("{from}:{to}{}", if read_only { ":ro" } else { "" })]);
        // podman would make the missing places to mount at as another user, which you couldn't remove
        let place = match (to.strip_prefix(&format!("{}/", self.home)), to.strip_prefix("/tmp/")) {
            (Some(rest), _) => format!("{}/home/{rest}", self.state),
            (_, Some(rest)) => format!("{}/tmp/{rest}", self.state),
            _ => return Ok(()),
        };
        if is_dir(from) {
            return files::make_dir(&place);
        }
        files::make_dir(crate::parent(&place))?;
        files::touch(&place)
    }

    /// A folder of yours, at the path it has outside. Not one that would hide the agent's own home
    fn yours(&mut self, dir: &str, read_only: bool) -> Result<(), String> {
        let dir = if dir == "/" { dir } else { dir.trim_end_matches('/') };
        if !is_dir(dir) {
            return Err(format!("no such folder: {dir}"));
        }
        if format!("{}/", self.home).starts_with(&format!("{}/", dir.trim_end_matches('/'))) {
            return Err(format!("{dir} has your home in it: name the folders it needs"));
        }
        self.add(dir, dir, read_only)
    }
}

/// Whether there's a file, or anything else, that can be read there, and has something in it
fn has_something(path: &str) -> bool {
    matches!(run("test", strs(&["-s", path, "-a", "-r", path])), Ok((0, _)))
}

/// Where a folder's repository keeps what its worktrees share
pub fn common_dir(dir: &str) -> Option<String> {
    match git(dir, &["rev-parse", "--path-format=absolute", "--git-common-dir"]) {
        Ok((0, out, _)) => Some(out.trim().to_string()),
        _ => None,
    }
}

/// The network: the internet, and of the host's own ports only its apps', where ntwk's nodes list themselves
fn network() -> String {
    let peers = ".local/share/ntwk/peers";
    let mut ports = BTreeSet::new();
    for (app, _) in files::list(peers).into_iter().filter(|(_, dir)| *dir) {
        for (node, _) in files::list(&format!("{peers}/{app}")).into_iter().filter(|(_, dir)| !dir) {
            let address = files::read(&format!("{peers}/{app}/{node}")).unwrap_or_default();
            let port = core::str::from_utf8(&address).ok().and_then(|a| a.trim().strip_prefix("127.0.0.1:")?.parse::<u16>().ok());
            ports.extend(port);
        }
    }
    let ports: Vec<String> = ports.iter().map(|p| format!("-T,{p}")).collect();
    if ports.is_empty() { "pasta".to_string() } else { format!("pasta:{}", ports.join(",")) }
}

// ── its life ────────────────────────────────────────────────────────────────

fn name(session: &str) -> String {
    format!("ntwk-{session}")
}

/// Run a program of a container's making; what it wrote, or its last words
fn step(program: &str, args: Vec<String>) -> Result<String, String> {
    match run_within(PATIENCE, program, args)? {
        (0, out, _) => Ok(out),
        (code, _, e) => Err(match e.lines().rev().find(|l| !l.trim().is_empty()) {
            Some(last) => last.trim().to_string(),
            None => format!("{program}: exit {code}"),
        }),
    }
}

fn podman(args: &[&str]) -> Result<String, String> {
    step("podman", strs(args))
}

/// The agents' image, by its name: podman is given it each time. That's nothing when it has it already, and it may have
/// been removed since the last
fn image(file: &str) -> Result<String, String> {
    let said = podman(&["load", "-i", file])?;
    let image = said.lines().find_map(|l| l.strip_prefix("Loaded image: ")).ok_or(format!("podman didn't say what image is in {file}"))?.trim().to_string();
    // the ones before it, once nothing uses them
    let repo = image.rsplit_once(':').map_or(image.as_str(), |(repo, _)| repo);
    let all = podman(&["images", "--format", "{{.Repository}}:{{.Tag}}", "--filter", &format!("reference={repo}")]).unwrap_or_default();
    for old in all.lines().filter(|l| *l != image) {
        let _ = podman(&["rmi", old]);
    }
    Ok(image)
}

/// What every container here has, whatever is run in it
fn common(session: &str) -> Vec<String> {
    let (key, home) = STATE.with(|st| (st.key.clone(), st.home.clone()));
    let mut args = strs(&["--name", &name(session), "--label", &format!("ntwk-agent={session}"), "--label", &format!("ntwk-runner={key}")]);
    // (keep-id also has it run as you)
    args.extend(strs(&["--userns", "keep-id", "--cap-drop", "all", "--security-opt", "no-new-privileges", "--read-only", "--read-only-tmpfs=false"]));
    args.extend(strs(&["-e", &format!("HOME={home}"), "-v", "/nix/store:/nix/store:ro"]));
    args
}

/// Make an agent's container. Answers the command that runs the agent in it, for its tmux pane
pub fn make(session: &str, dir: &str, ws: Option<&Workspace>, reads: &[String], cmd: Vec<String>) -> Result<Vec<String>, String> {
    let s = settings()?.ok_or(format!("this runner runs no agents in containers: there's no ~/{SETTINGS}"))?;
    if s.image.is_empty() {
        return Err(format!("~/{SETTINGS}: it doesn't say what the agents' image is: image = \"<file>\""));
    }
    let home = STATE.with(|st| st.home.clone());
    let state = format!("{CONTAINERS}/{session}");
    for d in ["home", "tmp"].iter().map(|d| d.to_string()).chain(BY_PROCESS.iter().map(|d| format!("claude/{d}"))) {
        files::make_dir(&format!("{state}/{d}"))?;
    }
    for d in BY_PROCESS {
        files::make_dir(&format!(".claude/{d}"))?;
    }
    for d in ["cargo", "sccache", "nix", "steps"] {
        files::make_dir(&format!("{CACHE}/{d}"))?;
    }
    // the one before a crash isn't trusted: what mattered was kept outside it
    remove(session)?;

    let (own, cache) = (format!("{home}/{state}"), format!("{home}/{CACHE}"));
    let mut m = Mounts { home: home.clone(), state, args: Vec::new(), at: BTreeSet::new() };
    let at_home = |path: &str| format!("{home}/{path}");
    let same = |m: &mut Mounts, path: &str, read_only| m.add(&at_home(path), &at_home(path), read_only);

    // its own: its home, and /tmp
    m.add(&format!("{own}/home"), &home, false)?;
    m.add(&format!("{own}/tmp"), "/tmp", false)?;
    m.add(&format!("{own}/tmp"), "/var/tmp", false)?;

    // its work, at the paths that has outside, so a session and a worktree are the same in both; and
    // the repositories its worktrees are of
    match ws {
        Some(w) => m.yours(&w.dir, false)?,
        None => match git(dir, &["rev-parse", "--show-toplevel"]) {
            Ok((0, out, _)) => m.yours(out.trim(), false)?,
            _ => m.yours(dir, false)?,
        },
    }
    let trees: Vec<&str> = ws.map_or(vec![dir], |w| w.trees.iter().map(|t| t.path.as_str()).collect());
    for git in trees.into_iter().filter_map(common_dir) {
        m.yours(&git, false)?;
        // the host runs these too
        let hooks = format!("{git}/hooks");
        if is_dir(&hooks) {
            m.yours(&hooks, true)?;
        }
    }

    // nix: the host's daemon (and its store, as all have)
    m.add("/nix/var/nix/daemon-socket", "/nix/var/nix/daemon-socket", true)?;

    // yours: Claude Code's folder, but for what's kept by process id
    same(&mut m, ".claude", false)?;
    for d in BY_PROCESS {
        m.add(&format!("{own}/claude/{d}"), &at_home(&format!(".claude/{d}")), false)?;
    }

    // everyone's: the build caches. All of CARGO_HOME, as cargo's lock for it is at its top
    m.add(&format!("{cache}/cargo"), &at_home(".cargo"), false)?;
    m.add(&format!("{cache}/sccache"), &at_home(".cache/sccache"), false)?;
    m.add(&format!("{cache}/nix"), &at_home(".cache/nix"), false)?;
    m.add(&format!("{cache}/steps"), &format!("{cache}/steps"), false)?;

    // ntwk: where the host's nodes are, and the keys to sign (its runner's) and to sync (yours) with
    let (keys, peers) = (".local/share/ntwk/keys", ".local/share/ntwk/peers");
    if is_dir(&at_home(peers)) {
        same(&mut m, peers, true)?;
    }
    for k in ["ntwk-me", "ntwk-runner"] {
        let key = format!("{keys}/{k}.key");
        if has_something(&at_home(&key)) {
            same(&mut m, &key, true)?;
        }
    }

    // the host's own programs, by their names, on the container's PATH: Claude Code, so everything that writes
    // ~/.claude is one version; and ntwk's apps, to report with, and to ask for another agent with (a review, say:
    // README.md, Kinds). The homes of those apps' commands are each locked while they're in use, here as
    // outside: a new one takes long to catch up
    for p in &s.programs {
        if !has_something(p) {
            return Err(format!("~/{SETTINGS}: there's no program {p}"));
        }
        m.add(p, &format!("/run/host/bin/{}", base_name(p)), true)?;
        let spare = format!(".local/share/{}/spare", base_name(p));
        if is_dir(&at_home(&spare)) {
            same(&mut m, &spare, false)?;
        }
    }
    if cmd.first().is_some_and(|c| c == "claude") && !s.programs.iter().any(|p| base_name(p) == "claude") {
        return Err(format!("~/{SETTINGS}: there's no claude in programs"));
    }

    // what its start asked for. After the rest: that's how the rest is given, whatever is asked
    for d in reads {
        m.yours(d, true)?;
    }
    let token = has_something(&s.github_token);
    if token {
        m.add(&s.github_token, TOKEN_THERE, true)?;
    }

    let image = image(&s.image)?;
    furnish(session, &image, &format!("{own}/home"), dir, token)?;

    // every agent is under this too, so together they can't fill the box
    let all = |size: &str| bytes(size).unwrap_or(0);
    step("systemctl", strs(&["--user", "set-property", "--runtime", SLICE, &format!("MemoryMax={}", all(&s.all_memory)), &format!("MemorySwapMax={}", all(&s.all_swap))]))?;
    step("systemctl", strs(&["--user", "start", SLICE]))?;
    // and there's how much they use: when there's no room in memory, a new agent waits, and so do the heavy steps of
    // the others' builds (podman/room.rs). Where that can't be told, nothing waits
    let cgroup = step("systemctl", strs(&["--user", "show", "-p", "ControlGroup", "--value", SLICE])).unwrap_or_default();
    let cgroup = format!("/sys/fs/cgroup{}", cgroup.trim());
    if matches!(run("test", strs(&["-r", &format!("{cgroup}/memory.stat")])), Ok((0, _))) {
        m.add(&cgroup, CGROUP_THERE, true)?;
    }

    let (memory, swap) = (all(&s.memory), all(&s.swap));
    let mut args = strs(&["run", "-d", "--init"]);
    args.extend(common(session));
    args.extend(strs(&["--hostname", &session.chars().take(63).collect::<String>(), "--network", &network(), "--cgroup-parent", SLICE]));
    args.extend(strs(&["--memory", &memory.to_string(), "--memory-swap", &(memory + swap).to_string(), "--cpus", &s.cpus, "--pids-limit", &s.pids]));
    for env in [format!("NTWK_KEYS={}", at_home(keys)), format!("NTWK_PEERS={}", at_home(peers)), format!("NTWK_ROOM_CGROUP={CGROUP_THERE}"), format!("NTWK_ROOM_AGENT={memory}"), format!("NTWK_ROOM_STEPS={cache}/steps")] {
        args.extend(["-e".to_string(), env]);
    }
    if token {
        args.extend(["-e".to_string(), format!("NTWK_AGENT_TOKEN={TOKEN_THERE}")]);
    }
    // (one without a value is the runner's own)
    args.extend(strs(&["-e", "USER"]));
    args.extend(m.args);
    args.extend(strs(&["-w", dir, &image, "sleep", "infinity"]));
    step("podman", args)?;

    let mut all = strs(&["podman", "exec", "-it", "--detach-keys=", "-e", "TERM", &name(session), ROOM, "--agent"]);
    all.extend(cmd);
    Ok(all)
}

/// Put what it needs of yours in an agent's home (home.sh)
fn furnish(session: &str, image: &str, its_home: &str, dir: &str, token: bool) -> Result<(), String> {
    let home = STATE.with(|st| st.home.clone());
    let you = |what: &str| git("/", &["config", "--global", what]).map(|(_, out, _)| out.trim().to_string()).unwrap_or_default();
    let repo = common_dir(dir).map_or(dir.to_string(), |git| git.strip_suffix("/.git").unwrap_or(&git).to_string());
    let mut args = strs(&["run", "--rm", "--network", "none"]);
    args.extend(common(session));
    args.extend(strs(&["-v", &format!("{its_home}:{home}")]));
    let yours = format!("{home}/.claude.json");
    if has_something(&yours) {
        args.extend(strs(&["-v", &format!("{yours}:{CLAUDE_JSON_THERE}:ro"), "-e", &format!("YOUR_CLAUDE_JSON={CLAUDE_JSON_THERE}")]));
    }
    args.extend(strs(&[image, "bash", "-c", include_str!("home.sh"), "home", dir, &repo, &you("user.name"), &you("user.email"), if token { "yes" } else { "" }]));
    step("podman", args).map(|_| ())
}

/// Ask an agent, in its container, whether its command has begun, and what it says it's doing. None: it can't be asked
pub fn said(session: &str) -> Option<(bool, String)> {
    match run_within(HEARING, "podman", strs(&["exec", &name(session), ROOM, "--said"])) {
        Ok((0, out, _)) => {
            let (up, doing) = out.split_once('\n').unwrap_or((&out, ""));
            // (tmux can't be given a NUL)
            Some((up == "up", doing.replace('\0', "")))
        }
        _ => None,
    }
}

/// How an agent ended whose command did, with this status. None: that can't be told now
pub fn ended(session: &str, status: &str) -> Option<String> {
    let c = name(session);
    let (code, running, _) = run_within(HEARING, "podman", strs(&["container", "inspect", "-f", "{{.State.Running}}", &c])).ok()?;
    if code != 0 || running.trim() != "true" {
        return Some(KILLED.to_string());
    }
    if status.trim() != "137" {
        return Some(format!("exited {}", status.trim()));
    }
    let (_, kills, _) = run_within(HEARING, "podman", strs(&["exec", &c, "sed", "-n", "s/^oom_kill //p", "/sys/fs/cgroup/memory.events"])).ok()?;
    if kills.trim().parse::<u64>().unwrap_or(0) == 0 {
        return Some("it was killed".to_string());
    }
    Some(match settings() {
        Ok(Some(s)) => format!("out of memory: it may have {}, and all agents together {}", s.memory, s.all_memory),
        _ => "out of memory".to_string(),
    })
}

/// Remove an agent's container, whatever runs in it
pub fn remove(session: &str) -> Result<(), String> {
    podman(&["rm", "-f", "-i", "-t", "5", &name(session)]).map(|_| ())
}

/// And its folder
pub fn clean(session: &str) -> Result<(), String> {
    remove(session)?;
    let own = STATE.with(|st| format!("{}/{CONTAINERS}/{session}", st.home));
    if !is_dir(&own) {
        return Ok(());
    }
    // downloads are often read-only, their folders too: only root can remove those as they are, and in podman's
    // user namespace you're that
    podman(&["unshare", "rm", "-rf", &own]).map(|_| ())
}

/// Remove this runner's containers but for these agents'
pub fn reap(keep: &BTreeSet<String>) -> Result<(), String> {
    let label = format!("label=ntwk-runner={}", STATE.with(|st| st.key.clone()));
    let there = podman(&["ps", "-a", "--filter", &label, "--format", "{{.Names}}"])?;
    let left: Vec<&str> = there.lines().map(|l| l.trim()).filter(|c| c.strip_prefix("ntwk-").is_some_and(|s| !keep.contains(s))).collect();
    if left.is_empty() {
        return Ok(());
    }
    let mut args = strs(&["rm", "-f", "-i", "-t", "5"]);
    args.extend(strs(&left));
    step("podman", args).map(|_| ())
}
