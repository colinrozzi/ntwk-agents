// The controller: does what follows from an event, by rules (docs/controllers.md). An actor beside its app's agent
// core, which it calls, and which writes for it as you, or as the coordinator. Its grant is running ntwk-tickets, and, for
// the second rule, ntwk-agents.
//
// It follows the tickets: `ntwk-tickets show --follow --json` stays up, and prints each ticket, and it again whenever
// something happens to it. What to do is decided from the last it printed of a ticket, and from the fleet, which its core
// has. So nothing is asked for again and again, and one that's started again goes on where the last one was.
//
// **Cleanup: when a ticket goes to done, the agent it was given to is stopped, and its workspace cleaned.** Whoever does
// the work says when it's done, so an agent ends by making its own ticket done.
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
//
// **Handoff: the next agent of a ticket is started, by how its last plan stands.** It's off, unless it's turned on.
//
//   the plan has           what's started, with `ntwk-agents work`
//   no verdict yet         a `plan-reviewer`, on the repos of the agent the ticket was given to last, and the plan's
//   approve                a `builder`, on the plan's repos
//   changes, or ask        nothing: a person decides, or someone writes another plan
//
// - Only for a ticket that's open or in progress, whose last linked agent was started by whoever this writes as. So of two
//   controllers only one goes on. It's started on that agent's runner.
// - Once for each plan: it's named `<kind>-<ticket>-<plan>`, by the first 6 of their ids. Nothing is started if the fleet has
//   one of that name, or the ticket has an agent of that kind linked after the plan, or one that isn't linked yet and hasn't
//   ended, as you start one by hand. An older plan's reviewer, which may still be up, is no reason not to.
// - Its prompt names the plan by its id, and a builder's says that it's approved: `work` reads the ticket for itself, and
//   what it reads may be behind.
// - If no agent was made, it's tried 3 times, half a minute apart, and then a comment on the ticket says so. If that can't
//   change by itself, as when the ticket isn't the writer's to hand over, the comment is there at once. If an
//   agent was made and `work` failed after that, a comment has what it said, and the link that says who has the ticket is
//   written here. None of this counts as failing: one ticket doesn't keep the others waiting.
// - `work` may take an hour, as an agent in a container waits for memory. It ends with this actor, and so may be cut off.
//   The next one then finds an agent and no link, and writes that, or no agent, and starts one. Left open: if this
//   process alone is killed outright, a `work` that hasn't made its agent goes on, and there may be two.
//
// **Failing** is when the follower ends, has been out of step with the other nodes for a minute (none is up, say), or has
// said nothing for two; or when an agent can't be stopped or cleaned, or a comment of the cleanup's can't be written. It's tried again half
// a minute later, with another follower if it was that, and `standing` says so meanwhile: its host is to tell someone. Nothing is
// done while it's out of step.
//
// All it does, and why, is logged.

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
    // how many times in a row it couldn't, half a minute or more apart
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
        spawn: func(spec: spawn-spec) -> result<string, string>,
        set-active: func(process-id: string, mode: string) -> result<_, string>,
        close: func(process-id: string) -> result<_, string>,
    }
}

exports {
    theater:simple/actor.init: func(config: value) -> result<_, string>,
    // once: the core; ntwk-tickets, as it's run; whether the core writes as the coordinator, as comments are to be signed
    // by the same; whether the cleanup rule is on; and ntwk-agents, as it's run, for the handoff rule ("": that's off)
    ntwk:agents/controller.setup: func(core: string, tickets: string, as-coordinator: bool, cleanup: bool, agents: string) -> result<_, string>,
    ntwk:agents/controller.tick: func() -> result<_, string>,
    ntwk:agents/controller.standing: func() -> standing,

    theater:simple/process-client.on-output: func(process-id: string, stream: string, data: list<u8>) -> result<_, string>,
    theater:simple/process-client.on-exit: func(process-id: string, status: process-status) -> result<_, string>,
    theater:simple/process-client.handle-process-transfer: func(process-id: string) -> result<_, string>,
}
