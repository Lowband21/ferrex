# What is outside of both houses: a film database, a provider, and somebody who
# runs Dispatcharr on what that provider has.
{
  pkgs,
  shelf,
  dispatcharr,
  ...
}:
let
  answers = script: port: {
    wantedBy = [ "multi-user.target" ];
    serviceConfig.ExecStart = "${
      pkgs.writers.writePython3 script { } (./. + "/${script}.py")
    } ${shelf} ${toString port}";
  };
in
{
  virtualisation = {
    cores = 4;
    memorySize = 5120;
    # Dispatcharr brings its own database and three gigabytes of programs.
    diskSize = 24576;
  };
  networking.firewall.enable = false;
  environment.systemPackages = [
    pkgs.curl
    pkgs.ffmpeg
  ];
  systemd.tmpfiles.rules = [ "d /srv/provider 0755 root root -" ];
  systemd.services = {
    tmdb = answers "tmdb" 8100;
    panel = answers "panel" 8200;
  };

  # As its own guide says, except that it shares the network of its machine.
  virtualisation.oci-containers = {
    backend = "podman";
    containers.dispatcharr = {
      image = "${dispatcharr.imageName}:${dispatcharr.imageTag}";
      imageFile = dispatcharr;
      environment = {
        DISPATCHARR_ENV = "aio";
        REDIS_HOST = "localhost";
        CELERY_BROKER_URL = "redis://localhost:6379/0";
        UWSGI_WORKERS = "2";
        CELERY_MAX_WORKERS = "2";
      };
      volumes = [ "dispatcharr:/data" ];
      extraOptions = [
        "--network=host"
        "--shm-size=256m"
      ];
    };
  };
}
