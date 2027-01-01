// The fleet's rules: what its events say, which of them count, the order they're in, and who they
// sync with. A package: the agent core links it with ntwk-sync (to which it gives ntwk:sync/app),
// ntwk-causal (which hands it events after their parents), ntwk-client (its node) and ntwk-accepting
// (which writes what they accept).
//
// The fleet is a ntwk: all of a person's runners and agents are events of it. These rules are a state
// machine over that: they take the ntwk any signed event can arrive in, and accept the ones that count.
// The bodies (an <id> is `sha256:` and 64 hex, a <key> `ed25519:` and 64 hex):
//
//   kind fleet\n                                the genesis: its author is the fleet's owner. Nothing in
//                                               it varies, so each node of theirs makes the same one,
//                                               and none has to be told which fleet is theirs
//   kind add\nrunner <key>\nname <name>\n       by the owner: a runner, and what it's called
//   kind add\ncoordinator <key>\n               by the owner: the agent that coordinates the others
//
//   kind agent\nname <name>\nrunner <key>\nrun <kind>\ndir <dir>\n[repos <target> ...\nbase <ref>\n][for <id>\n][in <container|host>\n][reads <dir> ...\n][model <model>\n][of-kind <name>\n]nonce <n>\n[was <id>\n]\n<prompt>
//                                               by the owner or the coordinator: start an agent, on a
//                                               runner of the fleet. Its id is this event's. <kind> is
//                                               claude-code (the prompt is its first message)
//                                               or command (the prompt is the command line).
//                                               With repos (targets: see `repos` below), it works in a
//                                               workspace of its own: a worktree of each, from its own base or PR, else
//                                               <ref>, on a branch of its own; else in <dir>.
//                                               for: a ticket of ntwk-tickets (these rules only keep
//                                               it).
//                                               in container: in one of its own, with limits (else
//                                               in its runner's own way: tmux), where it may read
//                                               <dir> ... too, and nothing else of yours.
//                                               model: what Claude Code is to use.
//                                               of-kind: its defaults and the first of its brief are
//                                               in a folder of this name on its runner. What the start
//                                               says itself goes before those: also in host, not in a
//                                               container
//                                               was: the id it had before it was moved here from the
//                                               format before this one
//
// and the ones about an agent, each with a line `agent <id>` after its kind:
//
//   kind briefed\nbrief <id>\n[in container\n][reads <dir> ...\n][model <model>\n]\n<brief>
//                                               by its runner, before it runs one with a kind: what it
//                                               got of that, which doesn't change after. <id> is the
//                                               brief's sha256; its first message is <brief>, then its
//                                               prompt. The others are what holds for it, the start's
//                                               own or else the kind's
//   kind running\nsession <session>\n[workspace <dir>\nbranch <branch>\n[note <note>\n]][socket <path>\n]
//                                               by its runner: it's running; attach to <session>,
//                                               on tmux's socket <path>. <note>: what there is to know of its workspace,
//                                               such as that a PR has no branch of origin's to push to
//   kind activity\nis <what>\n[note <note>\n][since <seconds>\n]
//                                               by its runner, while it runs: what it's doing.
//                                               As it says itself: working; idle, its turn is over
//                                               (<note>: its result, shortened); waiting (<note>: for
//                                               what, on you if that doesn't say); done; blocked
//                                               (<note>: by what). As its runner sees: silent, it said
//                                               it was working, and nothing has been heard from it
//                                               since <seconds> (of Unix time)
//   kind stop\n                                 by whoever started it: stop it
//   kind crashed\nwhy <why>\n                   by its runner: it was killed, and could be resumed
//   kind resume\n                               by whoever started it, once it's crashed: go on
//   kind resumed\n                              by its runner: it's running again
//   kind ended\nwhy <why>\n                     by its runner: it ended, and why
//   kind clean\nforce <yes|no>\n                by whoever started it: remove its workspace
//                                               (unless forced, only if no work would be lost)
//   kind cleaned\nwhy <why>\n                   by its runner: removed (why: done), or kept
//
// What counts is judged by what its author had seen, the events it descends from, and nothing else: who
// had been added by then, and that the agent it's about was there. So every node judges it alike,
// whenever it arrives, and once: nothing that comes later changes it.
//
// What's accepted is a graph as well, the input's without the rest: an accepted event follows its
// parents, or, for one that doesn't count, that one's nearest ancestors that do. The order is this
// graph's, by depth (the genesis 0, any other one more than the deepest it follows), then id. An agent
// is what the events about it make of it in that order (src/agent.rs). Its status is starting, running,
// crashed (until it's resumed), stopping (asked to stop) or ended. A new event's parents are this graph's
// heads (what nothing accepted follows), so it descends from all its author has seen that counts; but an
// add follows only the genesis, so that adding again is the same event.
//
// What's accepted is written, too, as a ntwk of this node's own (ntwk's accepting/README.md): an event for
// each accepted one, that names it and follows the accepts of what that follows. So others can read what
// counts without these rules. It's signed with the node's key, for which ntwk-me vouches. Every node writes
// its own, the same but for that key, and none is synced: whoever has the fleet works it out.
//
// What's by you is signed with my key, ntwk-me, which is the owner's; or, by the agent that coordinates
// the others for me, with its own, ntwk-coordinator (as-coordinator). Whoever started an agent is the one
// whose key did. A runner writes with its own, ntwk-runner. The owner adds both by itself, when a runner
// starts or the coordinator starts an agent: these rules run where the owner's key is.
//
// For now one person: the fleet syncs, whole and under its id, with the nodes of my own key (ntwk-me),
// and nothing else.
//
// Ids and keys are named with their algorithm in events and by the node. The protocol wants bare hex,
// and front ends are given it: both take these exports, so ids and keys are 64 hex in all of them.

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

// ntwk-sync's (../ntwk/sync/package/sync.pact)
record stored-event {
    id: string,
    scopes: list<string>,
}

record fingerprint {
    sum: string,
    count: u64,
}

record event-file {
    id: string,
    file: list<u8>,
}

// ntwk-client's (../ntwk/client/client.pact)
record event {
    id: string,
    author: string,
    sm: string,
    genesis: bool,
    parents: list<string>,
    body: list<u8>,
}

record stored {
    pos: u64,
    id: string,
    sm: string,
    author: string,
    parents: list<string>,
}

record notification {
    watch: string,
    stored: list<stored>,
}

record node-key {
    name: string,
    key: string,
}

record accepted {
    event: string,
    follows: list<string>,
}

// ntwk-causal's (../ntwk/causal/package/causal.pact), whose `event` this is
record given {
    id: string,
    ntwk: string,
    parents: list<string>,
    waits-for: option<list<string>>,
}

record place {
    depth: u32,
    id: string,
}

record waiting {
    id: string,
    parents: list<string>,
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

imports {
    theater:simple/self {
        log: func(msg: string),
    }
    theater:simple/keys {
        key-new: func(name: string) -> result<string, string>,
        public: func(name: string) -> result<string, string>,
        sign: func(name: string, data: list<u8>) -> result<string, string>,
    }
    theater:simple/random {
        random-u64: func() -> u64,
    }
    theater:simple/rpc {
        call: func(actor-id: string, function: string, params: value, options: value) -> value,
    }
    ntwk:client/node {
        use: func(node: string) -> result<_, string>,
        key: func(name: string) -> result<string, string>,
        publish: func(key: string, sm: option<string>, parents: list<string>, body: list<u8>) -> result<string, string>,
        admit: func(file: list<u8>) -> result<string, string>,
        files: func(ids: list<string>) -> result<list<event-file>, string>,
        events: func(ids: list<string>) -> result<list<event>, string>,
        watch: func(watcher: string, sms: option<list<string>>, since: option<u64>) -> result<string, string>,
        unwatch: func(watch: string) -> result<_, string>,
    }
    ntwk:client/identity {
        node-key: func() -> result<node-key, string>,
        vouch: func(person: string) -> result<list<u8>, string>,
    }
    // ntwk-accepting's (../ntwk/accepting/package/accepting.pact)
    ntwk:accepting/output {
        accept: func(input: string, rules: string, events: list<accepted>) -> result<string, string>,
        id: func(input: string, rules: string) -> result<string, string>,
        accepted: func(input: string, rules: string) -> result<list<string>, string>,
    }
    ntwk:causal/delivery {
        take: func(ntwk: string, events: list<given>) -> list<place>,
        delivered: func(ntwk: string, start: option<place>) -> list<place>,
        heads: func(ntwk: string) -> list<string>,
        waiting: func(ntwk: string) -> list<waiting>,
        missing: func(ntwk: string) -> list<string>,
    }
    ntwk:client/events {
        read: func(text: list<u8>) -> result<event, string>,
        notification: func(message: list<u8>) -> option<notification>,
    }
}

exports {
    // once: the node, and the actor its watch tells (pass those messages to noted). Answers my key
    ntwk:agents/rules.setup: func(node: string, watcher: string) -> result<string, string>,
    ntwk:agents/rules.me: func() -> string,
    // the fleet's id
    ntwk:agents/rules.fleet: func() -> string,
    // sign what I'd write with the key ntwk-coordinator from now on (if the app was given it), which
    // is made if there's none: answers it
    ntwk:agents/rules.as-coordinator: func() -> result<string, string>,
    // the key that signs: the coordinator's then, or mine
    ntwk:agents/rules.writer: func() -> string,
    ntwk:agents/rules.agents: func() -> list<agent>,
    ntwk:agents/rules.runners: func() -> list<runner>,
    // start an agent, for a ticket (its id) or "": answers its id
    ntwk:agents/rules.start: func(name: string, runner: string, run: string, dir: string, prompt: string, repos: list<string>, base: string, for: string, within: string, reads: list<string>, kind: string, model: string) -> result<string, string>,
    ntwk:agents/rules.stop: func(agent: string) -> result<string, string>,
    ntwk:agents/rules.resume: func(agent: string) -> result<string, string>,
    // remove an ended agent's workspace, and what else its runner keeps for it
    ntwk:agents/rules.clean: func(agent: string, force: bool) -> result<string, string>,
    // as a runner (with the key ntwk-runner): join the fleet (answers my runner key), and say what
    // became of an agent
    ntwk:agents/rules.announce: func(name: string) -> result<string, string>,
    ntwk:agents/rules.briefed: func(agent: string, brief-id: string, brief: string, within: string, reads: list<string>, model: string) -> result<string, string>,
    ntwk:agents/rules.running: func(agent: string, session: string, workspace: string, branch: string, note: string, socket: string) -> result<string, string>,
    ntwk:agents/rules.activity: func(agent: string, activity: string, note: string, since: string) -> result<string, string>,
    ntwk:agents/rules.ended: func(agent: string, why: string) -> result<string, string>,
    ntwk:agents/rules.crashed: func(agent: string, why: string) -> result<string, string>,
    ntwk:agents/rules.resumed: func(agent: string) -> result<string, string>,
    ntwk:agents/rules.cleaned: func(agent: string, why: string) -> result<string, string>,
    // a watch notification arrived: answers the new events, for ntwk-sync to push
    // whether every event of the fleet that the node held at setup has been noted. It tells of them some at
    // a time, so until then the agents are only those of a part of what's known here
    ntwk:agents/rules.has-read: func() -> result<bool, string>,
    ntwk:agents/rules.noted: func(message: list<u8>) -> list<stored-event>,
    ntwk:agents/rules.heard: func() -> heard,

    ntwk:sync/app.key: func() -> string,
    ntwk:sync/app.sign: func(data: list<u8>) -> result<list<u8>, string>,
    ntwk:sync/app.nonce: func() -> string,
    ntwk:sync/app.knows: func(key: string) -> bool,
    ntwk:sync/app.offer: func(key: string) -> list<string>,
    ntwk:sync/app.take-up: func(key: string, scope: string) -> bool,
    ntwk:sync/app.ids: func(scope: string, prefix: string) -> list<string>,
    ntwk:sync/app.fingerprints: func(scope: string, prefixes: list<string>) -> list<fingerprint>,
    ntwk:sync/app.in-scopes: func(scopes: list<string>, ids: list<string>) -> list<string>,
    ntwk:sync/app.scopes-of: func(text: list<u8>) -> list<string>,
    ntwk:sync/app.get: func(ids: list<string>) -> list<event-file>,
    ntwk:sync/app.admit: func(file: list<u8>) -> result<string, string>,
}
