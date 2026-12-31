# The agents' image, and the program that runs an agent in a container of it (ntwk-agents-podman).
# The image is links into /nix/store, and no store paths: a container has the host's store mounted,
# so the image is a few hundred KB and every agent shares one store. What it links to is kept by
# whatever keeps this package.
{ pkgs }:
let
  inherit (pkgs) lib;
  env = pkgs.buildEnv {
    name = "agent-env";
    paths = with pkgs; [
      bashInteractive coreutils findutils gnugrep gnused gawk gnutar gzip xz diffutils patch which file
      procps util-linux less curl cacert jq ripgrep fd openssh git gh tmux nix sccache iproute2
      dockerTools.usrBinEnv dockerTools.binSh
    ];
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
  ];
  # where things are mounted: a container's own root is read-only
  extraCommands = "mkdir -p nix home tmp var/tmp run etc";
  # by what's in it, so another one is another image
  tag = lib.substring 0 16 (builtins.hashString "sha256" (builtins.unsafeDiscardStringContext (builtins.toJSON [ "${env}" config extraCommands ])));
  # links to nothing but libc
  room = pkgs.runCommandCC "ntwk-agents-room" { nativeBuildInputs = [ pkgs.rustc ]; } ''
    mkdir -p $out/bin && rustc --edition 2021 -O -o $out/bin/ntwk-agents-room ${./room.rs}
  '';
  image = pkgs.dockerTools.streamLayeredImage {
    name = "localhost/ntwk-agent";
    contents = [ env ];
    includeStorePaths = false;
    inherit tag config extraCommands;
  };
in
# podman, tmux, git and systemctl are the host's: rootless podman needs what the host has set up
pkgs.runCommand "ntwk-agents-podman" { nativeBuildInputs = [ pkgs.makeWrapper ]; meta.mainProgram = "ntwk-agents-podman"; } ''
  install -Dm755 ${./ntwk-agents-podman} $out/bin/ntwk-agents-podman
  install -m755 ${room}/bin/ntwk-agents-room $out/bin/
  patchShebangs $out/bin
  wrapProgram $out/bin/ntwk-agents-podman \
    --suffix PATH : ${lib.makeBinPath (with pkgs; [ jq util-linux coreutils gnugrep gnused findutils ])} \
    --set NTWK_AGENT_IMAGE localhost/ntwk-agent:${tag} \
    --set NTWK_AGENT_LOAD ${image} \
    --set NTWK_AGENT_ENV ${env}
''
