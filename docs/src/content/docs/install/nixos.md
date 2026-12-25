---
title: "NixOS"
description: "Run the Ferrex server as a service on NixOS, update it and back it up."
sidebar:
  order: 6
---

Add Ferrex to the flake of the machine, which is called `server` here:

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

This starts the server and a database for it. The machine builds Ferrex from its source, which can take more than an hour the first time:

```bash
sudo nixos-rebuild switch
```

The last line in the terminal says what it is building at the moment.

The user `ferrex` has to be allowed to read `mediaRoot`.

Open `http://ADDRESS:3000`. NixOS makes up a setup token for the first account:

```bash
sudo grep FERREX_SETUP_TOKEN /var/lib/ferrex/secrets.env
```

[Settings](/operator/settings/) can be in the configuration as well, under `services.ferrex.settings`.

## Update

```bash
sudo nix flake update ferrex --flake /etc/nixos
sudo nixos-rebuild switch
```

## Back up

Back up `/var/lib/ferrex`. Its folder `backups` holds the database as well.

If Ferrex should put its backups on another disk, name the folder in the configuration, because the service may write nowhere else:

```nix
services.ferrex.settings.backup.folder = "/mnt/backup/ferrex";
```

Make the folder yourself and give it to the user `ferrex`.
