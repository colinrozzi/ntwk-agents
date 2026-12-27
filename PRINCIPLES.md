# Principles

The decisions that shape ntwk-agents, with the reason for each, so they don't have to be found again.
Judge a change by these. When a change makes a new decision of this kind, add it here in the same PR.

Each one says what was decided, why, what it means in practice, and where it was decided.

## An agent can't take the system down

Agents are designed so that one can't kill the machine, or each other, like Theater's actors. Each has memory,
CPU and process limits, and a runaway fails inside its own.

**Why:** on 2026-12-26 twelve agents' Rust builds ran a box out of memory, and the kernel killed every agent and
keeper.

**So:** agents can run in podman containers with limits, and all of them together have one
([docs/podman.md](docs/podman.md)). It's a second runtime beside tmux until it's proven, and then the default. Work an agent causes elsewhere, such as in nix's daemon, needs a limit too.

*Decided 2026-12-26 (ticket t-95dba1936e92).*

## The runner owns a container's whole life

It makes an agent's container, and it removes it.

**Why:** the old agents tool's 47 containers held 245 GB, because nothing removed them.

**So:** nothing an agent makes is without someone to remove it: the runner knows where each agent's files are.

*Decided 2026-12-26 (ticket t-95dba1936e92).*

## A crashed agent is resumed once, and then it waits

The runner resumes a crashed agent by itself the first time. If it crashes again, it waits for a person.

**So:** a crash, being asked to go on, and going on are each events, so what happened is on record. What crashed isn't
used again: the agent goes on in a new container, with the conversation and files that were kept outside the old one. This
is for agents in containers.

*Decided 2026-12-27 (ticket t-95dba1936e92, Colin's answer 5).*

## What an agent in a container can reach is given to it, by name

It gets its own work and what every agent needs. Anything more is named: extra folders in its genesis, read-only,
and GitHub through a token made for agents, never a person's own login.

**So:** there's nothing to give by accident. A new thing for agents to reach is a line in podman/ntwk-agents-podman or in a
start. The internet is open for now, to be tightened later; `ntwk-me.key` is in containers only until each node has a key
of its own.

*Decided 2026-12-26 and 2026-12-27 (ticket t-95dba1936e92, Colin's answers 1, 3 and 4).*
