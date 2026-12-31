#!/usr/bin/env bash
# Exercise the recorder with synthetic, loopback-only services and private
# storage. Never migrate, reset or read an existing Ferrex database.
set -euo pipefail
cd "$(dirname "$0")/../.."
for tool in pg_ctl initdb ffmpeg ffprobe cargo; do
    command -v "$tool" >/dev/null || { echo "Missing $tool" >&2; exit 1; }
done
unset DATABASE_URL DATABASE_URL_ADMIN SQLX_OFFLINE
FERREX_SQLX_DB_STATE_DIR="$(mktemp -d /tmp/ferrex-live.XXXXXXXX)"
export FERREX_SQLX_DB_STATE_DIR
export FERREX_SQLX_DB_ENV_FILE="$FERREX_SQLX_DB_STATE_DIR/test.env"
trap 'bash scripts/dev/sqlx-db.sh destroy' EXIT
bash scripts/dev/sqlx-db.sh start
# shellcheck disable=SC1090
source "$FERREX_SQLX_DB_ENV_FILE"
export DATABASE_URL="$DATABASE_URL_ADMIN" SQLX_OFFLINE=true
result=0
cargo test --locked -p ferrex-api-types --lib broadcast:: || result=1
cargo test --locked -p ferrex-server --lib infra::broadcast -- --include-ignored || result=1
cargo test --locked -p ferrex-server --test keep -- --include-ignored broadcast_ every_column_is_kept_or_left_out_on_purpose || result=1
cargo test --locked -p ferrex-server --test start_over -- a_new_scan_starts_from_nothing || result=1
cargo test --locked -p ferrex-server --test backup_restore -- starting_from_nothing_ broadcast_ || result=1
cargo test --locked -p ferrex-server --test device_auth_contract -- pin_login_profiles_lockout_and_revoked_fallback || result=1
# Each router test starts its own migrated database. Bound simultaneous
# setup so a large build host cannot exhaust the shared SQLx test pool.
cargo test --locked -p ferrex-server --test broadcast_routes -- --ignored --test-threads=3 || result=1
exit "$result"
