# One container for a home server: the server with its database, FFmpeg and
# the drivers for graphics. It holds the packages that NixOS machines run, so
# what was tried on one is what runs on the other.
#
#   nix build .#ferrex-image && ./result | docker load
#
# Every package gets a layer of its own as long as there are enough of them.
# An update then only brings the packages that changed.
{
  busybox,
  callPackage,
  curl,
  dockerTools,
  lib,
  postgresql_17,
  runCommand,
  testers,
  tzdata,
  server,
  ctl,
  ffmpeg,
  version,
  revision,
}:
let
  second = 1000000000;

  # NVIDIA's libraries belong to the driver of the machine. Its container
  # toolkit puts them into one of these folders, depending on the machine.
  nvidia = [
    "/usr/lib64"
    "/usr/lib/x86_64-linux-gnu"
    "/usr/lib/x86_64-linux-gnu/nvidia/current"
  ];

  # What programs look for in any system.
  system = runCommand "ferrex-image-system" { } ''
    mkdir -p $out/etc $out/usr/share
    ln -s ${tzdata}/share/zoneinfo $out/usr/share/zoneinfo
    cat > $out/etc/passwd <<'END'
    root:x:0:0::/config:/bin/sh
    ferrex:x:1000:1000::/config:/bin/sh
    nobody:x:65534:65534::/:/bin/false
    END
    cat > $out/etc/group <<'END'
    root:x:0:
    ferrex:x:1000:
    nobody:x:65534:
    END
    cat > $out/etc/nsswitch.conf <<'END'
    passwd: files
    group: files
    hosts: files dns
    END
    # Unlike a variable, this is only where the console begins.
    printf '[folders]\nmedia = "/media"\n' > $out/etc/ferrex.toml
    # The toolkit makes the short names of the libraries with ldconfig, which
    # reads this. Programs from Nix do not, hence LD_LIBRARY_PATH below.
    printf '%s\n' 'include /etc/ld.so.conf.d/*.conf' \
      ${toString nvidia} > $out/etc/ld.so.conf
  '';

  image = dockerTools.streamLayeredImage {
    name = "ferrex-server";
    tag = version;
    contents = [
      system
      server
      ctl
      # For whoever wants to look around. `initdb` needs a shell as well.
      ffmpeg
      busybox
      dockerTools.caCertificates
    ];
    extraCommands = ''
      mkdir -p config media usr/lib64
      mkdir -m 1777 tmp
    '';
    config = {
      # It takes over PUID and PGID by itself, see ferrexctl's `container.rs`.
      Entrypoint = [ "/bin/ferrex-server" ];
      WorkingDir = "/config";
      Env = [
        "PATH=/bin"
        "PUID=1000"
        "PGID=1000"
        "FERREX_DECLARED_SETTINGS=/etc/ferrex.toml"
        "LD_LIBRARY_PATH=${builtins.concatStringsSep ":" nvidia}"
        "NVIDIA_DRIVER_CAPABILITIES=compute,video,utility"
      ];
      ExposedPorts."3000/tcp" = { };
      Healthcheck = {
        Test = [ "CMD" "/bin/ferrex-server" "health" ];
        Interval = 30 * second;
        Timeout = 10 * second;
        Retries = 3;
        # An update of the database or a restore can take its time.
        StartPeriod = 600 * second;
      };
      Labels = {
        "org.opencontainers.image.title" = "Ferrex";
        "org.opencontainers.image.description" =
          "Media server that brings its own database";
        "org.opencontainers.image.url" = "https://ferrexmedia.org/";
        "org.opencontainers.image.documentation" =
          "https://docs.ferrexmedia.org/install/";
        "org.opencontainers.image.source" = "https://github.com/Lowband21/ferrex";
        "org.opencontainers.image.licenses" = "MIT OR Apache-2.0";
        "org.opencontainers.image.version" = version;
        "org.opencontainers.image.revision" = revision;
      };
    };
  };

  # What people do with it, on machines of their own.
  trial = testers.runNixOSTest {
    name = "ferrex-image";
    defaults = {
      environment.systemPackages = [ curl ];
      virtualisation = {
        cores = 4;
        memorySize = 4096;
        diskSize = 16384;
        # Something at /dev/dri, whose group the server has to join.
        qemu.options = [ "-device virtio-gpu-pci" ];
      };
    };
    nodes = {
      docker.virtualisation.docker.enable = true;
      podman.virtualisation.podman.enable = true;
    };
    testScript =
      let
        # The second Compose file asks for it.
        postgres = callPackage ./trial/postgres.nix {
          postgresql = postgresql_17;
        };
        files = lib.fileset.toSource {
          root = ../.;
          fileset = lib.fileset.unions [
            ../docker-compose.yml
            ../docker-compose.postgres.yml
            ../scripts/qa/image-trial.sh
          ];
        };
      in
      ''
        start_all()
        docker.wait_for_unit("docker.service")
        docker.succeed("${postgres} | docker load")
        trial = "bash ${files}/scripts/qa/image-trial.sh ferrex-server:${version}"
        for machine in [docker, podman]:
            name = machine.name
            machine.wait_for_unit("multi-user.target")
            machine.succeed(
                f"${image} | {name} load",
                f"(RUNTIME={name} {trial} && touch /tmp/passed; touch /tmp/ended)"
                " >/tmp/said 2>&1 &",
            )
        for machine in [docker, podman]:
            machine.wait_for_file("/tmp/ended", timeout=3000)
            print(machine.name, machine.succeed("cat /tmp/said"))
        for machine in [docker, podman]:
            machine.succeed("test -e /tmp/passed")
      '';
  };
in
image // { inherit trial; }
