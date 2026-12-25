# What is outside of the machine that a guide is about: the places in the
# internet that it names, a PostgreSQL in the house, and somebody's laptop.
{
  certificate,
  pkgs,
  self,
  ...
}:
let
  place = locations: {
    onlySSL = true;
    sslCertificate = "${certificate}/cert.pem";
    sslCertificateKey = "${certificate}/key.pem";
    inherit locations;
  };
  registry = place {
    "/" = {
      proxyPass = "http://127.0.0.1:5000";
      recommendedProxySettings = true;
    };
  };
in
{
  virtualisation = {
    cores = 4;
    memorySize = 3072;
    diskSize = 16384;
  };
  networking = {
    firewall.enable = false;
    # Where the guides look for it.
    interfaces.eth1.ipv4.addresses = [
      {
        address = "192.168.1.5";
        prefixLength = 24;
      }
    ];
  };
  environment.systemPackages = [ pkgs.skopeo ];

  services.nginx = {
    enable = true;
    virtualHosts = {
      "ghcr.io" = registry;
      "registry-1.docker.io" = registry;
      "raw.githubusercontent.com" = place {
        "/Lowband21/ferrex/main/".alias = "${self}/";
      };
      # A script puts there what GitHub knows.
      "api.github.com" = place { "/".root = "/srv/api.github.com"; };
      "github.com" = place { "/".root = "/srv/github.com"; };
    };
  };
  services.dockerRegistry.enable = true;

  services.postgresql = {
    enable = true;
    # The oldest one that will do.
    package = pkgs.postgresql_15;
    enableTCPIP = true;
    authentication = "host all all 192.168.1.0/24 scram-sha-256";
  };
}
