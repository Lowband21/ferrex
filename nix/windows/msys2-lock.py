#!/usr/bin/env python3
"""Pin the MSYS2 CLANG64 packages that make the Windows cross sysroot (nix/windows/sysroot.nix).

The sysroot holds the Windows builds of everything the player and libmpv link that Ferrex does not
build itself: the MinGW-w64 C runtime, LLVM 22's compiler-rt, libunwind and libc++ (matching the
cross clang), GStreamer and GLib, and libmpv's dependencies. FFmpeg, libplacebo and mpv are built
from source on top of it (nix/windows/libmpv.nix). Mesa supplies lavapipe for the test image.

    python3 nix/windows/msys2-lock.py                  # download the index, rewrite the lock
    python3 nix/windows/msys2-lock.py --db clang64.db  # resolve from a downloaded index

The lock names each package's file and SHA-256 as MSYS2's signed index lists them; Nix fetches
each file once. Run it again to move every package to the repository's current versions.
"""
import argparse
import io
import json
import re
import subprocess
import sys
import tarfile
import urllib.request
from pathlib import Path

REPO = "https://repo.msys2.org/mingw/clang64"
PREFIX = "mingw-w64-clang-x86_64-"
LOCK = Path(__file__).with_name("msys2.lock.json")

SETS = {
    # What builds link: the sysroot of nix/windows/sysroot.nix.
    "sysroot": [
        # The C runtime, and LLVM 22's runtime libraries for the cross clang (nixpkgs' llvmPackages_22).
        "crt", "headers", "libwinpthread", "winpthreads", "compiler-rt22", "libunwind22", "libc++22",
        # The player's own native dependencies.
        "gstreamer", "gst-plugins-base", "glib2",
        # libmpv's dependencies; FFmpeg, libplacebo and mpv themselves are built from source.
        "vulkan-headers", "vulkan-loader", "shaderc", "spirv-cross", "lcms2", "libass", "freetype",
        "harfbuzz", "fribidi", "dav1d", "zlib", "libiconv", "uchardet", "libjpeg-turbo", "zimg",
        "libdovi", "xxhash", "fast_float",
    ],
    # Mesa's lavapipe, software Vulkan for the GPU-less test image, with the DLLs it loads.
    "lavapipe": ["mesa"],
}

# Dependencies that only serve tools or scripting, never a library the sysroot links or ships.
SKIP = {"python", "tk", "tcl", "sqlite3", "ncurses", "readline", "gdbm", "mpdecimal", "tzdata",
        "perl", "gettext-tools", "gtk-doc", "ca-certificates", "p11-kit"}


def read_db(data):
    """{name: {"version", "file", "sha256", "depends", "provides"}} from a pacman sync database."""
    if data[:4] == b"\x28\xb5\x2f\xfd":
        data = subprocess.run(["zstd", "-dc"], input=data, capture_output=True, check=True).stdout
    packages = {}
    with tarfile.open(fileobj=io.BytesIO(data)) as archive:
        for member in archive:
            if not member.name.endswith("/desc"):
                continue
            fields, key = {}, None
            for line in archive.extractfile(member).read().decode().splitlines():
                if line.startswith("%") and line.endswith("%"):
                    key = line.strip("%")
                    fields[key] = []
                elif line and key:
                    fields[key].append(line)
            name = fields["NAME"][0]
            packages[name] = {
                "version": fields["VERSION"][0],
                "file": fields["FILENAME"][0],
                "sha256": fields["SHA256SUM"][0],
                "depends": [re.split(r"[<>=]", dep)[0] for dep in fields.get("DEPENDS", [])],
                "provides": [re.split(r"[<>=]", dep)[0] for dep in fields.get("PROVIDES", [])],
            }
    return packages


def closure(packages, roots):
    providers = {}
    for name, package in packages.items():
        for provided in package["provides"]:
            providers.setdefault(provided, name)
    wanted, queue = {}, [PREFIX + root for root in roots]
    while queue:
        name = queue.pop()
        name = name if name in packages else providers.get(name)
        if name is None or name in wanted or name.removeprefix(PREFIX) in SKIP:
            continue
        wanted[name] = packages[name]
        queue.extend(dep for dep in packages[name]["depends"] if dep.startswith(PREFIX))
    missing = [root for root in roots if PREFIX + root not in wanted]
    if missing:
        sys.exit(f"msys2-lock: not in the repository: {', '.join(missing)}")
    return wanted


def main():
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--db", type=Path, help="a downloaded clang64.db (default: download it)")
    parser.add_argument("--out", type=Path, default=LOCK)
    args = parser.parse_args()
    data = args.db.read_bytes() if args.db else urllib.request.urlopen(f"{REPO}/clang64.db", timeout=60).read()
    packages = read_db(data)
    sets = {name: closure(packages, roots) for name, roots in SETS.items()}
    wanted = {name: package for chosen in sets.values() for name, package in chosen.items()}
    lock = {
        "repo": REPO,
        "regenerate": "python3 nix/windows/msys2-lock.py",
        "roots": SETS,
        "sets": {name: sorted(n.removeprefix(PREFIX) for n in chosen) for name, chosen in sets.items()},
        "packages": [{"name": name.removeprefix(PREFIX), "version": package["version"],
                      "file": package["file"], "sha256": package["sha256"]}
                     for name, package in sorted(wanted.items())],
    }
    args.out.write_text(json.dumps(lock, indent=1) + "\n")
    print(f"msys2-lock: {len(wanted)} packages -> {args.out}")


if __name__ == "__main__":
    main()
