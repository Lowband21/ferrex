# Contributing to Ferrex

For a bug, include the Ferrex version, platform, steps to reproduce, and what you expected and saw. Remove tokens, addresses and identifying details from logs. [Report security issues privately](SECURITY.md). For a substantial change, open an issue or discussion first.

## Set up a checkout

Choose the [development guide](https://docs.ferrexmedia.org/developer/) for your component. On Linux, `nix develop .#server` provides the server toolchain. Use `nix develop .#ferrex-player` for desktop or whole-workspace changes. The [workspace manifest](../Cargo.toml) lists the Rust edition and minimum version.

| Working on | Guide |
| --- | --- |
| Server or console | [Run a local server](https://docs.ferrexmedia.org/developer/#run-the-server) · [Architecture](https://docs.ferrexmedia.org/developer/architecture/) |
| Desktop player | [Native builds](../crates/ferrex-player/README.md) · [UI tests](https://docs.ferrexmedia.org/developer/ui-testing-workflow/) |
| Mobile | [Android and TV](../mobile/android/README.md) · [iPhone](../mobile/ios/README.md) |
| Public website | [Build and preview ferrexmedia.org](../crates/ferrex-site/README.md) |
| Documentation | [Preview and check the site](../docs/README.md) |

## Before opening a pull request

- Keep the change focused. Add tests for new behavior and update affected guides or examples.
- Run `cargo fmt --all --check`, Clippy and the tests for the packages you changed. Use `SQLX_OFFLINE=true` to compile with the checked-in query metadata. See the [CI jobs](workflows/ci.yml) for exact commands and platform coverage. They run on pull requests. On `main` they run every night, and the Android, schema, remote and Flatpak jobs every Sunday.
- For desktop changes, check the [player dependencies](https://docs.ferrexmedia.org/developer/player-dependency-boundaries/#check-a-change). For documentation run `just docs-install`, `just docs-check` and `just docs-build`.
- Migrations on `main` are frozen. Add the next consecutive number and recheck it before merging. Use [compile-checked SQLx queries](https://docs.ferrexmedia.org/developer/sqlx-dynamic-query-allowlist/), [refresh the metadata](https://docs.ferrexmedia.org/developer/sqlx-postgres-workflow/) and run `just sqlx-enforcement`.
- For dependency updates, review release notes and advisories, run relevant builds and check `cargo deny check` and `cargo audit` for Rust dependencies. Say why you pin or exclude a version.

Describe what changed, why, and how you tested it. Link related issues and flag any migration or operational impact. Include screenshots for visible changes where useful.

## Git hooks

Signed commits are preferred. The [tracked hooks](../.githooks/) require `pre-commit` and check signing configuration and commit signatures. To enable them for this checkout, install `pre-commit`, configure Git signing and run `git config core.hooksPath .githooks`. See [the hook configuration](../.pre-commit-config.yaml) for required tools and checks.

## Community and licensing

Follow the [code of conduct](CODE_OF_CONDUCT.md). Report unacceptable behavior to [ferrex@lowband.me](mailto:ferrex@lowband.me). Grayson Hieb maintains the project and makes final decisions on scope and release readiness. Response times depend on availability.

Unless you explicitly state otherwise, any contribution intentionally submitted for inclusion in Ferrex by you shall be dual-licensed under [MIT](../LICENSE-MIT) or [Apache-2.0](../LICENSE-APACHE), at your option, without additional terms or conditions. See the [trademark policy](TRADEMARKS.md) for use of the name and logos.
