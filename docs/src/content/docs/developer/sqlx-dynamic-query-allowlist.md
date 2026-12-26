---
title: SQLx query policy
description: Check application queries at compile time and document exceptions for PostgreSQL administration.
sidebar:
  order: 6
---

Use SQLx macros such as `query!`, `query_as!`, `query_scalar!` and `query_file!` for application reads and writes. Bind values as parameters. After changing a query, [regenerate and check the offline metadata](/developer/sqlx-postgres-workflow/#change-a-query-or-migration).

## Exceptions

The [guard](https://github.com/Lowband21/ferrex/blob/main/scripts/check-sqlx-dynamic-guard.py) rejects dynamic SQLx calls in production code outside the [allowlist](https://github.com/Lowband21/ferrex/blob/main/scripts/sqlx-dynamic-allowlist.toml). Its exceptions cover PostgreSQL administration statements that cannot be prepared, including session `SET` and server `ALTER SYSTEM` tuning.

For a new administrative exception, explain why a macro cannot express the statement. Record its file, SQLx symbol, reason, reviewer and scope in the allowlist. Temporary exceptions need an `expires` date in `YYYY-MM-DD` form. Remove stale entries.

## Verify

Run `just sqlx-dynamic-guard` for changes to Rust database code or migrations. It also checks for gaps in migration numbers. If you change the guard, run `just sqlx-dynamic-guard-self-test`. Use `just sqlx-enforcement` for the combined guard and offline metadata check.
