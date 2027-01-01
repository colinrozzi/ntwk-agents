// The agent core: one actor, this entry composed with agent-rules (the fleet), ntwk-sync (the
// protocol), ntwk-peers (its connections), ntwk-causal (the order), ntwk-client (the node) and ntwk-accepting. The entry owns the actor's surface: the interface front
// ends and the runner call (ntwk:agents/core), the one its host calls (ntwk:agents/peers), and
// Theater's callbacks for its sync connections and its node's watch.

record channel-accept {
    accepted: bool,
    message: option<list<u8>>,
}

// agent-rules' (rules/rules.pact)
record agent {
    id: string,
    // the id it had before it was moved to this format, or ""
    was: string,
    name: string,
    // who started it
    author: string,
    // the runner's key
    runner: string,
    // claude-code or command
    run: string,
    dir: string,
    prompt: string,
    // starting, running, crashed, stopping or ended
    status: string,
    // the tmux session, once running
    session: string,
    // why it ended
    why: string,
    // what it was doing when last heard from: working, idle (its turn is over), waiting, done or
    // blocked; silent (it said it was working, and isn't heard from any more); or "" (it doesn't say)
    activity: string,
    // a few words with that: its last result, or what it's waiting for or blocked by
    note: string,
    // silent: since when, in seconds of Unix time, else ""
    since: string,
    // with a workspace: its targets (space between), each a repo (its name on the runner, or its path there: a full
    // one, or from the home there, ~/), and @<base> or #<PR> after it, or neither; and for those with neither,
    // where its worktrees start
    repos: string,
    base: string,
    // once running: the workspace, and its branch
    workspace: string,
    branch: string,
    // what there is to know of it: that a PR's has no branch to push to. Or ""
    workspace-note: string,
    // what it's for: an id (a ticket's), or ""
    for: string,
    // its workspace's removal: "", asked, asked force, done, or kept: <why>
    clean: string,
    // how many times its removal has been asked for
    cleans: u32,
    // and how many of those its runner has answered
    cleaned: u32,
    // where it runs: container (one of its own, with limits), or "" (its runner's own way: tmux)
    within: string,
    // in a container: folders it may read besides its own (space between)
    reads: string,
    // the model Claude Code is to use, or "" (its own default)
    model: string,
    // the kind it was started as, or "". Until its runner has read that (briefed), within (then host too: not
    // in a container), reads and model are what its start says over it; then what it got
    kind: string,
    // the brief it got from its kind, which comes before its prompt, and its sha256
    brief: string,
    brief-id: string,
    // the tmux socket its session is on, a full path; "" for tmux's own, or the runner didn't say
    socket: string,
    // how many times it has crashed, and why the last time
    crashes: u32,
    crash: string,
    // crashed, and whoever started it has asked for it to be resumed
    resume: bool,
}

record runner {
    key: string,
    name: string,
}

record stored-event {
    id: string,
    scopes: list<string>,
}

// what tells the core that it's in step with a peer (core/src/lib.rs, in-step)
record heard {
    // the fleet's events held here
    events: u32,
    // events of peers' that the node took and hasn't told of yet: what there is may be about to change
    unseen: u32,
    // how many events of peers' the node has taken
    admitted: u32,
    // how many times a peer has said it holds the fleet's genesis, by listing that alone
    answers: u32,
}

// where this is with the nodes it's connected to
record step {
    // how many
    peers: u32,
    // it has all that each had when this was first asked
    whole: bool,
    // the fleet's events held here
    events: u32,
}

// ntwk-peers' (../ntwk/peers/peers.pact)
record peer {
    conn: string,
    // its key, once it proved it
    key: option<string>,
    initiator: bool,
    // the scopes active on the connection
    scopes: list<string>,
}

// what a call did
record done {
    // how many messages it sent
    sent: u32,
    // the connections it dropped, for an app that keeps something by connection: they're gone, on-close or not
    dropped: list<string>,
}

// a peer to stay connected to
record address {
    address: string,
    // its connection, or the first connect to it while that's under way, as in peers
    conn: option<string>,
}

imports {
    theater:simple/self {
        log: func(msg: string),
        self: func() -> string,
    }
    theater:simple/message-server-host {
        register: func() -> result<_, string>,
    }
    ntwk:agents/rules {
        setup: func(node: string, watcher: string) -> result<string, string>,
        me: func() -> string,
        fleet: func() -> string,
        as-coordinator: func() -> result<string, string>,
        writer: func() -> string,
        agents: func() -> list<agent>,
        runners: func() -> list<runner>,
        start: func(name: string, runner: string, run: string, dir: string, prompt: string, repos: list<string>, base: string, for: string, within: string, reads: list<string>, kind: string, model: string) -> result<string, string>,
        stop: func(agent: string) -> result<string, string>,
        resume: func(agent: string) -> result<string, string>,
        clean: func(agent: string, force: bool) -> result<string, string>,
        announce: func(name: string) -> result<string, string>,
        briefed: func(agent: string, brief-id: string, brief: string, within: string, reads: list<string>, model: string) -> result<string, string>,
        running: func(agent: string, session: string, workspace: string, branch: string, note: string, socket: string) -> result<string, string>,
        activity: func(agent: string, activity: string, note: string, since: string) -> result<string, string>,
        ended: func(agent: string, why: string) -> result<string, string>,
        crashed: func(agent: string, why: string) -> result<string, string>,
        resumed: func(agent: string) -> result<string, string>,
        cleaned: func(agent: string, why: string) -> result<string, string>,
        noted: func(message: list<u8>) -> list<stored-event>,
        heard: func() -> heard,
        has-read: func() -> result<bool, string>,
    }
    ntwk:peers/connections {
        setup: func(listen: string) -> result<_, string>,
        add-peer: func(address: string) -> bool,
        tick: func() -> bool,
        addresses: func() -> list<address>,
        peers: func() -> list<peer>,
        accepted: func(conn: string) -> result<done, string>,
        connected: func(conn: string, outcome: result<_, string>) -> result<done, string>,
        received: func(conn: string, data: list<u8>) -> done,
        closed: func(conn: string) -> bool,
        stored: func(events: list<stored-event>) -> done,
        refresh: func() -> done,
        send: func(conn: string, data: list<u8>) -> done,
        drop: func(conn: string, why: string) -> done,
    }
}

exports {
    theater:simple/actor.init: func(config: value) -> result<_, string>,

    // for front ends
    ntwk:agents/core.me: func() -> result<string, string>,
    // the key that signs: mine, or the coordinator's
    ntwk:agents/core.writer: func() -> result<string, string>,
    ntwk:agents/core.agents: func() -> result<list<agent>, string>,
    ntwk:agents/core.runners: func() -> result<list<runner>, string>,
    // whether this has all that the nodes it's connected to have
    ntwk:agents/core.in-step: func() -> result<step, string>,
    ntwk:agents/core.start: func(name: string, runner: string, run: string, dir: string, prompt: string, repos: list<string>, base: string, for: string, within: string, reads: list<string>, kind: string, model: string) -> result<string, string>,
    ntwk:agents/core.stop: func(agent: string) -> result<string, string>,
    // go on with a crashed agent
    ntwk:agents/core.resume: func(agent: string) -> result<string, string>,
    ntwk:agents/core.clean: func(agent: string, force: bool) -> result<string, string>,
    // whether the agents are what this node's whole store makes of them: at a start it takes a while to read
    ntwk:agents/core.has-read: func() -> result<bool, string>,
    // for a runner (whose app holds the key ntwk-runner)
    ntwk:agents/core.announce: func(name: string) -> result<string, string>,
    ntwk:agents/core.briefed: func(agent: string, brief-id: string, brief: string, within: string, reads: list<string>, model: string) -> result<string, string>,
    ntwk:agents/core.running: func(agent: string, session: string, workspace: string, branch: string, note: string, socket: string) -> result<string, string>,
    ntwk:agents/core.activity: func(agent: string, activity: string, note: string, since: string) -> result<string, string>,
    ntwk:agents/core.ended: func(agent: string, why: string) -> result<string, string>,
    ntwk:agents/core.crashed: func(agent: string, why: string) -> result<string, string>,
    ntwk:agents/core.resumed: func(agent: string) -> result<string, string>,
    ntwk:agents/core.cleaned: func(agent: string, why: string) -> result<string, string>,

    // for its host: once, the node and where to listen for peers (answers my key); then peers
    ntwk:agents/peers.setup: func(node: string, listen: string) -> result<string, string>,
    // after that: sign what I'd write with the key ntwk-coordinator, not mine (answers it)
    ntwk:agents/peers.as-coordinator: func() -> result<string, string>,
    ntwk:agents/peers.add-peer: func(address: string) -> result<_, string>,
    ntwk:agents/peers.tick: func() -> result<_, string>,
    ntwk:agents/peers.status: func() -> result<string, string>,

    theater:simple/tcp-client.handle-connection: func(connection-id: string) -> result<_, string>,
    theater:simple/tcp-client.handle-connection-transfer: func(connection-id: string) -> result<_, string>,
    theater:simple/tcp-client.on-connect: func(connection-id: string, outcome: result<_, string>) -> result<_, string>,
    theater:simple/tcp-client.on-data: func(connection-id: string, data: list<u8>) -> result<_, string>,
    theater:simple/tcp-client.on-close: func(connection-id: string, reason: string) -> result<_, string>,

    theater:simple/message-server-client.handle-send: func(message: list<u8>) -> result<_, string>,
    theater:simple/message-server-client.handle-request: func(request-id: string, message: list<u8>) -> result<option<list<u8>>, string>,
    theater:simple/message-server-client.handle-channel-open: func(channel-id: string, message: list<u8>) -> result<channel-accept, string>,
    theater:simple/message-server-client.handle-channel-message: func(channel-id: string, message: list<u8>) -> result<_, string>,
    theater:simple/message-server-client.handle-channel-close: func(channel-id: string) -> result<_, string>,
}
