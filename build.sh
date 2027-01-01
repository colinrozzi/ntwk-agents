#!/bin/sh
# Build ntwk-agents: the agent rules and the core's entry, composed with ntwk's packages into the
# agent core; the runner; the controller; the root; then the ntwk-agents binary that embeds them and a node.
#
# Needs nix. Runs in the flake's dev shell, which has ntwk's packages. With tools/local-deps.sh on,
# ntwk's and Theater's crates and ntwk's packages come from the checkouts beside this one.
# Output: build/agent-core.wasm, target/release/ntwk-agents
set -eu
cd "$(dirname "$0")"
local=$(tools/local-deps.sh args)
# always a fresh shell: one you're in may have another ntwk's packages
# shellcheck disable=SC2086
[ "${1:-}" = --in-shell ] || exec nix develop "$PWD" $local -c ./build.sh --in-shell
if [ -z "$local${NTWK_LOCAL_WASMS:-}" ] && [ -n "$NTWK_MISMATCH" ]; then
    echo "build.sh: $NTWK_MISMATCH" >&2; exit 1
fi
out=wasm32-unknown-unknown/release

# pack_types!(file = ...) doesn't tell cargo about its .pact file: touch so an edited one is read
touch rules/src/lib.rs core/src/lib.rs runner/src/lib.rs controller/src/lib.rs app/src/lib.rs
for d in rules core runner controller app; do
    (cd $d && cargo build -q --release --target wasm32-unknown-unknown)
done
mkdir -p build
ntwk-compose -o build/agent-core.wasm core/target/$out/agent_core.wasm rules/target/$out/agent_rules.wasm "$NTWK_WASMS/ntwk-sync.wasm" "$NTWK_WASMS/ntwk-peers.wasm" "$NTWK_WASMS/ntwk-causal.wasm" "$NTWK_WASMS/ntwk-client.wasm" "$NTWK_WASMS/ntwk-accepting.wasm"
cargo build -q --release
echo "built target/release/ntwk-agents"
