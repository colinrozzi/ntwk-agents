// The controller: does what follows from an event, by rules (docs/controllers.md). An actor beside its app's agent
// core, which it calls, and which writes for it as you, or as the coordinator. Its grant is running ntwk-tickets.
//
// There's one rule so far, cleanup: **when a ticket goes to done, the agent it was given to is stopped, and its
// workspace cleaned.** Whoever does the work says when it's done, so an agent ends by making its own ticket done.
//
//   the agent                                    what's done
//   running, and not working (or crashed)        `stop`
//   ended, with a workspace never asked about    `clean`, never forced: its runner keeps one that has changes that
//                                                aren't committed, or commits that aren't pushed
//   ended, and its workspace kept                a comment on the ticket that says so, and why, once
//
// - Only for a ticket that is done, and was made so after the agent was given it (its link `agent:<id>` is on the
//   ticket by then): one that's done from before, and is being handed out again, ends nobody.
// - An agent that's working goes on to the end of its turn: it makes its ticket done, and then says what it did.
// - Only for agents of whoever this writes as: nobody else may stop or clean them.
// - If ntwk-tickets fails, by its exit code (3 is that no other node is up), nothing is done until it answers.
//   It's asked again every half minute, and `standing` says so meanwhile: its host is to tell someone.
// - An answer that may be behind, as ntwk-tickets then says on stderr, is acted on, and what it said is logged. Only an
//   agent whose ticket is done is ended, so not having heard of that yet only delays it. Not having heard that a ticket
//   was opened again can end its agent, as it would have had it looked before that. No work is lost then, as `clean` is
//   never forced. And one that's started again may comment a second time that a workspace was kept, if its first comment
//   hasn't come to where ntwk-tickets looks.
//
// The fleet tells it when an agent's turn is over, which is when a ticket is done, mostly. So it asks for the tickets
// then; when it starts, to know that it can; and else every five minutes while there's an agent this could be for, as a
// person may make a ticket done too.
//
// All it does, and why, is logged. What it has still to do is in the fleet and the tickets, so one that's started again
// goes on where the last one was.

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

// whether a controller can do its job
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
    // once: the core; ntwk-tickets, as it's run; whether the core writes as the coordinator, as comments are to be signed
    // by the same; and whether the cleanup rule is on
    ntwk:agents/controller.setup: func(core: string, tickets: string, as-coordinator: bool, cleanup: bool) -> result<_, string>,
    ntwk:agents/controller.tick: func() -> result<_, string>,
    ntwk:agents/controller.standing: func() -> standing,

    theater:simple/process-client.on-output: func(process-id: string, stream: string, data: list<u8>) -> result<_, string>,
    theater:simple/process-client.on-exit: func(process-id: string, status: process-status) -> result<_, string>,
    theater:simple/process-client.handle-process-transfer: func(process-id: string) -> result<_, string>,
}
