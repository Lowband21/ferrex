# OpenLGTV Buildroot, not the proprietary LG kit. Only target headers and
# libraries are taken from the SDK. The SDK's host executables never run.
{
  fetchurl,
  runCommand,
  binutils,
  xz,
}:
let
  # The SDK's glibc 2.12 predates getauxval in the precompiled Rust std.
  # Use a single ARM EABI libc for headers, linking and QEMU. The TV supplies
  # its own loader and libc at run time. No system library ships in the IPK.
  glibc =
    name: hash:
    fetchurl {
      url = "https://archive.debian.org/debian/pool/main/g/glibc/${name}_2.28-10+deb10u1_armel.deb";
      inherit hash;
    };
  runtime = glibc "libc6" "sha256-UOQ2EhsYrJElvFbcgo8a0aGLNKxvC/thINGRFOZcQIk=";
  development = glibc "libc6-dev" "sha256-vSZfXwBo8P328GSbqQQa+EW6H3idYkn6dxgYTi8mcm8=";
  version = "2026.11-webos";
  sdk = fetchurl {
    name = "ferrex-webos-sdk-${version}.tar.gz";
    url = "https://github.com/openlgtv/buildroot-nc4/releases/download/${version}/arm-webos-linux-gnueabi_sdk-buildroot-x86_64.tar.gz";
    sha256 = "6037927d651a0ee7721337af5ee23f015cde5cfac298cd457db9d5f3df6c56f6";
  };
in
runCommand "ferrex-webos-sysroot-${version}"
  {
    nativeBuildInputs = [
      binutils
      xz
    ];
  }
  ''
    tar -xzf ${sdk} --strip-components=1
    target=arm-webos-linux-gnueabi
    cp -a "$target/sysroot" "$out"
    chmod -R u+w "$out"
    cp -a "$target/include/c++" "$out/usr/include/"
    mkdir -p "$out/lib/gcc/$target"
    cp -a lib/gcc/"$target"/* "$out/lib/gcc/$target/"
    mkdir baseline
    for package in ${runtime} ${development}; do
      ar p "$package" data.tar.xz | tar -xJf - -C baseline
    done
    # Merge Debian multiarch directories into Buildroot's single-target tree.
    multi=arm-linux-gnueabi
    cp -a --remove-destination baseline/lib/"$multi"/. "$out/lib/"
    cp -a --remove-destination baseline/usr/lib/"$multi"/. "$out/usr/lib/"
    cp -a --remove-destination baseline/usr/include/"$multi"/. "$out/usr/include/"
    rm -r baseline/usr/include/"$multi"
    # glibc 2.26 moved locale_t into bits/types. Buildroot's older header
    # is still found by feature tests such as HarfBuzz's, redefining it.
    rm -f "$out/usr/include/xlocale.h"
    cp -a --remove-destination baseline/usr/include/. "$out/usr/include/"
    for file in "$out"/usr/lib/*.so; do
      if [ -L "$file" ]; then
        link=$(readlink "$file")
        if [[ "$link" == /lib/"$multi"/* ]]; then
          ln -sfn "../../lib/$(basename "$link")" "$file"
        fi
      elif grep -q '^/\* GNU ld script' "$file"; then
        sed -i "s|/lib/$multi/|/lib/|g" "$file"
      fi
    done
    ln -sfn ld-2.28.so "$out/lib/ld-linux.so.3"
    test -f "$out/usr/include/stdio.h"
    test -f "$out/lib/ld-linux.so.3"
  ''
