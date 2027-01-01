{ pkgs, toolchain }:
pkgs.stdenvNoCC.mkDerivation {
  pname = "ferrex-webos-bridge";
  version = "1";
  src = ./bridge.cpp;
  dontUnpack = true;
  dontFixup = true;
  nativeBuildInputs = [ toolchain ];
  buildPhase = ''
    headers=${toolchain.sysroot}/usr/include
    ${toolchain.triple}-clang++ -std=c++17 -O2 -fPIC -shared \
      -Wall -Wextra -Werror -fvisibility=hidden -Wl,-z,defs \
      -I"$headers/SDL2" -I"$headers/starfish-media-pipeline" \
      "$src" -o libferrex-webos.so -lplayerAPIs -lSDL2 -pthread
    # A weak declaration can turn into a mandatory import when the build
    # stub exports a different C++ overload than the TV. Inspect the ELF.
    ${toolchain.triple}-readelf --wide --dyn-syms libferrex-webos.so > symbols
    grep -F getMaxVideoResolution symbols > table
    test "$(wc -l < table)" = 1
    grep -E 'WEAK +DEFAULT +UND .*getMaxVideoResolutionERK' table
  '';
  installPhase = ''
    install -Dm755 libferrex-webos.so "$out/lib/libferrex-webos.so"
  '';
}
