---
title: "TrueNAS"
description: "Install Ferrex on TrueNAS as a custom app with one container, update it and back it up."
sidebar:
  order: 3
---

This is for TrueNAS 24.10 and newer, where apps are Docker containers.

1. Under **Datasets**, add a dataset for Ferrex, such as `tank/ferrex`, with the preset **Generic**.
2. Let the user `apps` read the dataset with your films and series. Choose it under **Datasets**, press **Edit** beside **Permissions**, and add the user with the permission to read.
3. Under **Apps**, choose **Discover Apps**, and in the menu with the three dots **Install via YAML**. Call the app `ferrex` and paste this, with your own two datasets on the left:

   ```yaml
   services:
     ferrex:
       image: ghcr.io/lowband21/ferrex-server:latest
       pull_policy: always
       environment:
         PUID: 568
         PGID: 568
         TZ: Etc/UTC
       volumes:
         - /mnt/tank/ferrex:/config
         - /mnt/tank/media:/media:ro
       ports:
         - 3000:3000
       restart: unless-stopped
       stop_grace_period: 1m
   ```

4. TrueNAS gets the image, about 1 GB, and unpacks it. That takes a few minutes, in which it says **pulling images** and can stay at 60%. Once the app is running, its log under **Workloads** shows the setup code. Open `http://ADDRESS:3000` and [create your account](/install/#the-first-account).

`568` is the user `apps` of TrueNAS.

TrueNAS gives up after 20 minutes and says **Failed 'up' action**. If your connection is too slow for that, run `sudo docker pull ghcr.io/lowband21/ferrex-server:latest` in its shell first.

## Update

Stop the app and start it again. It gets the latest image every time.

## Back up

Back up the dataset, or take snapshots of it. A snapshot holds everything at one moment, so it needs no exceptions. For a copy of single files, see [what to leave out](/install/#back-up).

## Graphics

For Intel and AMD graphics, add this below `ports`, on the same level:

```yaml
    devices:
      - /dev/dri:/dev/dri
```

[Converting films](/operator/conversion/) says how to check it, and what NVIDIA needs.
