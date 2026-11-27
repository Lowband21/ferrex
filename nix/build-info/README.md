# Build info

The release identity of a package build, read only by the outermost layer of the
packages (wrapper scripts), so compiled outputs never depend on it.

This in-tree default carries no version: a plain `nix build` reports
`unversioned` and takes the revision from the flake itself. The deploy and client
controllers override this input with the version the landing queue assigned to
the landed commit:

    nix build .#ferrex-server --override-input build-info path:/path/to/dir

where the directory holds a `build-info.json` like this one.
