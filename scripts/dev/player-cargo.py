#!/usr/bin/env python3
"""Use the packaged desktop compositor patches for locked Cargo development builds."""

import hashlib
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import sys
import tempfile


ROOT = Path(__file__).resolve().parents[2]
ICED = "https://github.com/Lowband21/iced-ferrex.git"
REVISION = "577abb7fa132ecd160adb5c8dfaf5c187b4f888d"
SOURCE = f"git+{ICED}#{REVISION}"


def local_config(staged, cache, patches):
    host = next(line[6:] for line in subprocess.check_output(
        ["rustc", "-vV"], text=True).splitlines() if line.startswith("host: "))
    metadata = json.loads(subprocess.check_output([
        "cargo", "metadata", "--locked", "--format-version=1", "--filter-platform", host,
        *(["--offline"] if "--offline" in sys.argv else []),
    ]))
    packages = {p["name"]: Path(p["manifest_path"]).parent for p in metadata["packages"]
                if p["source"] == SOURCE or (p["name"], p["version"]) == ("winit", "0.30.13")}
    for name, patch in patches:
        if name not in packages:
            sys.exit(f"The pinned {name} source changed. Review the compositor patches first.")
        dest = staged / name
        if not dest.exists():
            shutil.copytree(packages[name], dest, ignore=shutil.ignore_patterns(".git", "target"))
        subprocess.run(["patch", "--batch", "--forward", "-p1", "-i", str(patch)],
                       cwd=dest, check=True)

    # Verify the hooks used by the desktop package before caching the sources.
    hooks = {
        "iced/winit/src/lib.rs": ("pub fn run_with_compositor<",
                                  "Compositor constructor must only run once",
                                  "request_inner_size(requested_size)"),
        "iced/winit/src/window/state.rs": ("fn resize_viewport(",),
    }
    if (staged / "winit").exists():
        hooks["winit/src/platform_impl/linux/wayland/window/state.rs"] = (
            "fn client_controls_both_dimensions(",)
    for file, markers in hooks.items():
        contents = (staged / file).read_text()
        if not all(marker in contents for marker in markers):
            sys.exit(f"Incomplete desktop compositor patch in {file}.")

    # Match the four redirects in Cargo.toml as well as direct git dependencies.
    with (staged / "config.toml").open("w") as config:
        for source in [ICED, "crates-io", "https://github.com/iced-rs/iced.git",
                       "https://github.com/Lowband21/iced-ferrix.git"]:
            print(f'[patch."{source}"]', file=config)
            for name, directory in packages.items():
                if name == "winit":
                    if source != "crates-io" or not (staged / name).exists():
                        continue
                    path = cache / name
                else:
                    if source != ICED and name not in ("iced", "iced_core", "iced_widget", "iced_wgpu"):
                        continue
                    path = cache / "iced" / directory.relative_to(packages["iced"])
                print(f"{name} = {{ path = {json.dumps(str(path))} }}", file=config)


def workspace():
    # Cargo records [patch] path sources in Cargo.lock. Give it a private
    # manifest with live links to the workspace and the same locked versions.
    config = os.environ.get("FERREX_WINDOWS_CARGO_CONFIG")
    patches = []
    if not config:
        patches.append(("iced", "iced-custom-compositor"))
        if sys.platform == "darwin":
            patches += [("iced", "iced-macos-fullscreen"), ("iced", "iced-macos-image-queue")]
        else:
            patches.append(("winit", "winit-wayland-zero-configure-resize"))
    patches = [(name, ROOT / "nix" / "patches" / f"{patch}.patch") for name, patch in patches]
    key = hashlib.sha256(str((ROOT, config)).encode())
    for path in [Path(__file__), ROOT / "Cargo.toml", ROOT / "Cargo.lock", *(p for _, p in patches)]:
        key.update(path.read_bytes())
    target = Path(os.environ.setdefault("CARGO_TARGET_DIR", str(ROOT / "target"))).resolve()
    cache = target / "ferrex-compositor" / key.hexdigest()
    if not cache.is_dir():
        cache.parent.mkdir(parents=True, exist_ok=True)
        with tempfile.TemporaryDirectory(dir=cache.parent) as directory:
            staged = Path(directory) / "source"
            work = staged / "workspace"
            work.mkdir(parents=True)
            for name in ("crates", "mobile", "vendor", "fixtures", ".sqlx", "README.md"):
                (work / name).symlink_to(ROOT / name)
            shutil.copyfile(ROOT / "Cargo.toml", work / "Cargo.toml")
            lock = (ROOT / "Cargo.lock").read_text()
            if SOURCE not in lock:
                sys.exit("Review the compositor patch against the new Iced revision.")
            lock = lock.replace(f'source = "{SOURCE}"\n', "")
            # The Windows cross shell also supplies a path-patched winit.
            if config or any(name == "winit" for name, _ in patches):
                lock = re.sub(r'(name = "winit"\nversion = "0\.30\.13"\n)source = .*\nchecksum = .*\n',
                              r"\1", lock)
            (work / "Cargo.lock").write_text(lock)
            if not config:
                local_config(staged, cache, patches)
            try:
                staged.rename(cache)
            except OSError:
                if not cache.is_dir():  # Another invocation finished first.
                    raise
    return cache / "workspace" / "Cargo.toml", config or cache / "config.toml"


def main():
    if len(sys.argv) < 2 or sys.argv[1] not in ("build", "check", "clippy", "run", "test"):
        sys.exit("usage: player-cargo.py {build|check|clippy|run|test} -p PACKAGE [CARGO_ARGS...]")
    os.chdir(ROOT)
    manifest, config = workspace()
    os.execvp("cargo", ["cargo", sys.argv[1], "--locked", "--manifest-path", str(manifest),
                        "--config", str(config), "--features", "mpv-vulkan-composited", *sys.argv[2:]])


if __name__ == "__main__":
    main()
