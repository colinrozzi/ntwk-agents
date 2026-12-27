# The agents' image, and what's in it: links into /nix/store, and no store paths. A container of it
# has the host's /nix mounted, so the image is a few KB and every agent shares one store.
#   nix build --impure --expr 'import ./image.nix { flake = toString ../..; }'
{ flake, system ? builtins.currentSystem }:
let
  # the nixpkgs this repo's flake pins
  pkgs = (builtins.getFlake flake).inputs.nixpkgs.legacyPackages.${system};
  env = pkgs.buildEnv {
    name = "agent-env";
    paths = with pkgs; [
      bashInteractive coreutils findutils gnugrep gnused gawk gnutar gzip xz diffutils patch which file
      procps util-linux less curl cacert jq ripgrep fd openssh git gh tmux nix sccache iproute2
      dockerTools.usrBinEnv dockerTools.binSh
    ];
    pathsToLink = [ "/bin" "/etc/ssl" "/usr" "/share/terminfo" ];
  };
in
{
  # kept by a gc root of its own: the image only links to it
  inherit env;
  image = pkgs.dockerTools.streamLayeredImage {
    name = "ntwk-agent";
    tag = "spike";
    contents = [ env ];
    includeStorePaths = false;
    # where the runner mounts things: the container's own root is read-only
    extraCommands = "mkdir -p nix home tmp var/tmp run etc";
    config.Env = [
      "PATH=/run/host/bin:/bin"
      "SSL_CERT_FILE=/etc/ssl/certs/ca-bundle.crt"
      "NIX_SSL_CERT_FILE=/etc/ssl/certs/ca-bundle.crt"
      "NIX_REMOTE=daemon"
      "NIX_CONFIG=experimental-features = nix-command flakes"
      "TERMINFO_DIRS=/share/terminfo"
      "LANG=C.UTF-8"
    ];
  };
}
