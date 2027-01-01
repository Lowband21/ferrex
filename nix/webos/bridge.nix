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
  '';
  installPhase = ''
    install -Dm755 libferrex-webos.so "$out/lib/libferrex-webos.so"
  '';
}
