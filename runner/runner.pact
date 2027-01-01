// The runner: runs the agents that name it, each in a tmux session, and says what became of
// them. An actor beside its app's agent core (which it calls, and which writes for it with the
// key ntwk-runner); its grant is tmux, test (to see that a directory is there), git (for
// workspaces: a worktree of each of an agent's repos) and rmdir; and, if it's to run agents in
// containers, ntwk-agents-podman (podman/), which makes and removes them. It may read the folder its kinds are in, and no other file. Nothing else.
//
// Each tick it reconciles the agents that name it with its tmux sessions:
//   starting  → if it has a kind, read that (src/kind.rs) and say what
//               the agent got of it: `briefed`. Once the core shows that,
//               make its workspace (if it has repos), check its directory, start it
//               (remain-on-exit on, so its end is kept), `running`. One in a container waits in its
//               session, still starting, while there's no memory for it
//   running   → its pane exited: `ended` with the status, and the session closed; gone: `ended`;
//               first, its workspace's build output is removed (what git ignores in `target`)
//               else, what it's doing, when that changes: `activity`
//               one in a container that was killed, or whose session is gone: `crashed`
//   crashed   → the first time, or once it's asked for: start it again in a new container, with
//               the conversation it had, and `resumed`. Else it waits
//   stopping  → kill its session, remove its build output, `ended`
//   ended, asked to clean → remove its workspace, unless that would lose work (uncommitted
//               changes, or commits on no other branch and no remote) and it wasn't forced
// An agent in a container has its container removed when it ends (or crashes), its folder when it's
// cleaned; and any container of this runner's that none of its agents has is removed too.
// So a runner started again picks up where the last one was. Its first round waits until the core
// has read all its node holds (has-read): the node tells of that some at a time, and what no agent has, or
// what is still to be started, can't be told from a part. A `~/` in an agent's paths is the
// runner's own home.
//
// Its sessions are on a tmux socket it names itself, never what its environment makes tmux's own:
// that may be another one the next time it's started. An agent's session on what was tmux's own
// (from a runner before this) is still found there.
//
// What an agent is doing, it says itself, by setting an option on its tmux session:
//
//   tmux set-option -t "$TMUX_PANE" @ntwk-activity "<working|idle|waiting|done|blocked> <a few words>"
//
// Any program may. Claude Code does with hooks the runner starts it with (activity.rs). One that said
// it's working and then writes nothing to its terminal for ten minutes is `silent`, since then: the runner
// says that, as no one else sees it.
//
// An agent that was moved here from the format before this keeps its session, workspace and conversation,
// which are named by the id it had then.

record spawn-spec {
    program: string,
    args: list<string>,
    cwd: option<string>,
    env: list<tuple<string, string>>,
    clear-env: bool,
    pty: option<tuple<u16, u16>>,
    stdin: string,
    stdout: string,
    stderr: string,
}

record process-status {
    running: bool,
    exit-code: option<s32>,
    signal: option<s32>,
}

record run-output {
    status: process-status,
    stdout: list<u8>,
    stderr: list<u8>,
    truncated: bool,
}

variant filesystem-error {
    not-found(string),
    permission-denied(string),
    already-exists(string),
    not-a-directory(string),
    is-a-directory(string),
    invalid-path(string),
    io-error(string),
}

imports {
    theater:simple/filesystem {
        read-file: func(path: string) -> result<list<u8>, filesystem-error>,
        exists: func(path: string) -> result<bool, filesystem-error>,
    }
    theater:simple/self {
        log: func(msg: string),
    }
    theater:simple/rpc {
        call: func(actor-id: string, function: string, params: value, options: value) -> value,
    }
    theater:simple/process {
        run: func(spec: spawn-spec, input: list<u8>, timeout-ms: option<u64>) -> result<run-output, string>,
    }
}

exports {
    theater:simple/actor.init: func(config: value) -> result<_, string>,
    // once: the core; what this runner is called; the tmux socket (a full path, a name for tmux's
    // -L, or "" for $XDG_RUNTIME_DIR/tmux-<uid>/default); where workspaces go ("" for beside an
    // agent's first repo, in .agents); whether it may run agents in containers, and the file with
    // the GitHub token those get ("" for ~/.config/ntwk-agents/github-token); and the folder its kinds are in, which is
    // what its filesystem handler reads ("" for none). Answers its key
    ntwk:agents/runner.setup: func(core: string, name: string, socket: string, workspaces: string, containers: bool, github-token: string, kinds: string) -> result<string, string>,
    ntwk:agents/runner.tick: func() -> result<_, string>,

    theater:simple/process-client.on-output: func(process-id: string, stream: string, data: list<u8>) -> result<_, string>,
    theater:simple/process-client.on-exit: func(process-id: string, status: process-status) -> result<_, string>,
    theater:simple/process-client.handle-process-transfer: func(process-id: string) -> result<_, string>,
}
