{
  description = "ntwk-agents: start and manage coding agents over ntwk";

  inputs = {
    # Its packages: the wasms the core is composed with and ntwk-host embeds. The same revision as
    # ntwk-host and ntwk-syncer in Cargo.lock: tools/update-deps.sh moves both
    ntwk.url = "github:colinrozzi/ntwk";

    # the same Rust as ntwk's
    nixpkgs.follows = "ntwk/nixpkgs";

    # The controller goes by it: only the tests use it, with the ntwk it has itself
    # TODO(ntwk-tickets#13): back to github:colinrozzi/ntwk-tickets once that is merged. This is its commit, with which
    # an agent can make its own ticket done
    ntwk-tickets.url = "github:colinrozzi/ntwk-tickets/585c56fa97cf6a04832ce7ecf09cbbf26e8972a1";
  };

  outputs = { nixpkgs, ntwk, ntwk-tickets, ... }:
    let
      inherit (nixpkgs) lib;
      eachSystem = f: lib.genAttrs (lib.attrNames ntwk.packages) (system:
        f nixpkgs.legacyPackages.${system} ntwk.packages.${system} system);

      # What's wrong if Cargo.lock and flake.lock have different ntwks, or ""
      mismatch =
        let
          source = (lib.findFirst (p: p.name == "ntwk-host") { } (lib.importTOML ./Cargo.lock).package).source or "";
          crates = lib.last (lib.splitString "#" source);
          wasms = ntwk.rev or "a local checkout";
        in
        lib.optionalString (crates != wasms) ''
          two different ntwks: tools/update-deps.sh takes the newest for both
            Cargo.lock (ntwk-host, ntwk-syncer): ${if source == "" then "a local checkout (tools/local-deps.sh is on: use ./build.sh)" else crates}
            flake.lock (its wasms): ${wasms}'';

      vendored = lockFile: { inherit lockFile; allowBuiltinFetchGit = true; };
    in
    {
      packages = eachSystem (pkgs: ntwkPkgs: _:
        let
          # One of the actors, built as build.sh does. The manifests are for the root, which has its
          # children's built in
          wasm = dir: pkgs.stdenv.mkDerivation {
            name = "ntwk-agents-${dir}";
            src = lib.fileset.toSource {
              root = ./.;
              fileset = lib.fileset.unions [ (./. + "/${dir}") ./core/manifest.toml ./runner/manifest.toml ./controller/manifest.toml ];
            };
            sourceRoot = "source/${dir}";
            cargoDeps = pkgs.rustPlatform.importCargoLock (vendored (./. + "/${dir}/Cargo.lock"));
            nativeBuildInputs = with pkgs; [ cargo rustc lld rustPlatform.cargoSetupHook ];
            buildPhase = ''
              runHook preBuild
              cargo build --release --offline --locked --target wasm32-unknown-unknown --target-dir target
              runHook postBuild
            '';
            installPhase = ''
              runHook preInstall
              install -Dm644 -t $out target/wasm32-unknown-unknown/release/*.wasm
              runHook postInstall
            '';
            # the wasm as cargo made it
            dontFixup = true;
          };
          wasms = ntwkPkgs.default;
        in
        rec {
          # The app without its host, for another to run it (keeper): its root, agents-app.wasm; the
          # packages that spawns, each by its file's name; and the manifest its node runs with, which
          # its setup takes. No binary, so no check that Cargo.lock has the same ntwk
          app = pkgs.runCommand "ntwk-agents-app" { nativeBuildInputs = [ ntwkPkgs.ntwk-compose ]; } ''
            mkdir $out
            cp ${wasm "app"}/agents_app.wasm $out/agents-app.wasm
            cp ${wasm "runner"}/agent_runner.wasm $out/agent-runner.wasm
            cp ${wasm "controller"}/agent_controller.wasm $out/agent-controller.wasm
            cp ${wasms}/ntwk-node.wasm $out/
            cp ${ntwk}/node/manifest.toml $out/ntwk-node.toml
            ntwk-compose -o $out/agent-core.wasm ${wasm "core"}/agent_core.wasm \
              ${wasm "rules"}/agent_rules.wasm ${wasms}/ntwk-sync.wasm ${wasms}/ntwk-peers.wasm ${wasms}/ntwk-causal.wasm ${wasms}/ntwk-client.wasm \
              ${wasms}/ntwk-accepting.wasm
          '';

          default =
            if mismatch != "" then throw mismatch else
            pkgs.rustPlatform.buildRustPackage {
              pname = "ntwk-agents";
              version = (lib.importTOML ./Cargo.toml).package.version;
              src = lib.fileset.toSource {
                root = ./.;
                fileset = lib.fileset.unions [ ./Cargo.toml ./Cargo.lock ./src ./podman/room.rs ./rules/src/agent.rs ];
              };
              cargoLock = vendored ./Cargo.lock;
              nativeBuildInputs = [ pkgs.pkg-config ];
              # nixpkgs has aws-lc-sys and zstd-sys use the system's
              buildInputs = [ pkgs.aws-lc pkgs.zstd ];
              # ntwk-host and ntwk-syncer embed the node and the syncer from here
              NTWK_WASMS = "${wasms}";
              # where src/runtime.rs embeds the actors from
              preBuild = ''
                out_dir=target/wasm32-unknown-unknown/release
                install -Dm644 ${app}/agents-app.wasm app/$out_dir/agents_app.wasm
                install -Dm644 ${app}/agent-runner.wasm runner/$out_dir/agent_runner.wasm
                install -Dm644 ${app}/agent-controller.wasm controller/$out_dir/agent_controller.wasm
                install -Dm644 -t build ${app}/agent-core.wasm
              '';
              # the tests run tmux, and talk over loopback
              doCheck = false;
              meta.mainProgram = "ntwk-agents";
            };
        } // lib.optionalAttrs pkgs.stdenv.hostPlatform.isLinux (rec {
          # What a runner needs on its PATH to run agents in containers: ntwk-agents-podman, and the
          # agents' image, which is this package's to keep
          podman = import ./podman/image.nix { inherit pkgs; };
          # many agents building at once, in a VM: run by hand
          memory-test = import ./podman/memory-test.nix { inherit pkgs podman; };
        }));

      # What build.sh needs, and the tests but one
      devShells = eachSystem (pkgs: ntwkPkgs: system: rec {
        # and what tests/controller.rs needs besides: the real ntwk-tickets
        test = default.overrideAttrs { TICKETS_BIN = lib.getExe ntwk-tickets.packages.${system}.default; };

        default = pkgs.mkShell {
          packages = [ ntwkPkgs.ntwk-compose ] ++ (with pkgs; [ cargo rustc clippy rustfmt lld pkg-config jq ]);
          buildInputs = [ pkgs.openssl ] ++ lib.optional pkgs.stdenv.hostPlatform.isDarwin pkgs.libiconv;
          # build.sh stops on this
          NTWK_MISMATCH = mismatch;
          shellHook = ''
            export NTWK_WASMS="''${NTWK_LOCAL_WASMS:-${ntwkPkgs.default}}"
          '';
        };
      });
    };
}
