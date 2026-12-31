---
title: "Docker Compose"
description: Run Ferrex on an x86-64 host with Docker Compose, Docker Desktop or rootless Podman.
sidebar:
  order: 2
---

Use an x86-64 host with Docker Compose. On Windows, [use a managed volume](#docker-desktop-on-windows) before starting the container.

1. Download the Compose file into an empty folder on the host.

   ```bash
   curl -fLO https://raw.githubusercontent.com/Lowband21/ferrex/main/docker-compose.yml
   ```

2. Replace `./media` with the host folder containing your films and series. For example, `/srv/video:/media:ro` mounts it read-only. Run `id` as a user who can read those files. Set `PUID` and `PGID` to the numeric user and group IDs. Keep `./config` on local storage.

   For [Live TV and recordings](/operator/live-tv/), create a separate `./recordings` folder writable by that user and uncomment its mount. Keep `./media` read-only.

3. Start Ferrex and look for the setup code. Press Ctrl+C to leave the log.

   ```bash
   docker compose up -d
   docker compose logs -f ferrex
   ```

   On the first run, Docker shows progress as it downloads and unpacks about 700 MB. This can take several minutes. Look for the code in the log within about a minute of the container starting.

4. Open `http://localhost:3000` on the host or use its LAN address. [Create the administrator and add media](/install/#the-first-account).

If the page does not open, run `docker compose ps` and `docker compose exec ferrex ferrex-server health`. Check the logs for folder permission or database errors. If you changed the published port, use the host-side number in the browser.

## Update

If your Compose file has no `/config` mount, [preserve the server folder first](#from-an-older-version).

Check your [latest backup](/operator/backups/) and run these commands in the same folder. Include the same `-f` files you used to start the stack, including any [graphics overlay](/operator/conversion/#docker).

```bash
docker compose pull
docker compose up -d
```

### From an older version

Older three-container installations used `/app/cache` and a separate database. Keep the database and the existing cache mount. If you already updated the image without a `/config` mount, copy the settings, keys and backups out **before recreating the container**. Use its actual name and an empty destination.

```sh
docker cp ferrex_media_server:/config/. ./config
```

Add this mount under `volumes` in the `ferrex` service. Check write permissions and run `docker compose up -d`.

```yaml
      - ./config:/config
```

The artwork stays in the folder `cache`. After verifying the upgrade, remove the old Redis `cache` service and its entry in `depends_on`. Check for any other unused containers in this project before running `docker compose up -d --remove-orphans` to remove them.

## Back up

Back up the folder `config`. Check [which files to skip](/install/#back-up) and keep a recent [archive](/operator/backups/) on another machine.

<span id="with-a-separate-postgresql"></span>

## Separate database container

For a new installation with a separate database container, use this file **instead of** `docker-compose.yml`. Download it into an empty folder.

```bash
curl -fLO https://raw.githubusercontent.com/Lowband21/ferrex/main/docker-compose.postgres.yml
```

Adjust the media mount and IDs as above. Keep the database on the private Compose network. If you change `POSTGRES_PASSWORD`, update `DATABASE_URL` to match before the first start.

```sh
docker compose -f docker-compose.postgres.yml up -d
```

Use `docker logs ferrex` to find the setup code. The database stores its live files in `./database`. Ferrex archives include its data. For an existing database or a migration, see [external PostgreSQL](/install/#external-postgresql).

## Without Compose

```bash
docker run -d --name ferrex --restart unless-stopped --stop-timeout 60 \
  -e PUID=1000 -e PGID=1000 -e TZ=Etc/UTC \
  -v /srv/ferrex:/config -v /srv/media:/media:ro -p 3000:3000 \
  ghcr.io/lowband21/ferrex-server:latest
```

To update, first verify your `/config` mount and backup. Replace the container with these commands, then repeat the `docker run` command with the same mounts.

```bash
docker pull ghcr.io/lowband21/ferrex-server:latest
docker stop ferrex
docker rm ferrex
```

## Podman without root

Add `userns_mode: keep-id` below `image`, or pass `--userns keep-id` to `podman run`. Ferrex runs as your user and ignores `PUID` and `PGID`. Podman makes another copy of each new image. Allow a few extra minutes for the first start after an install or update.

Allow TCP port 3000 from your network. If SELinux blocks access, use `./config:/config:Z` and `./media:/media:ro,z` only on folders you can relabel.

For `podman-compose`, add this block at the end of the file.

```yaml
x-podman:
  in_pod: false
```

To pick up a new image, run `podman-compose pull` and then `podman-compose up -d --force-recreate`.

For Docker with `user: 1000:1000` instead of `PUID` and `PGID`, set ownership of the host config folder to that user before starting Ferrex.

## Docker Desktop on Windows

Use a Docker-managed volume for the database and settings. Replace `./config:/config` with `ferrex:/config` and add this block at the end of the file.

```yaml
volumes:
  ferrex:
```

Keep a copy of the [backups](/operator/backups/) outside that volume.

## Graphics

See [GPU access in Docker](/operator/conversion/#docker) to enable hardware conversion.
