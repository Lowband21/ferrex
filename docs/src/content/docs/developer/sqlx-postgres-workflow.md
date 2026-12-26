---
title: Use a development database
description: Start PostgreSQL for SQLx tests, apply migrations and refresh checked-in query metadata in one checkout.
sidebar:
  order: 5
  label: SQLx database
---

Use these commands for Rust tests and schema changes. For a running server see [Run the server](/developer/#run-the-server).

[sqlx-db.sh](https://github.com/Lowband21/ferrex/blob/main/scripts/dev/sqlx-db.sh) keeps a disposable PostgreSQL cluster for each checkout. It connects over a local Unix socket and writes connection variables to `.env.sqlx`. Begin in a clean shell without database URLs or a deployment `.env`. The script refuses unrelated URLs.

## Run database tests

From the repository root, use `nix develop .#server` or `nix develop .#ferrex-player`. Both provide PostgreSQL and `sqlx-cli`.

```bash
just sqlx-db-migrate
(
  source .env.sqlx
  SQLX_OFFLINE=true DATABASE_URL="$DATABASE_URL_ADMIN" cargo test --locked -p ferrex-core --lib
)
just sqlx-db-stop
```

`migrate` starts the cluster and applies migrations. The admin connection lets `#[sqlx::test]` create a database per test. The subshell keeps that connection out of later server runs. For an ordinary application connection use `DATABASE_URL` from the same file.

## Change a query or migration

1. Use [compile-checked queries](/developer/sqlx-dynamic-query-allowlist/). For schema changes, take the next consecutive number in [migrations](https://github.com/Lowband21/ferrex/tree/main/crates/ferrex-core/migrations). Recheck it before merging. Leave applied migrations intact.
2. Run `just sqlx-db-prepare`. It migrates the database and regenerates `.sqlx/`. Review the changed query files and commit them with the code.
3. Run `just sqlx-enforcement`. It checks the dynamic SQL policy and verifies the offline metadata. Run the affected tests as well.
4. Stop the cluster with `just sqlx-db-stop`.

## Manage local state

- `just sqlx-db-status` shows the state directory, socket and environment file.
- `just sqlx-db-start` starts or reuses the cluster without applying migrations.
- `just sqlx-db-prepare-check` checks metadata offline.
- **Both of the following discard local test data.** `just sqlx-db-reset` creates a fresh migrated cluster. `just sqlx-db-destroy` removes this checkout's cluster and `.env.sqlx`.
