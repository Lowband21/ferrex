# Building for webOS on x86-64 Linux

Run the cross check from the repository root.

```sh
nix develop .#webos-cross -c bash scripts/qa/webos-cross
```

The short form adds `--startup`. It links a small Rust program, checks the ARM
interpreter and hardware division in its machine code, and starts a thread
under QEMU. The full check runs the shared API, client, remote and connection
library tests as ARM processes. Tests run serially with two Tokio workers
and 8 MiB stacks so host defaults fit the guest address space. A watchdog
bounds each test executable to three minutes.

It also builds the player without desktop
integration and checks its dependencies against the target sysroot. QEMU
cannot exercise the TV’s graphics or video drivers.

The shell targets `armv7-unknown-linux-gnueabi`. Rust and Clang pass arguments
using the ARM EABI and generate hardware floating-point instructions. Rust’s
soft-float override is unstable, so keep the assembly check when changing
compilers. Set target-specific flags on the toolchain so host build scripts
and procedural macros use the host ABI.

The sysroot combines the [OpenLGTV Buildroot SDK](https://github.com/openlgtv/buildroot-nc4/releases/tag/2026.11-webos)
with Debian’s armel glibc 2.28 runtime and development files. Rust 1.92’s
prebuilt standard library needs symbols missing from the SDK’s glibc 2.12,
including `getauxval`. The pins and hashes are in [sysroot.nix](sysroot.nix).
Only use this sysroot at build time and for QEMU. Keep the loader, system
libraries and link stubs out of the app package.

Normal player builds enable the `desktop-integration` feature by default.
It includes file dialogs, the Linux gamepad backend and the network portal.

## Testing compressed playback

```sh
nix develop .#webos-cross -c bash scripts/qa/tv-packets
```

This builds two copies of the same libmpv with the private API in
[packet.h](packet/packet.h). The recorder uses a simulated device clock. It
checks each stream's configuration, keyframes, payload fingerprints, timing,
pause, resume, seek and end on Linux and under QEMU. The fixtures include
MP4, Matroska and a real Ferrex VOD playlist served over loopback. The stored
[transcript](../../scripts/qa/tv-packets.d/transcript) uses microseconds.
Inspect the detailed diff before changing it after a codec upgrade.

The packet library uses the project's existing mpv and libplacebo pins.
[install.py](packet/install.py) registers the extra drivers and checks every
insertion point when building mpv. FFmpeg includes the container readers,
bitstream filters and subtitle decoders. It has no picture or sound decoders.
The decoder on the television consumes the compressed streams. The application
must use the matching library and headers together. The normal desktop
library and its render tests continue to use the original drivers.

On ARM the replaceable `libmpv.so.2` contains private builds of FFmpeg, the
subtitle and font libraries, libplacebo, zlib and OpenSSL. Its export table
hides their symbols. The system player must be able to load the television's
own dependencies, including features that Ferrex has compiled out of its
copies. The build checks both the imports and the exported names.

The new mpv drivers are available under LGPL-2.1-or-later. The packet build
disables GPL options. FFmpeg enables version 3 for OpenSSL. Retain the matching
sources, build recipe and notices for distribution.
