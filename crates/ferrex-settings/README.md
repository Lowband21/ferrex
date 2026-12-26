# ferrex-settings

The [catalog](src/catalog/) defines the server's settings, defaults, limits and when a change takes effect. The server, `ferrexctl` and both consoles share this crate.

- [File parsing](src/file.rs) and [environment variables](src/environment.rs) provide values for [configuration layers](src/settings.rs).
- [Validation](src/change.rs) checks proposed changes. [Wire types](src/wire.rs) describe them to clients.
- [Reference generation](src/reference.rs) produces the [settings page](https://docs.ferrexmedia.org/operator/settings/).

When changing a definition, update the code that uses the key and regenerate the reference from the repository root.

```sh
FERREX_WRITE_REFERENCE=1 cargo test --locked -p ferrex-settings the_reference_page_is_up_to_date
cargo test --locked -p ferrex-settings
```

Review the [generated page](../../docs/src/content/docs/operator/settings.mdx) with the code change. See [configuration precedence](https://docs.ferrexmedia.org/operator/configuration/) for examples.
