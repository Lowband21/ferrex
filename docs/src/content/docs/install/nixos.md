---
title: "NixOS"
description: "Run the Ferrex server as a service on NixOS, update it and back it up."
sidebar:
  order: 6
---

Add Ferrex to your system flake. This example names the host `server`. Replace it in the configuration and commands with your host name.

```nix
{
  inputs.nixpkgs.url = "github:NixOS/nixpkgs/nixos-unstable";
  inputs.ferrex.url = "github:Lowband21/ferrex";

  outputs = { nixpkgs, ferrex, ... }: {
    nixosConfigurations.server = nixpkgs.lib.nixosSystem {
      system = "x86_64-linux";
      modules = [
        ./configuration.nix
        ferrex.nixosModules.ferrex-server
        {
          nixpkgs.overlays = [ ferrex.overlays.default ];
          services.ferrex = {
            enable = true;
            mediaRoot = "/srv/media";
            database.createLocally = true;
            openFirewall = true;
          };
        }
      ];
    };
  };
}
```

Apply the configuration to start Ferrex and PostgreSQL. The first build from source can take over an hour. The last line in the terminal shows what's building.

```bash
sudo nixos-rebuild switch --flake /etc/nixos#server
```

This creates the `ferrex` user. Grant it read access to `mediaRoot`.

By default, NixOS generates a setup token for the first account. Read it on the server and keep it private.

```bash
sudo grep FERREX_SETUP_TOKEN /var/lib/ferrex/secrets.env
```

Open `http://ADDRESS:3000`. Replace `ADDRESS` with the server's LAN address. Use the token to [create the administrator](/install/#the-first-account).

## Update

[Check your backup](/operator/backups/) first. Then update the Ferrex input and rebuild.

```bash
sudo nix flake update ferrex --flake /etc/nixos
sudo nixos-rebuild switch --flake /etc/nixos#server
```

## Back up

Back up `/var/lib/ferrex`. Its `backups` folder contains database archives. Preserve `secrets.env` or your configured `secretsFile` separately. See [what the archives include](/operator/backups/#keep-them-safe).

### Storage on another disk

Declare external cache, artwork, conversion and backup directories under [`services.ferrex.settings`](/operator/configuration/#nixos) so the service can write there. For example, set the backup destination in your NixOS configuration.

```nix
services.ferrex.settings.backup.folder = "/mnt/backup/ferrex";
```

Create the backup directory and give the `ferrex` user write access. Verify that the intended disk is mounted before switching.

### Recording volume

For [Live TV](/operator/live-tv/), mount a separate disk or create a dedicated directory outside every scanned library. Give the Ferrex service user write access. If the directory is outside the service's writable paths, grant access in the module.

```nix
services.ferrex.recordingFolder = "/mnt/recordings";
```

After switching, enter the same path in **Libraries → Live TV**. This option adds the directory to the service's writable paths. The module leaves a missing folder alone. Keep provider logins out of the Nix store and back up the recording directory separately.
