# Agents drive state machines to a state

A design, of which two rules are [built](#first-steps): cleanup, and handoff. Colin, 2026-12-31: "our agents should be responsible for driving a state machine
to a specific state. By moving everything into state machines that we track through the system and through
ntwks, we can build an inspectable, event based system ... The inspiration here are the classic cybernetic
systems."

## The idea

An agent is a controller. It's given a state machine and the state to bring it to, and it works until it
gets there.

- **Setpoint:** the state it's for. For a ticket: the ticket done.
- **Sensor:** the ntwks it reads. Where the ticket is, and where its change is: open, checks running or failed,
  reviewed, merged (the changes ntwk, a project of its own).
- **Actuator:** what it does about the difference: write code, push, answer a review, fix a failed check.

Colin: "in the ideal world, an agent is spawned with a single ticket, and is responsible for applying that ticket
into a pr, and seeing that pr through to completion".

## What follows from it

**Done is said by whoever does the work.** Colin, 2027-01-01: "I'm thinking perhaps a ticket is the agents unit of work",
and "I think it makes a lot of sense for the implementor of something to be the one to say when something is done". So an
agent makes its own ticket done when it judges the work finished, and that's how it ends.

**Nobody polls.** What happens to a change comes as events. An agent waiting on its checks is woken by their
result; it doesn't ask GitHub every few seconds. The controller is told of each change to a ticket
(`ntwk-tickets show --follow`), and goes by how the ticket stands then: so one that was down when something happened misses nothing.

**Other things happen on events, by rules.** A rule is: when this event, do that. For example:

- a change is open for review: start a review agent, with the change and the ticket, not its author's reasoning
- a ticket's plan is posted: start a reviewer of it; it's approved: start its builder (`handoff`)
- a check failed: wake the change's agent, with what failed
- a ticket is done: its agent is stopped, and its workspace goes, which makes room for the next
- a Theater change is open: tell Colin

The rules are in one place, an actor that follows the ntwks, as keeper follows its list. What the system does
on what is then one list to read and change.

**What an agent owns is named.** An agent is spawned for a ticket, and so owns that ticket's progress and the
change it makes. Another agent doesn't push to that change; a review agent owns only its review.

## Not decided

- Whether agents write to GitHub themselves, or write what they want done (merge this, comment that) as
  events, for one actor to carry out. The second gives one identity and one record of every action, and is
  where "agents never merge" can be enforced. Starting without it is fine.
- What an agent does that's stuck: a setpoint it can't reach (the ticket is wrong, the change keeps failing).
  It says so as an event, and waits; a rule can tell someone.
- How the runner's own lifecycle state machine (this repo's events) and the ticket's fit together: likely the
  agent's events say which ticket, and its end follows from the ticket being done.

## First steps

Colin, 2027-01-01: "lets just do the cleanup for right now".

1. The rules actor, with one rule, cleanup: when a ticket goes to done, the agent it was given to is stopped, and its
   workspace cleaned. It reads the tickets ntwk. It needs nothing of a change, so PRs aren't linked to agents for now, and
   the git ntwk isn't needed. *Built: [controller/](../controller/controller.pact), `ntwk-agents controller start`.*

2. Handoff: a ticket's plan gets a `plan-reviewer`, and an approved one a `builder`, on the plan's repos. Once for each
   plan, and only after an agent that the same key started. Reviews that say `changes` or `ask` are left to a person. The coordinator did
   this by hand before. *Built: the same actor, with `--handoffs on`.*

Later, and not scoped yet: the coordinator and agents waiting on the git ntwk
([git-ntwk](https://github.com/colinrozzi/git-ntwk), the changes ntwk of this design) instead of polling GitHub, and a rule
that starts a review agent when a change opens.
