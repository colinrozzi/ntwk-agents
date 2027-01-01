# Agents in podman containers

How agents run in containers, and why so. Ticket
t-95dba1936e92. It was written as a design, with a prototype, for a second runtime beside tmux on the host; since 2027-01-01 it's the
default. [podman/](../podman) and the runner are now that, but for what [As built](#as-built) says. How to use it: the [README](../README.md#containers).

**Why:** on 2026-12-26 twelve agents' Rust builds ran the box out of memory, and the kernel killed
every agent and keeper. An agent's runaway should fail inside that agent, as an actor's does in Theater.

**Decided by Colin (2026-12-26):** each agent has memory, CPU and pids limits; agents share
`~/.claude`; the whole internet for now; the runner owns a container's whole life; tmux stays the
default until this is proven. (Containers are the default since 2027-01-01, ticket t-cba1b0ad1f74.)

## As built

An agent is in one unless its start (`--host`) or its kind says it isn't; `in container`, in the event that starts it or the one with
what its kind says, has that on record. The runner makes the container
itself (`runner/src/container.rs`), with what `~/.config/ntwk-agents/runner.toml` says; its tmux pane runs Claude Code in it with
`podman exec`; and the runner removes it after. Until 2027-01-01 a program in between, ntwk-agents-podman, did that (ticket
t-cba1b0ad1f74). Three things aren't the runner's, but are done in the container, by `podman/room.rs`, which is in the image:

- **What's secret.** Theater keeps all that the runner reads, and all that a program it runs is given and says, in the runner's
  chain. So the GitHub token is mounted, as `/run/ntwk-agents/token`, and put in the agent's environment there; and the
  agent's own `~/.claude.json` is made from yours in a container that's for that alone (`runner/src/home.sh`).
- **Waiting for memory**, which its pane shows.
- **Saying what the agent is doing.** The hooks write a file, which the agent could make a pipe, a link or gigabytes of. The runner
  asks for it with a `podman exec`, which takes about a tenth of a second and may take three: at most four
  containers each tick, in turn. So with more agents, news of each comes a tick or two (of two seconds) later. It sets the
  answer on the agent's tmux session, with whether the agent has begun and how it ended, so a runner started again finds all that there.

One container is made in each tick, as that takes a second or two and a tick has thirty (so does fetching a PR, which counts as one). The image is given to podman
each time (`podman load`, a tenth of a second, and nothing when it has it), so one that was removed comes back.

Where this differs from the design below:

| the design | as built |
|---|---|
| the runner has `podman` and `cat` in its grant | `podman` and `systemctl`, for the slice; and of your files what runner/manifest.toml names |
| after three crashes in ten minutes, `ended` | resumed by itself once; after that it's `crashed`, and waits for you to `resume` or `stop` it. Each is an event |
| a crash the runner recovers from publishes an activity | `crashed` and `resumed` are events, so it's on record |
| all of `~/.local/share/ntwk`, read-only | the peers folder, and only the keys `ntwk-me` and `ntwk-runner` |
| | a start may name folders to read (`--read`), read-only, on record in its start |
| | without a token file, no GitHub credentials. With one, the token is in the environment of the agent's command, and in that file, mounted read-only; not in `podman inspect`, nor in the runner's chain |
| ntwk's keys and peers | where they are by default: an actor can't read `$NTWK_KEYS` or `$NTWK_PEERS` |

Agents may also use swap, and wait for memory: [below](#when-memory-is-short).

Not built: a check that the disk isn't nearly full, and a limit on the shared cargo and nix caches in
`~/.cache/ntwk-agents` (sccache's has one: 20 GB). Nix's daemon still needs its own limit, in `/etc/nixos`.

Checked on this box, 2027-01-01, with the runner making them, on real podman 5.8.2 with Claude Code: start to `running` in 5 s, limits
as set, `gh` with the token, which wasn't in `podman inspect`; container killed, and resumed with its conversation; a runaway
ended as `out of memory`; the runner killed and started again; `stop` and `clean`, with read-only folders in its home. And
an agent that the runner before this one started, in a container of ntwk-agents-podman's: the new runner went on with it, heard what it said,
resumed it in a container of its own after a crash, and cleaned it.

Checked on this box, 2026-12-27, with Claude Code in a container, on a worktree of this repo: the limits (4 CPUs,
8 GB, 2048), the extra folder readable and not writable, no `~/.ssh` and no GitHub login, `auto` mode, `git ls-remote`,
`ntwk-tickets show`, `nix develop`. A memory runaway beside it was killed and it went on. Its container was killed twice:
it was resumed by itself, with its conversation, and then waited, and went on when asked. Claude Code killed after memory
had run out was reported as `out of memory`. A made-up token reached `gh` and git, and wasn't in `podman inspect`. After
`stop` and `clean` there was no container, folder, branch or worktree left.

## In short

```text
tmux session fixer-1a2b3c                         as now: attach, watch, type
  └── podman exec -it ntwk-fixer-1a2b3c claude …
        container: 8 GB, 4 CPUs, 2048 processes, read-only root
          ├── /nix/store, nix's daemon             the host's
          ├── the workspace, and its repos' .git   the host's, at the same paths
          ├── ~/.claude                            the host's, but for sessions/, daemon/, jobs/
          ├── ~/.claude.json, ~, /tmp              its own: one folder on the host
          ├── ~/.cargo, sccache, nix's cache       shared by all agents
          └── 127.0.0.1:7801, :7802                the host's; no other port of the host's loopback
        all agents' containers in one systemd slice, with a limit of its own
```

- **A container holds nothing.** Its root is read-only. All an agent writes is in its workspace, its own
  folder, or a shared cache, so a container can be removed at any time, and disk use is in places the
  runner knows.
- **Paths are the same inside and out**, so worktrees, Claude Code's transcripts and memories (which are
  filed by path), and nix's gc roots mean the same in both. An agent can move between the runtimes.
- **This contains accidents, not an attacker.** An agent can still write things the host later runs:
  `~/.claude/settings.json` has hooks, a repo's `.git/config` can name commands, and nix's daemon
  builds what it's asked to.

## What the prototype showed

This was `spike/podman`, in this repo's history (#7).

On this box (24 CPUs, 31 GB, no swap; busy with other agents' builds), 2026-12-26. A Claude Code agent, started
with a prompt in a tmux session, in a container with 6 GB and 4 CPUs, on a worktree of this repo:

| | |
|---|---|
| started | logged in, folder trusted, in `auto` mode, with nobody attached |
| `./build.sh`, caches empty | 9 min 16 s |
| the same from another worktree, in another container, caches warm | 4 min 29 s; 90% of sccache's lookups hit (83% of Rust's). The box was less busy by then, so not all of that is the cache |
| `cargo test --release`: activity, agents, commands, restarts | 23 passed, 2 ignored (those start Claude Code). With real tmux, inside the container |
| the same in debug | `commands` had 2 of its 9 failing when the crash test below cut it short. Each passes alone in the container. They wait a fixed time, and debug builds are slow on 4 shared CPUs |
| memory | reached the 6 GB, all but about 1 GB of it file cache when looked at. The kernel took cache back, and killed nothing |
| GitHub | `git ls-remote origin` works, and with a `git@github.com:` address too. Pushing wasn't tried (see [below](#pushing-to-github)) |
| tickets | `ntwk-tickets show`, and `comment --as runner`: it wrote a comment on this ticket |
| other ports of the host's loopback | refused |
| a runaway (`tail /dev/zero`) beside the agent | killed at 6 GB. The agent, and the box, went on |
| 400 processes with a limit of 200 | `fork` failed at 200 |
| two containers under their own limits, over their slice's | the kernel killed one process in one of them |
| `podman kill`, then resume | every process gone, the pane `exited 137`; a new container in 0.5 s, and `claude --resume` still knew a word from its first prompt |
| `clean` | the container and the agent's folder gone. The container's own layer had 17 KB in it |

The prototype's containers, image and caches have been removed.

## The image

`podman/image.nix`, from the nixpkgs this repo's flake pins. It has links into `/nix/store` and no
store paths, and the container mounts the host's store read-only and its daemon's socket. So:

- the image is 207 KB, and a new one takes seconds;
- toolchains come from each repo's flake, as now: `nix develop` works, and what one agent fetches,
  every agent and the host have;
- basic tools (git, gh, tmux, jq, ripgrep, nix, sccache, ...) are the image's.

**Claude Code is the host's**, where runner.toml says. Everything that writes
`~/.claude` is then one version. `ntwk-tickets` and `ntwk-agents` are the host's too.

The runner loads the image when podman hasn't got it, and removes the ones before it once no
container uses them. The image's paths need a gc root while it's in use, as the image itself only has links.

This needs Linux with nix's daemon. On a Mac, podman runs in a VM with its own store: that runner stays
on tmux for now.

## Limits, and what happens at them

| limit | proposed | at the limit |
|---|---|---|
| memory | 8 GB, and 2 GB of swap | the kernel kills the biggest process in the container, so usually a compiler or linker. The build fails with `signal: 9`, and Claude Code sees that and goes on |
| CPU | 4 | it's slowed. cargo and `nproc` see 4 rather than 24, so builds start 4 jobs without being told |
| processes | 2048 | `fork` fails |
| all agents together | 18 GB, and 8 GB of swap | the kernel kills the biggest process among all agents |
| disk | none | see below |

The last memory limit is the one that saves the box: twelve agents at 8 GB each are 96 GB. It's on a systemd
slice that every container is in (`--cgroup-parent`). Within it agents can still cost each other a
build, when many are at work: so they [wait](#when-memory-is-short) before that.

A session costs more than Claude Code: the rust-analyzer plugin is on, and one of those had 1.8 GB when the kernel
killed it that night.

If Claude Code itself is what's killed, that's a crash: see [resume](#resume-after-a-crash). podman's
`OOMKilled` stays false when it isn't the container's first process that dies, so the runner should read
`oom_kill` in the container's `memory.events`, and say in `/ls` that something ran out of memory.

### When memory is short

Ticket t-445e6ff75cf5. The limits keep the box up, but at 18 GB the kernel killed whichever agent's process was
biggest, and a waiting agent couldn't give up any of its memory, as agents had no swap. Two things changed:

- **Swap.** What an agent that waits holds can go to swap, which with zram is the same memory, compressed. It's
  bounded for each, so a runaway can't take it all, and for all.
- **Waiting for room** (`podman/room.rs`). Room is what agents can still use before the kernel has to kill one's
  process: what's left of their limit, or of the machine's memory if that's less. A step of a build (a compiler with its linker, or a test) begins once there's room for it, whichever
  container it's in. A step takes seconds to use what it will, so for its first eight it counts as an eighth of what an
  agent may have (1 GB), or half for a test (4 GB); after that, as what it uses. A new agent waits for a quarter (2 GB),
  and half the free swap counts as room for it, as it mostly waits. For steps swap doesn't count: it's the slack for one that uses
  more than was thought.

It hooks in where cargo lets it: `RUSTC_WRAPPER` (it then runs sccache) and the target's `runner`, both in the
container's environment. A `runner` for the host's target in a repo's own `.cargo/config.toml` gives way to that. Other heavy
things (a `make`, a program an agent runs itself) don't wait, and have only the limits. The steps running now are locked files in
`~/.cache/ntwk-agents/steps`, and a lock goes with its process. A step never waits when no other runs, nor more than two
minutes, so nothing can hold up a build for good. A new agent waits as long as it takes.

Measured with `podman/memory-test.nix` (a VM with real podman, everything a sixth of the box; ten agents, all
building at once, 170 steps):

| | steps that failed | processes killed | waiting agents killed | time |
|---|---|---|---|---|
| before | 90 | 100 | all 10 | 47 s, with half the work lost |
| swap only | 27 | 37 | all 10 | 79 s |
| swap, and waiting | 0 | 0 | 0 | 133 s |
| the same, the runner making the containers (2027-01-01) | 0 | 0 | 0 | 137 s |

**nix's daemon is outside all this.** A `nix build` in a container runs in `nix-daemon.service`, which on
this box has no memory limit, 24 jobs at once, every core for each, and has peaked at 15.4 GB. Containers
alone wouldn't have stopped that. It needs its own limit in `/etc/nixos`:

```nix
nix.settings = { max-jobs = 4; cores = 4; };
systemd.services.nix-daemon.serviceConfig = { MemoryMax = "8G"; MemorySwapMax = 0; };
```

**Keeper** should be the last to go. It has an OOM score of 200 now, so it's killed before most things.
It can't go below 100, its parent's, without root, so that's also for `/etc/nixos`.

**Disk** has no limit: podman's needs XFS, and this is ext4. A container's own layer stays empty (17 KB in
the prototype), so what grows is the workspace and the agent's folder. The runner can measure both, say so
in `/ls`, and refuse to start an agent when the disk is nearly full.

## ~/.claude

Claude Code replaces `~/.claude.json` by writing a new file and renaming it over the old one. If only
that file is mounted, the rename can't work, and a container keeps the old file once the host has replaced it.
It's also one file that every session rewrites whole, which is how trust entries were lost. So it's the one thing
that isn't shared:

| what | how | why |
|---|---|---|
| `~/.claude/`: `projects/` (transcripts, memories), `settings.json`, `skills/`, `plugins/`, `history.jsonl`, ... | the host's folder, mounted | what Colin wants shared |
| `~/.claude/.credentials.json` | with the folder, never copied | refreshing it may retire the old refresh token, so a copy could log everyone else out. Its refresh lock appears to be beside it, so shared too |
| `~/.claude/sessions/`, `daemon/`, `jobs/` | the agent's own, mounted over the shared ones | kept by process id. In containers those are all small: the prototype's was `3.json`, so agents would overwrite each other's |
| `~/.claude.json` | a copy, made at the start | see above |

The copy is yours without other projects' entries. The folder the agent works in is trusted in it, whether or not you've
opened it before: Claude Code would ask that before anything else, and nobody is there. It's
[the documented way](https://code.claude.com/docs/en/permissions#project-allow-rules-and-workspace-trust),
`hasTrustDialogAccepted` for the repository's root, which for a worktree is the main checkout's. A folder above a
repository doesn't count for it, so trusting `~/src` on the host isn't enough. What an agent changes there (an MCP server)
stays with it. No container ever writes the host's file.

One thing is lost: with `sessions/` apart, Claude Code sessions in different containers don't find each other to send messages.

## Pushing to GitHub

Agents now push with your `gh` login. Its token has `repo`, `workflow` and `admin:public_key`: every
repository of yours, and your SSH keys. Your `~/.ssh` also opens your servers. Neither should be in a container.

**Proposed:** one fine-grained token for agents, for the wisp stack's repositories only, with read and write on
*contents* and *pull requests* (and *workflows*, if agents may change CI), and an expiry. The
runner gives it to `gh` and git in the container, which uses HTTPS whatever a remote says. `~/.ssh` is never mounted.

A token that can push a branch can push `main`, so what protects `main` is a ruleset. wisp, theater and
pack have one. **ntwk, ntwk-agents, ntwk-tickets and keeper have none**, so any agent can push to their `main` today.

A GitHub App, with a token for each agent that lasts an hour, would be better still, and can replace this later.

## Reaching the runner's apps

`--network pasta:-T,7801,-T,7802` makes those two ports of the container's `127.0.0.1` the host's. Nothing
else on the host's loopback can be reached, and the addresses in `$NTWK_PEERS` are right as they are. Chat's port is
one more `-T`. Better, the runner reads the ports from `$NTWK_PEERS`, so a new app needs no change here.

Each container has its own `127.0.0.1`, so agents' tests can't collide on ports any more.

`ntwk-tickets` in a container needs `ntwk-runner.key`, which signs what an agent says, and also `ntwk-me.key`:
**your key**, since its node syncs as you. The prototype mounts both read-only, which is no worse than
now. A runner's node syncing with its own key would fix it, in ntwk-tickets.

## Shared caches

| | where | how it's shared |
|---|---|---|
| cargo's downloads | a `CARGO_HOME` for agents, without your `credentials.toml` | cargo's own lock. That's at the top of `CARGO_HOME`, so all of it is shared, not only `registry/` |
| compiled crates | sccache, 20 GB | each container has a server of its own on one folder |
| nix's downloads | `~/.cache/nix` | 800 MB for each agent otherwise |
| `target/` | not shared | cargo would make agents wait for each other |

sccache keeps compiled dependencies, but not binaries, proc macros, or crates that are built differently in each
worktree. It needs `CARGO_INCREMENTAL=0`, so an agent's own rebuilds of the repo's crates are slower.
Each server prunes the folder by its own count, so 20 GB is approximate.

For t-3d83b6: when an agent ends, the runner removes `target/` from its worktrees. sccache makes the next build
quicker, and a stopped agent then costs megabytes, not 3 to 19 GB.

## tmux stays the interface

The session, its name and `tmux attach` are as now. The pane runs `podman exec -it`, so its exit status is
Claude Code's. The container's own first process only sleeps, so `podman exec` can also open a shell beside the agent.

- **Stopping has to stop the container.** Killing the pane, or `podman exec`, leaves the agent running
  inside, with nothing attached.
- **What an agent is doing** can't be said through tmux any more: that takes the host's socket, and an agent
  with it could end every session with one `tmux kill-server`. The hooks write a file in the agent's
  folder instead, which the runner reads.

## A container's life

The runner reconciles containers as it does sessions, each tick. They're labelled with their agent's id.

| when | the runner |
|---|---|
| start | makes the workspace, the agent's folder, the container, then the session |
| `stop`, or it exits | removes the container and `target/`. The workspace, the agent's folder and the transcript stay |
| `clean` | removes the workspace and the agent's folder, on the same terms as now |
| each tick | removes any container with its label that no running agent has |

Containers go when an agent ends, sooner than Colin's "removed on clean", as there's nothing in one to
keep. The last row is what the old tool lacked: a container that a crash left behind goes too.

## Resume after a crash

The transcript is in `~/.claude`, so a crashed agent gets a **new container and `claude --resume`**. The old container
isn't started again: as in Theater, what died isn't trusted, and what matters was kept outside it.

- Claude Code exited by itself: the agent `ended`, as now.
- Its container is gone, or it was killed (status 137), and nobody asked it to stop: the runner resumes it. After three
  times in ten minutes, it `ended`, with why.
- The box restarted, or tmux died: the same.

A resumed agent waits for you. It doesn't go on by itself, so it should be told what happened, with a prompt after
`--resume`. Today's `ended` is final, so a crash the runner recovers from publishes nothing but an activity.

## From the old agents tool

agentry (`~/work/actors/agentry`; images and recipes in `~/.config/agentry`; an earlier try in
`~/work/agent-image-poc`) also ran Claude Code in podman containers.

| it | here |
|---|---|
| mounted the host's `/nix`, in its later recipes | kept, but read-only |
| mounted `~/.claude`, and copied `~/.claude.json` at the start with trust added | kept, but for what's by process id |
| ran as you (`--userns keep-id`), in the first try | kept |
| had images of 3.7 GB, and Debian ones beside them | one, of links |
| ran as root in the container, in most recipes | not kept |
| let agents write to the container: one had 197 GB in `/tmp` | read-only root |
| removed a container only on `stop`: 47 were left, with 245 GB | the runner removes any it doesn't know |
| had no limits | the point of this |
| mounted `~/.ssh` and `gh`'s login, in some | not kept |
| had a `launch.sh` for each agent, daemon, workspaces over sshfs | not kept: one way, in the runner |
| attached with `podman attach` | tmux, as now |

## Building it

1. The image as a package of this flake, and `podman` and `cat` in the runner's grant. (`podman` lets the runner do anything
   you can, but so does the `tmux` it has.)
2. A driver in the runner: today's `start`, `pane` and stop, for tmux on the host and for podman. A runner's setup says
   which it uses, and an agent's start may ask for one. The events don't change.
3. The limits: the slice, and nix's daemon. The daemon's is worth doing now, whatever happens to the rest.
4. Resume, then removing `target/`, which help the tmux runtime too.
5. Run some real tickets in it, then make it the default.

## Not proven

- Pushing, and `gh` in a container: there's no token to give it yet.
- Two sessions refreshing the login at the same moment. The lock's place is a guess from its name.
- Many agents at once on the box itself: in a VM they no longer lose builds to each other
  ([above](#when-memory-is-short)).
- An agent whose work needs podman itself, or files outside its workspace (this ticket needed both).

## Questions for Colin

Answered on the ticket, 2026-12-27: (1) a fine-grained token, for wisp, pack, theater, ntwk, ntwk-agents, ntwk-tickets,
ntwk-chat and keeper, and rulesets on `main` in the four without; (2) these limits, with 8 GB for nix's daemon; (3) yes, until each
node has a key of its own; (4) yes, read-only, in its genesis; (5) by itself once, as an event, and a second crash waits;
(6) `auto` mode stays. They were:

1. **GitHub:** will you make the fine-grained token, and which repositories should it have? And should ntwk, ntwk-agents,
   ntwk-tickets and keeper get rulesets on `main` first? I'd do both before switching.
2. **Limits:** 8 GB and 4 CPUs each, 18 GB for all, 8 GB for nix's daemon? That leaves about 5 GB of 31 for
   everything else. You'd have to change `/etc/nixos` for the daemon.
3. **Your key:** is it all right that `ntwk-me.key` is in every container until ntwk-tickets doesn't need it?
4. **Files outside the workspace:** agents can read your other checkouts now, and in a container they can't. Should a start be able to
   ask for more folders, read-only? I'd say yes, named in its genesis so it's on record.
5. **Resuming:** should the runner resume a crashed agent by itself, as proposed, or only when you ask?
6. **Permissions:** agents keep your `auto` mode. Inside a container, should they skip permission prompts? I'd leave it, as this
   isn't a sandbox against an agent that means harm.
