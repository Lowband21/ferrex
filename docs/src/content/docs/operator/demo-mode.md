---
title: Try a demo library
description: Run an isolated development server with synthetic library entries and a demo administrator.
sidebar:
  order: 12
  label: Demo mode
---

Demo mode is for testing library browsing and administration. Ferrex fetches metadata from TMDB and creates empty files. To test playback, [add real test media](/operator/libraries/) on a separate server.

## Prepare a disposable instance

Use the [server development shell](/developer/#run-the-server) and a separate PostgreSQL instance. Keep the demo on this machine because it creates an administrator with a known password.

1. On the test PostgreSQL instance, create a database named `ferrex_demo` owned by your test role. Set `DATABASE_URL` to a regular connection URL for a **different** database on that instance, with the database name in the URL path. Ferrex substitutes `ferrex_demo` for that name at startup. Use `DEMO_DATABASE_NAME` to select another pre-created demo database.
2. Export `TMDB_API_KEY` in your shell. Use `FERREX_DEMO_USERNAME` and `FERREX_DEMO_PASSWORD` to change the default credentials before first use.
3. Run the following from the repository root. Use an empty directory for the synthetic media.

```sh
export FERREX_CONFIG_DIR="$(mktemp -d)"
export FERREX_DEMO_ROOT="$FERREX_CONFIG_DIR/demo-media"
FERREX_ENV_FILE=/dev/null SQLX_OFFLINE=true cargo run --locked -p ferrex-server --features demo -- --demo --host 127.0.0.1
```

Start `just run-player-demo` in the [player shell](/developer/#run-the-desktop-player). Connect to `http://127.0.0.1:3000`. The default account is `demo` with password `demodemo`. Check that the generated libraries appear.

## Adjust the sample

Set `FERREX_DEMO_MOVIE_COUNT` and `FERREX_DEMO_SERIES_COUNT` before seeding. See the [demo options](https://github.com/Lowband21/ferrex/blob/main/crates/ferrex-core/src/domain/demo/config.rs) for other controls. Demo settings live in the `demo` subfolder of the server folder.

Administrators can also change the size later. Open the **Demo** page at the end of the settings in the player that `just run-player-demo` starts.

Administrators can inspect `GET /api/v1/admin/demo/status`. The `POST` actions at `/api/v1/admin/demo/resize` and `/api/v1/admin/demo/reset` change the generated library. Keep personal files out of the demo root.
