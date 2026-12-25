---
title: "Synology"
description: "Install Ferrex on a Synology NAS with one container, update it and back it up."
sidebar:
  order: 4
---

You need a model with an Intel or AMD processor and DSM 7.2 or newer. Install **Container Manager** from Package Center first.

1. In File Station, open the shared folder `docker` and make a folder `ferrex` with a folder `config` in it.
2. Find the numbers of a user who may read your films. Turn on SSH under **Control Panel → Terminal & SNMP**, sign in, and type `id`. The first account that you made usually has the numbers `1026` and `100`.
3. In Container Manager, choose **Project → Create**. Call it `ferrex`, choose the folder `docker/ferrex` as its path, choose **Create docker-compose.yml** as its source, and paste this with your own numbers and folders:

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

4. Skip the web portal and finish. A window shows how the NAS gets the image, about 1 GB, and unpacks it. That takes a few minutes, and is done when **Exit Code: 0** stands at the end. Under **Container**, open **ferrex** and then **Log** to see the setup code. Open `http://ADDRESS:3000` and [create your account](/install/#the-first-account).

## Update

Open the project, press **Action → Stop** and then **Action → Build**. It gets the latest image every time.

## Back up

Include `docker/ferrex/config` in Hyper Backup. [What to leave out](/install/#back-up).

## Graphics

Models with Intel graphics have a folder `/dev/dri`. Add this below `ports`, on the same level:

```yaml
    devices:
      - /dev/dri:/dev/dri
```

[Converting films](/operator/conversion/) says how to check it.
