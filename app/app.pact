// ntwk-agents' root actor: the app itself. Its host grants it everything the app may reach, and
// it spawns its children with a share of that (each from the manifest beside its actor):
//
//   agents-app
//     ├── ntwk-node      (ntwk's node/manifest.toml)
//     ├── agent-core     (core/manifest.toml): given the node
//     ├── agent-runner   (runner/manifest.toml), on a runner: given the core
//     └── agent-controller (controller/manifest.toml), on a controller: given the core
//
// It monitors each child. When one ends, it starts it again, and what depends on it after it: a
// new node means a new core, and a new core a new runner or controller. If it can't, or has too often, it panics:
// without one of them it isn't the app, and whoever keeps it up can start it afresh. It passes its
// host's peer calls to whichever core is running, and its ticks to the runner or the controller too.

variant spawn-failure {
    bad-manifest(string),
    wasm-fetch(string),
    handler-registry(string),
    wasm-invalid(string),
    interface-mismatch(string),
    missing-interface(string),
    missing-metadata(string),
    init-failed(string),
    child-panicked(string),
    child-stopped(string),
    timeout(string),
    internal(string),
}

variant runtime-error {
    permission-denied(string),
    runtime-unavailable,
    actor-not-found(string),
    invalid-argument(string),
    spawn-failed(spawn-failure),
    internal(string),
}

// controller/controller.pact's: whether a controller can do its job
record standing {
    // the last time, it did all there was to do. Before the first time it isn't so, with no failures either
    works: bool,
    // how many times in a row it couldn't, half a minute apart
    failures: u32,
    // why, the last time
    error: string,
}

imports {
    theater:simple/self {
        log: func(msg: string),
        self: func() -> string,
        panic: func(reason: string) -> result<_, string>,
    }
    theater:simple/rpc {
        call: func(actor-id: string, function: string, params: value, options: value) -> value,
    }
    theater:simple/runtime {
        spawn: func(manifest: string, init-state: option<value>, wasm-bytes: option<list<u8>>) -> result<string, runtime-error>,
        stop-actor: func(id: string) -> result<_, runtime-error>,
    }
    theater:simple/lifecycle {
        monitor: func(subject: string) -> result<_, string>,
    }
}

exports {
    theater:simple/actor.init: func(config: value) -> result<_, string>,

    // once, from its host: the app's home (its node's store goes in <home>/node), where the core
    // syncs, and, to be a runner, its name, tmux socket and workspaces ("" for no runner; a full
    // path, a name for tmux's -L, or "" for $XDG_RUNTIME_DIR/tmux-<uid>/default; "" for beside an agent's repos); and the manifest its node runs with
    // (ntwk-host's NODE_MANIFEST). Answers the core's id
    ntwk:agents/app.setup: func(home: string, sync: string, runner: string, socket: string, workspaces: string, node-manifest: string) -> result<string, string>,
    // the same for a runner that may also run agents in containers, so its host has to have granted
    // running ntwk-agents-podman too: github-token is the file with the token its containers get
    // ("" for ~/.config/ntwk-agents/github-token; with no such file they get none)
    ntwk:agents/app.setup-with-containers: func(home: string, sync: string, runner: string, socket: string, workspaces: string, github-token: string, node-manifest: string) -> result<string, string>,
    // for a runner with all of that, and kinds: the folder they're in, a full path ("" for none; then it's as with
    // those above). Its host has to have granted `filesystem` on a folder with both that and the home in it, as a
    // handler has one path: the node then gets only its store, the runner only kinds, to read, and the core none.
    // containers: yes or no
    ntwk:agents/app.setup-runner: func(home: string, sync: string, runner: string, socket: string, workspaces: string, kinds: string, containers: string, github-token: string, node-manifest: string) -> result<string, string>,
    // for an app that writes as the coordinator, and is no runner: its core signs what you'd write with
    // the key ntwk-coordinator, which its host has to have granted
    ntwk:agents/app.setup-as-coordinator: func(home: string, sync: string, node-manifest: string) -> result<string, string>,
    // for a controller (controller/controller.pact), which is no runner: tickets is ntwk-tickets as it's run, which its
    // host has to have granted running; as-coordinator, whether its core signs as above, and so whose agents it looks
    // after; cleanup, whether that rule is on
    ntwk:agents/app.setup-as-controller: func(home: string, sync: string, tickets: string, as-coordinator: bool, cleanup: bool, node-manifest: string) -> result<string, string>,
    // the core running now (a restart makes a new one)
    ntwk:agents/app.core: func() -> result<string, string>,
    // for a controller: how it stands. Its host is to say where people look when it fails, as it only logs it
    ntwk:agents/app.controller-standing: func() -> result<standing, string>,

    // passed to the core (and tick to the runner, or the controller)
    ntwk:agents/peers.add-peer: func(address: string) -> result<_, string>,
    ntwk:agents/peers.tick: func() -> result<_, string>,
    ntwk:agents/peers.status: func() -> result<string, string>,

    // a child ended
    theater:simple/lifecycle-handlers.handle-actor-event: func(subject: string, event-type: string, data: list<u8>) -> result<_, string>,
}
