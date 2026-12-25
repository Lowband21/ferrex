---
title: "Docker Compose"
description: "Install Ferrex on any machine with Docker or Podman, with or without a separate PostgreSQL, update it and back it up."
sidebar:
  order: 5
---

1. In an empty folder, get the file:

   ```bash
   curl -fLO https://raw.githubusercontent.com/Lowband21/ferrex/main/docker-compose.yml
   ```

2. Open it and put the folder with your films and series in the place of `./media`. If `id` prints other numbers than 1000 for you, change `PUID` and `PGID` as well.
3. Start it, and wait for the setup code. Ctrl+C then leaves the log:

   ```bash
   docker compose up -d
   docker compose logs -f ferrex
   ```

   The first time, Docker gets about 1 GB and unpacks it, which takes a few minutes. It shows how far it is. The setup code follows within a minute.

4. Open `http://localhost:3000`, or the address of the machine, and [create your account](/install/#the-first-account).

## Update

```bash
docker compose pull
docker compose up -d
```

### From an older version

Earlier files started three containers. They still work, but have no folder for the settings, keys and backups, which would be lost with the container. If you updated already, copy them out of it first:

```bash
docker cp ferrex_media_server:/config config
```

Then add the folder below `volumes` of `ferrex`, and run `docker compose up -d`:

```yaml
      - ./config:/config
```

The artwork stays in the folder `cache`. Ferrex does not use Redis any more, so you can remove the service `cache`, and its name below `depends_on`. `docker compose up -d --remove-orphans` then removes its container as well.

## Back up

Back up the folder `config`. [What to leave out](/install/#back-up).

## With a separate PostgreSQL

`docker-compose.postgres.yml` runs the database in a container of its own. It works from an empty folder in the same way:

```bash
curl -fLO https://raw.githubusercontent.com/Lowband21/ferrex/main/docker-compose.postgres.yml
docker compose -f docker-compose.postgres.yml up -d
```

Its data is in the folder `database`. The backups in `config` include it. For a PostgreSQL that you have already, see [A PostgreSQL of yours](/install/#a-postgresql-of-yours).

## Without Compose

```bash
docker run -d --name ferrex --restart unless-stopped --stop-timeout 60 \
  -e PUID=1000 -e PGID=1000 -e TZ=Etc/UTC \
  -v /srv/ferrex:/config -v /srv/media:/media:ro -p 3000:3000 \
  ghcr.io/lowband21/ferrex-server:latest
```

To update, do this and then run the same command again:

```bash
docker pull ghcr.io/lowband21/ferrex-server:latest
docker stop ferrex
docker rm ferrex
```

## Podman without root

Add `userns_mode: keep-id` below `image`, or `--userns keep-id` to `podman run`. Ferrex then runs as you, owns its files as you, and ignores `PUID` and `PGID`. For that, Podman copies the whole image once more. The first start with each new image therefore takes some minutes longer, and the command only ends after that. A firewall on the machine has to let port 3000 through. On systems with SELinux, such as Fedora, write `./config:/config:Z` and `./media:/media:ro,z`.

`podman-compose` also needs this at the end of the file:

```yaml
x-podman:
  in_pod: false
```

It does not notice a new image by itself. To update, use `up -d --force-recreate` after `pull`.

You can also choose the user yourself on Docker, with `user: 1000:1000` instead of `PUID` and `PGID`. The folder for `/config` has to belong to that user then.

## Docker Desktop on Windows

A folder on a Windows disk cannot hold a database. Let Docker keep it: write `ferrex:/config` in the place of `./config:/config`, and add this at the end of the file.

```yaml
volumes:
  ferrex:
```

Download a backup in the console now and then, since nothing else copies what is in there.

## Graphics

[Converting films](/operator/conversion/#docker) says how to give the container the graphics of the machine.
