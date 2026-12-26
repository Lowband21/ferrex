---
title: Synology
description: Run Ferrex in Container Manager, set folder permissions and update the project on a Synology NAS.
sidebar:
  order: 5
---

Use an x86-64 Synology NAS with DSM 7.2 or later and **Container Manager** installed.

1. In File Station, open the `docker` share and make a folder `ferrex` with a folder `config` in it.
2. Choose a user with read access to your videos and write access to `config`. Turn on SSH under **Control Panel → Terminal & SNMP**, sign in as an administrator and run `id NAME` to find the numeric user and group IDs. The example uses `1026` and `100`.
3. In **Container Manager → Project → Create**, name the project `ferrex` and choose `docker/ferrex` as its path. Select **Create docker-compose.yml** and paste this with your own IDs, folders and time zone.

   ```yaml
   services:
     ferrex:
       image: ghcr.io/lowband21/ferrex-server:latest
       container_name: ferrex
       pull_policy: always
       environment:
         PUID: 1026
         PGID: 100
         TZ: Etc/UTC
       volumes:
         - /volume1/docker/ferrex/config:/config
         - /volume1/video:/media:ro
       ports:
         - 3000:3000
       restart: unless-stopped
       stop_grace_period: 1m
   ```

4. Skip the optional web portal and finish. The progress window shows the NAS downloading and unpacking about 700 MB. Allow a few minutes and look for **Exit Code: 0**.
5. Under **Container**, open **ferrex** and then **Log** to see the setup code. Visit `http://NAS_ADDRESS:3000` and [create the first account](/install/#the-first-account).

## Update

Open the [project](https://kb.synology.com/en-global/DSM/help/ContainerManager/docker_project), press **Action → Stop** and then **Action → Build**. It gets the latest image and starts the project. Check **Overview**.

## Back up

Include `docker/ferrex/config` in Hyper Backup. Keep [Ferrex backups](/operator/backups/) off the NAS. See [what to leave out](/install/#back-up) when copying files.

## Graphics

If the NAS has a supported GPU and `/dev/dri` exists, map the device in the `ferrex` service. Add this block alongside `ports`.

```yaml
    devices:
      - /dev/dri:/dev/dri
```

Rebuild the project and [test hardware conversion](/operator/conversion/#see-what-your-server-uses).
