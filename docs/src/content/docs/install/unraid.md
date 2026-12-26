---
title: Unraid
description: Install the x86-64 server template, map a media share and keep app data through updates.
sidebar:
  order: 3
---

The [Unraid template](https://github.com/Lowband21/ferrex/blob/main/unraid/ferrex.xml) runs Ferrex, PostgreSQL and FFmpeg in one container. Make sure Docker is enabled and TCP port `3000` is available.

1. If you customized `my-ferrex.xml`, keep a copy first. Open Unraid's terminal and download the template.

   ```bash
   curl -fLo /boot/config/plugins/dockerMan/templates-user/my-ferrex.xml \
     https://raw.githubusercontent.com/Lowband21/ferrex/main/unraid/ferrex.xml
   ```

2. On the **Docker** page choose **Add Container**, and then **ferrex** under **Template**.
3. Under **Media**, choose the share with your films and series. It mounts read-only at `/media`. Keep **Ferrex's folder** on local storage. By default, Ferrex stores the database and settings in `/mnt/user/appdata/ferrex`.
4. Check that the container account can read the media and write to the app data folder. The template defaults to user `99` and group `100`. Select **Apply**. Keep the page open while Unraid downloads and unpacks about 700 MB. Allow several minutes and wait for **The command finished successfully!**
5. Click the container icon. **Logs** shows the setup code, and **WebUI** opens Ferrex. [Create the first account](/install/#the-first-account).

## Update

If your template has no `/config` path, [preserve the server folder first](#from-an-older-version).

Press **Check for Updates** on the Docker page, and then **apply update** beside Ferrex. Check **Overview** after startup.

### From an older version

Earlier templates have no folder for the settings, keys and backups. Back up the existing app data. If you already updated without a `/config` mount, copy the files out before editing the container. Adjust the container name or path if needed.

```bash
docker cp ferrex:/config/. /mnt/user/appdata/ferrex
```

Edit the container, choose **Add another Path, Port, Variable, Label or Device** and add a path with the container path `/config` and the host path `/mnt/user/appdata/ferrex`. Verify the artwork, settings and backups. Then remove **Cache Path** and the obsolete **Redis URL**.

## Back up

Back up `/mnt/user/appdata/ferrex`. See [what to leave out](/install/#back-up). Keep a separate copy of your [backups](/operator/backups/) off the NAS.

## Graphics

To give the server a GPU, see [conversion on Unraid](/operator/conversion/#unraid).
