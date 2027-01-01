# The agents' image, for runner.toml's `image` (README.md, Containers): a folder with image.tar.gz, which the
# runner has podman load when it hasn't got it.
# The image is links into /nix/store, and no store paths: a container has the host's store mounted,
# so the image is a few hundred KB and every agent shares one store. What it links to is kept by
# whatever keeps this package: that's what `env` in it is for.
{ pkgs }:
let
  inherit (pkgs) lib;
  # what an agent's command, and the heavy steps of its builds, are started by; it needs nothing but libc
  room = pkgs.runCommandCC "ntwk-agents-room" { nativeBuildInputs = [ pkgs.rustc ]; } ''
    mkdir -p $out/bin && rustc --edition 2021 -O -o $out/bin/ntwk-agents-room ${./room.rs}
  '';
  env = pkgs.buildEnv {
    name = "agent-env";
    paths = [ room ] ++ (with pkgs; [
      bashInteractive coreutils findutils gnugrep gnused gawk gnutar gzip xz diffutils patch which file
      procps util-linux less curl cacert jq ripgrep fd openssh git gh tmux nix sccache iproute2
      dockerTools.usrBinEnv dockerTools.binSh
    ]);
    pathsToLink = [ "/bin" "/etc/ssl" "/usr" "/share/terminfo" ];
  };
  config.Env = [
    "PATH=/run/host/bin:/bin"
    "SSL_CERT_FILE=/etc/ssl/certs/ca-bundle.crt"
    "NIX_SSL_CERT_FILE=/etc/ssl/certs/ca-bundle.crt"
    "NIX_REMOTE=daemon"
    "NIX_CONFIG=experimental-features = nix-command flakes"
    "TERMINFO_DIRS=/share/terminfo"
    "LANG=C.UTF-8"
    "SHELL=/bin/bash"
    "TMPDIR=/tmp"
    "COLORTERM=truecolor"
    # cargo runs its compilers and tests through what has them wait for room in memory (room.rs), and that runs sccache
    "RUSTC_WRAPPER=/bin/ntwk-agents-room"
    "NTWK_ROOM_THEN=/bin/sccache"
    "CARGO_TARGET_${lib.toUpper pkgs.stdenv.hostPlatform.parsed.cpu.name}_UNKNOWN_LINUX_GNU_RUNNER=/bin/ntwk-agents-room --"
    "CARGO_INCREMENTAL=0"
    "SCCACHE_CACHE_SIZE=20G"
  ];
  # where things are mounted: a container's own root is read-only
  extraCommands = "mkdir -p nix home tmp var/tmp run etc";
  image = pkgs.dockerTools.buildLayeredImage {
    name = "localhost/ntwk-agent";
    contents = [ env ];
    includeStorePaths = false;
    # by what's in it, so another one is another image
    tag = lib.substring 0 16 (builtins.hashString "sha256" (builtins.unsafeDiscardStringContext (builtins.toJSON [ "${env}" config extraCommands ])));
    inherit config extraCommands;
  };
in
pkgs.runCommand "ntwk-agents-image" { } ''
  mkdir $out
  ln -s ${image} $out/image.tar.gz
  ln -s ${env} $out/env
''
