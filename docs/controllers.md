# Agents drive state machines to a state

A design, not built yet. Colin, 2026-12-31: "our agents should be responsible for driving a state machine
to a specific state. By moving everything into state machines that we track through the system and through
ntwks, we can build an inspectable, event based system ... The inspiration here are the classic cybernetic
systems."

## The idea

An agent is a controller. It's given a state machine and the state to bring it to, and it works until it
gets there.

- **Setpoint:** the state it's for. For a ticket: a change that does the ticket, merged, and the ticket done.
- **Sensor:** the ntwks it reads. Where the ticket is, and where its change is: open, checks running or failed,
  reviewed, merged (the changes ntwk, a project of its own).
- **Actuator:** what it does about the difference: write code, push, answer a review, fix a failed check.

Colin: "in the ideal world, an agent is spawned with a single ticket, and is responsible for applying that ticket
into a pr, and seeing that pr through to completion".

## What follows from it

**Done is seen, not said.** Today an agent says it's done, and someone checks. Here an agent is over when its
state machine is at its setpoint, as the ntwks show: the change merged, the ticket done. Anyone can see that,
and nobody has to believe it.

**Nobody polls.** What happens to a change comes as events. An agent waiting on its checks is woken by their
result; it doesn't ask GitHub every few seconds.

**Other things happen on events, by rules.** A rule is: when this event, do that. For example:

- a change is open for review: start a review agent, with the change and the ticket, not its author's reasoning
- a check failed: wake the change's agent, with what failed
- a change merged: the ticket is done; the agent's container and its resources go, which makes room for the next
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
  agent's events say which ticket, and its end is the ticket's setpoint seen.

## First steps

1. The changes ntwk, read-only, with GitHub as its first source (its own project).
2. The coordinator and agents wait on it instead of polling GitHub.
3. The rules actor, with two rules: a review agent when a change opens, cleanup when it merges.
