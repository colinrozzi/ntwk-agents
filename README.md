# ntwk-agents

Start and manage coding agents over ntwk. Your runners and agents are
one ntwk, your **fleet**: starting an agent is an event in it, and so is all that becomes of it. A **runner** (a
Theater app on a machine you trust) runs the agents that name it.

Status: a first version. Agents run in tmux, on runners of yours: as local processes, or each in a
[container](#containers) with limits.

## Using it

```sh
git clone https://github.com/colinrozzi/ntwk-agents && cd ntwk-agents
./build.sh                          # needs nix, nothing else (see Building)
target/release/ntwk-agents runner   # on a machine to run agents: leave it running
                                    #   (--workspaces <dir>: where agents' workspaces go;
                                    #   --socket <path>: tmux's, see Attaching)
target/release/ntwk-agents          # anywhere of yours: start, list, stop agents
target/release/ntwk-agents ls       # or one command at a time, for scripts and other agents
```

In the terminal:

```
/start fixer ~/work/thing fix the failing test     Claude Code in ~/work/thing, with a first message
/run tests ~/work/thing cargo test                 any command
/work flake ~/work/theater@main fix the flake      Claude Code in a workspace of its own
/work web ~/work/ntwk-chat,~/work/ntwk@main ...    ... of several repos, side by side
/ls                                                your agents, and how to attach to each
/work --container web ~/work/ntwk-chat ...         ... in a container, with limits
/attach fixer                                      tmux -S ... attach -t fixer-1a2b3c
/resume web                                        go on with one that crashed
/stop fixer
/clean flake                                       remove a stopped agent's workspace
/clean flake force                                 ... even with work in it
```

### One command at a time

The same commands, each a process that exits once a runner has acted on it:

```sh
ntwk-agents runners [--json]
ntwk-agents ls [--json]                             # every field of each agent
ntwk-agents start fixer ~/work/thing fix the failing test
ntwk-agents run --runner mini tests ~/work/thing cargo test
ntwk-agents work flake ~/work/theater@main fix the flake
ntwk-agents work --ticket t-3f9a2c timer ~/work/ntwk@main      # see From a ticket
ntwk-agents work --kind builder menu ~/work/ntwk-chat fix it   # see Kinds
ntwk-agents stop fixer
ntwk-agents clean flake [force]
```

- `start`, `run` and `work` wait until the agent is running, and print its `tmux attach` line; or
  until it has ended, and say why. `stop` waits until it has ended, `clean` until its workspace is
  removed.
- `--timeout <seconds>` (60) bounds the whole command. Exit status: 0 done; 1 it failed (the agent
  ended with anything but `exited 0`, a workspace was kept, no such agent); 2 wrong arguments; 124
  timed out. The answer is on stdout, everything else on stderr.
- Options go before the name, in any order. What comes after the directory or repos, a prompt or command, is taken
  as it is (`--` ends the options before that).
- `--as coordinator`, on any of them, has the agent that coordinates the others for you sign, not you:
  see Who signs.
- An agent goes by its name, its session (`fixer-1a2b3c`), or the start of its id. If more than one
  that could be stopped (or cleaned) has the name, nothing is done.
- `<dir>` and `<repo>` are paths on the runner's machine (see [Paths](#paths)).
- With no runner or terminal up on this machine, nothing is asked for, so nothing is left to happen
  later. If one is up but the runner doesn't act in time, a start still stands: the message says how
  to call it off.

A node store is one process's at a time, so each home is locked while it's in use (a second runner
on one is refused). Each command, and a second terminal, takes the first free home in
`~/.local/share/ntwk-agents/spare/`, and leaves it for the next, which then only has to catch up.
Commands aren't listed in `$NTWK_PEERS/agents`: they connect to the others.

### Paths

A directory or repo you name is on the runner's machine, which may not be the one you're on. So it's a
full path, or one from the runner's home, `~/`; a relative one is refused, as it would be from a folder
here. A shell puts your own home in place of a `~/` that starts a word, so for a runner on another
machine, quote it:

```sh
ntwk-agents work --runner nixos flake '~/src/theater,~/src/wisp@main' fix the flake
```

A runner from before this doesn't know `~/`, and says there's no such directory.

### From a ticket

```sh
ntwk-agents work --ticket t-3f9a2c [--runner <r>] timer ~/work/ntwk@main mind the tests
```

hands a ticket of ntwk-tickets (tickets on ntwk, not public yet) to an agent. The apps don't talk to
each other: this runs the `ntwk-tickets` on your PATH (or `$NTWK_TICKETS`), as you.

1. It reads the ticket (`show --json`). The agent's first message is its title, how its plan stands if it
   has one (its id, the repos it's for, and `approve`, `changes`, `ask` or not reviewed yet), its body, the last plan's
   reviews, that plan, and the comments; then the prompt, then how to report back. tmux takes 16K of command, so a longer
   ticket is cut to fit, and the message says how to read the rest. The plan is after its reviews so that what's cut is the
   plan's end. An ntwk-tickets from before plans shows none, and all else is the same.
2. It adds the runner's key to the ticket's project, if it isn't a member, and says so. A runner has
   to be one to write there. This does it, rather than ask you to, as you're the one who may, and
   giving that runner the ticket is what you've just asked for; your runners' machines sync your
   projects already, so it shows them nothing new.
3. It starts the agent, whose start says `for <ticket id>`. That's part of its start, so it can't
   change; `ls` shows it, and in `ls --json` it's `for`.
4. Once it's running, it links `agent:<id>` on the ticket, makes it `in-progress` and assigns the
   runner's key. An agent that didn't start leaves the ticket as it was. If the ticket can't be
   written, the agent stays, and stderr has the commands still to run.

**Who signs.** Those three are the handing over, which you do, so they're signed by you: a ticket
takes a status or an assignee only from its reporter, its owner (whose runner opened it) or its assignee
(if you're none of them, no agent is started), and a runner's key is only on its own machine, which may not be this one. What the agent
says is signed by its runner: `ntwk-tickets comment --as runner`, `link --as runner`, and `new --as
runner` for a ticket of something else it found.

**`--as coordinator`** is for the agent that runs the others for you, so what it does isn't taken for yours.
It signs with a key of its own, `$NTWK_KEYS/ntwk-coordinator.key`, made on first use, and the same one
ntwk-tickets has. `work --as coordinator --ticket` signs the handing over with it too, so it has to be a
member of the ticket's project (`ntwk-tickets project add`), and the ticket's reporter or assignee (a
ticket a runner opened has you as its owner, not the coordinator).
The node is still yours, and syncs as you. Only whoever started an agent may stop or clean it, so one the
coordinator started takes `--as coordinator`, and one you started can't be stopped with it.

**Reporting back** is the agent's to do, with those commands, which its first message gives it.
It knows when it's done, what came of it and where its PR is. The runner knows only that it's idle, which
it may be for days without ending, and would have to write to another app. So an agent that dies
says nothing on the ticket, but its own record says how it ended. It needs `ntwk-tickets` on its
runner's PATH, or `$NTWK_TICKETS`.

**An agent ends by making its ticket done**, when it judges the work finished: `ntwk-tickets status --as runner <ticket>
done`, which its first message tells it. It may, as the ticket is assigned to its runner. That takes an ntwk-tickets with
[#13](https://github.com/colinrozzi/ntwk-tickets/pull/13); one from before refuses it. With [the controller](#the-controller)
up, the agent is then stopped and its workspace cleaned.

### The controller

```sh
ntwk-agents controller                      # leave it running: on any machine with your ntwk-tickets, and one is enough
ntwk-agents controller --cleanup off        # the same, with the rule off
ntwk-agents controller --as coordinator     # for the agents the coordinator started
```

does what follows from an event, by rules ([docs/controllers.md](docs/controllers.md)). There's one, `cleanup`: **when a
ticket goes to done, the agent it was given to (`work --ticket`) is stopped, and its workspace cleaned.**

- **Never before the ticket is done.** One that was done already when the agent was given it doesn't count, until it's made
  done again.
- **It lets an agent finish its turn**: one that's `working` is stopped once it isn't.
- **Work isn't lost.** It never forces. A workspace with changes that aren't committed, or commits that aren't pushed, is
  kept, and a comment on the ticket says so: why, where it is, and how to remove it.
- **It logs all it does**, and why, on stdout: `cleanup: stopping fixer-1a2b3c: 8b307a55 made its ticket t-3f9a2c3f9a2c done`.
  And, once for each, which agents it leaves alone though their ticket seems done.
- **Only agents started by whoever it signs as**: you, or with `--as coordinator` the coordinator, as nobody else may stop
  them. If you have both kinds, run both; each has a home of its own.
- **When it looks:** when it starts; when an agent's turn ends, which the fleet tells it; and every five minutes while there's an agent it may
  be for, as you can make a ticket done too. It asks the `ntwk-tickets` on its PATH, or `$NTWK_TICKETS`, and needs a node
  that stays up with your tickets (`ntwk-tickets keep`, or a keeper's). If that fails or may be behind, it does nothing, and tries again
  half a minute later.
- **If it can't do its job, it says so.** From the first failure until it works again, `ntwk-agents ls` on its machine starts
  with a line such as `controller: failing since 00:04: ntwk-tickets ls: spawn ... failed: No such file or directory`
  (`controller-coordinator` for the coordinator's). `ls --json` has it as the last of its list, in an agent's
  fields: `name` is `controller`, `status` and `activity` are `failing`, `note` is the error, `since` is in Unix time, and the others,
  `id` too, are empty. After 10 failures in a row (`--give-up <failures>`) it exits 1: in about five minutes if each try fails at once,
  and in about twelve if `ntwk-tickets` hangs, as a try may take 40 seconds. If its node doesn't start, or stops for good, it exits at once.
  Systemd records the unit as failed, and starts it again.
  The line stays meanwhile, and its time. It's `failing.json` in the controller's home: if you turn a failing one off for good, remove that.
- **The first time it's started**, agents whose tickets are done by then are cleaned up too.

As a systemd user unit, `~/.config/systemd/user/ntwk-agents-controller.service`, turned on with `systemctl --user enable --now
ntwk-agents-controller`, and off with `disable --now`, or for this rule alone with `--cleanup off`:

```ini
[Service]
ExecStart=%h/.local/bin/ntwk-agents controller
# it has to find ntwk-tickets
Environment=NTWK_TICKETS=%h/.local/bin/ntwk-tickets
# it exits when it can't do its job
Restart=on-failure

[Install]
WantedBy=default.target
```

### Kinds

A kind of agent is a folder on the runner's machine, `~/.config/ntwk-agents/kinds/<name>/`:

```toml
# kind.toml: defaults, each of which may be left out (and so may the file)
container = true
model = "opus"                  # as `claude --model` takes it
reads = ["~/work/theater"]      # in a container: folders it may read
```

and `brief.md`, what every agent of that kind is told first. So an agent that wants its work reviewed asks for that:

```sh
ntwk-agents work --kind reviewer menu-review ~/work/ntwk-chat "review https://github.com/..."
```

- **Its first message** is the kind's brief, then its ticket (with `--ticket`), then the prompt. tmux takes 16K of
  command, so with a kind a ticket is cut to fit 6K, not 12K: that leaves 6K for the brief, and more if the
  rest is short. An agent whose message is too long ends, and says so.
- **The command's options go before the kind's defaults:** `--container` or `--no-container`, `--model` (which `start` and
  `work` also take without a kind), and `--read`, which replaces the kind's `reads`, all of them.
- **The runner reads the folder** when it starts the agent, so the kind is the one on its machine, wherever you ask. It
  says what the agent got before running it (`briefed`): the brief, its sha256, and what holds for it. A change to the
  folder is for agents started after it; one that goes on after a crash is as it was.
- `ls` shows `as builder (brief 1a2b3c4d5e6f)`, the start of that sha256 (`sha256sum brief.md`); in `--json`
  they're `kind` and `brief`, whole.
- A kind that isn't there, has no `brief.md`, or has something in its `kind.toml` that isn't one of these is an error:
  the agent ends, saying which, and the command exits 1.
- The runner may read that folder, and not write it. So a file there that's a link to
  somewhere outside it is refused.
- A runner from before kinds starts the agent without its kind. The command then says so, and exits 1.

### Attaching

An agent's session is on a tmux socket its runner names itself: `--socket <path>`, or
`$XDG_RUNTIME_DIR/tmux-<uid>/default` (in `/tmp` without an `XDG_RUNTIME_DIR`). It doesn't depend on the
`TMUX_TMPDIR` a runner happens to be started with, so one started again in another environment still has
its agents. The attach line has the path. Where your shell's own `TMUX_TMPDIR` is `$XDG_RUNTIME_DIR`, as
on NixOS, a plain `tmux ls` shows them too.

Agents that a runner from before this started on tmux's own socket are still found there, and stopped
there; new ones start on the named one.

### Containers

```sh
ntwk-agents work --container web ~/work/ntwk-chat@main fix the menu
ntwk-agents work --container --read ~/work/theater --read ~/notes web ~/work/ntwk-chat@main ...
```

`--container` (with `start`, `run` or `work`, and in the terminal before the name) runs an agent in a podman
container of its own; without it, agents run as they always have. The start says so for good,
with the folders it may read. You attach to it, and it says what it's doing, as any other.
[docs/podman.md](docs/podman.md) is the design; in short:

- **Limits:** 8 GB of memory, 4 CPUs and 2048 processes each, and 18 GB for all of them together; and of swap 2 GB each
  and 8 GB together, so what waits makes way for what works. A build that runs away is killed in its own container.
- **When memory is short, they wait**, rather than have the kernel kill something. A new agent starts once there's
  room for it: until then it's `starting`, and its session says why (`stop` calls it off). In agents' builds, cargo's compilers,
  linkers and tests wait for room too, across containers. There's no limit on how many agents or builds there are.
- **It has** its workspace, its repos' `.git`, `~/.claude` (so your settings, `auto` mode too, memories and
  login), nix, the internet, and this machine's ntwk apps, with `ntwk-tickets` and `ntwk-agents` if they're among
  the runner's `programs` (below): so it can ask for another agent, which is then started by you, as it has your key. **It hasn't** the rest of your home:
  `--read <dir>` gives it a folder more, read-only.
- **If it's killed** (or its container is, or the machine restarts) it's `crashed`, and the first time its runner
  resumes it by itself: a new container, the same conversation, and a message saying what happened. A second
  time it waits for you: `resume` or `stop` it. That's for Claude Code: a command that's killed has ended.
- **Restarting the runner**, or a keeper that runs it, leaves it running, as it does agents in tmux: the runner comes back to
  it. Under systemd that takes `KillMode=process` in the runner's unit, for tmux; podman's containers are in scopes of their own.
- **Its container** goes when it ends. Its own folder, `~/.local/share/ntwk-agents/containers/<session>` (its home
  and `/tmp`), goes with `clean`, which it needs even if it had no workspace.

A runner needs podman on its PATH (rootless, on Linux with cgroups v2 and nix's daemon), the agents' image, which is a
package here, and to be told what they're made with. Keep the link: it keeps what the image needs from nix's garbage collection.

```sh
nix build github:colinrozzi/ntwk-agents#image -o ~/.local/share/ntwk-agents/image
```

```toml
# ~/.config/ntwk-agents/runner.toml: full paths, or from ~/
image = "~/.local/share/ntwk-agents/image/image.tar.gz"
# programs of this machine's that agents have too, by their names: Claude Code, and the apps to report with
programs = ["/run/current-system/sw/bin/claude", "~/.nix-profile/bin/ntwk-tickets", "~/.nix-profile/bin/ntwk-agents"]

# and these may be left out: they're as here
github-token = "~/.config/ntwk-agents/github-token"
[limits]
memory = "8g"           # each agent's
swap = "2g"
cpus = 4
pids = 2048
all-memory = "18g"      # all of them together
all-swap = "8g"
```

The runner reads it for each agent it starts in a container, so a change needs no restart. Without it, or with something wrong
in it, such an agent ends and says so; others go on. It can't be a link to somewhere else.

**GitHub:** agents in containers never get your own login. They get the token in
`~/.config/ntwk-agents/github-token` (or what runner.toml says), for `gh` and for git over HTTPS;
with no such file they can read what's public, and push nothing. Make a
[fine-grained token](https://github.com/settings/personal-access-tokens/new) for just the repositories agents
work on, with read and write on *Contents* and *Pull requests*, and save it with `umask 077`. Agents started
after that have it.

### What an agent is doing

`/ls`, and a line whenever it changes, say what a running agent is doing, if it says:

- `working`
- `idle`: it finished its turn, with the start of its last message, which doesn't say how it stands
- `waiting for you`: on a permission, a question, a plan to approve, or trusting its folder
- `done`, `blocked` or `waiting`, and by or on what: it finished its turn, and said so. Its last message
  began with `Done:`, `Blocked:` or `Waiting on` (in bold or not). An agent given a ticket is asked to do that
- `silent for 12m`: it said it was working, and has written nothing to its terminal for ten minutes. Its
  runner says that, with since when. One that said it's idle, done, blocked or waiting is never silent

Claude Code says so through hooks the runner starts it with (`--settings`, beside your own hooks).
A command can too, by setting an option on its tmux session:

```sh
tmux set-option -t "$TMUX_PANE" @ntwk-activity "waiting may I deploy?"   # or working, idle, done, blocked
```

The runner looks each tick, so it can miss something shorter than that, and an agent started by a
runner from before this says nothing.

### Workspaces

`/work` gives an agent a workspace of its own, so agents don't step on each other or on your
checkout. The runner makes it: a git worktree of each repo, from the base (`@main`; else each
repo's HEAD), on a branch `agent/<session>`, side by side as the repos are, so a path from one to
another (`../ntwk`) still works. The agent starts in the first:

```text
~/work/.agents/flake-521469/      beside the first repo, in .agents (or the runner's --workspaces)
  ├── theater/                    worktree of ~/work/theater, on agent/flake-521469
  └── ntwk/                       ...
```

Its `running` event says where, so `/ls` shows it on every device. Stopping an agent keeps its
workspace (its work is on that branch); `/clean` removes the worktrees, the branch and the folder,
and the runner keeps it instead, saying why, if that would lose work: uncommitted changes, or
commits that no other branch and no remote has (a branch the agent went over to in there isn't another). `/clean ... force` removes it anyway.

When an agent ends, by itself or stopped, the runner removes the build output from its workspace: what
git ignores in folders named `target` (see [Disk and builds](#disk-and-builds)). Nothing else goes
until `/clean`.

An agent in a [container](#containers) starts without being asked whether its folder is trusted. Outside one,
Claude Code asks whether you trust a workspace's repository the first time, and then remembers it for
the repository: every later worktree of it starts without asking (it's `hasTrustDialogAccepted` on the
main checkout's path in `~/.claude.json`). Until it's answered, `/ls` shows the agent waiting for you. A repo the agent
only builds against needs its files beside the worktree: a worktree of it, or a link to your
checkout (remove links before `/clean`, which only removes the workspace folder once it's empty).
Workspaces
separate files only: agents outside [containers](#containers) still share your home, `~/.claude`, the network and your git
credentials.

### Disk and builds

This is about agents outside [containers](#containers), which have limits.

Each worktree builds into its own `target/`, gigabytes of it, and an agent's first build is a full one.

- **Disk:** the runner removes an agent's `target/` when it ends, so what's on disk is the running
  agents' builds, not every agent's there has been. An idle agent is still running: stop the ones
  you're done with. Nothing limits how big a running agent's build gets.
- **Memory and load:** cargo starts a job for each core, in each build. On a machine that runs several
  agents, set fewer, for every build of yours there, in `~/.cargo/config.toml`:

  ```toml
  [build]
  jobs = 4
  ```

Builds aren't shared between agents yet. What was tried, compiling wasmtime at a path it wasn't
compiled at before (536 seconds of CPU with nothing shared):

- [sccache](https://github.com/mozilla/sccache): 456. A crate that includes what its build script made
  is cached by that path, which is in `target/`. serde is one, so all that depends on it is compiled
  again.
- one cargo `build-dir` for all: 0.1. But cargo locks it for a whole build, so agents would wait for each
  other, and nothing removes what's old from it.

Both find each other through `$NTWK_PEERS/agents` on one machine and sync the fleet (they hold
the same key). A runner's agents keep running when the runner stops; a runner started again picks
them up.

## Building

```sh
./build.sh                                  # target/release/ntwk-agents: needs nix, nothing else
nix build                                   # the same, in result/bin/
nix develop .#test -c cargo test            # the tests, after ./build.sh; they need tmux. (.#test has the real
                                            #   ntwk-tickets, for tests/controller.rs; the others do without)
nix develop                                 # the shell build.sh runs in: Rust, lld, ntwk-compose
```

ntwk's and Theater's crates are git dependencies, pinned by the Cargo.locks. The wasms the core is
composed with (ntwk-sync, ntwk-peers, ntwk-causal, ntwk-client and ntwk-accepting), and the node and syncer that ntwk-host and ntwk-syncer embed, are packages
of ntwk's flake, pinned by flake.lock. So ntwk's revision is pinned twice, and has to be the same in
both: `./build.sh` and `nix build` check that it is, and stop if not. To take the newest ntwk and
Theater, in all of them together:

```sh
tools/update-deps.sh
```

Theater is spelled `branch = "main"` everywhere, as in ntwk: to cargo, another `branch` or `rev` is
another Theater, with types that don't match.

### The app without this binary

`packages.<system>.app` is what the app runs, for another host to run it, as a machine's keeper does.
It's a folder with the root, `agents-app.wasm`; the packages that spawns by name, `ntwk-node`,
`agent-core`, `agent-runner` and `agent-controller` (each a `.wasm`); and `ntwk-node.toml`, which its setup takes last
(app/app.pact). `src/runtime.rs` is the grant it needs. A runner is set up with `ntwk:agents/app.setup-runner`, and granted
running what runner/manifest.toml lists (podman and systemctl too, whether or not its agents have containers). It's told where your
home is, for its [kinds](#kinds) and [runner.toml](#containers), and then needs `filesystem` granted on a folder that has both that
and the app's home in it (your home, as a rule), since a handler has one path. The app hands on less: to its node its store,
to the runner what its manifest names, and to its core none. A controller is set up with `ntwk:agents/app.setup-as-controller`, in a home
of its own, granted running ntwk-tickets, and no runner's programs; its host is to ask `ntwk:agents/app.controller-standing`, and
tell someone when it's failing, as this binary does (src/main.rs), for the app itself only logs it. Each has to be granted the keys `ntwk-node-*` beside yours and the runner's: its node makes one
for itself (ntwk's docs/NODE-KEYS.md), and doesn't start without that. A host locks the app's home (`<home>/lock`),
as this binary does, lists where the app syncs in `$NTWK_PEERS/agents`, and calls its
`ntwk:agents/peers.add-peer` and `tick` (ntwk-syncer's `discover` does both).

### Changing ntwk or Theater with it

With ntwk (and Theater, if you're changing it) checked out beside this repo:

```sh
tools/local-deps.sh on                                      # from ../ntwk, and ../theater if it's there
./build.sh
nix develop $(tools/local-deps.sh args) -c cargo test
tools/local-deps.sh off                                     # back to the pinned ones
```

`on` writes a gitignored `.cargo/config.toml` with cargo's `[patch]`, and build.sh then takes the wasms
from ntwk's flake with `--override-input ntwk git+file:...` (what git tracks in `../ntwk`, committed or
not; `path:` would copy its `target/` too). A new file there needs a `git add`. While it's on, cargo
rewrites the Cargo.locks without the revisions: don't commit them (`off` puts the committed ones
back), and don't `nix build`, which can't see the checkouts. Cargo warns of patches a crate has no
use for; that's fine.

ntwk's flake builds its wasms with the Theater that ntwk's Cargo.locks pin. For ones built with
`../theater`, build them in ntwk and say where they are:

```sh
(cd ../ntwk && tools/local-deps.sh on && ./build.sh)
NTWK_LOCAL_WASMS=$(realpath ../ntwk/build) ./build.sh       # and the same for nix develop
```

## How it's put together

```text
agents-app                 app/             granted in src/runtime.rs
  ├── ntwk-node            ntwk's node/manifest.toml
  ├── agent-core           core/manifest.toml: agent-rules + ntwk-sync + ntwk-peers + ntwk-causal + ntwk-client + ntwk-accepting
  ├── agent-runner         runner/manifest.toml (on a runner): tmux, test, git, rmdir, and
  │                                            podman and systemctl; nothing else
  └── agent-controller     controller/manifest.toml (on a controller): ntwk-tickets; nothing else
```

```
rules/   agent-rules, a package: the events, which count, what an agent is by them (src/agent.rs), the
         sync policy
core/    the agent core's entry: composed with agent-rules, ntwk-sync, ntwk-peers, ntwk-causal, ntwk-client and ntwk-accepting
runner/  the runner: reconciles the agents that name it with its tmux sessions, each tick; src/kind.rs reads kinds,
         and src/container.rs makes, runs in and removes an agent's container
controller/  the controller: what follows from an event, by rules
app/     the root actor: the tree above, and restarts; it dies if it gives up on a child
src/     the host: runtime.rs (the runtime and the root), lib.rs (App), main.rs (runner, terminal),
         oneshot.rs (one command at a time), ticket.rs (`work --ticket`), migrate.rs (`migrate`),
         failing.rs (what a controller that can't do its job leaves for `ls`)
tests/   agents.rs: a front end and a runner, with real tmux on a socket of the test's own;
         rules.rs: what counts, whoever wrote it, in any order; migrate.rs: moving from the old format;
         activity.rs: what agents say they're doing;
         controller.rs: the cleanup rule, with the real ntwk-tickets, and without it;
         commands.rs: the one-shot commands, as processes, against such a runner;
         containers.rs: agents in containers, with a stand-in for podman;
         restarts.rs: the root's restarts, and giving up
         room.rs: what agents' builds wait with
podman/  the image of agents in containers; room.rs, the program in it that starts an agent, and
         has it and builds wait for memory; memory-test.nix, ten agents building at once in a
         VM, with real podman: `nix build -L .#memory-test` (it needs KVM, and 6 GB for a few minutes)
spike/   the first spike: Claude Code driven through Theater's process handler
```

## The fleet

The fleet is one ntwk. These rules are a state machine over it: they take the events anyone may have written
there, and accept the ones that count ([rules/rules.pact](rules/rules.pact) has them in full). They're about an
agent's lifecycle, not its conversation: you talk to an agent in its own interface (for now, Claude Code's
UI in a tmux session).

| event | counts if written by | says |
|---|---|---|
| `fleet` (the genesis) | you: it makes you the owner | nothing else: every node of yours makes the same one |
| `add` | the owner | a runner's key and name, or the coordinator's key |
| `agent` | the owner, or a coordinator that was added | start one; its id is this event's: name, runner (a key that was added), what it runs (`claude-code` or `command`), directory or repos and base, prompt; what it's `for`, if anything (a ticket's id); if it's `in container`, and what it `reads` there; its `model`; the kind it's `of-kind` |

And these about an agent, each naming it (`agent <id>`):

| event | counts if written by | says |
|---|---|---|
| `briefed` | its runner, once, before it runs one with a kind | the brief it got and its sha256, and what holds for it: `in container`, `reads`, `model` |
| `running` | its runner | its tmux session: how to attach; with repos, its workspace and branch; the tmux socket |
| `activity` | its runner, when it changes | what it's doing: `working`, `idle`, `waiting`, `done`, `blocked` or `silent`, and a short note, or since when |
| `stop` | whoever started it | stop it |
| `crashed` | its runner | it was killed, and could be resumed (in a container): why |
| `resume` | whoever started it, once it's crashed | go on with it |
| `resumed` | its runner, by itself after the first crash, else after a `resume` | it's running again |
| `ended` | its runner | why: `exited <status>`, `stopped`, `no such directory: ...`, `couldn't make its workspace: ...` |
| `clean` | whoever started it, once it's ended | remove its workspace (`force yes` or `no`) |
| `cleaned` | its runner, once for each `clean` | `done`, or `kept: <why>` |

- An event counts by what its author had seen, the events it follows: who had been added, and that the agent
  was there. So every node judges it alike, once, whenever it comes.
- The start names its runner: only that runner runs it, so there's nothing to agree on.
- A runner is added as it starts, and the coordinator as it starts its first agent. They sign with keys of
  their own (`ntwk-runner`, `ntwk-coordinator`), and the owner adds them: the app does it, with your key, which
  it holds. Adding again is the same event.
- For now, one person: the fleet syncs only with nodes holding my key (`ntwk-me`), and nothing else does.
- What counts is written too, for whoever would read it without these rules: each node has an accepting ntwk
  of its own in its store, beside the fleet. Its genesis names the fleet and the rules (`agents 2`), and each other
  event names one that counts and follows the accepts of what that follows. It's signed with the node's key,
  for which you vouch, and isn't synced: every node writes the same, but for its key. Each start writes what's
  missing, so a store from before this gets it by itself. A node whose key isn't there works as ever, and writes
  it once the key is back. [ntwk's accepting/README.md](https://github.com/colinrozzi/ntwk/blob/main/accepting/README.md)
  has the format.

## Moving from the old format

Before the fleet was a ntwk, each runner and each agent was a state machine of its own, in events a node now
refuses. `migrate` reads old homes and writes the same as new events, each signed again by the key that signed
it, into the runner's home (the terminal's, on a machine without a runner's key):

```sh
# with the runner and the terminals stopped, on every machine: old and new nodes don't sync. The agents
# go on in their tmux sessions meanwhile. Leave containers/ and podman where they are
cd ~/.local/share/ntwk-agents
mkdir ../ntwk-agents.old && mv runner cli spare ../ntwk-agents.old/    # those of them there are
ntwk-agents migrate --dry-run ../ntwk-agents.old                       # all but the writing
ntwk-agents migrate ../ntwk-agents.old
```

- The old homes are only read. Before anything is written, the new rules read all of it in a folder of their
  own, and it stops unless every runner and agent is as it was. One thing may differ, and is listed: which of
  two things an agent said at once was the last, as only their ids said so.
- Ids are new. An agent keeps its old one as another name: `stop <old id>` finds it, and `--json` has it as
  `was`. Its session, workspace, branch and conversation are named by the old one and stay, so a runner that
  starts again finds the agents it had running.
- What didn't count is left, and listed; so are events whose past isn't there.
- **An event whose key is on another machine** can't be signed here. A new event's id follows from the old one
  and what that followed, so every machine works out the same ids. This one writes what it can sign, and says how
  many it couldn't and whose; the other's come by syncing, once it has migrated too. Until then its agents show as
  `starting` here.
- **A host that runs [the app](#the-app-without-this-binary)** has to grant it the keys `ntwk-node-*` as well.

## Built to move

The events say *what* (an agent, its environment, how much isolation it needs), never *how* it
runs, so how agents run can change under them:

- **How it runs** is a driver in the runner: a local process in tmux, with no
  sandbox, or a container ([docs/podman.md](docs/podman.md)) if its start asks for one; a microVM
  later, and in time a wasm actor in Theater.
- **How you talk to it** is separate: the attach method in `running` (tmux now). Input and
  output may come back later, perhaps as a chat per agent, without changing the
  events above.

## The spike (spike/)

- `actor/`: a Theater actor that runs a program through the process handler and keeps its output
  lines. It knows nothing about Claude.
- `host/`: two drivers of it.
  - `agent-spike-host <dir>`: Claude Code in stream-json mode, a two-turn conversation over one
    process (it remembered turn one).
  - `tmux <dir> <session> <uuid>`: Claude Code's UI in a tmux session, started by the actor; the
    session outlives the actor and the host. Attach with `tmux attach -t <session>`.

Build: `cd spike/actor && cargo build --release --target wasm32-unknown-unknown`, then
`cd spike/host && cargo build`, in `nix develop`.

## Found along the way

- A new working directory stops Claude Code at "Trust this folder?": start agents in folders
  you've trusted, or attach and answer it. It runs no hooks until then, so the runner takes 15
  seconds of silence from the start to mean it's waiting (so would hooks turned off, with
  `disableAllHooks`).
- Claude Code has no hook for a permission being given: it's `waiting` until the tools it was
  about are done. It says it's waiting about six seconds after it asks. A subagent at work
  while another waits on you makes it `working` again.
- tmux prints `_` for anything not ASCII, newlines too, without a UTF-8 locale: ask with `-u`.
  And it reads a `;` at the end of an argument as the end of its command.
- tmux, given a missing directory, starts in your home directory: the runner checks first.
- tmux runs a command given as separate words without a shell, so a prompt can't run commands.
- An agent that exits at once would take its status with it: the runner starts the session on a
  placeholder, sets `remain-on-exit`, then puts the agent in its place.
- `set-option`, `respawn-pane` and `display-message` take a pane (`=name:`), and
  `display-message` on a missing session answers nothing with exit 0: ask `has-session` first.
