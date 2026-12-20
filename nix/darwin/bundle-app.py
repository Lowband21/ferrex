#!/usr/bin/env python3
"""Make a self-contained macOS app bundle from Nix-built Mach-O files.

bundle-app.py APP --binary BIN --scanner GST_PLUGIN_SCANNER --icd VULKAN_ICD_JSON
              --mpv LIBMPV --loader VULKAN_LOADER [--plugins DIR]... [--system DIR]...

APP must already hold Contents/Info.plist, Contents/MacOS/ferrex-player (the launcher
script) and Contents/Resources. This copies the player to Contents/MacOS/ferrex-player-bin,
the GStreamer plugin scanner beside it, the plugins to Contents/Resources/gstreamer-1.0 and
the Vulkan driver named by the ICD manifest (MoltenVK) to Contents/Frameworks with a
relative manifest in Contents/Resources/vulkan/icd.d. Every library they load from
/nix/store is copied to Contents/Frameworks and every reference is rewritten to @rpath, so
the bundle runs on a Mac without Nix. All Mach-O files are then re-signed ad hoc (rewriting
load commands invalidates the linker's signature). It refuses if any load command still
names /nix/store afterwards.

--system names a store directory whose libraries are the ones macOS itself ships in /usr/lib
(nixpkgs' Apple libiconv): references into it are pointed at /usr/lib instead of being
bundled, which also keeps it apart from a same-named GNU library that is bundled.

Needs otool, install_name_tool and codesign on PATH (cctools and sigtool in nixpkgs), with
CODESIGN_ALLOCATE set for sigtool.
"""
import argparse
import json
import os
from pathlib import Path
import shutil
import stat
import subprocess
import sys

STORE = "/nix/store/"


def run(*args):
    return subprocess.run(args, check=True, capture_output=True, text=True).stdout


def is_macho(path):
    if path.is_symlink() or not path.is_file():
        return False
    with path.open("rb") as stream:
        magic = stream.read(4)
    return magic in (b"\xcf\xfa\xed\xfe", b"\xce\xfa\xed\xfe", b"\xca\xfe\xba\xbe", b"\xfe\xed\xfa\xcf")


def dependencies(path):
    """Load-command library names, without the file's own install name."""
    lines = run("otool", "-L", str(path)).splitlines()[1:]
    names = [line.strip().split(" (compatibility")[0] for line in lines if line.strip()]
    own = run("otool", "-D", str(path)).splitlines()[1:]
    own = own[0].strip() if own else None
    return [name for name in names if name != own]


def rpaths(path):
    found, lines = [], run("otool", "-l", str(path)).splitlines()
    for index, line in enumerate(lines):
        if line.strip() == "cmd LC_RPATH":
            for follow in lines[index + 1:index + 4]:
                follow = follow.strip()
                if follow.startswith("path "):
                    found.append(follow[5:].split(" (offset")[0])
    return found


def resolve(name, origin, original_rpaths):
    """The /nix/store file a reference loads, or None for system and bundle references."""
    if name.startswith(STORE):
        return Path(name)
    if name.startswith("@rpath/"):
        for base in original_rpaths:
            base = base.replace("@loader_path", str(origin.parent))
            if base.startswith(STORE) and (Path(base) / name[7:]).exists():
                return Path(base) / name[7:]
    if name.startswith("@loader_path/") and str(origin).startswith(STORE):
        candidate = origin.parent / name[13:]
        if candidate.exists():
            return candidate
    return None


def writable_copy(source, target):
    shutil.copyfile(source, target)
    target.chmod(stat.S_IRUSR | stat.S_IWUSR | stat.S_IXUSR | stat.S_IRGRP | stat.S_IXGRP
                 | stat.S_IROTH | stat.S_IXOTH)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("app", type=Path)
    parser.add_argument("--binary", type=Path, required=True)
    parser.add_argument("--scanner", type=Path, required=True)
    parser.add_argument("--icd", type=Path, required=True)
    parser.add_argument("--loader", type=Path, required=True)
    parser.add_argument("--mpv", type=Path, required=True)
    parser.add_argument("--plugins", type=Path, action="append", default=[])
    parser.add_argument("--system", type=Path, action="append", default=[])
    args = parser.parse_args()
    system = [str(directory.resolve()) + "/" for directory in args.system]

    contents = args.app / "Contents"
    macos, frameworks = contents / "MacOS", contents / "Frameworks"
    plugins_dir = contents / "Resources" / "gstreamer-1.0"
    icd_dir = contents / "Resources" / "vulkan" / "icd.d"
    for directory in (macos, frameworks, plugins_dir, icd_dir):
        directory.mkdir(parents=True, exist_ok=True)

    # (bundle file, original store file, rpath the file uses to reach Frameworks)
    work = []
    writable_copy(args.binary, macos / "ferrex-player-bin")
    work.append((macos / "ferrex-player-bin", args.binary, "@executable_path/../Frameworks"))
    writable_copy(args.scanner, macos / "gst-plugin-scanner")
    work.append((macos / "gst-plugin-scanner", args.scanner, "@executable_path/../Frameworks"))
    for directory in args.plugins:
        for plugin in sorted(directory.iterdir()):
            if plugin.suffix in (".dylib", ".so") and is_macho(plugin.resolve()):
                target = plugins_dir / plugin.name
                if target.exists():
                    sys.exit(f"duplicate GStreamer plugin {plugin.name}")
                writable_copy(plugin.resolve(), target)
                work.append((target, plugin.resolve(), "@loader_path/../../Frameworks"))

    icd = json.loads(args.icd.read_text())
    driver = Path(icd["ICD"]["library_path"])
    if not driver.is_absolute():
        driver = (args.icd.parent / driver).resolve()
    driver = driver.resolve()
    writable_copy(driver, frameworks / driver.name)
    work.append((frameworks / driver.name, driver, "@loader_path"))
    icd["ICD"]["library_path"] = f"../../../Frameworks/{driver.name}"
    (icd_dir / args.icd.name).write_text(json.dumps(icd, indent=2) + "\n")

    # ash dynamically opens libvulkan.dylib. Keep the normal loader install
    # name for linked dependencies and make the dlopen spelling an alias.
    loader = args.loader.resolve(strict=True)
    writable_copy(loader, frameworks / args.loader.name)
    work.append((frameworks / args.loader.name, loader, "@loader_path"))
    copied = {driver.name: driver, args.loader.name: loader}
    collisions = set()
    queue = list(work)
    while queue:
        target, origin, rpath = queue.pop()
        original_rpaths = rpaths(target)
        for name in dependencies(target):
            source = resolve(name, origin, original_rpaths)
            if source is None:
                if name.startswith(STORE) or (name.startswith("@") and "nix" in name):
                    sys.exit(f"{target}: cannot resolve {name}")
                continue
            real = source.resolve()
            base = Path(name).name
            if any(str(real).startswith(prefix) for prefix in system):
                run("install_name_tool", "-change", name, f"/usr/lib/{base}", str(target))
                continue
            if base in copied and copied[base] != real:
                collisions.add(f"{base}: {copied[base]} and {real}")
                continue
            if base not in copied:
                copied[base] = real
                writable_copy(real, frameworks / base)
                entry = (frameworks / base, real, "@loader_path")
                work.append(entry)
                queue.append(entry)
            run("install_name_tool", "-change", name, f"@rpath/{base}", str(target))
        for old in original_rpaths:
            if old.startswith(STORE) or old.startswith("@loader_path"):
                run("install_name_tool", "-delete_rpath", old, str(target))
        if rpath not in rpaths(target):
            run("install_name_tool", "-add_rpath", rpath, str(target))
        # Libraries and GStreamer plugins carry their own install name (executables do not).
        if run("otool", "-D", str(target)).splitlines()[1:]:
            run("install_name_tool", "-id", f"@rpath/{target.name}", str(target))

    if collisions:
        sys.exit("different libraries share a name:\n  " + "\n  ".join(sorted(collisions)))
    if copied.get(args.mpv.name) != args.mpv.resolve(strict=True):
        sys.exit("the app must link the patched Vulkan libmpv")
    if "libvulkan.dylib" not in copied:
        (frameworks / "libvulkan.dylib").symlink_to(args.loader.name)
    elif copied["libvulkan.dylib"] != loader:
        sys.exit("conflicting Vulkan loaders in the bundle")
    leaks = []
    for target, _origin, _rpath in work:
        # The first line is the file's own path; only load commands matter.
        load = "\n".join(run("otool", "-l", str(target)).splitlines()[1:])
        if STORE in load:
            leaks.append(str(target))
        run("codesign", "-f", "-s", "-", str(target))
    if leaks:
        sys.exit("load commands still name /nix/store:\n  " + "\n  ".join(leaks))
    print(f"bundled {len(copied)} libraries and {len(list(plugins_dir.iterdir()))} plugins")


if __name__ == "__main__":
    main()
