#!/bin/sh
# Build ntwk-agents: the agent rules and the core's entry, composed with ntwk's packages into the
# agent core; the runner; the root; then the ntwk-agents binary that embeds them and a node.
#
# Needs nix, with ntwk (../ntwk, built: ../ntwk/build.sh, for its packages and packr) and Theater
# (../theater, its branch runtime-built-ins until it's merged) beside this repo. Output:
# build/agent-core.wasm, target/release/ntwk-agents
set -eu
cd "$(dirname "$0")"
wasm="nix shell nixpkgs#cargo nixpkgs#rustc nixpkgs#lld -c"
host="nix shell nixpkgs#cargo nixpkgs#rustc nixpkgs#libiconv nixpkgs#pkg-config nixpkgs#openssl -c"
compose="nix shell nixpkgs#binaryen -c env PATH=$PWD/../ntwk/tools/packr/bin:$PATH python3 ../ntwk/tools/compose.py"
out=wasm32-unknown-unknown/release

# pack_types!(file = ...) doesn't tell cargo about its .pact file: touch so an edited one is read
touch rules/src/lib.rs core/src/lib.rs runner/src/lib.rs app/src/lib.rs
for d in rules core runner app; do
    (cd $d && $wasm cargo build -q --release --target wasm32-unknown-unknown)
done
mkdir -p build
$compose -o build/agent-core.wasm core/target/$out/agent_core.wasm rules/target/$out/agent_rules.wasm ../ntwk/build/ntwk-sync.wasm ../ntwk/build/ntwk-client.wasm
$host cargo build -q --release
echo "built target/release/ntwk-agents"
