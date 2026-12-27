# Principles

The decisions that shape ntwk-agents, with the reason for each, so they don't have to be found again.
Judge a change by these. When a change makes a new decision of this kind, add it here in the same PR.

Each one says what was decided, why, what it means in practice, and where it was decided.

## An agent can't take the system down

Agents are designed so that one can't kill the machine, or each other, like Theater's actors. Each has memory,
CPU and process limits, and a runaway fails inside its own.

**Why:** on 2026-12-26 twelve agents' Rust builds ran a box out of memory, and the kernel killed every agent and
keeper.

**So:** agents move to podman containers, as a second runtime beside tmux until it's proven
([docs/podman.md](docs/podman.md)). Work an agent causes elsewhere, such as in nix's daemon, needs a limit too.

*Decided 2026-12-26 (ticket t-95dba1936e92).*

## The runner owns a container's whole life

It makes an agent's container, and it removes it.

**Why:** the old agents tool's 47 containers held 245 GB, because nothing removed them.

**So:** nothing an agent makes is without someone to remove it: the runner knows where each agent's files are.

*Decided 2026-12-26 (ticket t-95dba1936e92).*
