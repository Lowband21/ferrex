# Ferrex server tests

Run these commands at the repository root in `nix develop .#server`. See [core tests](../../ferrex-core/tests/README.md) for the scanner test kit.

## Server and browser tests

On Linux with KVM, run a [NixOS test](../../../nix/trial/) in a virtual machine from the repository root.

| Command | What it exercises |
| --- | --- |
| `nix build .#ferrex-server-trial` | First account, settings, rebuild and database recovery with and without a backup |
| `nix build .#ferrex-server-faults` | Disk, job and media failures, console warnings and webhook notifications |
| `nix build .#ferrex-server-programs` | Importers, folder mapping and webhooks |
| `nix build .#ferrex-server-browser` | Browser setup and administration with screenshots |

For an [installation guide](../../../nix/trial/guides/), use `nix build .#ferrex-guide-compose` or replace `compose` with `nixos`, `synology`, `truenas` or `unraid`.

## Scanner regressions

```sh
SQLX_OFFLINE=true cargo test --locked -p ferrex-server --lib infra::scan::scan_manager::tests
SQLX_OFFLINE=true cargo test --locked -p ferrex-server --test scan_completion_regression -- --test-threads=1
```

`scan_completion_regression` starts its own temporary PostgreSQL server with `initdb` and `postgres`. For the following tests, use the admin connection from the [disposable SQLx database](https://docs.ferrexmedia.org/developer/sqlx-postgres-workflow/) to create per-test databases.

```bash
just sqlx-db-migrate
(
  source .env.sqlx
  export DATABASE_URL="$DATABASE_URL_ADMIN" SQLX_OFFLINE=true
  cargo test --locked -p ferrex-server --test scan_lifecycle -- --test-threads=1
  cargo test --locked -p ferrex-server --test mobile_media_flatbuffers series_bundle_finalization_emits_once_and_feeds_sync_fetch -- --test-threads=1
)
just sqlx-db-stop
```

These cover the scan lifecycle and series bundle finalization. For queue and recovery tests, see the [scanner contracts](../../ferrex-core/src/domain/scan/orchestration/BOUNDARY_CONTRACTS.md).

## Ignored fixtures

Run individual fixtures by name after reading their setup instructions. Some start long-lived services.

- [Image prewarming](image_card_prewarm_routes.rs) uses a process-wide subscriber. Run `manifest_and_blob_statement_counts_do_not_scale_with_keys` alone with `--test-threads=1`.
- [Lab](lab_routes.rs) requires an isolated database and `LAB_BROWSER_READY_FILE`. The `lab_browser_fixture` runs until `<ready-file>.stop` exists.
- [Native playback](native_playback_qa.rs) requires an owned directory with mode `0700` and generated media. Set `FERREX_NATIVE_PLAYBACK_QA_ROOT` for `native_playback_qa_server`.
