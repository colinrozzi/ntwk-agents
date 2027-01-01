# Many agents at work at once, on a machine in a VM: real podman, systemd and cgroups, and a
# runner that makes their containers. It takes a minute or two, and isn't in the test suite:
#
#   nix build -L .#memory-test && cat result/report
#
# Everything is a sixth of the box ntwk-agents was made for: 31 GB, 18 GB for all agents, 8 GB for each.
# Ten agents hold 170 MB each, as Claude Code waiting does (1 GB there). Then all of them build at the
# same moment: four steps at once, each of 130 to 230 MB (0.8 to 1.4 GB), and last a test of 700 MB
# (4 GB). Together that's more than there is, so with nobody waiting the kernel kills some.
{ pkgs, agents, image, strict ? true }:
let
  # hold <MB> <seconds>: fill that much memory over a second, as compressible as a program's usually is,
  # and keep using it
  hold = pkgs.writeCBin "hold" ''
    #include <stdio.h>
    #include <stdlib.h>
    #include <string.h>
    #include <time.h>
    #include <unistd.h>
    int main(int n, char **a) {
      size_t mb = atoi(a[1]), size = mb << 20;
      double secs = atof(a[2]);
      unsigned char *m = malloc(size);
      unsigned x = getpid() * 2654435761u;
      for (size_t p = 0; p < size; p += 4096) {
        memset(m + p, 1, 4096);
        for (int i = 0; i < 1300; i++) { x ^= x << 13; x ^= x >> 17; x ^= x << 5; m[p + i] = x; }
        if (p % (size / 20 / 4096 * 4096) == 0) usleep(50000);
      }
      time_t end = time(0) + secs;
      /* one that waits (0) touches nothing */
      if (secs == 0) for (;;) pause();
      while (time(0) < end) { for (size_t p = 0; p < size; p += 4096) m[p]++; usleep(100000); }
      return 0;
    }
  '';
  # Claude Code, as far as the runner knows: it waits, then builds with cargo's settings from its container
  claude = pkgs.writeShellScriptBin "claude" ''
    out=$PWD/agent
    ${hold}/bin/hold 170 0 & claude=$!
    echo up > $out.up
    while [ ! -e /home/colin/begin/go ]; do sleep 0.2; done
    # the compiler here isn't one sccache knows
    export NTWK_ROOM_THEN=/bin/env
    wrapper=$RUSTC_WRAPPER; [ "$wrapper" != /bin/sccache ] || wrapper=/bin/env
    runner=$CARGO_TARGET_X86_64_UNKNOWN_LINUX_GNU_RUNNER
    failed=0
    for round in 1 2 3 4; do
      steps=()
      for mb in 130 160 200 230; do $wrapper ${hold}/bin/hold $mb 3 --crate-name x & steps+=($!); done
      for s in "''${steps[@]}"; do wait $s || failed=$((failed + 1)); done
    done
    $runner ${hold}/bin/hold 700 5 || failed=$((failed + 1))
    kill -0 $claude 2>/dev/null && alive=yes || alive=no
    echo "$failed $alive" > $out.done
    sleep infinity
  '';
  settings = pkgs.writeText "runner.toml" ''
    image = "${image}/image.tar.gz"
    programs = ["${claude}/bin/claude"]
    repos = ["~/src"]
    [limits]
    memory = "1365m"
    swap = "341m"
    all-memory = "3072m"
    all-swap = "1365m"
  '';
in
pkgs.testers.runNixOSTest {
  name = "ntwk-agents-memory";
  nodes.machine = {
    virtualisation = { memorySize = 5300; cores = 8; diskSize = 4096; podman.enable = true; writableStore = false; };
    # a test's machine panics when anything is killed for memory: that's what's counted here
    boot.kernel.sysctl."vm.panic_on_oom" = pkgs.lib.mkForce 0;
    zramSwap = { enable = true; memoryPercent = 50; };
    users.users.colin = { isNormalUser = true; linger = true; uid = 1000; autoSubUidGidRange = true; };
    environment.systemPackages = [ agents pkgs.tmux pkgs.git ];
  };
  testScript = ''
    import os
    import time
    AGENTS = 10
    slice = "/sys/fs/cgroup/user.slice/user-1000.slice/user@1000.service/ntwkagents.slice"

    def me(cmd):
        return machine.succeed(f"su - colin -c 'export XDG_RUNTIME_DIR=/run/user/1000; {cmd}'")

    machine.wait_for_unit("multi-user.target")
    machine.wait_for_unit("user@1000.service")
    me("mkdir -p begin src/work .config/ntwk-agents && git -C src/work init -q && git -C src/work -c user.name=me -c user.email=me@example.com commit -q --allow-empty -m first && cp ${settings} .config/ntwk-agents/runner.toml")
    me("ntwk-agents runner start --name test >runner.log 2>&1 &")
    machine.wait_until_succeeds("grep -q 'running the agents' /home/colin/runner.log", timeout=60)
    for i in range(AGENTS):
        me(f"ntwk-agents work --name a{i} --read /home/colin/begin work")
    try:
        machine.wait_until_succeeds(f"test $(ls /home/colin/src/.agents/*/work/agent.up | wc -l) = {AGENTS}", timeout=60)
    except Exception:
        print(machine.execute("tail -n 50 /home/colin/runner.log; free -m")[1])
        raise
    print(machine.succeed(f"cat {slice}/memory.max {slice}/memory.swap.max {slice}/memory.current; free -m"))
    machine.succeed("(while sleep 0.5; do awk '/MemAvailable/ {print $2}' /proc/meminfo; done > /tmp/available) >/dev/null 2>&1 &")
    begun = time.time()
    me("touch begin/go")
    machine.wait_until_succeeds(f"test $(ls /home/colin/src/.agents/*/work/agent.done | wc -l) = {AGENTS}", timeout=300)
    took = time.time() - begun
    done = [machine.succeed(f"cat /home/colin/src/.agents/a{i}-*/work/agent.done").split() for i in range(AGENTS)]
    kills = int(machine.succeed(f"sed -n 's/^oom_kill //p' {slice}/memory.events"))
    swapped = int(machine.succeed(f"cat {slice}/memory.swap.peak")) >> 20
    least = int(machine.succeed("sort -n /tmp/available | head -1")) >> 10
    failed = sum(int(d[0]) for d in done)
    dead = sum(d[1] == "no" for d in done)
    report = f"{AGENTS} agents: {failed} of {AGENTS * 17} steps failed; {kills} processes killed for memory, {dead} of them waiting agents; {took:.0f} s; at most {swapped} MB swapped; the machine had at least {least} MB available"
    print(report)
    with open(f"{os.environ['out']}/report", "w") as f:
        f.write(report + "\n")
    if ${if strict then "True" else "False"}:
        assert failed == kills == dead == 0, report
  '';
}
