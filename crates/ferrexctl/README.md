# ferrexctl

Local tools for configuring a Ferrex server, running the Docker development stack and building packages. For a new installation, start with [Install a server](https://docs.ferrexmedia.org/install/).

From a checkout in a [development shell](https://docs.ferrexmedia.org/developer/), inspect the CLI or install it locally.

```sh
cargo run --locked -p ferrexctl --bin ferrexctl -- --help
cargo install --locked --path crates/ferrexctl --bin ferrexctl
```

## Inspect a server

Run as the server account with the same `FERREX_CONFIG_DIR` and environment. The [settings commands](https://docs.ferrexmedia.org/operator/configuration/#command-line) use local files.

```sh
ferrexctl settings list
ferrexctl settings get scanning.watch.every
ferrexctl settings check /path/to/ferrex.toml
```

Use `ferrexctl hardware` to [test conversion](https://docs.ferrexmedia.org/operator/conversion/) with the server's FFmpeg build and device permissions.

## Run the development stack

From the repository root with Docker Compose available, generate a private `.env` and run the [development stack](../../docker-compose.dev.yml).

```sh
ferrexctl init --runner host
ferrexctl stack up
ferrexctl status
ferrexctl logs --follow
```

Press Ctrl+C to leave the log. Use `ferrexctl stack down` to stop. See `ferrexctl check --help` for configuration checks and `ferrexctl db --help` for preflight and migration options. The [normal Compose installation](https://docs.ferrexmedia.org/install/compose/) uses a separate file.

## Package a build

Use `ferrexctl package --help` for available targets. Preview workspace checks with `ferrexctl package preflight --scope workspace --dry-run`. See the [release guide](https://docs.ferrexmedia.org/release/) for package sources and checks.

[CLI definitions](src/bin/ferrexctl.rs) · MIT OR Apache-2.0
