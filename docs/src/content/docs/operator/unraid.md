---
title: "Unraid deployment notes"
description: "Compose-first guidance for running Ferrex on Unraid with recommended appdata paths, permissions, and performance overlay notes."
sidebar:
  order: 4
---

> **Drift-prevention:** This Starlight page is the canonical docs-site version. The legacy `docs/*.md` path now points here instead of carrying a second copy.

Ferrex targets Docker-first self-hosting, and Unraid is a great fit. The smoothest
path today is running the provided Compose stack (server + Postgres + Redis).

## Recommended: Compose stack

1) Copy these files into a persistent app folder, keeping their relative paths
   (the Compose files refer to them that way), e.g.:

- `/mnt/user/appdata/ferrex/docker-compose.yml`
- `/mnt/user/appdata/ferrex/docker/initdb/01-init.sh` (required: creates the
  application database role; it runs only when the Postgres volume is first
  initialized)
- `/mnt/user/appdata/ferrex/docker-compose.perf.yml` (optional)
- `/mnt/user/appdata/ferrex/seccomp-allow-iouring.json` (required with the perf
  overlay)
- `/mnt/user/appdata/ferrex/docker-compose.graphics.yml` or
  `docker-compose.nvidia.yml` (optional: graphics hardware for
  [converting films](/operator/conversion/#unraid))
- `/mnt/user/appdata/ferrex/.env` (create from `.env.example`)

2) Edit `.env`:

- `MEDIA_ROOT=/mnt/user/media` (or wherever your library lives)
- `TMDB_API_KEY=...` (optional but recommended)

Before the first start, also replace the `changeme_*` placeholders and choose an
HTTPS mode. With the template values the server exits at startup:

- `AUTH_PASSWORD_PEPPER` and `AUTH_TOKEN_KEY`: random values of at least 32
  characters, e.g. `openssl rand -hex 32`.
- `DATABASE_ADMIN_PASSWORD`, `DATABASE_APP_PASSWORD` and `FERREX_SETUP_TOKEN`:
  your own values. Postgres keeps the passwords from its first start, and
  Compose puts them into `postgresql://` URLs, so use URL-safe values such as
  hex. Compose builds the container's database URLs itself; update the
  `DATABASE_URL*` lines only for host-side tools.
- HTTPS: `ENFORCE_HTTPS` defaults to true outside dev mode, and the server will
  not start without TLS or a trusted proxy. Uncomment `ENFORCE_HTTPS=false` for
  plain HTTP on your LAN, set `TRUST_PROXY_HEADERS=true` behind a TLS reverse
  proxy, or point `TLS_CERT_PATH`/`TLS_KEY_PATH` at certificates mounted into
  the container.

Optional (permissions / typical Unraid template style):

- `PUID=99`
- `PGID=100`
- `UMASK=0022`

3) Bring it up:

```bash
cd /mnt/user/appdata/ferrex
docker compose up -d
```

### Perf overlay (optional)

If your host supports huge pages and you want io_uring + larger Postgres buffers:

```bash
docker compose -f docker-compose.yml -f docker-compose.perf.yml up -d
```

Notes:
- `docker-compose.perf.yml` sets very large Postgres memory defaults (e.g.
  `shared_buffers=16GB`) and `/dev/shm` size. Adjust to your machine.
- Huge pages are host-managed. The perf overlay sets `huge_pages=on`, so
  Postgres will not start unless the host has huge pages reserved. Set
  `FERREX_POSTGRES_HUGE_PAGES=try` in `.env` to fall back to normal pages (the
  base `docker-compose.yml` already uses `try`).

## Alternative: single-container template

Ferrex depends on Postgres + Redis. If you prefer Unraid Community Applications,
you can run Ferrex as a single container and point it at separate Postgres/Redis
containers, but Compose remains the most turnkey path.
