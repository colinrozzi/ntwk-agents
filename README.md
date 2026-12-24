# ntwk-agents

Start and manage coding agents over ntwk. An agent is a state machine of its own, like a chat in
ntwk-chat; a **runner** (a Theater app on a machine you trust) runs the agents that name it.

Status: design, and a spike. Nothing here is the real thing yet.

## The agent state machine (first version)

The machine is about an agent's lifecycle, not its conversation: you talk to an agent in its own
interface (for now, Claude Code's UI in a tmux session).

| event | written by | says |
|---|---|---|
| `start` (the genesis) | you | name, runner (a key), kind (`claude-code`), working directory, first prompt |
| `running` | the runner | how to attach (now: `tmux attach -t agent-<id>`) |
| `stop` | you | stop it |
| `ended` | the runner | exit status |

- The start names its runner: only that runner runs it, so there's nothing to agree on. A
  `running` or `ended` counts only if that runner signed it.
- A runner accepts starts only from keys it trusts (to begin with: its owner's).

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

Found: a new working directory stops Claude Code at "Trust this folder?"; a runner must start
agents somewhere already trusted, or say they're waiting.
