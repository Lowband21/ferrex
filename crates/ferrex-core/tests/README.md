# Ferrex core tests

Use [a development shell](https://docs.ferrexmedia.org/developer/) from the repository root. The scanner test kit uses temporary directories, in-memory events and fake providers.

```sh
SQLX_OFFLINE=true cargo test --locked -p ferrex-core --test scanner_runtime_testkit
SQLX_OFFLINE=true cargo test --locked -p ferrex-core --lib domain::scan::actors::library::tests
```

## Database tests

The SQLx test harness creates databases and applies `ferrex_core::MIGRATOR`. Give it a [disposable PostgreSQL instance](https://docs.ferrexmedia.org/developer/sqlx-postgres-workflow/) where the test role can create and drop databases. `SQLX_OFFLINE=true` controls compile-time query checks. Runtime tests still connect to PostgreSQL.

```bash
just sqlx-db-migrate
(
  source .env.sqlx
  export DATABASE_URL="$DATABASE_URL_ADMIN" SQLX_OFFLINE=true
  cargo test --locked -p ferrex-core --lib
  cargo test --locked -p ferrex-core --test semantic_discovery
  cargo test --locked -p ferrex-core --features test-utils --test collection_repository --test collection_authoring_repository
)
just sqlx-db-stop
```

For a focused scanner change, see the [runtime](../src/domain/scan/orchestration/runtime/README.md), [behavior covered by tests](../src/domain/scan/orchestration/BOUNDARY_CONTRACTS.md) and [server regressions](../../ferrex-server/tests/README.md). Check each test's prerequisites before enabling ignored cases.
