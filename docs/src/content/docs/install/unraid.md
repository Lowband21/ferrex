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
3. Under **Media**, choose the share with your films and series. Press **Apply**.
4. Click the icon of the container. **Logs** shows the setup code, and **WebUI** opens Ferrex, where you [create your account](/install/#the-first-account).

Ferrex keeps everything in `/mnt/user/appdata/ferrex`. If your appdata share uses a cache pool, the database is on fast disks.

## Update

Press **Check for Updates** on the Docker page, and then **apply update** beside ferrex.

## Back up

Back up `/mnt/user/appdata/ferrex`. [What to leave out](/install/#back-up).

## Graphics

To convert films on the graphics of the machine, edit the container. See [Converting films](/operator/conversion/#unraid).
