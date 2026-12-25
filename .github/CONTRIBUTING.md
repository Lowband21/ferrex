# Contributing to Ferrex

Thanks for your interest in improving Ferrex! This document explains how to get set up, how we work, and what we expect in pull requests so contributions are smooth and productive.

Ferrex is a Rust workspace with several crates (server, player, core, models, contracts). We value focused changes, clear communication, and a fast feedback loop.

## Quick Expectations

- Be considerate and constructive. We follow the spirit of the Contributor Covenant (see “Code of Conduct”).
- Prefer signed commits (GPG or SSH). If you enable the local hooks in `.githooks`, unsigned commits may be rejected by the pre-push checks.
- Contributions are under MIT OR Apache‑2.0. See “License of Contributions”.
- Report security issues privately. See `SECURITY.md`.

## Ways to Contribute

1. File an issue to report a bug or discuss a feature.
2. Open a discussion for design questions or larger proposals.
3. Submit a pull request for a focused improvement.

For substantial changes, please open an issue or discussion first so we can align on approach.

## Local Setup

Prerequisites:

- Rust toolchain (stable, `rustc 1.91+`, edition 2024)
- just (command runner): https://github.com/casey/just
- Docker + Docker Compose (for the database and the full stack)
- pre-commit (to run tracked git hooks)
- Node.js `>=22.12.0` with Corepack, or the Nix dev shell, for documentation work

Recommended tool installs:

```bash
cargo install just # or: your preferred/system package manager
rustup component add rustfmt clippy
pipx install pre-commit   # or: pip install --user pre-commit

# Tools used by hooks and checks
cargo install sqlx-cli       # for SQLx prepare/check (included in Nix dev shells)
cargo install cargo-deny     # for license/advisory checks
```

Enable the repository’s tracked hooks so `pre-commit` and `pre-push` run automatically:

```bash
git config core.hooksPath .githooks
pre-commit run --all-files   # optional warmup
```

## Running the Project

Generate configuration and start the local stack (Postgres and the server):

```bash
# from repo root
just config      # interactive generator for .env in project root
just start            # boots the database + ferrex-server
```

Common development tasks:

```bash
just run-server       # run server (debug)
just test-playback        # run headless session and input tests
just check-player-native  # check embedded mpv and the patched compositor
just run-player           # run the player with the compositor
just fmt              # format
just lint             # clippy (workspace)
just test             # tests (workspace)
```

You can also use plain cargo:

```bash
cargo fmt --all
cargo clippy --locked --workspace --all-targets -- -W warnings
cargo test --locked --workspace --all-targets --no-fail-fast
```

For player crate graph or UI/domain extraction changes, also run:

```bash
./scripts/check-player-crate-boundaries.sh
./scripts/check-native-mpv-boundaries.sh
cargo test -p ferrex-player-app --test ui_end_to_end
```

## Documentation Site

The Starlight documentation app lives under `docs/`. The Nix `.#server` and `.#ferrex-player` dev shells include Node.js 24 and Corepack; Corepack selects the PNPM version pinned in `docs/package.json`.

```bash
nix develop .#server
just docs-install
just docs-check      # astro check
just docs-build      # static build (links are not validated)
just docs-dev        # local authoring server
just docs-preview    # preview docs/dist after a build
```

Without Nix, install Node.js `>=22.12.0` with Corepack and use the documented `corepack pnpm --dir docs ...` commands in [`docs/README.md`](../docs/README.md). No link validation is configured, locally or in CI; manually review internal links and external URLs when adding or changing them.

## Database and SQLx

Migrations under `crates/ferrex-core/migrations/` that are on `main` are frozen. Add a new one with the next free number; never edit, renumber or remove an old one.

Parts of the codebase use SQLx with offline metadata under `./.sqlx/`. Non-test repository/business queries must use compile-checked SQLx macros; dynamic SQLx APIs are allowed only for reviewed non-preparable admin/DDL exceptions in [`scripts/sqlx-dynamic-allowlist.toml`](../scripts/sqlx-dynamic-allowlist.toml). See the [SQLx dynamic query policy](https://ferrexmedia.org/developer/sqlx-dynamic-query-allowlist/) for the policy and exception process.

Prefer the [disposable per-worktree PostgreSQL workflow](https://ferrexmedia.org/developer/sqlx-postgres-workflow/) when preparing or checking SQLx metadata; it uses Nix-provided PostgreSQL with `pg_uuidv7`, Unix sockets, no passwords, and no `.env`/production URL dependency.

```bash
nix develop .#server
./scripts/dev/sqlx-db.sh start          # or: just sqlx-db-start
./scripts/dev/sqlx-db.sh migrate        # or: just sqlx-db-migrate
./scripts/dev/sqlx-db.sh prepare        # regenerate .sqlx cache (or: just sqlx-db-prepare)
./scripts/dev/sqlx-db.sh prepare-check  # offline cache check (or: just sqlx-db-prepare-check)
./scripts/dev/sqlx-db.sh stop           # or: just sqlx-db-stop
./scripts/dev/sqlx-db.sh destroy        # or: just sqlx-db-destroy
```

Use `./scripts/dev/sqlx-db.sh reset` to recreate an empty migrated database for the current worktree. The script writes `.env.sqlx` with safe local `DATABASE_URL` and `DATABASE_URL_ADMIN` values for manual commands.

Before pushing database/query changes, run:

```bash
just sqlx-enforcement
```

That composite target runs the dynamic SQLx guard and the offline SQLx prepare/cache check.

## Git Hooks (pre-commit)

We keep fast checks in `pre-commit` and heavier checks in `pre-push`. After enabling hooks (`git config core.hooksPath .githooks`):

- Pre-commit (quick):
  - Trailing whitespace / EOF / line endings
  - YAML / TOML / JSON syntax checks
  - Private key and case-conflict detection
  - Shell formatting (shfmt) and lint (shellcheck)
  - rustfmt (check)

- Pre-push (heavier):
  - cargo clippy (workspace, all targets, default features)
  - SQLx dynamic-query guard (`./scripts/check-sqlx-dynamic-guard.py`)
  - SQLx offline prepare/cache check (`./scripts/dev/sqlx-db.sh prepare-check`)
  - cargo-deny (per `deny.toml`)
  - hadolint (Dockerfiles)

Manual runs:

```bash
pre-commit run --all-files --verbose
pre-commit run --hook-stage pre-push --all-files --verbose
```

Keep hooks fresh:

```bash
pre-commit autoupdate
pre-commit migrate-config   # when prompted by pre-commit
```

## Development Guidelines

- Keep PRs scoped and reviewable. Prefer a series of small changes over one large one.
- Add or update tests when behavior changes or new behavior is introduced.
- Run formatting, linting, and tests locally before pushing.
- Update documentation (README, comments) when public behavior or workflows change.
- Avoid unrelated refactors in the same PR unless they’re mechanical and low-risk.

## Pull Requests

Please include:

- Motivation and context for the change (link related issues/discussions).
- Summary of the approach and any trade-offs.
- Test coverage or a manual test plan.
- Notes on migration or operational impact (if any).

CI builds on Linux/macOS/Windows. Linux/macOS run `fmt`, `audit`, `deny`, `clippy`, and builds/doctests; Windows focuses on building the player (fmt/clippy/build).

## Dependency Updates

Dependabot maintains third‑party dependencies with small, predictable batches.

- Schedule: weekly on Mondays at 04:00 UTC.
- Scope: Cargo workspace, GitHub Actions, the Starlight docs package under `docs/`, and Dockerfiles under `docker/`.
- Grouping:
  - Cargo: one PR for all patch updates, one for all minor updates (majors are separate).
  - Actions/Docs/Docker: one PR grouping patch + minor updates per ecosystem.
- Labels: `dependencies`. Reviewer: `@Lowband21`.

Review/merge guidelines:

- Let CI run. For Cargo updates, ensure `cargo build`, `cargo deny`, and `cargo audit` pass.
- Skim release notes for non‑trivial changes or transitive advisory fixes.
- Prefer squash merge with the generated title. Keep one PR per group for a clean history.

If a dependency needs to be pinned or ignored, propose a change to `.github/dependabot.yml` with rationale.

## License of Contributions

Unless you explicitly state otherwise, any contribution intentionally submitted for inclusion in Ferrex by you shall be dual-licensed under MIT or Apache‑2.0, at your option, without additional terms or conditions. See `LICENSE-MIT` and `LICENSE-APACHE`.

## Code of Conduct

We strive to provide a welcoming, harassment‑free experience for everyone. Please read and follow our local Code of Conduct:

`.github/CODE_OF_CONDUCT.md`

If you experience or witness unacceptable behavior, contact ferrex@lowband.me.

## Security

Please report security issues privately as described in `SECURITY.md`. Do not create public issues for vulnerabilities.

## Governance

Ferrex is currently maintained by a single maintainer (Grayson Hieb) on a best‑effort basis. As the project grows, we may evolve governance and invite additional maintainers.

- For large or controversial changes, open an issue or discussion first.
- Response times may vary based on availability.
- Final decisions on scope and release readiness rest with the maintainer.

## Trademarks

“Ferrex” is a trademark of Grayson Hieb. Use of the name or any logos must not imply endorsement or affiliation. See `TRADEMARKS.md` for guidance.

---

Thank you again for contributing! If anything in this document is unclear or missing, please open an issue or discussion so we can improve it.
