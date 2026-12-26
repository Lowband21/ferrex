# Package build information

The outer package wrappers read [build-info.json](build-info.json) to report the release version, code and revision. The compiled binaries can be reused across builds.

With the in-tree defaults, a local Nix build reports `unversioned` and takes its revision from the flake. For a versioned build, supply a directory with the same JSON schema and the release values.

```sh
nix build .#ferrex-server --override-input build-info path:/path/to/directory
```

See [release and packaging](https://docs.ferrexmedia.org/release/) for version checks.
