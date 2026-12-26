// The runner: runs the agents that name it, each in a tmux session, and says what became of
// them. An actor beside its app's agent core (which it calls, and which writes for it with the
// key ntwk-runner); its grant is tmux, test (to see that a directory is there), git (for
// workspaces: a worktree of each of an agent's repos) and rmdir, nothing else.
//
// Each tick it reconciles the agents that name it with its tmux sessions:
//   starting  → make its workspace (if it has repos), check its directory, start it
//               (remain-on-exit on, so its end is kept), `running`
//   running   → its pane exited: `ended` with the status, and the session closed; gone: `ended`;
//               first, its workspace's build output is removed (what git ignores in `target`)
//               else, what it's doing, when that changes: `activity`
//   stopping  → kill its session, remove its build output, `ended`
//   ended, asked to clean → remove its workspace, unless that would lose work (uncommitted
//               changes, or commits on no other branch and no remote) and it wasn't forced
// so a runner started again picks up where the last one was. A `~/` in an agent's paths is the
// runner's own home.
//
// What an agent is doing, it says itself, by setting an option on its tmux session:
//
//   tmux set-option -t "$TMUX_PANE" @ntwk-activity "<working|idle|waiting> <a few words>"
//
// Any program may. Claude Code does with hooks the runner starts it with (activity.rs).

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

imports {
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
    // once: the core, what this runner is called, the tmux socket ("" for tmux's own), and
    // where workspaces go ("" for beside an agent's first repo, in .agents). Answers its key
    ntwk:agents/runner.setup: func(core: string, name: string, socket: string, workspaces: string) -> result<string, string>,
    ntwk:agents/runner.tick: func() -> result<_, string>,

    theater:simple/process-client.on-output: func(process-id: string, stream: string, data: list<u8>) -> result<_, string>,
    theater:simple/process-client.on-exit: func(process-id: string, status: process-status) -> result<_, string>,
    theater:simple/process-client.handle-process-transfer: func(process-id: string) -> result<_, string>,
}
