#!/usr/bin/env python3
"""Build the shared connectivity FFI for Android and for host JVM unit tests.

Modes:
  android  cargo-ndk cdylibs per ABI (--abis) into <out>/jniLibs/<abi>/ (16 KB aligned)
  host     unstripped host cdylib into <out>/hostLib/ and uniffi Kotlin into <out>/uniffi/kotlin/

Gradle runs this in builds with -Pferrex.rustBuild=direct.
"""
import argparse
import os
from pathlib import Path
import re
import shutil
import subprocess

ROOT = Path(__file__).resolve().parents[1]
REPO = ROOT.parents[2]
CONFIG = (ROOT.parent / "decoder-ffmpeg/native-config.json").read_text()
PINNED_NDK = re.search(r'"ndk": "([^"]+)"', CONFIG).group(1)
MIN_SDK = re.search(r'"minSdk": (\d+)', CONFIG).group(1)
LIBRARY = "libferrex_connect_ffi.so"
# Same ABI set as decoder-ffmpeg and JNA's AAR: a device whose first ABI has no
# connectivity library would install that ABI and fail at the first bridge call.
ABIS = {
    "arm64-v8a": ("aarch64-linux-android", 2, 183),
    "armeabi-v7a": ("armv7-linux-androideabi", 1, 40),
    "x86": ("i686-linux-android", 1, 3),
    "x86_64": ("x86_64-linux-android", 2, 62),
}
# Rust closure whose sources must be fresh in the shared target. build.gradle.kts
# (rustInputs) lists the same crates; keep the two lists equal.
CLOSURE = ["crates/ferrex-model", "crates/ferrex-api-types", "crates/ferrex-client-core", "crates/ferrex-offline",
           "crates/ferrex-connect", "crates/ferrex-connect-ffi", "crates/ferrex-uniffi-bindgen",
           "vendor/iroh", "Cargo.toml", "Cargo.lock"]


def run(args, **kwargs):
    print("+", " ".join(map(str, args)), flush=True)
    subprocess.run(list(map(str, args)), check=True, **kwargs)


def touch_closure():
    # The release builder keeps its target and dates each file by the build that first had it.
    if os.environ.get("FERREX_SOURCES_DATED"):
        return
    # The shared target keys workspace crates by relative path; another snapshot's
    # newer artifacts would otherwise satisfy cargo's mtime check.
    for entry in CLOSURE:
        path = REPO / entry
        files = [path] if path.is_file() else [p for p in path.rglob("*")
                                               if p.is_file() and (p.suffix == ".rs" or p.name == "Cargo.toml")]
        for file in files:
            file.touch()


def target_dir() -> Path:
    value = os.environ.get("CARGO_TARGET_DIR")
    return Path(value) if value else REPO / "target"


def replace(source: Path, destination: Path):
    destination.parent.mkdir(parents=True, exist_ok=True)
    temporary = destination.with_name(destination.name + ".tmp")
    shutil.copyfile(source, temporary)
    temporary.replace(destination)


def payload_error(abi: str, library: Path, readelf: Path):
    _, elf_class, machine = ABIS[abi]
    if not library.is_file():
        return f"missing {library.name}"
    header = library.read_bytes()[:20]
    if (len(header) != 20 or header[:4] != b"\x7fELF" or header[4] != elf_class or header[5] != 1
            or int.from_bytes(header[18:20], "little") != machine):
        return "invalid ELF library or wrong ABI"
    headers = subprocess.check_output([readelf, "-lW", library], text=True, timeout=30)
    loads = [line.split() for line in headers.splitlines() if line.strip().startswith("LOAD ")]
    if not loads or any(int(line[-1], 16) < 16384 for line in loads):
        return "library is not 16 KB aligned"
    symbols = subprocess.check_output([readelf, "--dyn-syms", library], text=True, timeout=30)
    if "uniffi_ferrex_connect_ffi" not in symbols:
        return "missing exported connectivity bindings"
    return None


def build_android(out: Path, abis):
    ndk = Path(os.environ.get("ANDROID_NDK_HOME") or os.environ.get("ANDROID_NDK_ROOT") or "")
    properties = (ndk / "source.properties").read_text() if (ndk / "source.properties").is_file() else ""
    if not re.search(r"Pkg.Revision\s*=\s*" + re.escape(PINNED_NDK) + r"\s*$", properties, re.M):
        raise SystemExit(f"Set ANDROID_NDK_HOME to Android NDK {PINNED_NDK}")
    readelf = ndk / "toolchains/llvm/prebuilt/linux-x86_64/bin/llvm-readelf"
    env = dict(os.environ, ANDROID_NDK_HOME=str(ndk))
    flags = " -C link-arg=-Wl,-z,max-page-size=16384"
    if os.environ.get("FERREX_SOURCES_DATED"):
        # Released libraries name no folder of the machine that built them. Other builds keep their
        # paths: these flags would make each checkout compile everything again.
        cargo = os.environ.get("CARGO_HOME") or Path.home() / ".cargo"
        flags += f" --remap-path-prefix={REPO}=/ferrex --remap-path-prefix={cargo}=/cargo"
    for abi in abis:
        triple = ABIS[abi][0]
        # 16 KB pages for 64-bit devices; harmless and uniform for 32-bit ABIs.
        key = "CARGO_TARGET_" + triple.upper().replace("-", "_") + "_RUSTFLAGS"
        env[key] = (env.get(key, "") + flags).strip()
    args = ["cargo", "ndk"]
    for abi in abis:
        args += ["-t", abi]
    args += ["-P", MIN_SDK, "rustc", "--locked", "-p", "ferrex-connect-ffi", "--lib",
             "--crate-type", "cdylib", "--profile", "android-ffi"]
    run(args, cwd=REPO, env=env)
    for abi in abis:
        built = target_dir() / ABIS[abi][0] / "android-ffi" / LIBRARY
        destination = out / "jniLibs" / abi / LIBRARY
        error = payload_error(abi, built, readelf)
        if error:
            raise SystemExit(f"connectivity {abi}: {error} ({built})")
        replace(built, destination)
        print(f"connectivity {abi}: {destination.stat().st_size} bytes, 16 KB aligned", flush=True)


def host_triple() -> str:
    output = subprocess.check_output(["rustc", "-vV"], text=True)
    return re.search(r"^host: (\S+)$", output, re.M).group(1)


def build_host(out: Path):
    triple = host_triple()
    run(["cargo", "build", "--locked", "-p", "ferrex-connect-ffi", "--lib", "--target", triple], cwd=REPO)
    run(["cargo", "build", "--locked", "-p", "ferrex-uniffi-bindgen", "--bin", "uniffi-bindgen"], cwd=REPO)
    library = out / "hostLib" / LIBRARY
    replace(target_dir() / triple / "debug" / LIBRARY, library)
    kotlin = out / "uniffi" / "kotlin"
    # Wipe so bindings for renamed types never linger.
    shutil.rmtree(kotlin, ignore_errors=True)
    kotlin.mkdir(parents=True)
    run([target_dir() / "debug" / "uniffi-bindgen", "generate", "--library", library, "--language", "kotlin",
         "--out-dir", kotlin, "--no-format", "--metadata-no-deps"], cwd=REPO)
    if not any(kotlin.rglob("*.kt")):
        raise SystemExit("uniffi-bindgen produced no Kotlin bindings")


def inside(mode: str, out: Path, abis):
    touch_closure()
    out.mkdir(parents=True, exist_ok=True)
    if mode == "android":
        build_android(out, abis)
    else:
        build_host(out)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("mode", choices=["android", "host"])
    parser.add_argument("--out", type=Path, required=True)
    parser.add_argument("--abis", type=lambda value: value.split(","), default=list(ABIS),
                        help="android: the processor types to build, comma-separated (all by default)")
    args = parser.parse_args()
    inside(args.mode, args.out.resolve(), args.abis)


if __name__ == "__main__":
    main()
