#!/usr/bin/env python3
"""Build the pinned audio-only FFmpeg JNI library with the Android NDK."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import platform
import re
import shutil
import subprocess
import tarfile
import urllib.request

ROOT = Path(__file__).resolve().parents[1]
CONFIG = json.loads((ROOT / "native-config.json").read_text())
TARGETS = {
    "armeabi-v7a": ("arm", "armv7-a", "armv7a-linux-androideabi"),
    "arm64-v8a": ("aarch64", "armv8-a", "aarch64-linux-android"),
    "x86": ("x86", "i686", "i686-linux-android"),
    "x86_64": ("x86_64", "x86-64", "x86_64-linux-android"),
}

def run(args, cwd=None):
    subprocess.run(list(map(str, args)), cwd=cwd, check=True)

def payload_error(abi, output, key, tools):
    stamp = output / ".build-key"
    library = output / "libffmpegJNI.so"
    if not stamp.is_file() or stamp.read_text() != key:
        return "missing or mismatched build fingerprint"
    if not library.is_file():
        return "missing libffmpegJNI.so"
    with library.open("rb") as handle:
        header = handle.read(20)
    elf_class, machine = {"armeabi-v7a": (1, 40), "arm64-v8a": (2, 183),
        "x86": (1, 3), "x86_64": (2, 62)}[abi]
    if len(header) != 20 or header[:4] != b"\x7fELF" or header[4] != elf_class or header[5] != 1 or int.from_bytes(header[18:20], "little") != machine:
        return "invalid ELF library or wrong ABI"
    try:
        headers = subprocess.check_output([tools / "llvm-readelf", "-lW", library], text=True, timeout=10)
    except (OSError, subprocess.SubprocessError):
        return "could not validate ELF load segments"
    loads = [line.split() for line in headers.splitlines() if line.strip().startswith("LOAD ")]
    if not loads or any(int(line[-1], 16) < 16384 for line in loads):
        return "JNI library is not 16 KB aligned"
    return None

def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--ndk", required=True, type=Path)
    parser.add_argument("--build-dir", type=Path, default=ROOT / "build",
        help="Gradle's actual decoder build directory, including native cache and generated JNI outputs")
    parser.add_argument("--abis", type=lambda value: value.split(","), default=CONFIG["abis"],
        help="The processor types to build or verify, comma-separated (all configured ones by default)")
    parser.add_argument("--offline", action="store_true")
    parser.add_argument("--verify-only", action="store_true",
        help="Validate every selected JNI payload and fingerprint without downloading or building")
    args = parser.parse_args()
    ndk = args.ndk.resolve()
    properties = (ndk / "source.properties").read_text()
    if not re.search(r"Pkg.Revision\s*=\s*" + re.escape(CONFIG["ndk"]) + r"\s*$", properties, re.M):
        raise SystemExit("Expected Android NDK " + CONFIG["ndk"])
    host = {"Linux": "linux-x86_64", "Darwin": "darwin-x86_64"}.get(platform.system())
    if not host:
        raise SystemExit("Build on Linux or macOS (or use the Nix shell).")
    tools = ndk / "toolchains/llvm/prebuilt" / host / "bin"
    build = args.build_dir.resolve()
    native = build / "native"
    downloads = build / "native-downloads"
    generated = build / "generated/jniLibs"
    # The script, inputs and pinned NDK determine the cache. Failed builds never
    # write a successful stamp or replace a previously complete JNI library.
    fingerprint = hashlib.sha256()
    for file in [Path(__file__), ROOT / "native-config.json", ROOT / "src/main/jni/ffmpeg_jni.cc"]:
        fingerprint.update(file.read_bytes())
    fingerprint.update(str(ndk).encode())
    key = fingerprint.hexdigest()
    payloads = {abi: payload_error(abi, generated / abi, key, tools) for abi in args.abis}
    if args.verify_only:
        for abi, error in payloads.items():
            if error:
                raise SystemExit(f"FFmpeg audio {abi}: {error} in {generated / abi}")
        print(f"Verified {len(payloads)} FFmpeg JNI payloads in {generated}", flush=True)
        return
    if not any(payloads.values()):
        print(f"FFmpeg audio: {len(payloads)} matching cached ABI payloads in {generated}", flush=True)
        return
    make = shutil.which("make")
    if make is None:
        raise SystemExit("GNU make is required for native compilation; use decoder-ffmpeg/shell.nix.")
    downloads.mkdir(parents=True, exist_ok=True)
    archive = downloads / f"ffmpeg-{CONFIG['ffmpeg']}.tar.xz"
    test_cache = os.environ.get("FERREX_ANDROID_TEST_CACHE")
    if test_cache:
        archive = Path(test_cache) / archive.name
    if not archive.exists():
        if args.offline or test_cache:
            raise SystemExit(f"Missing {archive}; run once online to populate the verified source cache.")
        temporary = archive.with_suffix(".download")
        with urllib.request.urlopen(f"https://ffmpeg.org/releases/{archive.name}", timeout=120) as response:
            with temporary.open("wb") as output:
                shutil.copyfileobj(response, output)
        temporary.replace(archive)
    if hashlib.sha256(archive.read_bytes()).hexdigest() != CONFIG["sha256"]:
        raise SystemExit("FFmpeg source checksum mismatch; refusing to build.")
    source = native / f"ffmpeg-{CONFIG['ffmpeg']}"
    if not source.exists():
        native.mkdir(parents=True, exist_ok=True)
        with tarfile.open(archive) as package:
            # Only the verified upstream source tree is extracted.
            package.extractall(native, filter="data")
    jobs = str(os.cpu_count() or 1)
    common = [
        "--target-os=android", "--enable-cross-compile", "--enable-static",
        "--disable-shared", "--enable-pic", "--disable-doc", "--disable-programs",
        "--disable-everything", "--disable-autodetect", "--disable-network",
        "--disable-avdevice", "--disable-avformat", "--disable-swscale",
        "--disable-postproc", "--disable-avfilter", "--disable-symver",
        "--disable-v4l2-m2m", "--disable-vulkan", "--enable-swresample",
        "--extra-cflags=-O2 -fPIC -ffunction-sections -fdata-sections",
        f"--ar={tools / 'llvm-ar'}", f"--ranlib={tools / 'llvm-ranlib'}",
        f"--nm={tools / 'llvm-nm'}", f"--strip={tools / 'llvm-strip'}",
    ] + [f"--enable-decoder={decoder}" for decoder in CONFIG["decoders"]]
    for abi in args.abis:
        arch, cpu, target = TARGETS[abi]
        output = generated / abi
        stamp = output / ".build-key"
        library = output / "libffmpegJNI.so"
        if payloads[abi] is None:
            print(f"FFmpeg audio {abi}: cached", flush=True)
            continue
        work = native / abi
        if work.exists():
            shutil.rmtree(work)
        work.mkdir(parents=True)
        output.mkdir(parents=True, exist_ok=True)
        compiler = tools / f"{target}{CONFIG['minSdk']}-clang"
        extra = ["--disable-x86asm"] if arch in ("x86", "x86_64") else []
        if abi == "armeabi-v7a":
            extra += ["--extra-cflags=-O2 -fPIC -ffunction-sections -fdata-sections -march=armv7-a -mfloat-abi=softfp"]
        print(f"Building FFmpeg audio {abi} ({jobs} jobs)", flush=True)
        run([source / "configure", *common, f"--arch={arch}", f"--cpu={cpu}", f"--cc={compiler}", *extra], work)
        run([make, f"-j{jobs}"], work)
        temporary = library.with_suffix(".so.tmp")
        run([
            tools / f"{target}{CONFIG['minSdk']}-clang++", "-std=c++17", "-O2", "-shared", "-fPIC",
            "-fvisibility=hidden", "-fno-exceptions", "-fno-rtti", "-nostdlib++",
            "-Wl,-z,max-page-size=16384", "-Wl,-z,common-page-size=16384",
            "-Wl,-Bsymbolic", "-Wl,--gc-sections", "-Wl,--exclude-libs,ALL",
            f"-I{source}", f"-I{work}", ROOT / "src/main/jni/ffmpeg_jni.cc",
            "-Wl,--start-group", work / "libavcodec/libavcodec.a",
            work / "libswresample/libswresample.a", work / "libavutil/libavutil.a",
            "-Wl,--end-group", "-landroid", "-llog", "-lm", "-o", temporary,
        ])
        run([tools / "llvm-strip", "--strip-unneeded", temporary])
        headers = subprocess.check_output([tools / "llvm-readelf", "-lW", temporary], text=True)
        loads = [line.split() for line in headers.splitlines() if line.strip().startswith("LOAD ")]
        if not loads or any(int(line[-1], 16) < 16384 for line in loads):
            raise SystemExit(f"{abi}: JNI library is not 16 KB aligned")
        temporary.replace(library)
        stamp.write_text(key)
        print(f"FFmpeg audio {abi}: {library.stat().st_size} bytes, 16 KB aligned", flush=True)

if __name__ == "__main__":
    main()
