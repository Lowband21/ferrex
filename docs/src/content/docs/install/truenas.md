---
title: TrueNAS
description: Install Ferrex as a custom Docker app with separate configuration and media datasets on TrueNAS.
sidebar:
  order: 4
---

Use an x86-64 system with Docker-based Apps (TrueNAS 24.10 or later). Choose an apps pool before starting.

1. Under **Datasets**, add a dataset for Ferrex, such as `tank/ferrex`, with the **Generic** preset. Ferrex takes ownership of it when it starts.
2. Let the user `apps` read the dataset with your films and series. Under **Permissions → Edit**, grant read and directory traversal access. The example uses UID and GID `568`. Check both on your NAS.
3. Under **Apps → Discover Apps**, open the menu with three dots and choose [Install via YAML](https://apps.truenas.com/managing-apps/installing-custom-apps/). Call the app `ferrex` and paste this configuration with your own dataset paths and time zone.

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

4. Deploy the app. The **pulling images** step can stay at 60% for several minutes while TrueNAS downloads and unpacks about 700 MB. Once the app is running, its log under **Workloads** shows the setup code. Visit `http://NAS_ADDRESS:3000` and [create the first account](/install/#the-first-account).

If the download hits the [20-minute timeout](https://github.com/truenas/middleware/blob/master/src/middlewared/middlewared/plugins/apps/compose_utils.py#L69-L75) with **Failed 'up' action**, run `sudo docker pull ghcr.io/lowband21/ferrex-server:latest` in the TrueNAS shell and retry.

## Update

Use the [installed app controls](https://apps.truenas.com/managing-apps/managing-installed-apps/) to update. Stop the app and start it again. It gets the latest image with the configuration above. If you pinned a tag, edit the YAML and redeploy. Check the running image and **Overview**.

## Back up

Copy [Ferrex backups](/operator/backups/) off the NAS. You can also back up the dataset or take snapshots of it. A snapshot holds everything at one point in time. For file copies, see [what to exclude](/install/#back-up).

## Graphics

For supported Intel and AMD graphics, add this block alongside `ports`.

```yaml
    devices:
      - /dev/dri:/dev/dri
```

Redeploy the app and test the hardware under **Playback**. See [GPU access in Docker](/operator/conversion/#docker) for NVIDIA.
