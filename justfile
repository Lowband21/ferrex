# This file can be detected and used directly from subfolders
# Useful for keeping in sync with multiple projects/worktrees
# Uses the .env from it's containing folder

set dotenv-path := ".env"
set dotenv-override := true

# Current date

date := shell('date --iso-8601=minutes')

# Persist test output

test_output := '--show-output > logs/test/test_' + date + '.log'

# Filter for cargo json-diagnostic-short output

diagnostic_filter := 'utils/jq/cargo-diagnostic-filter.jq'

# Documentation package manager through Corepack.
# Uses the pnpm version pinned by docs/package.json.

docs_pnpm := "cd docs && corepack pnpm"

# Timestamped log file definitions

warn_file := 'logs/warn/warn_' + date + '.log'
warn_core_file := 'logs/warn/warn_core_' + date + '.log'
warn_server_file := 'logs/warn/warn_server_' + date + '.log'
warn_player_file := 'logs/warn/warn_player_' + date + '.log'
error_file := 'logs/error/error_' + date + '.log'
error_core_file := 'logs/error/error_core_' + date + '.log'
error_server_file := 'logs/error/error_server_' + date + '.log'
error_player_file := 'logs/error/error_player_' + date + '.log'
clippy_file := 'logs/clippy/clippy_' + date + '.log'
clippy_core_file := 'logs/clippy/clippy_core_' + date + '.log'
clippy_server_file := 'logs/clippy/clippy_server_' + date + '.log'
clippy_player_file := 'logs/clippy/clippy_player_' + date + '.log'

# Enable cached sqlx queries to avoid compile time errors without live db connection

export SQLX_OFFLINE := 'true'

#######################################
# Server Configuration and Management #
#######################################

[no-cd]
up *args: ensure-installed
    ferrexctl stack up {{ args }}

[no-cd]
up-nochk *args:
    ferrexctl stack up {{ args }}

[no-cd]
up-noinstall *args:
    cargo run -p ferrexctl --bin ferrexctl -- stack up {{ args }}

[no-cd]
down *args='--clean': ensure-installed
    ferrexctl stack down {{ args }}

[no-cd]
down-nochk *args='--clean':
    ferrexctl stack down {{ args }}

[no-cd]
config *args="--runner host": ensure-installed
    ferrexctl init {{ args }}

[no-cd]
check-config *args:
    ferrexctl check {{ args }}

[no-cd]
logs service="ferrex":
    ferrexctl logs --service {{ service }} --follow

[no-cd]
db-preflight profile="release" wild="auto" *args="":
    DATABASE_URL=$DATABASE_URL_ADMIN ferrexctl db preflight --profile {{ profile }} --wild {{ wild }} {{ args }}

[no-cd]
db-migrate profile="release" wild="auto" *args="":
    DATABASE_URL=$DATABASE_URL_ADMIN ferrexctl db migrate --profile {{ profile }} --wild {{ wild }} {{ args }}

alias shst := show-setup-token

[no-cd]
@show-setup-token *args: ensure-installed ensure-env
    ferrexctl show-token {{ args }}

alias cpst := copy-setup-token

[no-cd]
@copy-setup-token *args: ensure-env
    ferrexctl show-token {{ args }} | wl-copy >/dev/null 2>&1

[no-cd]
rebuild-server profile="release" wild="1":
    ferrexctl stack down --clean || true
    FERREX_BUILD_PROFILE={{ profile }} FERREX_ENABLE_WILD={{ wild }} docker build -f docker/Dockerfile.dev --build-arg BUILD_PROFILE={{ profile }} --build-arg ENABLE_WILD={{ wild }} -t ferrex/server:local .

# The image that people install, with everything in one container
[no-cd]
image:
    nix build .#ferrex-image && ./result | docker load

[no-cd]
@ensure-env env_file=".env":
    if [ ! -f {{ env_file }} ]; then \
        echo "Env missing: {{ env_file }}. Run: just config" >&2; \
        exit 1; \
    fi

[no-cd]
@ensure-installed:
    # Determine if ferrexctl is missing or older than the source tree; reinstall when stale.
    # Temporary until crate is published
    need_build=1; \
    if command -v ferrexctl >/dev/null 2>&1; then \
        bin_path="$(command -v ferrexctl)"; \
        src_mtime=$(find crates/ferrexctl -type f \( -name '*.rs' -o -name 'Cargo.toml' \) -print0 | xargs -0 stat -c %Y | sort -nr | head -n1); \
        bin_mtime=$(stat -c %Y "$bin_path"); \
        if [ "$src_mtime" -le "$bin_mtime" ]; then need_build=0; fi; \
    fi; \
    if [ "$need_build" -eq 1 ]; then \
        echo "Installing/updating ferrexctl from workspace..."; \
        cargo install --path crates/ferrexctl --bin ferrexctl --force >/dev/null 2>&1 || cargo install --path crates/ferrexctl --bin ferrexctl --force; \
    fi

# Manual grey-box init/config validation (requires docker + local resources)
[no-cd]
init-e2e: ensure-installed
    cargo test -p ferrexctl --test init_e2e --jobs 1 -- --ignored # --nocapture

#########################
# Development shortcuts #
#########################

alias c := check
alias cq := check-quiet
alias ca := check-all
alias caq := check-all-quiet
alias start := up
alias stop := down
alias cpq := check-player-nowarn
alias rp := run-player
alias rpd := run-player-dev
alias rpq := run-player-nowarn
alias rpr := run-player-release
alias rs := run-server
alias rsr := run-server-release
alias gs := gstat
alias aqd := android-qa-doctor
alias aqb := android-qa-build
alias aqs := android-qa-start
alias aqi := android-qa-install
alias aql := android-qa-launch
alias aqc := android-qa-check
alias aqv := android-visual-qa
alias aqvs := android-visual-qa-smoke
alias aqvc := android-visual-qa-complete
alias aqcap := android-visual-qa-capture
alias aqva := android-visual-qa-accessibility

[no-cd]
android-qa-doctor *args:
    ./scripts/qa/android-emulator-qa.sh doctor {{ args }}

[no-cd]
android-qa-build:
    ./scripts/qa/android-emulator-qa.sh build

[no-cd]
android-qa-start:
    ./scripts/qa/android-emulator-qa.sh start

[no-cd]
android-qa-install target="all":
    ./scripts/qa/android-emulator-qa.sh install {{ target }}

[no-cd]
android-qa-launch target="all":
    ./scripts/qa/android-emulator-qa.sh launch {{ target }}

[no-cd]
android-qa-check target="all":
    ./scripts/qa/android-emulator-qa.sh check {{ target }}

[no-cd]
android-visual-qa *args:
    ./scripts/qa/android-visual-qa.sh {{ args }}

[no-cd]
android-visual-qa-smoke:
    ./scripts/qa/android-visual-qa.sh gate --mode smoke

[no-cd]
android-visual-qa-complete:
    ./scripts/qa/android-visual-qa.sh gate --mode complete

[no-cd]
android-visual-qa-verify mode="smoke":
    ./scripts/qa/android-visual-qa.sh verify --mode {{ mode }}

[no-cd]
android-visual-qa-capture target="all" scenario="all":
    ./scripts/qa/android-visual-qa.sh capture --target {{ target }} --scenario {{ scenario }}

[no-cd]
android-visual-qa-accessibility target="all" scenario="all":
    ./scripts/qa/android-visual-qa.sh accessibility --target {{ target }} --scenario {{ scenario }}

default:
    @just --list

[no-cd]
dev: check fmt lint
    @echo "✅ All checks passed!"

# Public website
site-build:
    python3 crates/ferrex-site/media.py
    cargo run --locked --quiet -p ferrex-site

site-check: site-build
    cargo test --locked -p ferrex-site
    python3 crates/ferrex-site/check.py

site-preview: site-build
    python3 crates/ferrex-site/preview.py

# Documentation site
docs-install:
    {{ docs_pnpm }} install --frozen-lockfile

docs-dev *args:
    {{ docs_pnpm }} run dev {{ args }}

docs-check:
    {{ docs_pnpm }} run check

docs-build:
    {{ docs_pnpm }} run build

docs-preview *args:
    {{ docs_pnpm }} run preview {{ args }}

# # Check
[no-cd]
check *args="":
    cargo check --workspace {{ args }}

[no-cd]
check-quiet:
    RUSTFLAGS=-Awarnings cargo check --workspace --quiet

[no-cd]
check-all *args="":
    cargo check --workspace --all-targets {{ args }}

[no-cd]
check-all-quiet:
    RUSTFLAGS=-Awarnings cargo check --workspace --all-targets --quiet

[no-cd]
check-player:
    cargo check -p ferrex-player

[no-cd]
check-server:
    cargo check -p ferrex-server

[no-cd]
check-core:
    cargo check -p ferrex-core

[no-cd]
check-player-nowarn:
    RUSTFLAGS=-Awarnings cargo check -p ferrex-player --quiet

[no-cd]
check-server-nowarn:
    RUSTFLAGS=-Awarnings cargo check -p ferrex-server

[no-cd]
check-core-nowarn:
    RUSTFLAGS=-Awarnings cargo check -p ferrex-core

[no-cd]
log-error: prep-logs log-core-error log-server-error log-player-error
    #!/usr/bin/env bash
    set -euo pipefail
    RUSTFLAGS=-Awarnings cargo check --all-targets --workspace --message-format=json-diagnostic-short |
      jq -r -R -f {{ diagnostic_filter }} > {{ error_file }}

[no-cd]
log-core-error: prep-logs
    #!/usr/bin/env bash
    set -euo pipefail
    RUSTFLAGS=-Awarnings cargo check --all-targets --all-features -p ferrex-core -p ferrex-model -p ferrex-contracts --message-format=json-diagnostic-short |
      jq -r -R -f {{ diagnostic_filter }} > {{ error_core_file }}

[no-cd]
log-server-error: prep-logs
    #!/usr/bin/env bash
    set -euo pipefail
    RUSTFLAGS=-Awarnings cargo check --all-targets --all-features -p ferrex-server --message-format=json-diagnostic-short |
      jq -r -R -f {{ diagnostic_filter }} > {{ error_server_file }}

[no-cd]
log-player-error: prep-logs
    #!/usr/bin/env bash
    set -euo pipefail
    RUSTFLAGS=-Awarnings cargo check --all-targets -p ferrex-player --message-format=json-diagnostic-short |
      jq -r -R -f {{ diagnostic_filter }} > {{ error_player_file }}

[no-cd]
log-warn: prep-logs log-core-warn log-server-warn log-player-warn
    #!/usr/bin/env bash
    set -euo pipefail
    cargo check --all-targets --workspace --message-format=json-diagnostic-short |
      jq -r -R -f {{ diagnostic_filter }} > {{ warn_file }}

[no-cd]
log-core-warn: prep-logs
    #!/usr/bin/env bash
    set -euo pipefail
    cargo check --all-targets --all-features -p ferrex-core -p ferrex-model -p ferrex-contracts --message-format=json-diagnostic-short |
      jq -r -R -f {{ diagnostic_filter }} > {{ warn_core_file }}

[no-cd]
log-server-warn: prep-logs
    #!/usr/bin/env bash
    set -euo pipefail
    cargo check --all-targets --all-features -p ferrex-server --message-format=json-diagnostic-short |
      jq -r -R -f {{ diagnostic_filter }} > {{ warn_server_file }}

[no-cd]
log-player-warn: prep-logs
    #!/usr/bin/env bash
    set -euo pipefail
    cargo check --all-targets -p ferrex-player --message-format=json-diagnostic-short |
      jq -r -R -f {{ diagnostic_filter }} > {{ warn_player_file }}

# Test
[no-cd]
test args="" pt_args="":
    DATABASE_URL=$DATABASE_URL_ADMIN RUSTFLAGS=-Awarnings cargo test --workspace --all-targets --no-fail-fast --quiet {{ args }} -- {{ pt_args }}

[no-cd]
log-tests args="" pt_args=test_output: prep-logs
    DATABASE_URL=$DATABASE_URL_ADMIN RUSTFLAGS=-Awarnings cargo test --workspace --all-targets --no-fail-fast {{ args }} -- {{ pt_args }}

# Exercise session logic without a windowing stack, GPU or linked libmpv.
[no-cd]
test-playback:
    cargo test --locked -p ferrex-player-playback --no-default-features

[no-cd]
test-player:
    DATABASE_URL=$DATABASE_URL_ADMIN RUSTFLAGS=-Awarnings cargo test -p ferrex-player --no-fail-fast

[no-cd]
test-server:
    DATABASE_URL=$DATABASE_URL_ADMIN RUSTFLAGS=-Awarnings cargo test -p ferrex-server --no-fail-fast

[no-cd]
test-core:
    DATABASE_URL=$DATABASE_URL_ADMIN RUSTFLAGS=-Awarnings cargo test -p ferrex-core --no-fail-fast

# Format
[no-cd]
fmt:
    cargo fmt --all

[no-cd]
fmt-player:
    cargo fmt -p ferrex-player

[no-cd]
fmt-server:
    cargo fmt -p ferrex-server

[no-cd]
fmt-core:
    cargo fmt -p ferrex-core

# Clippy
[no-cd]
lint:
    cargo clippy --workspace --all-targets

[no-cd]
lint-player:
    cargo clippy --all-targets -p ferrex-player

[no-cd]
log-clippy: prep-logs log-core-clippy log-server-clippy log-player-clippy
    #!/usr/bin/env bash
    set -euo pipefail
    cargo clippy --all-targets --workspace --message-format=json-diagnostic-short |
      jq -r -R -f {{ diagnostic_filter }} > {{ clippy_file }}

[no-cd]
log-core-clippy: prep-logs
    #!/usr/bin/env bash
    set -euo pipefail
    cargo clippy --all-targets --all-features -p ferrex-core -p ferrex-model -p ferrex-contracts --message-format=json-diagnostic-short |
      jq -r -R -f {{ diagnostic_filter }} > {{ clippy_core_file }}

[no-cd]
log-server-clippy: prep-logs
    #!/usr/bin/env bash
    set -euo pipefail
    cargo clippy --all-targets --all-features -p ferrex-server --message-format=json-diagnostic-short |
      jq -r -R -f {{ diagnostic_filter }} > {{ clippy_server_file }}

[no-cd]
log-player-clippy: prep-logs
    #!/usr/bin/env bash
    set -euo pipefail
    cargo clippy --all-targets -p ferrex-player --message-format=json-diagnostic-short |
      jq -r -R -f {{ diagnostic_filter }} > {{ clippy_player_file }}

# Fix
[no-cd]
fix: fmt
    cargo fix --edition-idioms --all-targets --workspace --message-format short
    cargo clippy --fix --all-targets --workspace --message-format short

[no-cd]
fixp package="ferrex-core": fmt
    cargo fix -p {{ package }} --edition-idioms --all-targets --all-features --message-format short
    cargo clippy -p {{ package }} --fix --all-targets --all-features --message-format short

[no-cd]
fix-dirty: fmt
    cargo fix --edition-idioms --all-targets --workspace --message-format short --allow-dirty --allow-staged
    cargo clippy --fix --all-targets --workspace --message-format short --allow-dirty --allow-staged

[no-cd]
fixp-dirty package="ferrex-core": fmt
    cargo fix -p {{ package }} --edition-idioms --all-targets --all-features --message-format short --allow-dirty --allow-staged
    cargo clippy -p {{ package }} --fix --all-targets --all-features --message-format short --allow-dirty --allow-staged

# Validate native linkage and the same compositor used by the player package.
[no-cd]
check-player-native:
    python3 "{{justfile_directory()}}/scripts/dev/player-cargo.py" check -p ferrex-player

# Run
[no-cd]
run-player-dev PROFILE="dev":
    python3 "{{justfile_directory()}}/scripts/dev/player-cargo.py" run -p ferrex-player --profile {{ PROFILE }}

[no-cd]
run-player PROFILE="priority":
    python3 "{{justfile_directory()}}/scripts/dev/player-cargo.py" run -p ferrex-player --profile {{ PROFILE }}

[no-cd]
run-player-nowarn PROFILE="priority":
    RUSTFLAGS=-Awarnings python3 "{{justfile_directory()}}/scripts/dev/player-cargo.py" run -p ferrex-player --profile {{ PROFILE }}

[no-cd]
run-player-release:
    python3 "{{justfile_directory()}}/scripts/dev/player-cargo.py" run -p ferrex-player --release

[no-cd]
run-player-demo PROFILE="release":
    python3 "{{justfile_directory()}}/scripts/dev/player-cargo.py" run -p ferrex-player --profile {{ PROFILE }} --features demo -- --demo

# Screenshot capture shortcuts write disposable artifacts under target/ui-screenshots by default.
[no-cd]
screenshot-list:
    cargo run -p ferrex-player --profile priority -- screenshot list

[no-cd]
screenshot *args:
    cargo run -p ferrex-player --profile priority -- screenshot {{ args }}

[no-cd]
screenshot-desktop-720 output="target/ui-screenshots/desktop-library-1280x720.png":
    cargo run -p ferrex-player --profile priority -- screenshot --preset DesktopLibraryHome --viewport 1280x720 --scale-factor 1 --mode Immediate --settle-ms 200 --output {{ output }}

[no-cd]
screenshot-first-run-900 output="target/ui-screenshots/first-run-1280x900.png":
    cargo run -p ferrex-player --profile priority -- screenshot --preset FirstRunAuth --viewport 1280x900 --scale-factor 1 --mode Patient --settle-ms 200 --output {{ output }}

[no-cd]
screenshot-tv-1080 output="target/ui-screenshots/tenfoot-home-1920x1080.png":
    cargo run -p ferrex-player --profile priority -- screenshot --preset TenFootHome --viewport 1920x1080 --scale-factor 1 --mode Immediate --settle-ms 200 --output {{ output }}

[no-cd]
screenshot-tv-800p output="target/ui-screenshots/tenfoot-home-1280x800.png":
    cargo run -p ferrex-player --profile priority -- screenshot --preset TenFootHome --viewport 1280x800 --scale-factor 1 --mode Immediate --settle-ms 200 --output {{ output }}

[no-cd]
run-server:
    cargo run -p ferrex-server

[no-cd]
run-server-release:
    cargo run --release -p ferrex-server

[no-cd]
run-server-demo:
    cargo run --release -p ferrex-server --features demo -- --demo

# sqlx
[no-cd]
sqlx-dynamic-guard:
    @echo "Checking for dynamic SQLx calls outside approved admin/DDL exceptions..."
    ./scripts/check-sqlx-dynamic-guard.py

[no-cd]
sqlx-dynamic-guard-self-test:
    @echo "Running SQLx dynamic guard fixture tests..."
    ./scripts/check-sqlx-dynamic-guard.py --self-test

[no-cd]
sqlx-enforcement: sqlx-dynamic-guard sqlx-db-prepare-check
    @echo "✅ SQLx dynamic guard and offline prepare check passed."

[no-cd]
sqlx-db *args:
    ./scripts/dev/sqlx-db.sh {{ args }}

[no-cd]
sqlx-db-start:
    ./scripts/dev/sqlx-db.sh start

[no-cd]
sqlx-db-status:
    ./scripts/dev/sqlx-db.sh status

[no-cd]
sqlx-db-migrate:
    ./scripts/dev/sqlx-db.sh migrate

[no-cd]
sqlx-db-prepare:
    ./scripts/dev/sqlx-db.sh prepare

[no-cd]
sqlx-db-prepare-check:
    ./scripts/dev/sqlx-db.sh prepare-check

[no-cd]
sqlx-db-stop:
    ./scripts/dev/sqlx-db.sh stop

[no-cd]
sqlx-db-reset:
    ./scripts/dev/sqlx-db.sh reset

[no-cd]
sqlx-db-destroy:
    ./scripts/dev/sqlx-db.sh destroy

[no-cd]
prepare $SQLX_OFFLINE="false":
    DATABASE_URL=$DATABASE_URL_ADMIN cargo sqlx prepare --workspace -- --workspace --exclude 'ferrex-player*' --all-features --all-targets

[confirm]
[no-cd]
migrate:
    cd crates/ferrex-core &&  DATABASE_URL=$DATABASE_URL_ADMIN cargo sqlx migrate run

[no-cd]
reset:
    cd crates/ferrex-core && DATABASE_URL=$DATABASE_URL_ADMIN cargo sqlx database reset

[no-cd]
reset-demo:
    cd crates/ferrex-core && DATABASE_URL="postgresql://${DATABASE_ADMIN_USER}:${DATABASE_ADMIN_PASSWORD}@${DATABASE_HOST}:${DATABASE_PORT}/${DEMO_DATABASE_NAME}" cargo sqlx database reset

# Git
[no-cd]
gstat:
    git status

wtadd relative-path branch:
    git worktree add ./{{ relative-path }} -b {{ branch }}
    cp -r ./.cargo ./.env ./{{ relative-path }}

[no-cd]
@prep-logs:
    mkdir -p logs/test
    mkdir -p logs/warn
    mkdir -p logs/error
    mkdir -p logs/clippy

[no-cd]
@log: log-warn log-clippy
    echo "Log files saved to logs/"

##########################
# Compilation benchmarking
##########################

set shell := ["bash", "-eu", "-o", "pipefail", "-c"]

INCR_FILE := "crates/ferrex-core/src/lib.rs"
LEAF_FILE := "crates/ferrex-player/src/main.rs"
RESULTS_DIR := "docs/bench_results"
BASE := "env -u RUSTFLAGS -u CARGO_ENCODED_RUSTFLAGS -u RUSTC_WRAPPER \
    -u CARGO_PROFILE_RELEASE_INCREMENTAL"
OPT_BASE := "-u CARGO_PROFILE_RELEASE_OPT_LEVEL -u CARGO_PROFILE_DEBUG_OPT_LEVEL"
WILD := "RUSTFLAGS='-Clinker=clang -Clink-args=--ld-path=wild'"
INCR := "CARGO_PROFILE_RELEASE_INCREMENTAL=true"
CRANELIFT := "CARGO_PROFILE_DEV_CODEGEN_BACKEND=cranelift"

[no-cd]
bench_linkers PROFILE="release":
    mkdir -p {{ RESULTS_DIR }}
    # Benchmarking linkers
    @hyperfine --warmup 1 --prepare "cargo clean" --min-runs 3 --export-json {{ RESULTS_DIR }}/linkers_{{ PROFILE }}.json \
        --reference "{{ BASE }} cargo build --{{ PROFILE }}" \
        "{{ BASE }} {{ WILD }} cargo build --{{ PROFILE }}" \
        "{{ BASE }} mold -run cargo build --{{ PROFILE }}"

[no-cd]
bench_linkers_incr PROFILE="release" FILE=INCR_FILE JOBS="0":
    mkdir -p {{ RESULTS_DIR }}
    # Benchmarking linkers with incremental changes
    @hyperfine \
      --warmup 1 --min-runs 3 --export-json {{ RESULTS_DIR }}/linkers_incr_{{ PROFILE }}.json \
      --prepare "{{ BASE }} {{ INCR }} cargo build --profile {{ PROFILE }} && touch {{ FILE }}" \
        --reference "{{ BASE }} {{ INCR }} cargo build --profile {{ PROFILE }} -j{{ JOBS }}" \
      --prepare "{{ BASE }} {{ INCR }} {{ WILD }} cargo build --profile {{ PROFILE }} && touch {{ FILE }}" \
        "{{ BASE }} {{ INCR }} {{ WILD }} cargo build --profile {{ PROFILE }} -j{{ JOBS }}" \
      --prepare "{{ BASE }} {{ INCR }} mold -run cargo build --profile {{ PROFILE }} && touch {{ FILE }}" \
        "{{ BASE }} {{ INCR }} mold -run cargo build --profile {{ PROFILE }} -j{{ JOBS }}"

[no-cd]
bench_opt PROFILE="release":
    mkdir -p {{ RESULTS_DIR }}
    # Benchmarking opt levels
    hyperfine --prepare "cargo clean" --warmup 1 \
      --runs 3 --export-json {{ RESULTS_DIR }}/opt_{{ PROFILE }}.json \
        --reference "cargo build --profile {{ PROFILE }}" \
        "{{ BASE }} {{ OPT_BASE }} CARGO_PROFILE_DEV_OPT_LEVEL=0 CARGO_PROFILE_RELEASE_OPT_LEVEL=0 \
          cargo build --profile {{ PROFILE }}" \
        "{{ BASE }} {{ OPT_BASE }} CARGO_PROFILE_DEV_OPT_LEVEL=1 CARGO_PROFILE_RELEASE_OPT_LEVEL=1 \
          cargo build --profile {{ PROFILE }}" \
        "{{ BASE }} {{ OPT_BASE }} CARGO_PROFILE_DEV_OPT_LEVEL=2 CARGO_PROFILE_RELEASE_OPT_LEVEL=2 \
          cargo build --profile {{ PROFILE }}" \
        "{{ BASE }} {{ OPT_BASE }} CARGO_PROFILE_DEV_OPT_LEVEL=3 CARGO_PROFILE_RELEASE_OPT_LEVEL=3 \
          cargo build --profile {{ PROFILE }}" \
        "{{ BASE }} {{ OPT_BASE }} CARGO_PROFILE_DEV_OPT_LEVEL=s CARGO_PROFILE_RELEASE_OPT_LEVEL=s \
          cargo build --profile {{ PROFILE }}" \
        "{{ BASE }} {{ OPT_BASE }} CARGO_PROFILE_DEV_OPT_LEVEL=z CARGO_PROFILE_RELEASE_OPT_LEVEL=z \
          cargo build --profile {{ PROFILE }}"

[no-cd]
bench_opt_incr PROFILE="release" FILE=INCR_FILE:
    mkdir -p {{ RESULTS_DIR }}
    # Benchmarking opt levels with incremental changes
    @hyperfine --setup "cargo build --profile {{ PROFILE }}" --prepare "touch {{ FILE }}" \
      --warmup 1 --runs 3 --export-json {{ RESULTS_DIR }}/opt_incr_{{ PROFILE }}.json \
        --reference "cargo build --profile {{ PROFILE }}" \
        "{{ BASE }} {{ OPT_BASE }} CARGO_PROFILE_DEV_OPT_LEVEL=0 CARGO_PROFILE_RELEASE_OPT_LEVEL=0 \
          cargo build --profile {{ PROFILE }}" \
        "{{ BASE }} {{ OPT_BASE }} CARGO_PROFILE_DEV_OPT_LEVEL=1 CARGO_PROFILE_RELEASE_OPT_LEVEL=1 \
          cargo build --profile {{ PROFILE }}" \
        "{{ BASE }} {{ OPT_BASE }} CARGO_PROFILE_DEV_OPT_LEVEL=2 CARGO_PROFILE_RELEASE_OPT_LEVEL=2 \
          cargo build --profile {{ PROFILE }}" \
        "{{ BASE }} {{ OPT_BASE }} CARGO_PROFILE_DEV_OPT_LEVEL=3 CARGO_PROFILE_RELEASE_OPT_LEVEL=3 \
          cargo build --profile {{ PROFILE }}" \
        "{{ BASE }} {{ OPT_BASE }} CARGO_PROFILE_DEV_OPT_LEVEL=s CARGO_PROFILE_RELEASE_OPT_LEVEL=s \
          cargo build --profile {{ PROFILE }}" \
        "{{ BASE }} {{ OPT_BASE }} CARGO_PROFILE_DEV_OPT_LEVEL=z CARGO_PROFILE_RELEASE_OPT_LEVEL=z \
          cargo build --profile {{ PROFILE }}"

[no-cd]
bench_caching PROFILE="release":
    mkdir -p {{ RESULTS_DIR }}
    # Benchmarking with vs without sccaching
    @hyperfine --setup "{{ BASE }} cargo build --profile {{ PROFILE }}" --prepare "cargo clean" --warmup 1 \
      --runs 3 --export-json {{ RESULTS_DIR }}/caching_{{ PROFILE }}.json \
        "{{ BASE }} {{ WILD }} cargo build --profile {{ PROFILE }}" \
        "{{ BASE }} {{ WILD }} RUSTC_WRAPPER=sccache cargo build --profile {{ PROFILE }}"

[no-cd]
bench-caching-incr PROFILE="release" FILE=INCR_FILE:
    mkdir -p {{ RESULTS_DIR }}
    # Benchmarking with vs without sccaching after incremental changes
    @hyperfine --setup "{{ BASE }} {{ WILD }} cargo build --profile {{ PROFILE }}" --prepare "touch {{ FILE }}" --warmup 1 \
      --runs 3 --export-json {{ RESULTS_DIR }}/caching_incr_{{ PROFILE }}.json \
        "{{ BASE }} {{ WILD }} cargo build --profile {{ PROFILE }}" \ "{{ BASE }} {{ WILD }} RUSTC_WRAPPER=sccache cargo build --profile {{ PROFILE }}"

[no-cd]
bench-commands:
    mkdir -p {{ RESULTS_DIR }}
    hyperfine --prepare 'cargo clean' --runs 3 --export-json {{ RESULTS_DIR }}/commands_dev.json \
        "cargo check" \
        "cargo build" \
        "cargo test --no-run"

# Packaging
[no-cd]
package-windows target="x86_64-pc-windows-gnullvm" profile="release" mpv_root="" out_dir=".":
    # The windows-cross shell supplies FERREX_WINDOWS_LIBMPV and the target DLLs.
    ferrexctl package windows --target {{ target }} --profile {{ profile }} {{ if mpv_root == "" { "" } else { "--mpv-root=" + quote(mpv_root) } }} --out {{ quote(out_dir) }}

[no-cd]
package-windows-msvc profile="release" mpv_root="" out_dir=".":
    ferrexctl package windows --target x86_64-pc-windows-msvc --profile {{ profile }} {{ if mpv_root == "" { "" } else { "--mpv-root=" + quote(mpv_root) } }} --out {{ quote(out_dir) }}

[no-cd]
release-workspace version:
    ferrexctl package release --version {{ version }}

[no-cd]
release-init version:
    ferrexctl package release-init {{ version }}
