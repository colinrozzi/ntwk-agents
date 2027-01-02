# ntwk-agents

Start and manage coding agents over ntwk. Your runners and agents are
one ntwk, your **fleet**: starting an agent is an event in it, and so is all that becomes of it. A **runner** (a
Theater app on a machine you trust) runs the agents that name it.

Status: a first version. Agents run in tmux, on runners of yours: as local processes, or each in a
[container](#containers) with limits.

## Using it

```sh
git clone https://github.com/colinrozzi/ntwk-agents && cd ntwk-agents
./build.sh                          # needs nix, nothing else (see Building)
target/release/ntwk-agents runner start   # on a machine to run agents: leave it running
                                    #   (--workspaces <dir>: where agents' workspaces go;
                                    #   --socket <path>: tmux's, see Attaching)
```

And then anywhere of yours, for you, scripts and other agents:

```sh
ntwk-agents work theater@main "fix the flake"                   # Claude Code, in a workspace and a container of its own
ntwk-agents work ntwk-chat ntwk@main "..."                      # ... of several repos, side by side
ntwk-agents work --kind reviewer theater#12 "review it"         # ... at a PR's head; see Kinds
ntwk-agents work --kind builder --ticket t-3f9a2c ntwk          # see From a ticket
ntwk-agents ls [--json]                                         # your agents, and how to attach to each; every field
ntwk-agents stop theater                                        # stop it, and remove its workspace, unless that loses work
ntwk-agents resume theater                                      # go on with one that crashed
ntwk-agents runners [--json]
ntwk-agents runner status [--json]                              # how this machine's runner stands; see below
```

- Each is a process that exits once a runner has acted on it. `work` waits until the agent is running, and prints its
  `tmux attach` line; or until it has ended, and says why. `stop` waits until it has ended and its workspace is removed, or kept.
- `--timeout <seconds>` (60) bounds the whole command. Exit status: 0 done; 1 it failed (the agent
  ended with anything but `exited 0`, no such agent); 2 wrong arguments; 124
  timed out. The answer is on stdout, everything else on stderr.
- Options go anywhere before a `--`.
- `--as coordinator`, on any of them, has the agent that coordinates the others for you sign, not you:
  see Who signs.
- An agent goes by its name, its session (`fixer-1a2b3c`), or the start of its id. If more than one
  that could be stopped has the name, nothing is done.
- With no runner up on this machine, nothing is asked for, so nothing is left to happen
  later. If one is up but the runner doesn't act in time, a start still stands: the message says how
  to call it off.

A node store is one process's at a time, so each home is locked while it's in use (a second runner
on one is refused). Each command takes the first free home in
`~/.local/share/ntwk-agents/spare/`, and leaves it for the next, which then only has to catch up.
Commands aren't listed in `$NTWK_PEERS/agents`: they connect to the others.

### work

```
ntwk-agents work [--kind <kind>] [--ticket <ticket>] [--name <name>] [--runner <runner>] [--read <dir>]... [--host]
                 [--model <model>] <target>... ["<prompt>"]
```

**A target** is a repo to work on, and there may be several. Each gets a worktree in the agent's [workspace](#workspaces):

- `theater`: a repo of the runner's, by its name. The runner looks for it in the folders that its
  [runner.toml](#containers) names, `repos = ["~/work"]`. None, or more than one, is an error.
- `~/work/theater`: its path there. The runner's machine may not be the one you're on, so it's a
  full path, or one from the runner's home, `~/`; a relative one is refused, as it would be from a folder
  here. A shell puts your own home in place of a `~/` that starts a word, so for a runner on another
  machine, quote it: `'~/work/theater'`.
- `theater@main`: from a branch, a tag or a commit. Else from where that repo's checkout is.
- `theater#12`: PR 12's head, as origin has it now. The agent's branch is its own (`agent/<session>`), and a plain `git push`
  goes to the PR's. Origin only says which commit each branch is at, so the one at the PR's is taken for its own, and the command and
  the agent's first message name it. If there's none (it's a fork's, or its branch is gone), or several, no push goes anywhere by
  itself, and they say that. For this the runner turns on git's
  `extensions.worktreeConfig` in the repo, as that push is set for the one worktree.

Which repo and which commit that is, the runner settles once, as it starts the agent.

**The prompt** is the last argument, if it has a space in it, or else all that's after a `--`: `work theater -- test`. Every other word is a
target, so a prompt that isn't quoted fails: `no repo fix on nixos`.

**In a [container](#containers)**, unless `--host`, or its kind says `container = false`. `--read <dir>` lets it read a folder more there.

**Its name** is its kind and its ticket (`builder-3f9a2c`), or the one it has of those (`builder`, `t-3f9a2c`), or the first
repo's, unless `--name` gives one.

### stop

Stops an agent, and has its runner remove its workspace and its container's folder. **Work isn't lost:** with changes that aren't
committed, or commits that no other branch and no remote has, they're kept, and it says why and where. That's no failure (it exits 0). Ask
again once it's pushed, as `stop` cleans an agent that has ended too. `stop --force` removes them anyway. It wants
the one agent that ever had the name; else name it by its session or id.

### runner status

```console
$ ntwk-agents runner status
nixos: up since 09:12
  last error, over 11:40: 8b307a55 running: ...
  2 agents:
  1a2b3c4d5e6f  builder-3f9a2c   claude-code ntwk in a container as builder ...  working; tmux attach -t builder-3f9a2c-1a2b3c
$ ntwk-agents controller status
controller: up since 2027-01-01 09:12
  last did, 11:02: cleanup: cleaning fixer-1a2b3c's workspace, unless that loses work: 8b307a55 made its ticket t-3f9a2c3f9a2c done
```

say whether this machine's runner or [controller](#the-controller) is up, since when, and the last thing that went wrong: `failing since`
while it's so, and `last error, over` after. A runner's has its agents that haven't ended, and a controller's what it did last.
`--as coordinator` asks for that one's controller, and `--json` gives each field.

- It exits 0 if it's up and nothing is wrong, and 1 if not, so a script or a monitor can ask. A runner is asked for its agents, so one
  that hangs is found out: `it doesn't answer`, and `"answers": false`. A controller can't be asked, and one that hangs looks up.
- **Up** is that its home (`~/.local/share/ntwk-agents/runner`, or `controller`, or `$NTWK_AGENTS_HOME`) is locked, which a
  [keeper](https://github.com/colinrozzi/keeper) that runs it does too. So it makes no difference who keeps it up. The rest is in files there, in `status/`, and only about this machine.
- An agent that couldn't start isn't an error of its runner's: `ls` has why it ended.
- **There's no `stop`:** what keeps it up stops it (`systemctl --user stop`, a keeper), or ctrl-c. Its agents go on without it.

### From a ticket

```sh
ntwk-agents work --ticket t-3f9a2c ntwk@main "mind the tests"
```

hands a ticket of ntwk-tickets (tickets on ntwk, not public yet) to an agent. The apps don't talk to
each other: this runs the `ntwk-tickets` on your PATH (or `$NTWK_TICKETS`), as you.

1. It reads the ticket (`show --json`). The agent's first message is its title, how its plan stands if it
   has one (its id, the repos it's for, and `approve`, `changes`, `ask` or not reviewed yet), the last plan's reviews,
   its body, that plan, and the comments; then the prompt, then how to report back. tmux takes 16K of command, so a longer
   ticket is cut to fit, and the message says how to read the rest. The reviews are before the body and the plan so that
   what's cut isn't what to change in the plan. An ntwk-tickets from before plans shows none, and all else is the same.
2. It adds the runner's key to the ticket's project, if it isn't a member, and says so. A runner has
   to be one to write there. This does it, rather than ask you to, as you're the one who may, and
   giving that runner the ticket is what you've just asked for; your runners' machines sync your
   projects already, so it shows them nothing new.
3. It starts the agent, whose start says `for <ticket id>`. That's part of its start, so it can't
   change; `ls` shows it, and in `ls --json` it's `for`.
4. Once it's running, it links `agent:<id>` on the ticket, makes it `in-progress` and assigns the
   runner's key. An agent that didn't start leaves the ticket as it was. If the ticket can't be
   written, the agent stays, and stderr has the commands still to run.

**Who signs.** Those three are the handing over, which you do, so they're signed by you: a ticket
takes a status or an assignee only from its reporter, its owner (whose runner opened it) or its assignee
(if you're none of them, no agent is started), and a runner's key is only on its own machine, which may not be this one. What the agent
says is signed by its runner: `ntwk-tickets comment --as runner`, `link --as runner`, and `new --as
runner` for a ticket of something else it found.

**`--as coordinator`** is for the agent that runs the others for you, so what it does isn't taken for yours.
It signs with a key of its own, `$NTWK_KEYS/ntwk-coordinator.key`, made on first use, and the same one
ntwk-tickets has. `work --as coordinator --ticket` signs the handing over with it too, so it has to be a
member of the ticket's project (`ntwk-tickets project add`), and the ticket's reporter or assignee (a
ticket a runner opened has you as its owner, not the coordinator).
The node is still yours, and syncs as you. Only whoever started an agent may stop it, so one the
coordinator started takes `--as coordinator`, and one you started can't be stopped with it.

**Reporting back** is the agent's to do, with those commands, which its first message gives it.
It knows when it's done, what came of it and where its PR is. The runner knows only that it's idle, which
it may be for days without ending, and would have to write to another app. So an agent that dies
says nothing on the ticket, but its own record says how it ended. It needs `ntwk-tickets` on its
runner's PATH, or `$NTWK_TICKETS`.

**An agent ends by making its ticket done**, when it judges the work finished: `ntwk-tickets status --as runner <ticket>
done`, which its first message tells it. It may, as the ticket is assigned to its runner. That takes an ntwk-tickets with
[#13](https://github.com/colinrozzi/ntwk-tickets/pull/13); one from before refuses it. With [the controller](#the-controller)
up, the agent is then stopped and its workspace cleaned.

With `--kind`, that isn't in the message: **the kind's brief says what's the agent's to do and how it finishes**. A builder makes its
ticket done, once its PR is merged, say; a reviewer or a scoper doesn't, as the work isn't done when they are, so for now whoever
started them stops them.

### The controller

```sh
ntwk-agents controller start                     # leave it running: on any machine with your ntwk-tickets, and one is enough
ntwk-agents controller start --handoffs on       # the same, and it starts a ticket's plan-reviewer, and its builder
ntwk-agents controller start --cleanup off       # with the rule that's on otherwise off
ntwk-agents controller start --as coordinator    # for the agents the coordinator started
```

does what follows from an event, by rules ([docs/controllers.md](docs/controllers.md)). There are two. `cleanup`: **when a
ticket goes to done, the agent it was given to (`work --ticket`) is stopped, and its workspace cleaned.**

- **Never before the ticket is done.** One that was done already when the agent was given it doesn't count, until it's made
  done again.
- **It lets an agent finish its turn**: one that's `working` is stopped once it isn't.
- **Work isn't lost.** It never forces. A workspace with changes that aren't committed, or commits that aren't pushed, is
  kept, and a comment on the ticket says so: why, where it is, and how to remove it.
- **It logs all it does**, and why, on stdout: `cleanup: stopping fixer-1a2b3c: 8b307a55 made its ticket t-3f9a2c3f9a2c done`.
  And, once for each, which agents it leaves alone though their ticket seems done.
- **Only agents started by whoever it signs as**: you, or with `--as coordinator` the coordinator, as nobody else may stop
  them. If you have both kinds, run both; each has a home of its own.
- **It's told of each change to a ticket**, and acts within seconds, whoever made it. It keeps `ntwk-tickets show --follow --json` up: the
  `ntwk-tickets` on its PATH, or `$NTWK_TICKETS`, which has to be one with
  [#17](https://github.com/colinrozzi/ntwk-tickets/pull/17). That needs a node that stays up with your tickets (`ntwk-tickets keep`, or a
  keeper's), and the controller does nothing while it hasn't caught up with one. If it ends, isn't in step with another node for a
  minute, or says nothing for two, that's failing, and half a minute later another is started.
- **If it can't do its job, it says so.** From the first failure until it works again, `ntwk-agents ls` on its machine starts
  with a line such as `controller: failing since 00:04: ntwk-tickets show --follow: spawn ... failed: No such file or directory`
  (`controller-coordinator` for the coordinator's). `ls --json` has it as the last of its list, in an agent's
  fields: `name` is `controller`, `status` and `activity` are `failing`, `note` is the error, `since` is in Unix time, and the others,
  `id` too, are empty. After 10 failures in a row (`--give-up <failures>`) it exits 1: in about five minutes if each try fails at once,
  and in about a quarter of an hour if none gets in step. If its node doesn't start, or stops for good, it exits at once.
  Systemd records the unit as failed, and starts it again.
  The line stays meanwhile, and its time. It's `failing.json` in the controller's home: if you turn a failing one off for good, remove that.
- **The first time it's started**, agents whose tickets are done by then are cleaned up too.

`handoff`, which is off without `--handoffs on`: **a ticket's plan gets a `plan-reviewer`, and once a review approves it a `builder`.**

- **Which tickets:** open or in progress, with a plan, whose last agent was started by whoever it signs as. The next agent goes
  on that one's runner. After a review that says `changes` or `ask` nothing is started: that's a person's, or a newer plan's, to answer.
- **On what:** a reviewer has the repos of the agent before it, and the plan's (`--target`); a builder has the plan's. The runner
  finds those by name, so its [runner.toml](#containers) has to say where repos are, and it needs both [kinds](#kinds).
- **Once for each plan.** They're called `plan-reviewer-<ticket>-<plan>` and `builder-<ticket>-<plan>`, by the first 6 of the ids. One you
  started by hand for that plan counts too.
- **If one can't be started**, a comment on the ticket says why, and it isn't tried again for that plan: after 3 tries, or at once if the
  ticket isn't whoever it signs as's to hand over. That isn't the controller failing, and other tickets go on.
- **The first time it's turned on**, each unfinished ticket that has such a plan by then gets its agent, old ones too. So look for those first.

As a systemd user unit, `~/.config/systemd/user/ntwk-agents-controller.service`, turned on with `systemctl --user enable --now
ntwk-agents-controller`, and off with `disable --now`, or for cleanup alone with `--cleanup off`:

```ini
[Service]
ExecStart=%h/.local/bin/ntwk-agents controller start
# it has to find ntwk-tickets
Environment=NTWK_TICKETS=%h/.local/bin/ntwk-tickets
# it exits when it can't do its job
Restart=on-failure

[Install]
WantedBy=default.target
```

### Kinds

A kind of agent is a folder on the runner's machine, `~/.config/ntwk-agents/kinds/<name>/`:

```toml
# kind.toml: defaults, each of which may be left out (and so may the file)
container = true                # which it is without this; false: as with --host
model = "opus"                  # as `claude --model` takes it
reads = ["~/work/theater"]      # in a container: folders it may read
```

and `brief.md`, what every agent of that kind is told first. So an agent that wants its work reviewed asks for that:

```sh
ntwk-agents work --kind reviewer ntwk-chat#31 "review it"
```

- **Its first message** is the kind's brief, then its ticket (with `--ticket`), then the prompt. tmux takes 16K of
  command, so with a kind a ticket is cut to fit 6K, not 12K: that leaves 6K for the brief, and more if the
  rest is short. An agent whose message is too long ends, and says so.
- **The command's options go before the kind's defaults:** `--host`, `--model`, and `--read`, which replaces the kind's `reads`,
  all of them.
- **When it's finished** is the brief's to say: see [From a ticket](#from-a-ticket).
- **The runner reads the folder** when it starts the agent, so the kind is the one on its machine, wherever you ask. It
  says what the agent got before running it (`briefed`): the brief, its sha256, and what holds for it. A change to the
  folder is for agents started after it; one that goes on after a crash is as it was.
- `ls` shows `as builder (brief 1a2b3c4d5e6f)`, the start of that sha256 (`sha256sum brief.md`); in `--json`
  they're `kind` and `brief`, whole.
- A kind that isn't there, has no `brief.md`, or has something in its `kind.toml` that isn't one of these is an error:
  the agent ends, saying which, and the command exits 1.
- The runner may read that folder, and not write it. So a file there that's a link to
  somewhere outside it is refused.
- A runner from before kinds starts the agent without its kind. The command then says so, and exits 1.

### Attaching

An agent's session is on a tmux socket its runner names itself: `--socket <path>`, or
`$XDG_RUNTIME_DIR/tmux-<uid>/default` (in `/tmp` without an `XDG_RUNTIME_DIR`). It doesn't depend on the
`TMUX_TMPDIR` a runner happens to be started with, so one started again in another environment still has
its agents. The attach line has the path. Where your shell's own `TMUX_TMPDIR` is `$XDG_RUNTIME_DIR`, as
on NixOS, a plain `tmux ls` shows them too.

Agents that a runner from before this started on tmux's own socket are still found there, and stopped
there; new ones start on the named one.

### Containers

```sh
ntwk-agents work ntwk-chat@main "fix the menu"
ntwk-agents work --read ~/work/theater --read ~/notes ntwk-chat@main "..."
ntwk-agents work --host ntwk-chat@main "..."                                # not in one
```

An agent runs in a podman container of its own, unless it's started with `--host`, or its kind says `container = false`.
The start says so for good, with the folders it may read. You attach to it, and it says what it's doing, as any other.
[docs/podman.md](docs/podman.md) is the design; in short:

- **Limits:** 8 GB of memory, 4 CPUs and 2048 processes each, and 18 GB for all of them together; and of swap 2 GB each
  and 8 GB together, so what waits makes way for what works. A build that runs away is killed in its own container.
- **When memory is short, they wait**, rather than have the kernel kill something. A new agent starts once there's
  room for it: until then it's `starting`, and its session says why (`stop` calls it off). In agents' builds, cargo's compilers,
  linkers and tests wait for room too, across containers. There's no limit on how many agents or builds there are.
- **It has** its workspace, its repos' `.git`, `~/.claude` (so your settings, `auto` mode too, memories and
  login), nix, the internet, and this machine's ntwk apps, with `ntwk-tickets` and `ntwk-agents` if they're among
  the runner's `programs` (below): so it can ask for another agent, which is then started by you, as it has your key. **It hasn't** the rest of your home:
  `--read <dir>` gives it a folder more, read-only.
- **If it's killed** (or its container is, or the machine restarts) it's `crashed`, and the first time its runner
  resumes it by itself: a new container, the same conversation, and a message saying what happened. A second
  time it waits for you: `resume` or `stop` it. That's for Claude Code: a command that's killed has ended.
- **Restarting the runner**, or a keeper that runs it, leaves it running, as it does agents in tmux: the runner comes back to
  it. Under systemd that takes `KillMode=process` in the runner's unit, for tmux; podman's containers are in scopes of their own.
- **Its container** goes when it ends. Its own folder, `~/.local/share/ntwk-agents/containers/<session>` (its home
  and `/tmp`), goes with `stop`, on the same terms as its workspace.

A runner needs podman on its PATH (rootless, on Linux with cgroups v2 and nix's daemon), the agents' image, which is a
package here, and to be told what they're made with. Keep the link: it keeps what the image needs from nix's garbage collection.

```sh
nix build github:colinrozzi/ntwk-agents#image -o ~/.local/share/ntwk-agents/image
```

```toml
# ~/.config/ntwk-agents/runner.toml: full paths, or from ~/
# the folders your repos are in: `work theater` is ~/work/theater
repos = ["~/work"]
# what containers are made with
image = "~/.local/share/ntwk-agents/image/image.tar.gz"
# programs of this machine's that agents have too, by their names: Claude Code, and the apps to report with
programs = ["/run/current-system/sw/bin/claude", "~/.nix-profile/bin/ntwk-tickets", "~/.nix-profile/bin/ntwk-agents"]

# and these may be left out: they're as here
github-token = "~/.config/ntwk-agents/github-token"
[limits]
memory = "8g"           # each agent's
swap = "2g"
cpus = 4
pids = 2048
all-memory = "18g"      # all of them together
all-swap = "8g"
```

The runner reads it for each agent it starts in a container or on a repo by its name, so a change needs no restart. Without it, or with something wrong
in it, such an agent ends and says so; others go on. It can't be a link to somewhere else.

**GitHub:** agents in containers never get your own login. They get the token in
`~/.config/ntwk-agents/github-token` (or what runner.toml says), for `gh` and for git over HTTPS;
with no such file they can read what's public, and push nothing. Make a
[fine-grained token](https://github.com/settings/personal-access-tokens/new) for just the repositories agents
work on, with read and write on *Contents* and *Pull requests*, and save it with `umask 077`. Agents started
after that have it.

### What an agent is doing

`ls` says what a running agent is doing, if it says:

- `working`
- `idle`: it finished its turn, with the start of its last message, which doesn't say how it stands
- `waiting for you`: on a permission, a question, a plan to approve, or trusting its folder
- `done`, `blocked` or `waiting`, and by or on what: it finished its turn, and said so. Its last message
  began with `Done:`, `Blocked:` or `Waiting on` (in bold or not). An agent given a ticket is asked to do that
- `silent for 12m`: it said it was working, and has written nothing to its terminal for ten minutes. Its
  runner says that, with since when. One that said it's idle, done, blocked or waiting is never silent

Claude Code says so through hooks the runner starts it with (`--settings`, beside your own hooks).
Any program can too, by setting an option on its tmux session:

```sh
tmux set-option -t "$TMUX_PANE" @ntwk-activity "waiting may I deploy?"   # or working, idle, done, blocked
```

The runner looks each tick, so it can miss something shorter than that, and an agent started by a
runner from before this says nothing.

### Workspaces

`work` gives an agent a workspace of its own, so agents don't step on each other or on your
checkout. The runner makes it: a git worktree of each [target](#work), on a branch `agent/<session>`, side by side as the repos are, so a path from one to
another (`../ntwk`) still works. The agent starts in the first:

```text
~/work/.agents/flake-521469/      beside the first repo, in .agents (or the runner's --workspaces)
  ├── theater/                    worktree of ~/work/theater, on agent/flake-521469
  └── ntwk/                       ...
```

Its `running` event says where, so `ls` shows it on every device. [`stop`](#stop) removes the worktrees, the branch and the folder,
and the runner keeps them instead, saying why, if that would lose work: uncommitted changes, or
commits that no other branch and no remote has (a branch the agent went over to in there isn't another).

When an agent ends, by itself or stopped, the runner removes the build output from its workspace: what
git ignores in folders named `target` (see [Disk and builds](#disk-and-builds)). Of one that ended by itself, or whose work was kept,
nothing else goes until `stop`. Of one that never began, all of it goes at once.

An agent in a [container](#containers) starts without being asked whether its folder is trusted. Outside one,
Claude Code asks whether you trust a workspace's repository the first time, and then remembers it for
the repository: every later worktree of it starts without asking (it's `hasTrustDialogAccepted` on the
main checkout's path in `~/.claude.json`). Until it's answered, `ls` shows the agent waiting for you. A repo the agent
only builds against needs its files beside the worktree: a worktree of it, or a link to your
checkout (remove links before `stop`, which only removes the workspace folder once it's empty).
Workspaces
separate files only: agents outside [containers](#containers) still share your home, `~/.claude`, the network and your git
credentials.

### Disk and builds

This is about agents outside [containers](#containers), which have limits.

Each worktree builds into its own `target/`, gigabytes of it, and an agent's first build is a full one.

- **Disk:** the runner removes an agent's `target/` when it ends, so what's on disk is the running
  agents' builds, not every agent's there has been. An idle agent is still running: stop the ones
  you're done with. Nothing limits how big a running agent's build gets.
- **Memory and load:** cargo starts a job for each core, in each build. On a machine that runs several
  agents, set fewer, for every build of yours there, in `~/.cargo/config.toml`:

  ```toml
  [build]
  jobs = 4
  ```

Builds aren't shared between agents yet. What was tried, compiling wasmtime at a path it wasn't
compiled at before (536 seconds of CPU with nothing shared):

- [sccache](https://github.com/mozilla/sccache): 456. A crate that includes what its build script made
  is cached by that path, which is in `target/`. serde is one, so all that depends on it is compiled
  again.
- one cargo `build-dir` for all: 0.1. But cargo locks it for a whole build, so agents would wait for each
  other, and nothing removes what's old from it.

Both find each other through `$NTWK_PEERS/agents` on one machine and sync the fleet (they hold
the same key). A runner's agents keep running when the runner stops; a runner started again picks
them up.

## Building

```sh
./build.sh                                  # target/release/ntwk-agents: needs nix, nothing else
nix build                                   # the same, in result/bin/
nix develop .#test -c cargo test            # the tests, after ./build.sh; they need tmux. (.#test has the real
                                            #   ntwk-tickets, for tests/controller.rs; the others do without)
nix develop                                 # the shell build.sh runs in: Rust, lld, ntwk-compose
```

ntwk's and Theater's crates are git dependencies, pinned by the Cargo.locks. The wasms the core is
composed with (ntwk-sync, ntwk-peers, ntwk-causal, ntwk-client and ntwk-accepting), and the node and syncer that ntwk-host and ntwk-syncer embed, are packages
of ntwk's flake, pinned by flake.lock. So ntwk's revision is pinned twice, and has to be the same in
both: `./build.sh` and `nix build` check that it is, and stop if not. To take the newest ntwk and
Theater, in all of them together:

```sh
tools/update-deps.sh
```

Theater is spelled `branch = "main"` everywhere, as in ntwk: to cargo, another `branch` or `rev` is
another Theater, with types that don't match.

### The app without this binary

`packages.<system>.app` is what the app runs, for another host to run it, as a machine's keeper does.
It's a folder with the root, `agents-app.wasm`; the packages that spawns by name, `ntwk-node`,
`agent-core`, `agent-runner` and `agent-controller` (each a `.wasm`); and `ntwk-node.toml`, which its setup takes last
(app/app.pact). `src/runtime.rs` is the grant it needs. A runner is set up with `ntwk:agents/app.setup-runner`, and granted
running what runner/manifest.toml lists (podman and systemctl too, whether or not its agents have containers). It's told where your
home is, for its [kinds](#kinds) and [runner.toml](#containers), and then needs `filesystem` granted on a folder that has both that
and the app's home in it (your home, as a rule), since a handler has one path. The app hands on less: to its node its store,
to the runner what its manifest names, and to its core none. A controller is set up with `ntwk:agents/app.setup-as-controller`, in a home
of its own, granted running ntwk-tickets (and, for the handoff rule, ntwk-agents, whose path that takes: "" is off), and no runner's programs; its host is to ask `ntwk:agents/app.controller-standing`, and
tell someone when it's failing, as this binary does (src/main.rs), for the app itself only logs it, and has it in `<home>/status` for `controller status`. Each has to be granted the keys `ntwk-node-*` beside yours and the runner's: its node makes one
for itself (ntwk's docs/NODE-KEYS.md), and doesn't start without that. A host locks the app's home (`<home>/lock`),
as this binary does, lists where the app syncs in `$NTWK_PEERS/agents`, and calls its
`ntwk:agents/peers.add-peer` and `tick` (ntwk-syncer's `discover` does both).

### Changing ntwk or Theater with it

With ntwk (and Theater, if you're changing it) checked out beside this repo:

```sh
tools/local-deps.sh on                                      # from ../ntwk, and ../theater if it's there
./build.sh
nix develop $(tools/local-deps.sh args) -c cargo test
tools/local-deps.sh off                                     # back to the pinned ones
```

`on` writes a gitignored `.cargo/config.toml` with cargo's `[patch]`, and build.sh then takes the wasms
from ntwk's flake with `--override-input ntwk git+file:...` (what git tracks in `../ntwk`, committed or
not; `path:` would copy its `target/` too). A new file there needs a `git add`. While it's on, cargo
rewrites the Cargo.locks without the revisions: don't commit them (`off` puts the committed ones
back), and don't `nix build`, which can't see the checkouts. Cargo warns of patches a crate has no
use for; that's fine.

ntwk's flake builds its wasms with the Theater that ntwk's Cargo.locks pin. For ones built with
`../theater`, build them in ntwk and say where they are:

```sh
(cd ../ntwk && tools/local-deps.sh on && ./build.sh)
NTWK_LOCAL_WASMS=$(realpath ../ntwk/build) ./build.sh       # and the same for nix develop
```

## How it's put together

```text
agents-app                 app/             granted in src/runtime.rs
  ├── ntwk-node            ntwk's node/manifest.toml
  ├── agent-core           core/manifest.toml: agent-rules + ntwk-sync + ntwk-peers + ntwk-causal + ntwk-client + ntwk-accepting
  ├── agent-runner         runner/manifest.toml (on a runner): tmux, test, git, rmdir, and
  │                                            podman and systemctl; nothing else
  └── agent-controller     controller/manifest.toml (on a controller): ntwk-tickets, and ntwk-agents if it starts agents; nothing else
```

```
rules/   agent-rules, a package: the events, which count, what an agent is by them (src/agent.rs), what a target is
         (src/target.rs, which the runner and the command have too), the
         sync policy
core/    the agent core's entry: composed with agent-rules, ntwk-sync, ntwk-peers, ntwk-causal, ntwk-client and ntwk-accepting
runner/  the runner: reconciles the agents that name it with its tmux sessions, each tick; src/workspace.rs makes and
         removes workspaces, src/kind.rs reads kinds,
         and src/container.rs makes, runs in and removes an agent's container
controller/  the controller: what follows from an event, by rules
app/     the root actor: the tree above, and restarts; it dies if it gives up on a child. src/status.rs: what it leaves
         in its home of how it stands
src/     the host: runtime.rs (the runtime and the root), lib.rs (App), main.rs (runner, controller),
         oneshot.rs (one command at a time), ticket.rs (`work --ticket`),
         failing.rs (what a controller that can't do its job leaves for `ls`), status.rs (`runner status`, `controller status`)
tests/   agents.rs: a front end and a runner, with real tmux on a socket of the test's own;
         rules.rs: what counts, whoever wrote it, in any order;
         activity.rs: what agents say they're doing;
         controller.rs: the controller's rules, with the real ntwk-tickets, and without it;
         commands.rs: the one-shot commands, as processes, against such a runner;
         containers.rs: agents in containers, with a stand-in for podman;
         restarts.rs: the root's restarts, and giving up
         room.rs: what agents' builds wait with
podman/  the image of agents in containers; room.rs, the program in it that starts an agent, and
         has it and builds wait for memory; memory-test.nix, ten agents building at once in a
         VM, with real podman: `nix build -L .#memory-test` (it needs KVM, and 6 GB for a few minutes)
spike/   the first spike: Claude Code driven through Theater's process handler
```

## The fleet

The fleet is one ntwk. These rules are a state machine over it: they take the events anyone may have written
there, and accept the ones that count ([rules/rules.pact](rules/rules.pact) has them in full). They're about an
agent's lifecycle, not its conversation: you talk to an agent in its own interface (for now, Claude Code's
UI in a tmux session).

| event | counts if written by | says |
|---|---|---|
| `fleet` (the genesis) | you: it makes you the owner | nothing else: every node of yours makes the same one |
| `add` | the owner | a runner's key and name, or the coordinator's key |
| `agent` | the owner, or a coordinator that was added | start one; its id is this event's: name, runner (a key that was added), what it runs (`claude-code` or `command`), directory or repos ([targets](#work), as they were given) and base, prompt; what it's `for`, if anything (a ticket's id); if it's `in container`, and what it `reads` there; its `model`; the kind it's `of-kind` |

And these about an agent, each naming it (`agent <id>`):

| event | counts if written by | says |
|---|---|---|
| `briefed` | its runner, once, before it runs one with a kind | the brief it got and its sha256, and what holds for it: `in container`, `reads`, `model` |
| `running` | its runner | its tmux session: how to attach; with repos, its workspace and branch, and a note of what there is to know of that (where a push goes of a PR's); the tmux socket |
| `activity` | its runner, when it changes | what it's doing: `working`, `idle`, `waiting`, `done`, `blocked` or `silent`, and a short note, or since when |
| `stop` | whoever started it | stop it |
| `crashed` | its runner | it was killed, and could be resumed (in a container): why |
| `resume` | whoever started it, once it's crashed | go on with it |
| `resumed` | its runner, by itself after the first crash, else after a `resume` | it's running again |
| `ended` | its runner | why: `exited <status>`, `stopped`, `no such directory: ...`, `couldn't make its workspace: ...` |
| `clean` | whoever started it, once it's ended | remove its workspace (`force yes` or `no`): `stop` writes both |
| `cleaned` | its runner, once for each `clean` | `done`, or `kept: <why>` |

- An event counts by what its author had seen, the events it follows: who had been added, and that the agent
  was there. So every node judges it alike, once, whenever it comes.
- The start names its runner: only that runner runs it, so there's nothing to agree on.
- A runner is added as it starts, and the coordinator as it starts its first agent. They sign with keys of
  their own (`ntwk-runner`, `ntwk-coordinator`), and the owner adds them: the app does it, with your key, which
  it holds. Adding again is the same event.
- For now, one person: the fleet syncs only with nodes holding my key (`ntwk-me`), and nothing else does.
- What counts is written too, for whoever would read it without these rules: each node has an accepting ntwk
  of its own in its store, beside the fleet. Its genesis names the fleet and the rules (`agents 2`), and each other
  event names one that counts and follows the accepts of what that follows. It's signed with the node's key,
  for which you vouch, and isn't synced: every node writes the same, but for its key. Each start writes what's
  missing, so a store from before this gets it by itself. A node whose key isn't there works as ever, and writes
  it once the key is back. [ntwk's accepting/README.md](https://github.com/colinrozzi/ntwk/blob/main/accepting/README.md)
  has the format.

## Built to move

The events say *what* (an agent, its environment, how much isolation it needs), never *how* it
runs, so how agents run can change under them:

- **How it runs** is a driver in the runner: a local process in tmux, with no
  sandbox, or a container ([docs/podman.md](docs/podman.md)) if its start asks for one; a microVM
  later, and in time a wasm actor in Theater.
- **How you talk to it** is separate: the attach method in `running` (tmux now). Input and
  output may come back later, perhaps as a chat per agent, without changing the
  events above.

## The spike (spike/)

- `actor/`: a Theater actor that runs a program through the process handler and keeps its output
  lines. It knows nothing about Claude.
- `host/`: two drivers of it.
  - `agent-spike-host <dir>`: Claude Code in stream-json mode, a two-turn conversation over one
    process (it remembered turn one).
  - `tmux <dir> <session> <uuid>`: Claude Code's UI in a tmux session, started by the actor; the
    session outlives the actor and the host. Attach with `tmux attach -t <session>`.

Build: `cd spike/actor && cargo build --release --target wasm32-unknown-unknown`, then
`cd spike/host && cargo build`, in `nix develop`.

## Found along the way

- A new working directory stops Claude Code at "Trust this folder?": start agents in folders
  you've trusted, or attach and answer it. It runs no hooks until then, so the runner takes 15
  seconds of silence from the start to mean it's waiting (so would hooks turned off, with
  `disableAllHooks`).
- Claude Code has no hook for a permission being given: it's `waiting` until the tools it was
  about are done. It says it's waiting about six seconds after it asks. A subagent at work
  while another waits on you makes it `working` again.
- tmux prints `_` for anything not ASCII, newlines too, without a UTF-8 locale: ask with `-u`.
  And it reads a `;` at the end of an argument as the end of its command.
- tmux, given a missing directory, starts in your home directory: the runner checks first.
- tmux runs a command given as separate words without a shell, so a prompt can't run commands.
- An agent that exits at once would take its status with it: the runner starts the session on a
  placeholder, sets `remain-on-exit`, then puts the agent in its place.
- `set-option`, `respawn-pane` and `display-message` take a pane (`=name:`), and
  `display-message` on a missing session answers nothing with exit 0: ask `has-session` first.
