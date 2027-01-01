# An agent's home, each time before it starts: what's in it of yours, and of who it is. It's run in a container with
# nothing else in it (container.rs), as the agent may have made anything of its home, and as the runner never reads
# ~/.claude.json: what it reads is kept, in its chain.
#
#   <the folder it works in> <that one's repository> <your name> <your email> <whether it has a GitHub token: yes or "">
set -euo pipefail
cd ~

# what the one before it said (podman/room.rs)
rm -rf .ntwk-up .ntwk-activity

# ~/.claude.json, a copy: yours without what's of other projects. The folder it works in is
# trusted, or Claude Code would ask that before anything else, with nobody there: starting an agent
# in it is the answer. A worktree goes by its repository's main checkout, and no folder above a
# repository counts for it. It keeps its own after that
if [ ! -e .claude.json ]; then
  if [ -n "${YOUR_CLAUDE_JSON:-}" ]; then cat "$YOUR_CLAUDE_JSON"; else echo '{}'; fi |
    jq --arg dir "$1" --arg repo "$2" '
      del(.githubRepoPaths)
      | .projects = ([$dir, $repo] | map({(.): {hasTrustDialogAccepted: true}}) | add)' > .claude.json.new ||
    { echo "couldn't read ~/.claude.json" >&2; exit 1; }
  mv .claude.json.new .claude.json
fi

# your name on its commits, and HTTPS for GitHub, whatever a remote says. An agent's git never
# decides that another's worktree is gone: it can't see that one's folder
rm -rf .gitconfig
{
  printf '[user]\n\tname = %s\n\temail = %s\n' "$3" "$4"
  printf '[gc]\n\tworktreePruneExpire = never\n'
  printf '[url "https://github.com/"]\n\tinsteadOf = git@github.com:\n\tinsteadOf = ssh://git@github.com/\n'
  [ -z "$5" ] || printf '[credential "https://github.com"]\n\thelper = !gh auth git-credential\n'
} > .gitconfig
