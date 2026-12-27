// The agents' rules: what their events say, who may write each, and who they sync with. A
// package: the agent core links it with ntwk-sync (to which it gives ntwk:sync/app) and
// ntwk-client (its node).
//
// Two kinds of state machine. A runner's (one event, by the runner's own key, ntwk-runner):
//
//   kind runner\nname <name>\n                  a runner: what it's called
//
// and an agent's, whose events are (each by whom):
//
//   kind agent\nname <name>\nrunner <key>\nrun <kind>\ndir <dir>\n[repos <repo> ...\nbase <ref>\n][for <id>\n][in container\n][reads <dir> ...\n]nonce <n>\n\n<prompt>
//                                               the genesis, by you: start an agent. <kind> is
//                                               claude-code (the prompt is its first message)
//                                               or command (the prompt is the command line).
//                                               With repos (full paths, or ~/ ones), it works in a
//                                               workspace of its own: a worktree of each, from
//                                               <ref>, on a branch of its own; else in <dir>.
//                                               <id>: what it's for, a ticket of ntwk-tickets
//                                               (these rules only keep it).
//                                               in container: in one of its own, with limits (else
//                                               in its runner's own way: tmux), where it may read
//                                               <dir> ... too, and nothing else of yours
//   kind running\nsession <session>\n[workspace <dir>\nbranch <branch>\n][socket <path>\n]
//                                               by its runner: it's running; attach to <session>,
//                                               on tmux's socket <path>
//   kind activity\nis <working|idle|waiting>\n[note <note>\n]
//                                               by its runner, while it runs: what it's doing.
//                                               idle: it finished its turn (<note>: its result,
//                                               shortened); waiting: on you (<note>: for what)
//   kind stop\n                                 by whoever started it: stop it
//   kind crashed\nwhy <why>\n                   by its runner: it was killed, and could be resumed
//   kind resume\n                               by whoever started it, once it's crashed: go on
//   kind resumed\n                              by its runner: it's running again
//   kind ended\nwhy <why>\n                     by its runner: it ended, and why
//   kind clean\nforce <yes|no>\n                by whoever started it: remove its workspace
//                                               (unless forced, only if no work would be lost)
//   kind cleaned\nwhy <why>\n                   by its runner: removed (why: done), or kept
//
// An event by anyone else is ignored. Each new event's parents are the machine's heads, and
// events are applied in the order every node agrees on: by depth, then id. An agent's status
// follows: starting, running, crashed (until it's resumed), stopping (asked to stop), ended.
//
// What's by you is signed with my key, ntwk-me; or, by the agent that coordinates the others for me,
// with its own, ntwk-coordinator (as-coordinator). Whoever started an agent is the one whose key did.
//
// For now one person: every machine syncs with the nodes of my own key (ntwk-me), and nothing
// else.

record agent {
    id: string,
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
    // what it was doing when last heard from: working, idle (it finished its turn), waiting (on
    // you), or "" (it doesn't say)
    activity: string,
    // a few words with that: its last result, or what it's waiting for
    note: string,
    // with a workspace: its repos (full paths, or from the runner's home, ~/; space between), and
    // where its worktrees start
    repos: string,
    base: string,
    // once running: the workspace, and its branch
    workspace: string,
    branch: string,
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

// what a watch notification changed
record noted {
    // the new events, for ntwk-sync to push
    events: list<stored-event>,
    // the sync policy changed (a machine arrived): ntwk-sync should refresh
    policy: bool,
}

imports {
    theater:simple/keys {
        key-new: func(name: string) -> result<string, string>,
        public: func(name: string) -> result<string, string>,
        sign: func(name: string, data: list<u8>) -> result<string, string>,
    }
    theater:simple/random {
        random-u64: func() -> u64,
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
    ntwk:client/events {
        read: func(text: list<u8>) -> result<event, string>,
        notification: func(message: list<u8>) -> option<notification>,
    }
}

exports {
    // once: the node, and the actor its watch tells (pass those messages to noted). Answers my key
    ntwk:agents/rules.setup: func(node: string, watcher: string) -> result<string, string>,
    ntwk:agents/rules.me: func() -> string,
    // sign what I'd write with the key ntwk-coordinator from now on (if the app was given it), which
    // is made if there's none: answers it
    ntwk:agents/rules.as-coordinator: func() -> result<string, string>,
    // the key that signs: the coordinator's then, or mine
    ntwk:agents/rules.writer: func() -> string,
    ntwk:agents/rules.agents: func() -> list<agent>,
    ntwk:agents/rules.runners: func() -> list<runner>,
    // start an agent, for a ticket (its id) or "": answers its id
    ntwk:agents/rules.start: func(name: string, runner: string, run: string, dir: string, prompt: string, repos: list<string>, base: string, for: string, within: string, reads: list<string>) -> result<string, string>,
    ntwk:agents/rules.stop: func(agent: string) -> result<string, string>,
    ntwk:agents/rules.resume: func(agent: string) -> result<string, string>,
    // remove an ended agent's workspace, and what else its runner keeps for it
    ntwk:agents/rules.clean: func(agent: string, force: bool) -> result<string, string>,
    // as a runner (with the key ntwk-runner): say who I am (answers my runner key), and what
    // became of an agent
    ntwk:agents/rules.announce: func(name: string) -> result<string, string>,
    ntwk:agents/rules.running: func(agent: string, session: string, workspace: string, branch: string, socket: string) -> result<string, string>,
    ntwk:agents/rules.activity: func(agent: string, activity: string, note: string) -> result<string, string>,
    ntwk:agents/rules.ended: func(agent: string, why: string) -> result<string, string>,
    ntwk:agents/rules.crashed: func(agent: string, why: string) -> result<string, string>,
    ntwk:agents/rules.resumed: func(agent: string) -> result<string, string>,
    ntwk:agents/rules.cleaned: func(agent: string, why: string) -> result<string, string>,
    // a watch notification arrived
    ntwk:agents/rules.noted: func(message: list<u8>) -> noted,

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
