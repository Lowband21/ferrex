#!/usr/bin/env bash
# Runs against a disposable sqlx test database. Pass the administrator URL
# created by scripts/dev/sqlx-db.sh in DATABASE_URL_ADMIN.
set -euo pipefail
cd "$(dirname "$0")/../.."
: "${DATABASE_URL_ADMIN:?source .env.sqlx from the disposable development database}"
export SQLX_OFFLINE=true
desktop=$(
    cargo test --locked -p ferrex-player-ui --features mpv --lib --no-run \
        --message-format=json-render-diagnostics |
        python3 -c '
import json, sys
paths = [msg["executable"] for line in sys.stdin if
         (msg := json.loads(line)).get("reason") == "compiler-artifact"
         and msg["target"]["name"] == "ferrex_player_ui" and msg["executable"]]
if len(paths) != 1:
    sys.exit("Expected exactly one desktop test executable")
print(paths[0])'
)
FERREX_STORY_TRIAL="$desktop" DATABASE_URL="$DATABASE_URL_ADMIN" \
    cargo test --locked -p ferrex-server --test story_navigation \
        -- --ignored story_desktop_trial --test-threads=1 --nocapture
