# A machine of somebody who has NixOS, before Ferrex comes. This is also what
# lies in its /etc/nixos, so it says as well what only a virtual one needs.
{ lib, modulesPath, ... }:
{
  imports = [
    "${modulesPath}/testing/test-instrumentation.nix"
    "${modulesPath}/virtualisation/qemu-vm.nix"
  ];

  networking = {
    hostName = "server";
    useDHCP = false;
    interfaces.eth1.ipv4.addresses = lib.mkForce [
      {
        address = "192.168.1.1";
        prefixLength = 24;
      }
    ];
    hosts."192.168.1.2" = [
      "api.github.com"
      "github.com"
    ];
  };
  nix.settings = {
    experimental-features = [
      "nix-command"
      "flakes"
    ];
    substituters = lib.mkForce [ ];
    ssl-cert-file = "/etc/world.pem";
  };
  security.sudo.wheelNeedsPassword = false;
  users.users.anna = {
    isNormalUser = true;
    extraGroups = [ "wheel" ];
  };

  boot.loader.grub.enable = false;
  documentation.enable = false;
  system.stateVersion = "25.11";
  system.switch.enable = true;
  virtualisation = {
    cores = 4;
    # It evaluates its own system.
    memorySize = 6144;
    diskSize = 16384;
    writableStoreUseTmpfs = false;
  };
}
