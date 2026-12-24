# ntwk-agents

Start and manage coding agents over ntwk. An agent is a state machine of its own, like a chat in
ntwk-chat; a **runner** (a Theater app on a machine you trust) runs the agents that name it.

Status: a first version. Agents run as local processes in tmux, on runners of yours.

## Using it

```sh
./build.sh                          # needs nix; ../ntwk (built) and ../theater beside this repo
target/release/ntwk-agents runner   # on a machine to run agents: leave it running
                                    #   (--workspaces <dir>: where agents' workspaces go)
target/release/ntwk-agents          # anywhere of yours: start, list, stop agents
```

In the terminal:

```
/start fixer ~/work/thing fix the failing test     Claude Code in ~/work/thing, with a first message
/run tests ~/work/thing cargo test                 any command
/work flake ~/work/theater@main fix the flake      Claude Code in a workspace of its own
/work web ~/work/ntwk-chat,~/work/ntwk@main ...    ... of several repos, side by side
/ls                                                your agents, and how to attach to each
/attach fixer                                      tmux attach -t fixer-1a2b3c
/stop fixer
/clean flake                                       remove a stopped agent's workspace
/clean flake force                                 ... even with work in it
```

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

Each worktree builds into its own `target/`, so an agent's first build is a full one. Claude Code's
folder trust covers subfolders, so trusting `~/work` covers every workspace there. Workspaces
separate files only: agents still share your home, `~/.claude`, the network and your git
credentials.

Both find each other through `$NTWK_PEERS/agents` on one machine and sync every agent (they hold
the same key). A runner's agents keep running when the runner stops; a runner started again picks
them up.

## How it's put together

```text
agents-app                 app/             granted in src/runtime.rs
  ├── ntwk-node            ../ntwk/node/manifest.toml
  ├── agent-core           core/manifest.toml: agent-rules + ntwk-sync + ntwk-client
  └── agent-runner         runner/manifest.toml (on a runner): tmux, test, git, rmdir, nothing else
```

```
rules/   agent-rules, a package: the events, who may write each, the sync policy
core/    the agent core's entry: composed with agent-rules, ntwk-sync and ntwk-client
runner/  the runner: reconciles the agents that name it with its tmux sessions, each tick
app/     the root actor: the tree above, and restarts
src/     the host: runtime.rs (the runtime and the root), lib.rs (App), main.rs (runner, terminal)
tests/   a front end and a runner, with real tmux on a socket of the test's own
spike/   the first spike: Claude Code driven through Theater's process handler
```

## The agent state machine (first version)

The machine is about an agent's lifecycle, not its conversation: you talk to an agent in its own
interface (for now, Claude Code's UI in a tmux session).

| event | written by | says |
|---|---|---|
| `agent` (the genesis) | you | name, runner (a key), what it runs (`claude-code` or `command`), directory or repos and base, prompt |
| `running` | the runner | its tmux session: how to attach; with repos, its workspace and branch |
| `activity` | the runner, when it changes | what it's doing: `working`, `idle` or `waiting`, and a short note (its result, or what it's waiting for) |
| `stop` | whoever started it | stop it |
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

- **How it runs** is a driver in the runner: `host` now (a local process in tmux, no sandbox),
  a container (podman, OCI images) next, a microVM later, and in time a wasm actor in Theater.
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
`cd spike/host && cargo build` (needs ../theater beside this repo).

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
