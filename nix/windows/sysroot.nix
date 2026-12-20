# One set of the pinned MSYS2 CLANG64 packages (msys2.lock.json), unpacked into a single tree:
# `$out/clang64/{bin,include,lib,share}` as MSYS2 lays it out. The pkg-config files name their own
# location instead of MSYS2's `/clang64`, so builds use them without a pkg-config sysroot.
{
  lib,
  stdenvNoCC,
  fetchurl,
  zstd,
  set,
}:
let
  lock = lib.importJSON ./msys2.lock.json;
  packages = lib.listToAttrs (map (package: lib.nameValuePair package.name package) lock.packages);
  fetch =
    name:
    let
      package = packages.${name};
    in
    fetchurl {
      url = "${lock.repo}/${package.file}";
      sha256 = package.sha256;
    };
in
stdenvNoCC.mkDerivation {
  name = "msys2-clang64-${set}";
  srcs = map fetch lock.sets.${set};
  nativeBuildInputs = [ zstd ];
  dontUnpack = true;
  dontConfigure = true;
  dontBuild = true;
  dontFixup = true;
  installPhase = ''
    runHook preInstall
    mkdir -p "$out"
    for src in $srcs; do
      zstd -dc "$src" | tar -x -C "$out" \
        --exclude=.PKGINFO --exclude=.BUILDINFO --exclude=.MTREE --exclude=.INSTALL
    done
    chmod -R u+w "$out"
    # MSYS2's prefix is /clang64; nothing else in a pkg-config file names that path.
    find "$out/clang64" -name '*.pc' -exec sed -i "s#/clang64#$out/clang64#g" {} +
    runHook postInstall
  '';
  passthru = {
    inherit lock set;
    root = "clang64";
  };
  meta.description = "MSYS2 CLANG64 packages for Ferrex's Windows cross builds (${set})";
}
