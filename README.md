# ntwk-agents

Start and manage coding agents over ntwk. An agent is a state machine of its own, like a chat in
ntwk-chat; a **runner** (a Theater app on a machine you trust) runs the agents that name it.

Status: a first version. Agents run as local processes in tmux, on runners of yours.

## Using it

```sh
./build.sh                          # needs nix; ../ntwk (built) and ../theater beside this repo
                                    # (Theater's branch runtime-built-ins until it's merged)
target/release/ntwk-agents runner   # on a machine to run agents: leave it running
target/release/ntwk-agents          # anywhere of yours: start, list, stop agents
```

In the terminal:

```
/start fixer ~/work/thing fix the failing test     Claude Code in ~/work/thing, with a first message
/run tests ~/work/thing cargo test                 any command
/ls                                                your agents, and how to attach to each
/attach fixer                                      tmux attach -t fixer-1a2b3c
/stop fixer
```

Both find each other through `$NTWK_PEERS/agents` on one machine and sync every agent (they hold
the same key). A runner's agents keep running when the runner stops; a runner started again picks
them up.

## How it's put together

```text
agents-app                 app/             granted in src/runtime.rs
  ├── ntwk-node            ../ntwk/node/manifest.toml
  ├── agent-core           core/manifest.toml: agent-rules + ntwk-sync + ntwk-client
  └── agent-runner         runner/manifest.toml (on a runner): tmux and test, nothing else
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
| `agent` (the genesis) | you | name, runner (a key), what it runs (`claude-code` or `command`), directory, prompt |
| `running` | the runner | its tmux session: how to attach |
| `stop` | whoever started it | stop it |
| `ended` | the runner | why: `exited <status>`, `stopped`, `no such directory: ...` |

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
  output may come back later, perhaps as a chat machine per agent, without changing the four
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
  you've trusted, or attach and answer it.
- tmux, given a missing directory, starts in your home directory: the runner checks first.
- tmux runs a command given as separate words without a shell, so a prompt can't run commands.
- An agent that exits at once would take its status with it: the runner starts the session on a
  placeholder, sets `remain-on-exit`, then puts the agent in its place.
- `set-option`, `respawn-pane` and `display-message` take a pane (`=name:`), and
  `display-message` on a missing session answers nothing with exit 0: ask `has-session` first.
