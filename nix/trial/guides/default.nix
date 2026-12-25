# Every guide of docs/src/content/docs/install, followed from an empty folder
# to a server that is lost and comes back. A trial types the commands and uses
# the files that the page prints, so it tries what the page says today. They
# need KVM, but no internet.
#
#   nix build .#ferrex-guide-compose
#   nix build .#ferrex-guide-nixos
#   nix build .#ferrex-guide-synology
#   nix build .#ferrex-guide-truenas
#   nix build .#ferrex-guide-unraid
{
  lib,
  callPackage,
  dockerTools,
  openssl,
  postgresql_17,
  postgresql_18,
  redis,
  runCommand,
  testers,
  # What people get today, and the inputs of its flake.
  self,
  inputs,
}:
let
  # Whom the guides ask for something. `world.nix` answers instead.
  places = [
    "api.github.com"
    "ghcr.io"
    "github.com"
    "raw.githubusercontent.com"
    "registry-1.docker.io"
  ];

  certificate = runCommand "guide-certificate" { nativeBuildInputs = [ openssl ]; } ''
    mkdir $out
    openssl req -x509 -newkey ec -pkeyopt ec_paramgen_curve:P-256 -nodes \
      -days 3650 -subj /CN=world -keyout $out/key.pem -out $out/cert.pem \
      -addext subjectAltName=${lib.concatMapStringsSep "," (name: "DNS:${name}") places}
  '';

  # `server` is what the guide is about, and `constants` is what its script
  # needs to know.
  guide =
    name: server: constants:
    testers.runNixOSTest {
      name = "ferrex-guide-${name}";
      # The script says what it needs by failing.
      skipTypeCheck = true;
      nodes = {
        inherit server;
        world = {
          imports = [
            ../laptop.nix
            ./world.nix
          ];
          _module.args = { inherit certificate self; };
        };
      };
      testScript = ''
        ${lib.concatMapAttrsStringSep "\n" (name: value: "${name} = ${builtins.toJSON value}") (
          { GUIDES = "${self}/docs/src/content/docs/install"; } // constants
        )}
        ${builtins.readFile ../console.py}
        ${builtins.readFile ./guide.py}
        ${builtins.readFile ./${name}.py}
      '';
    };

  # A machine with Docker, on which Ferrex was never installed.
  docker = more: {
    imports = [ more ];
    virtualisation = {
      docker.enable = true;
      cores = 4;
      memorySize = 4096;
      # The console asks for 5 GB that stay free.
      diskSize = 32768;
      # Something at /dev/dri.
      qemu.options = [ "-device virtio-gpu-pci" ];
    };
    networking.hosts."192.168.1.2" = places;
    security.pki.certificateFiles = [ "${certificate}/cert.pem" ];
  };

  nixos = callPackage ./nixos.nix { inherit self inputs; };

  image = self.packages.x86_64-linux.ferrex-image;
  images = {
    IMAGE = "${image}";
    NEXT_IMAGE = "${image.override { version = "next"; }}";
  };
in
{
  compose =
    guide "compose"
      (docker (
        { pkgs, ... }:
        {
          virtualisation.podman.enable = true;
          environment.systemPackages = [ pkgs.podman-compose ];
          users.users.anna = {
            isNormalUser = true;
            extraGroups = [ "docker" ];
            # Podman without root needs what signing in sets up.
            linger = true;
          };
        }
      ))
      (
        images
        // {
          # What the Compose files ask for besides, from now and from before
          # Ferrex brought its own database.
          OTHERS = {
            "postgres:17" = "${callPackage ../postgres.nix { postgresql = postgresql_17; }}";
            "postgres:18" = "${callPackage ../postgres.nix { postgresql = postgresql_18; }}";
            "redis:8-alpine" = "${
              dockerTools.streamLayeredImage {
                name = "redis";
                tag = "8-alpine";
                contents = [ redis ];
                config.WorkingDir = "/data";
              }
            }";
          };
          INITDB = "${self}/docker/initdb";
          OLDER = "${./older}";
        }
      );

  nixos = guide "nixos" {
    imports = [ ./server.nix ];
    virtualisation.additionalPaths = nixos.paths;
  } (nixos.constants // { CERTIFICATE = "${certificate}/cert.pem"; });

  synology = guide "synology" (docker (
    { pkgs, ... }:
    {
      # DSM 7.2 brings version 24.
      virtualisation.docker.package = pkgs.docker_25;
    }
  )) images;

  truenas = guide "truenas" (docker (
    { pkgs, ... }:
    {
      boot.supportedFilesystems.zfs = true;
      networking.hostId = "00000001";
      virtualisation.emptyDiskImages = [ 16384 ];
      environment.systemPackages = [ pkgs.acl ];
    }
  )) images;

  unraid = guide "unraid" (docker (
    { pkgs, ... }: { environment.systemPackages = [ pkgs.mergerfs ]; }
  )) (images // { OLDER = "${./older}"; });
}
