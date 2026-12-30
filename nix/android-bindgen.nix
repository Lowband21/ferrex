{ pkgs, craneLib }:
let
  inherit (pkgs) lib;
  inherit (builtins.fromTOML (builtins.readFile ../Cargo.toml)) workspace;
  lock = builtins.fromTOML (builtins.readFile ../Cargo.lock);
  # Only include the CLI's locked dependencies. The other workspace members
  # would introduce unrelated Git checkouts, even at evaluation time.
  name = "ferrex-uniffi-bindgen";
  byName = lib.groupBy (pkg: pkg.name) lock.package;
  resolve = dep:
    let
      parts = lib.splitString " " dep;
      versions = builtins.filter
        (p: builtins.length parts == 1 || p.version == builtins.elemAt parts 1)
        byName.${builtins.head parts};
      pkg = lib.head versions;
    in
    assert builtins.length versions == 1;
    assert pkg.name == name || pkg.source == "registry+https://github.com/rust-lang/crates.io-index";
    { key = [ pkg.name pkg.version ]; inherit pkg; };
  closure = builtins.genericClosure {
    startSet = [ (resolve name) ];
    operator = node: map resolve (node.pkg.dependencies or [ ]);
  };
  cargoLockParsed = { inherit (lock) version; package = map (node: node.pkg) closure; };

  # The generator inherits its package metadata and pinned version from the
  # workspace. Keep that inheritance in a single-member workspace inside Nix.
  fields = lib.generators.toKeyValue { mkKeyValue = k: v: "${k} = ${builtins.toJSON v}"; };
  manifest = ''
    [workspace]
    resolver = ${builtins.toJSON workspace.resolver}

    [workspace.package]
    ${fields workspace.package}
    [workspace.dependencies.uniffi]
    ${fields workspace.dependencies.uniffi}
  '';
  cargoLock = pkgs.writeText "Cargo.lock" ''
    version = ${toString lock.version}
    ${lib.concatMapStrings (node: "[[package]]\n" + fields node.pkg) closure}
  '';
in
craneLib.buildPackage {
  src = builtins.path { inherit name; path = ../crates/ferrex-uniffi-bindgen; };
  postPatch = ''
    cat >>Cargo.toml <<'TOML'
    ${manifest}
    TOML
    cat ${cargoLock} >Cargo.lock
  '';
  pname = name;
  version = workspace.package.version;
  strictDeps = true;
  cargoVendorDir = craneLib.vendorCargoDeps { inherit cargoLockParsed; };
  # Askama walks from generated include paths to the real template files.
  # Resolve Crane's registry and crate links only in this disposable build.
  preBuild = ''
    cp -rL "$cargoVendorDir" "$TMPDIR/vendor"
    substituteInPlace "$CARGO_HOME/config.toml" --replace-fail "$cargoVendorDir" "$TMPDIR/vendor"
  '';
  cargoArtifacts = null;
  CARGO_PROFILE = "dev";
  CARGO_PROFILE_DEV_DEBUG = "0";
  # Cargo can prune optional dependencies that only other workspace members
  # enable. It can only use these locked archives. Check its actual selections
  # against the workspace at the point of use.
  cargoExtraArgs = "--offline -p ${name} --bin uniffi-bindgen";
  postInstall = ''
    cargo tree --frozen -p ${name} -e normal,build --prefix none --format '{p}|{f}' > "$out/tree.txt"
  '';
  doCheck = false;
}
