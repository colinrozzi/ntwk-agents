# DRAFT: the first rule, cleaning up an agent whose work is merged

Ticket t-7cd244. Notes from before building: nothing here is built or decided. To be scoped with the coordinator
first (Colin, 2027-01-01).

## Proposed

- **Where:** an actor of its own (`controller/`), in an app of its own: `ntwk-agents controller --git <id>
  [--as coordinator]`, one for all runners, with its own home. Not in the runner's app.
- **Reads** the git ntwk by running `git-ntwk events --json`, then `git-ntwk events --follow --json --after <last>`,
  as `work --ticket` runs `ntwk-tickets`. What happens is pushed to it; nothing asks GitHub.
- **Acts on** an agent when at least one change has its branch, every such change is merged or abandoned, and it's
  `idle`, `done` or ended already. Not when it's working, waiting, blocked, silent, crashed, or says nothing.
- **Settles first:** all of that has to have been so for a minute. An agent that waits for its own merge to do
  something after it is idle just then, and wakes up seconds later.
- **Does:** `stop`; once it has ended, the ticket's comment, and `done` if it's due; then `clean`, never forced. In that
  order an agent that hasn't been asked to be cleaned is one still to do, so a restart needs no state of its own.
- **Says why:** a `why` line on its `stop` and `clean` events, naming the changes. What counts doesn't change, so
  `RULES` stays `agents 1`.

## Questions

1. **Whose key?** Only whoever started an agent may stop or clean it, and only some may set a ticket's status. Proposed:
   it signs as you, or with `--as coordinator` as the coordinator, and leaves the other's agents alone. The
   other way is a key of its own, which changes what counts here (`agents 2`, on every node) and needs ntwk-tickets to
   know it.
2. **When is the ticket done?** It may have other agents, or link other PRs. Proposed: only if all of this agent's changes
   merged, and no other agent or linked PR of the ticket is still open.
3. **PRs the git ntwk doesn't know** (a repo it doesn't follow, or ended before it did). Proposed: if the ticket links
   one, do nothing and log it, as it may be open.
4. **An agent between two PRs** (a design merged, the build still to come) is idle with all its work merged. A minute's
   settling doesn't tell it from a finished one. Should only `done` count, and not `idle`?
5. **A workspace that's kept** (it would lose work): is `ntwk-agents ls` enough, or should the ticket say so? Saying so
   means cleaning before commenting, and remembering what's still to be said.
6. **Tests:** the real git-ntwk as a flake input of the test shell, with a GitHub in the test as its adapter's source?
   And the real ntwk-tickets, or the stand-in script the tests have now?
