# A household on NixOS, tried out on a virtual machine. They need KVM.
#
#   nix build .#ferrex-server-trial     from its first account to a lost database
#   nix build .#ferrex-server-faults    what people hear when something breaks
#   nix build .#ferrex-server-programs  other programs bring something
#   nix build .#ferrex-server-browser   all of it in a browser, with pictures
#   nix build .#ferrex-server-neighbours  two households and a provider share films
{
  lib,
  dockerTools,
  testers,
  writers,
  module,
  server,
  # The server with another film database than the one in the internet.
  serverAsking,
  ctl,
  ffmpeg,
}:
let
  # A household with a server.
  house =
    { pkgs, ... }:
    {
      imports = [ module ];
      virtualisation = {
        cores = 4;
        memorySize = lib.mkDefault 3072;
        diskSize = 10240;
      };
      environment.systemPackages = [ pkgs.curl ];
      systemd.tmpfiles.rules = [
        "d /srv/media 0755 root root -"
        "d /srv/media/films 0755 root root -"
        "d /srv/media/series 0755 root root -"
      ];
      services.postgresql.package = pkgs.postgresql_18;
      services.ferrex = {
        enable = true;
        package = lib.mkDefault server;
        ctlPackage = ctl;
        mediaRoot = "/srv/media";
        cacheDir = "/var/lib/ferrex-cache";
        serverUrl = "http://localhost:3000";
        database.createLocally = true;
        database.runMigrations = true;
      };
    };

  trial =
    name: more:
    testers.runNixOSTest {
      name = "ferrex-server-${name}";
      # The script says what it needs by failing.
      skipTypeCheck = true;
      nodes.machine.imports = [
        house
        more
      ];

      testScript = ''
        ${builtins.readFile ./console.py}
        is_up()
        ${builtins.readFile ./${name}.py}
      '';
    };

  # As in programs.py.
  programKey = "0123456789abcdef0123456789abcdef";

  # One of two households that reach each other, as far as nobody cuts a wire.
  neighbour = name: {
    imports = [ house ];
    environment.systemPackages = [ ffmpeg ];
    # Their films are over after a minute, and nobody goes on with such a one.
    systemd.services.ferrex-server.environment = {
      FERREX_WATCH_RESUME_MIN_REMAINING_SECONDS = "10";
    };
    services.ferrex = {
      package = serverAsking "http://world:8100/3";
      tmdb.apiKey = "0123456789abcdef0123456789abcdef";
      direct = {
        enable = true;
        addresses = [ "${name}:33111" ];
        openFirewall = true;
      };
    };
  };

  shelf = ./neighbours/shelf.json;

  # As people get it, and nothing of it is part of Ferrex.
  dispatcharr = dockerTools.pullImage {
    imageName = "ghcr.io/dispatcharr/dispatcharr";
    imageDigest = "sha256:8aea37f24c813e74c4f9f1b6ac90d17658c465011e5ed9f906f266e5650e0c2d";
    hash = "sha256-i9+ldy2QbvyY269f5FduT7ZYCj8cJqWx4/T0WX6zRJI=";
    finalImageTag = "0.35.1";
  };

  # Whatever the server tells people arrives here.
  mailbox = {
    systemd.services.mailbox = {
      wantedBy = [ "multi-user.target" ];
      serviceConfig = {
        StateDirectory = "mailbox";
        ExecStart = writers.writePython3 "mailbox" { } ./mailbox.py;
      };
    };
  };
in
{
  household = trial "household" {
    # A machine in a test can only change its system if it is told so.
    system.switch.enable = true;
    services.ferrex = {
      # Configurations from before still say this.
      redis.createLocally = true;
      settings.scanning.watch = {
        mode = "timer";
        every = lib.mkDefault "2m";
      };
      settings.conversion.at_once = lib.mkDefault 1;
      locked = [ "conversion" ];
    };
    # What somebody writes into their configuration later.
    specialisation.rebuilt.configuration.services.ferrex.settings = {
      scanning.watch.every = "3m";
      conversion.at_once = 2;
    };
  };

  faults = trial "faults" {
    imports = [ mailbox ];
    environment.systemPackages = [ ffmpeg ];
  };

  programs = trial "programs" {
    virtualisation.memorySize = 4096;
    environment.systemPackages = [
      ffmpeg
      (writers.writePython3Bin "shelve" { } ./shelve.py)
    ];
    # Two real programs, as examples of all that have the same interface. The
    # script starts them once each of them has a title.
    services.radarr.enable = true;
    services.sonarr.enable = true;
    systemd.services = {
      radarr = {
        wantedBy = lib.mkForce [ ];
        environment.RADARR__AUTH__APIKEY = programKey;
      };
      sonarr = {
        wantedBy = lib.mkForce [ ];
        environment.SONARR__AUTH__APIKEY = programKey;
      };
    };
  };

  browser = trial "browser" {
    imports = [
      mailbox
      ./laptop.nix
    ];
    virtualisation.memorySize = 4096;
    environment.systemPackages = [ ffmpeg ];
    services.ferrex = {
      settings.scanning.watch = {
        mode = "timer";
        every = "2m";
      };
      settings.conversion.at_once = 1;
      locked = [ "conversion" ];
    };
  };

  neighbours = testers.runNixOSTest {
    name = "ferrex-server-neighbours";
    skipTypeCheck = true;
    nodes = {
      machine = neighbour "machine";
      friend = neighbour "friend";
      world = {
        imports = [ ./neighbours/world.nix ];
        _module.args = { inherit dispatcharr shelf; };
      };
    };
    testScript = ''
      SHELF = ${builtins.toJSON (lib.importJSON shelf)}
      ${builtins.readFile ./console.py}
      ${builtins.readFile ./neighbours/story.py}
    '';
  };
}
