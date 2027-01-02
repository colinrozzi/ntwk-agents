# Principles

The decisions that shape ntwk-agents, with the reason for each, so they don't have to be found again.
Judge a change by these. When a change makes a new decision of this kind, add it here in the same PR.

Each one says what was decided, why, what it means in practice, and where it was decided.

## The fleet is one ntwk, and an agent is an event in it

A person's runners and agents are one ntwk. Its genesis is the owner's, and the owner adds the runners and the
coordinator, by key. An agent is an event in it, whose id is the agent's, and what happens to an agent names it in
the body. It used to be a state machine for each agent and each runner.

**Why:** a ntwk per app-thing (ntwk's docs/EVENTS.md). A runner follows the one ntwk and picks out the agents that name
it, so there's no agent to discover.

**So:** a new event follows the fleet's heads. `activity` is in the fleet too and may be noisy: if it is, it moves to a ntwk per
runner. The rules are a filter over the fleet, and what they accept is a graph as well: a ntwk of its own (below).

*Decided 2026-12-26 (ticket t-636934bbf723, the design comment).*

## The genesis and the adds are the same on every machine

There is nothing in the fleet's genesis but that it is one, and an add follows only the genesis. So each is the same event
wherever and however often the owner's app writes it.

**Why:** each machine and each command has a node of its own that starts with nothing. This way none has to be told
which fleet is the owner's, two can't make two, and a runner can be added at every start without knowing whether it was.

**So:** members aren't named in the genesis but added after it. And the owner's app adds the runner or coordinator it runs
as, without asking: it holds the owner's key. When a runner is someone else's, adding it will have to be a person's act.

*Decided 2026-12-27 (ticket t-636934bbf723, in building it).*

## An event counts by what its author had seen

`agent` counts by the owner or a coordinator, on a runner that was added; `stop`, `resume` and `clean` only by whoever started
the agent; `running`, `activity`, `crashed`, `resumed`, `ended` and `cleaned` only by the runner the agent names. Each is
judged once, by the events it descends from.

**Why:** parenthood is the only order there is (ntwk's PRINCIPLES.md), so every node comes to the same.

**So:** ids only break ties between events that hadn't seen each other. Nothing may be made of when an event arrived.

*Decided 2026-12-26 (ticket t-636934bbf723, the design comment; ntwk's PRINCIPLES.md).*

## Every node writes what the rules accept

The rules are a state machine from the fleet to an accepting ntwk, whose events mirror the graph of the ones they
accept (ntwk's PRINCIPLES.md and accepting/README.md). Every node that runs the rules writes one, signed with its own
key: the runner's and each command's.

**Why:** the fleet viewer and the ntwk explorer can then read what counts without running the rules. The rules are
pure, so no node knows better than another, and picking one to write for all would need them to agree.

**So:** it isn't synced, as whoever has the fleet works it out. It holds nothing of its own time, so it's worked out
again at each start, and only what's missing is written: a store from before this needs no migration. **A change to
what counts needs a new version in `RULES`** (rules/src/lib.rs), which makes it a new output.

*Decided in building, ticket t-59472b, as ntwk-tickets does (ticket t-adc6a01ef41f).*

## Silence is an event, and never idleness

An agent says how it stands: working, idle, waiting, done, blocked. One that said it's working and isn't heard from past a
deadline is `silent`, a state of its own, and its runner says so: `silent`, since when.

**Why:** on 2026-12-26 four agents sat finished for hours and nobody noticed. And time isn't an input to a state machine, so
the silence has to come in as an event, by someone who witnessed it: the runner.

**So:** the rules never look at a clock. An agent's heartbeat is what it writes to its terminal, which the runner sees without an
event for each beat.

*Decided 2026-12-26 (ticket t-636934bbf723, the comment on idle detection).*

## An agent can't take the system down

Agents are designed so that one can't kill the machine, or each other, like Theater's actors. Each has memory,
CPU and process limits, and a runaway fails inside its own.

**Why:** on 2026-12-26 twelve agents' Rust builds ran a box out of memory, and the kernel killed every agent and
keeper.

**So:** agents can run in podman containers with limits, and all of them together have one
([docs/podman.md](docs/podman.md)). It was a second runtime beside tmux at first, and is now the default: an agent is in one
unless its start or its kind says it isn't. Work an agent causes elsewhere, such as in nix's daemon, needs a limit too.

*Decided 2026-12-26 (ticket t-95dba1936e92). The default since ticket t-cba1b0ad1f74, 2027-01-01.*

## When memory is short, agents wait

A new agent, and a heavy step of an agent's build, begins once there's room in memory for it. There's no number of
agents, or of builds, that may run at once. The kernel's limits stay, for what this doesn't foresee.

**Why:** agents hold little and now and then use a lot, so any fixed number is too low most of the time and too high
when they all build. What has to be avoided is the kernel killing something, and that depends on memory only. A build that waits is
late; one that's killed is lost, and may take the agent with it.

**So:** what decides is measured, for all containers together, when a step begins. A step never waits for good: not when it's
the only one, and not past a time. If memory can't be measured, nothing waits. Something heavy that isn't cargo's
is a hook more to podman/room.rs, not a lower limit for everyone.

*Decided in building, ticket t-445e6ff75cf5.*

## A runner acts on all it knows, or not at all

A runner that starts does nothing about its agents until its core has read everything its node holds.

**Why:** the node tells of its history in pages, so for a second or so after a start the fleet is a part of itself: an
agent isn't there yet, or hasn't ended yet. On 2026-12-28 a restart of keeper removed a working agent's container, as
none of the agents known so far had it.

**So:** what follows from something *not* being there (removing what no agent has, starting what isn't running) asks the
core's `has-read` first. A time to wait isn't an answer: a history gets longer.

*Decided in building, ticket t-9d5422336d67.*

## The runner owns a container's whole life

It makes an agent's container, and it removes it.

**Why:** the old agents tool's 47 containers held 245 GB, because nothing removed them.

**So:** nothing an agent makes is without someone to remove it: the runner knows where each agent's files are.

*Decided 2026-12-26 (ticket t-95dba1936e92).*

And it does so itself, in its actor, granted `podman`. There used to be a program between them, ntwk-agents-podman, so that the
runner was never granted podman itself.

**Why:** Colin, 2027-01-01: "I kind of think putting it all in the theater actor is ideal. What are we saving ourselves from by
putting it in a bash command?" It only guarded the runner against its own bugs, as Theater grants a program by its path, whatever
its arguments.

**So:** if a narrower grant is ever needed, it belongs in Theater, as one that limits a program's arguments. What a container
is made with is the machine's, in `~/.config/ntwk-agents/runner.toml`, and nothing of it is on a PATH.

*Colin, 2027-01-01 (ticket t-cba1b0ad1f74).*

## The runner never reads what's secret, nor a file an agent can write

The GitHub token and your `~/.claude.json` are only mounted in containers, and read in there. What an agent says it's doing is asked
of its container.

**Why:** Theater keeps all that an actor is told in its chain: what a host call answers, and what a program is given and says.
And its `read-file` waits for whoever writes to a pipe, and reads a file whole however big, so an agent could hold up its
runner, and with it every other agent.

**So:** the token is a file an agent can see in its container. It had it in its environment already. What the runner may read is
named, file by file, in runner/manifest.toml, and doesn't have the folder the token is in. Something new that needs a secret, or
an agent's word, is a program's work in the container (podman/room.rs).

*Decided in the plan and its review, ticket t-cba1b0ad1f74.*

## What an agent works on is settled once, by its runner

`work theater`, `theater@main` or `theater#12` goes in the agent's start as it was written. The runner settles which repo
and which commit that is, as it starts the agent. After that the workspace is where its `running` event says, and a worktree's repo is
the one git says it's of.

**Why:** the command may run on another machine, so only the runner knows where its repos are. And what a name leads to changes: with
the folders in runner.toml edited, or a PR pushed to, an ended agent's workspace would be looked for in another place, not be found, and be
called removed.

**So:** nothing asks runner.toml or origin again for an agent that has begun. A name that leads to no repo or to two is an error, not a
guess; and a PR's branch that can't be told is none. Origin doesn't say which is a PR's, so the agent and whoever started it are told
which was taken for it, or that none was. An agent that never began leaves
no workspace, as there's no event to say where it is.

*Decided in the plan's review and in building, ticket t-cba1b0ad1f74.*

## Stopping an agent is being done with it

`stop` also removes its workspace, as the controller does when its ticket is done, and on the same terms: work that's nowhere else is
kept, and it says where.

**Why:** as two commands, the second was there to be forgotten, and then the workspace stayed on the disk.

**So:** work that's kept is no failure, and `stop` can be asked again once it's pushed. They're still two events, `stop` and `clean`. Losing
work takes `--force`, and then a name that only ever was one agent's.

*Scoped in ticket t-cba1b0ad1f74, 2027-01-01; what `--force` takes: decided in building it.*

## A crashed agent is resumed once, and then it waits

The runner resumes a crashed agent by itself the first time. If it crashes again, it waits for a person.

**So:** a crash, being asked to go on, and going on are each events, so what happened is on record. What crashed isn't
used again: the agent goes on in a new container, with the conversation and files that were kept outside the old one. This
is for agents in containers.

*Decided 2026-12-27 (ticket t-95dba1936e92, Colin's answer 5).*

## What an agent in a container can reach is given to it, by name

It gets its own work and what every agent needs. Anything more is named: extra folders in its start, read-only,
and GitHub through a token made for agents, never a person's own login.

**So:** there's nothing to give by accident. A new thing for agents to reach is a line in runner/src/container.rs, in the runner's
`programs` (runner.toml), or in a start. The internet is open for now, to be tightened later; `ntwk-me.key` is in containers only until each node has a key
of its own.

*Decided 2026-12-26 and 2026-12-27 (ticket t-95dba1936e92, Colin's answers 1, 3 and 4).*

## Starting an agent in a folder is trusting it there

An agent in a container has the folder it works in, and its repository, marked as trusted in its own
`~/.claude.json`, whether or not you've opened that repository before.

**Why:** Claude Code asks before anything else, and nobody is there to answer: on 2026-12-29 two agents sat at that question.
Whoever starts an agent in a repository has already said it may work there, and the container limits what it reaches.

**So:** only its own folder and repository are trusted, only in the agent's copy; the host's file is never written. An
agent outside a container uses your own file, so there Claude Code still asks you, once for each repository.

*Decided in building, ticket t-fcbe5ca2b524.*

## Whoever does the work says when it's done

A ticket is an agent's unit of work, and the agent makes it done when it judges the work finished. That's how an agent
ends.

**Why:** Colin, 2027-01-01: "I'm thinking perhaps a ticket is the agents unit of work", and "I think it makes a lot of sense
for the implementor of something to be the one to say when something is done".

**So:** an agent's first message tells it to make its ticket done as its last act, signed by its runner. Nothing infers it
from a merged PR, or from an agent being idle. This replaces "done is seen, not said" in docs/controllers.md.

An agent of a kind is told that by its kind's brief instead, and by nothing else: whoever reviews or scopes a ticket hasn't done it when
they finish, and only the kind knows. *(The plan of ticket t-cba1b0ad1f74, as its review has it.)*

*Colin, 2027-01-01 (ticket t-7cd244e5249e).*

## An agent whose ticket is done is cleaned up, and no other

One rule, on the tickets ntwk: when a ticket goes to done, the agent it was given to is stopped, and its workspace cleaned.
Never for a ticket that isn't done. A workspace with changes that aren't committed, or commits that aren't pushed, is kept, and a
comment on the ticket says so. All it does is logged with why, and one switch turns it off.

**Why:** Colin, 2027-01-01: "lets just do the cleanup for right now".

**So:** it links no PRs, and doesn't need the git ntwk. An agent that finishes with its ticket not done, as a reviewer does, is stopped by
hand. Colin, 2027-01-01 (ticket t-cba1b0ad1f74): "lets not worry about finishing conditions too much yet. lets just let them hang and
clean up manually and we can design a better cleanup system when we are done".

*Scoped with Colin, 2027-01-01, as the coordinator passed it on (ticket t-7cd244e5249e). Only the quote is Colin's wording.*

How it does that is *decided in building, ticket t-7cd244e5249e*:

- **The controller is an app of its own**, not a part of each runner. The rules are in one place (docs/controllers.md), one is
  enough for all runners, and turning it on or off touches no runner.
- **It signs as you or as the coordinator, and has no key of its own.** Only whoever started an agent may stop it. A third key
  would change what counts, on every node, to save running a second process.
- **It waits for the end of the turn.** An agent makes its ticket done and then says what it did; stopping it at once
  would cut that off.
- **Done counts from when the agent was given the ticket**, by the link `agent:<id>` that handing it over writes. Else
  handing out a ticket that was done before would end the new agent as it starts.
- **It follows the tickets, and asks for none.** `ntwk-tickets show --follow` stays up, and tells of each ticket, and again when it changes.
  Until then it asked when an agent's turn ended, and else every five minutes, so a ticket that someone else made done waited, and each look cost seconds
  of CPU. *(Decided in building, ticket t-9bc5676c3ea8.)*
- **It keeps no state of its own.** What's still to do is read from the fleet and the tickets, and so is whether a ticket says already
  that a workspace was kept, so one that's started again goes on, and says nothing twice.
- **While its tickets aren't in step with another node's, it does nothing, and after a minute of that it's failing.** Starting an agent by an old
  ticket could start a second one, and what follows a ticket can tell whether it's in step. For what it writes, ntwk-tickets' exit code says whether that's
  done; a warning on stderr is only logged, as it may come with every command. *(Decided in building, ticket t-9bc5676c3ea8. It was to go on with
  tickets that may be old, decided by the coordinator, 2027-01-02, ticket t-5abf6e93b13a, as a command may say that they are even when it's in
  step, and then no agent would ever be cleaned. The follower doesn't have that fault.)*

## A plan is handed on by a rule, once

With `--handoffs on`, the controller starts a `plan-reviewer` when an agent's ticket has a plan that no review speaks of, and a `builder` once
one approves it. A review that says `changes` or `ask` starts nobody: that's for a person.

**Why:** the coordinator did it by hand, and a plan waited until it looked. What's next follows from the ticket alone.

**So:**

- **It goes by how the ticket stands, not by the event**, so a controller that was down goes on where things are.
- **An agent's name has its ticket and its plan**, and the fleet is asked for that name before one is started. That's what makes it once, over a
  restart too, with no state of its own. An older plan's reviewer, which may still be up, doesn't keep a newer plan waiting.
- **Of two controllers, yours and the coordinator's, the one that started the ticket's last agent goes on.**
- **It runs `ntwk-agents work`, as a person would**, so that there's one way to hand a ticket over. Its prompt names the plan, since `work` reads
  the ticket for itself, and may be behind what the controller was told.
- **An agent that can't be started is the ticket's trouble, and not the controller's:** a comment says it, once, and `--give-up` doesn't count it.
- **It's off unless it's turned on**, as turning it on starts an agent for each old ticket that has a plan waiting.

*The plan of ticket t-9bc5676c3ea8, as its review has it, and details decided in building.*

## An agent's record has what it was started with

An agent of a kind gets its defaults and its brief from a folder on its runner. The runner publishes what it read, the
whole brief with its sha256, before it starts the agent, and then starts it from that event and not from the folder.

**Why:** the folder is edited, and the agent isn't. What one was told has to be known when its work is judged, and after
a crash or a restart of the runner it has to be the same agent.

**So:** the runner reads the folder, not the command, which may run on another machine or in a container. What a start says
itself goes before what the kind does. A kind that isn't there, or that says something unknown, ends the agent with that
as the reason: it's never started as something else.

*The folder: Colin, 2027-01-01 (ticket t-8519c9b42d0c). The event: decided in building, the same ticket.*

## What can't do its job says so where people look

A controller that fails shows in `ntwk-agents ls`, from the first failure until it works again. After ten in a row it exits, as
failed. A line in a log tells nobody.

**Why:** on 2027-01-01 the controller's ntwk-tickets was gone, and for 8 hours it logged that every 30 seconds, while systemd had
it as active.

**So:** something that runs by itself and retries has to have a place where its failure is seen, and an end to its retrying. It's
tried once at the start too, so one that's set up wrong shows at once, and not when it's first needed.

It's said in a file in the controller's home, not in the fleet. It isn't about an agent, and what the rules accept would need a
new kind of event and a new version of them, on every node. A file can also be written when it's the node that fails. The cost: only `ls` on the
controller's machine shows it. If controllers come to run where nobody runs `ls`, it belongs in the fleet.

*Decided in building, ticket t-7acc8afae206.*

The same for a runner, and for whoever asks: `ntwk-agents runner status` and `controller status` say if it's up, since when, and the last
thing that went wrong. Up is the lock on its home, which a keeper takes too, and not what a process said of itself: that would
still say so after it was killed. What else there is, the app's root writes in its home, as it's the same whether ntwk-agents or a keeper
runs it. There's no `stop`: a service is stopped by what keeps it up, or that would start it again. (Colin, 2027-01-01, ticket
t-cba1b0ad1f74, asked for `runner start`, and the coordinator scoped the rest there; how it's known: that ticket's plan, and
decided in building.)
