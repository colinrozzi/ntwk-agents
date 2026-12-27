# ntwk-agents

Start and manage coding agents over ntwk. An agent is a state machine of its own, like a chat in
ntwk-chat; a **runner** (a Theater app on a machine you trust) runs the agents that name it.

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
ntwk-agents stop fixer
ntwk-agents clean flake [force]
```

- `start`, `run` and `work` wait until the agent is running, and print its `tmux attach` line; or
  until it has ended, and say why. `stop` waits until it has ended, `clean` until its workspace is
  removed.
- `--timeout <seconds>` (60) bounds the whole command. Exit status: 0 done; 1 it failed (the agent
  ended with anything but `exited 0`, a workspace was kept, no such agent); 2 wrong arguments; 124
  timed out. The answer is on stdout, everything else on stderr.
- Options go before a prompt or command, which is taken as it is (`--` ends them).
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

1. It reads the ticket (`show --json`). The agent's first message is its title, body and comments,
   then the prompt, then how to report back. tmux takes 16K of command, so a longer ticket is cut to
   fit, and the message says how to read the rest.
2. It adds the runner's key to the ticket's project, if it isn't a member, and says so. A runner has
   to be one to write there. This does it, rather than ask you to, as you're the one who may, and
   giving that runner the ticket is what you've just asked for; your runners' machines sync your
   projects already, so it shows them nothing new.
3. It starts the agent, whose start says `for <ticket id>`. That's part of its genesis, so it can't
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
runner's PATH, or `$NTWK_TICKETS`. The message tells it to leave the ticket's status to you, and `--as runner`
can't set one: `ntwk-tickets merged`, which you run, makes a ticket `done` once its PRs are merged.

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
container of its own; without it, agents run as they always have. The start says so for good, in its genesis,
with the folders it may read. You attach to it, and it says what it's doing, as any other.
[docs/podman.md](docs/podman.md) is the design; in short:

- **Limits:** 8 GB of memory, 4 CPUs and 2048 processes each, and 18 GB for all of them together. A build
  that runs away is killed in its own container.
- **It has** its workspace, its repos' `.git`, `~/.claude` (so your settings, `auto` mode too, memories and
  login), nix, the internet, and this machine's ntwk apps. **It hasn't** the rest of your home:
  `--read <dir>` gives it a folder more, read-only.
- **If it's killed** (or its container is, or the machine restarts) it's `crashed`, and the first time its runner
  resumes it by itself: a new container, the same conversation, and a message saying what happened. A second
  time it waits for you: `resume` or `stop` it. That's for Claude Code: a command that's killed has ended.
- **Its container** goes when it ends. Its own folder, `~/.local/share/ntwk-agents/containers/<session>` (its home
  and `/tmp`), goes with `clean`, which it needs even if it had no workspace.

A runner needs, on its PATH, podman (rootless, on Linux with cgroups v2 and nix's daemon) and this repo's
`ntwk-agents-podman`, which has the agents' image with it. Keep the link: it keeps the image from nix's
garbage collection.

```sh
nix build github:colinrozzi/ntwk-agents#podman -o ~/.local/share/ntwk-agents/podman
ln -s ../share/ntwk-agents/podman/bin/ntwk-agents-podman ~/.local/bin/
```

**GitHub:** agents in containers never get your own login. They get the token in
`~/.config/ntwk-agents/github-token` (or `runner --github-token <file>`), for `gh` and for git over HTTPS;
with no such file they can read what's public, and push nothing. Make a
[fine-grained token](https://github.com/settings/personal-access-tokens/new) for just the repositories agents
work on, with read and write on *Contents* and *Pull requests*, and save it with `umask 077`. Agents started
after that have it.

### What an agent is doing

`/ls`, and a line whenever it changes, say what a running agent is doing, if it says:

- `working`
- `idle`: it finished its turn, with the start of its last message
- `waiting for you`: on a permission, a question, a plan to approve, or trusting its folder

Claude Code says so through hooks the runner starts it with (`--settings`, beside your own hooks).
A command can too, by setting an option on its tmux session:

```sh
tmux set-option -t "$TMUX_PANE" @ntwk-activity "waiting may I deploy?"   # or working, or idle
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
commits that no other branch and no remote has. `/clean ... force` removes it anyway.

When an agent ends, by itself or stopped, the runner removes the build output from its workspace: what
git ignores in folders named `target` (see [Disk and builds](#disk-and-builds)). Nothing else goes
until `/clean`.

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

Both find each other through `$NTWK_PEERS/agents` on one machine and sync every agent (they hold
the same key). A runner's agents keep running when the runner stops; a runner started again picks
them up.

## Building

```sh
./build.sh                                  # target/release/ntwk-agents: needs nix, nothing else
nix build                                   # the same, in result/bin/
nix develop -c cargo test                   # the tests, after ./build.sh; they need tmux
nix develop                                 # the shell build.sh runs in: Rust, lld, ntwk-compose
```

ntwk's and Theater's crates are git dependencies, pinned by the Cargo.locks. The wasms the core is
composed with (ntwk-sync and ntwk-client), and the node and syncer that ntwk-host and ntwk-syncer embed, are packages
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
`agent-core` and `agent-runner` (each a `.wasm`); and `ntwk-node.toml`, which its setup takes last
(app/app.pact). `src/runtime.rs` is the grant it needs. A runner whose agents may have containers is set up with
`ntwk:agents/app.setup-with-containers`, granted running `ntwk-agents-podman` too; one set up with
`ntwk:agents/app.setup`, as before, needs no more than before, and refuses them. A host locks the app's home (`<home>/lock`),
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
  ├── agent-core           core/manifest.toml: agent-rules + ntwk-sync + ntwk-client
  └── agent-runner         runner/manifest.toml (on a runner): tmux, test, git, rmdir, and
                                               ntwk-agents-podman if it may; nothing else
```

```
rules/   agent-rules, a package: the events, who may write each, the sync policy
core/    the agent core's entry: composed with agent-rules, ntwk-sync and ntwk-client
runner/  the runner: reconciles the agents that name it with its tmux sessions, each tick
app/     the root actor: the tree above, and restarts; it dies if it gives up on a child
src/     the host: runtime.rs (the runtime and the root), lib.rs (App), main.rs (runner, terminal),
         oneshot.rs (one command at a time), ticket.rs (`work --ticket`)
tests/   agents.rs: a front end and a runner, with real tmux on a socket of the test's own;
         commands.rs: the one-shot commands, as processes, against such a runner;
         containers.rs: agents in containers, with a stand-in for podman;
         restarts.rs: the root's restarts, and giving up
podman/  ntwk-agents-podman, which makes, runs in and removes an agent's container, and its image
spike/   the first spike: Claude Code driven through Theater's process handler
```

## The agent state machine (first version)

The machine is about an agent's lifecycle, not its conversation: you talk to an agent in its own
interface (for now, Claude Code's UI in a tmux session).

| event | written by | says |
|---|---|---|
| `agent` (the genesis) | you, or your coordinator | name, runner (a key), what it runs (`claude-code` or `command`), directory or repos and base, prompt; what it's `for`, if anything (a ticket's id); if it's `in container`, and what it `reads` there |
| `running` | the runner | its tmux session: how to attach; with repos, its workspace and branch; the tmux socket |
| `activity` | the runner, when it changes | what it's doing: `working`, `idle` or `waiting`, and a short note (its result, or what it's waiting for) |
| `stop` | whoever started it | stop it |
| `crashed` | the runner | it was killed, and could be resumed (in a container): why |
| `resume` | whoever started it, once it's crashed | go on with it |
| `resumed` | the runner, by itself after the first crash, else after a `resume` | it's running again |
| `ended` | the runner | why: `exited <status>`, `stopped`, `no such directory: ...`, `couldn't make its workspace: ...` |
| `clean` | whoever started it, once it's ended | remove its workspace (`force yes` or `no`) |
| `cleaned` | the runner, once for each `clean` | `done`, or `kept: <why>` |

A runner announces itself once, as a machine of its own (`kind runner`, by its key
`ntwk-runner`), so front ends know which runners there are.

- The start names its runner: only that runner runs it, so there's nothing to agree on. A
  `running` or `ended` counts only if that runner signed it.
- For now, one person: every machine syncs only with nodes holding my key (`ntwk-me`).

## Built to move

The events say *what* (an agent, its environment, how much isolation it needs), never *how* it
runs, so how agents run can change under them:

- **How it runs** is a driver in the runner: a local process in tmux, with no
  sandbox, or a container ([docs/podman.md](docs/podman.md)) if its start asks for one; a microVM
  later, and in time a wasm actor in Theater.
- **How you talk to it** is separate: the attach method in `running` (tmux now). Input and
  output may come back later, perhaps as a chat machine per agent, without changing the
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
