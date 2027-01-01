# Keep the exact media library sources and modifications alongside each IPK.
# All components come from the same derivations used to build libmpv.so.2.
{
  lib,
  stdenvNoCC,
  runCommand,
  packetTV,
  gzip,
  gnutar,
  zstd,
}:
let
  component =
    pkg:
    stdenvNoCC.mkDerivation {
      pname = "${pkg.pname}-sources";
      inherit (pkg) version src;
      nativeBuildInputs = [ zstd ];
      dontConfigure = true;
      dontBuild = true;
      dontFixup = true;
      installPhase = ''
        mkdir -p "$out/sources/${pkg.pname}" "$out/licenses/${pkg.pname}"
        cp -R . "$out/sources/${pkg.pname}"
        for license in COPYING COPYING.LGPL* LICENSE LICENSE.LGPL LICENSE.txt Copyright docs/FTL.TXT; do
          if [ -f "$license" ]; then
            cp "$license" "$out/licenses/${pkg.pname}/"
          fi
        done
        if [ -f zlib.h ]; then
          sed -n '1,/\*\//p' zlib.h > "$out/licenses/${pkg.pname}/zlib.txt"
        fi
        test -n "$(ls -A "$out/licenses/${pkg.pname}")" || {
          echo "Missing licence file in ${pkg.pname}" >&2
          ls -1
          exit 1
        }
      '';
    };
  parts = map component ([ packetTV ] ++ packetTV.libraries);
in
runCommand "webos-media-sources"
  {
    nativeBuildInputs = [
      gnutar
      gzip
    ];
  }
  ''
    mkdir -p "$out/licenses" media/nix/webos
    for part in ${lib.escapeShellArgs parts}; do
      cp -R "$part/licenses/." "$out/licenses/"
      cp -R "$part/sources/." media/
    done
    cp -R ${./packet} media/nix/webos/packet
    cp ${./libmpv.nix} media/nix/webos/libmpv.nix
    cp ${./README.md} media/nix/webos/README.md
    cp ${../../flake.lock} media/flake.lock
    tar --sort=name --mtime=@1 --owner=0 --group=0 --numeric-owner -cf - media \
      | gzip -n -3 >"$out/ferrex-webos-media.tar.gz"
  ''
