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
//
// As a runner or a controller, it has in <home>/status how it stands: when it was up, what last went wrong, and what it last
// did (src/status.rs). Its host locks <home>/lock before it starts this: the home is found by that.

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
    // what it last did, or ""
    last: string,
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
    // for <home>/status: src/status.rs
    theater:simple/filesystem {
        read-file: func(path: string) -> result<list<u8>, filesystem-error>,
        exists: func(path: string) -> result<bool, filesystem-error>,
        create-dir: func(path: string) -> result<_, filesystem-error>,
        write-file: func(path: string, content: list<u8>) -> result<_, filesystem-error>,
    }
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
    // path, a name for tmux's -L, or "" for $XDG_RUNTIME_DIR/tmux-<uid>/default; "" for beside an agent's repos), and your
    // home, a full path: its kinds of agents, and what it makes containers with, are in .config/ntwk-agents there ("": it has
    // neither); and the manifest its node runs with (ntwk-host's NODE_MANIFEST). Answers the core's id.
    // A runner's host has to have granted running what runner/manifest.toml lists, and, with your home, `filesystem` on
    // a folder with both that and the app's home in it (your home, as a rule), as a handler has one path: the node then gets
    // only its store, the runner what its manifest says, and the core none
    ntwk:agents/app.setup-runner: func(home: string, sync: string, runner: string, socket: string, workspaces: string, your-home: string, node-manifest: string) -> result<string, string>,
    // for an app that writes as the coordinator, and is no runner: its core signs what you'd write with
    // the key ntwk-coordinator, which its host has to have granted
    ntwk:agents/app.setup-as-coordinator: func(home: string, sync: string, node-manifest: string) -> result<string, string>,
    // for a controller (controller/controller.pact), which is no runner: tickets is ntwk-tickets as it's run, which its
    // host has to have granted running; as-coordinator, whether its core signs as above, and so whose agents it looks
    // after; cleanup, whether that rule is on; agents, ntwk-agents as it's run, granted too, for the handoff rule ("": off)
    ntwk:agents/app.setup-as-controller: func(home: string, sync: string, tickets: string, as-coordinator: bool, cleanup: bool, agents: string, node-manifest: string) -> result<string, string>,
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
