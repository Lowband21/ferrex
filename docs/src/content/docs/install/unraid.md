---
title: "Unraid"
description: "Install Ferrex on Unraid with one container, update it and back it up."
sidebar:
  order: 2
---

1. Open Unraid's terminal and get the template:

   ```bash
   curl -fLo /boot/config/plugins/dockerMan/templates-user/my-ferrex.xml \
     https://raw.githubusercontent.com/Lowband21/ferrex/main/unraid/ferrex.xml
   ```

2. On the **Docker** page choose **Add Container**, and then **ferrex** under **Template**.
3. Under **Media**, choose the share with your films and series. Press **Apply**. Unraid gets the image, about 1 GB, and unpacks it, which takes a few minutes. Leave the page open until it says **The command finished successfully!**, and press **Done**. Some versions show nothing before that.
4. Click the icon of the container. **Logs** shows the setup code, and **WebUI** opens Ferrex, where you [create your account](/install/#the-first-account).

Ferrex keeps everything in `/mnt/user/appdata/ferrex`. If your appdata share uses a cache pool, the database is on fast disks.

## Update

Press **Check for Updates** on the Docker page, and then **apply update** beside ferrex.

### From an older version

Earlier templates have no folder for the settings, keys and backups, which would be lost with the container. If you updated already, copy them out of it first, in Unraid's terminal:

```bash
docker cp ferrex:/config/. /mnt/user/appdata/ferrex
```

Then edit the container, choose **Add another Path, Port, Variable, Label or Device**, and add a path with the container path `/config` and the host path `/mnt/user/appdata/ferrex`. The artwork is in there already, so you can remove **Cache Path**. Ferrex does not use Redis any more, and **Redis URL** can go as well.

## Back up

Back up `/mnt/user/appdata/ferrex`. [What to leave out](/install/#back-up).

## Graphics

To convert films on the graphics of the machine, edit the container. See [Converting films](/operator/conversion/#unraid).
