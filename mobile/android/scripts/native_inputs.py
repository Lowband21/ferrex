#!/usr/bin/env python3
"""One Cargo-resolved input closure for Gradle and shared-target freshness.

Resolve both the linked library and its host binding generator. Cargo owns path,
workspace, target, build and patched dependencies; registry/git sources are
immutable under Cargo.lock. Keep all files in reachable local packages (including
build.rs, include_bytes! assets and uniffi.toml), not just Rust sources.
"""
import hashlib
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys

REPO = Path(__file__).resolve().parents[3]
LIBRARIES = {"presentation-ffi": "ferrex-presentation-ffi", "connectivity-ffi": "ferrex-connect-ffi"}
GENERATOR = "ferrex-uniffi-bindgen"
IGNORED_DIRS = {"target", ".git", ".jj", "__pycache__"}


def local_package_dirs(metadata, repo, module):
    packages = {p["id"]: p for p in metadata["packages"]}
    nodes = {n["id"]: n for n in metadata["resolve"]["nodes"]}
    pending = []
    for name in (LIBRARIES[module], GENERATOR):
        matches = [p["id"] for p in packages.values()
                   if p["name"] == name and p["source"] is None]
        if len(matches) != 1:
            raise ValueError(f"expected one local {name}, found {len(matches)}")
        pending.extend(matches)
    visited, directories = set(), set()
    while pending:
        package_id = pending.pop()
        if package_id in visited:
            continue
        visited.add(package_id)
        package = packages[package_id]
        if package["source"] is None:
            directory = Path(package["manifest_path"]).resolve().parent
            # External mutable packages cannot be represented by this checkout.
            directory.relative_to(repo)
            directories.add(directory)
        pending.extend(nodes[package_id]["dependencies"])
    return directories


def tree_files(directory):
    for root, dirs, files in os.walk(directory):
        dirs[:] = sorted(d for d in dirs if d not in IGNORED_DIRS)
        for name in sorted(files):
            path = Path(root) / name
            if path.is_file():
                yield path


def input_groups(repo, module):
    """Keep local packages separate so a change only invalidates the affected crates."""
    repo = repo.resolve()
    metadata = json.loads(subprocess.check_output(
        ["cargo", "metadata", "--locked", "--format-version", "1"], cwd=repo, text=True))
    packages = {directory.relative_to(repo).as_posix(): sorted(tree_files(directory))
                for directory in local_package_dirs(metadata, repo, module)}
    files = set()
    # These affect resolution, profiles, compiler/linker options, the devShell,
    # Android ABI/minSdk/NDK selection, or how bindings/libraries are generated.
    for name in ("Cargo.toml", "Cargo.lock", "flake.nix", "flake.lock",
                 "rust-toolchain", "rust-toolchain.toml", "nix/dev-toolchain.nix",
                 "mobile/android/decoder-ffmpeg/native-config.json",
                 f"mobile/android/{module}/build.gradle.kts",
                 "mobile/android/scripts/native_inputs.py", "mobile/android/scripts/host_ffi.py"):
        if (repo / name).is_file():
            files.add(repo / name)
    for name in (".cargo", f"mobile/android/{module}/scripts"):
        files.update(tree_files(repo / name))
    return sorted(files), packages


def input_files(repo=REPO, module="presentation-ffi"):
    common, packages = input_groups(repo, module)
    return sorted(set(common).union(*packages.values()))


def fingerprint(files, repo=REPO):
    digest = hashlib.sha256()
    for path in files:
        name = path.relative_to(repo).as_posix().encode()
        content = path.read_bytes()
        for value in (name, content):
            digest.update(len(value).to_bytes(8, "big"))
            digest.update(value)
    return digest.hexdigest()


def retain_bindgen(package):
    """Keep the last verified package alive until the queue reclaims this slot."""
    cache = Path(os.environ.get("XDG_CACHE_HOME", ""))
    if not cache.is_absolute():
        return
    link = cache / "ferrex/android-bindgen"
    try:
        if link.is_symlink() and link.readlink() == package:
            return
        link.parent.mkdir(parents=True, exist_ok=True)
        # Register an existing output, without a derivation or substitutes.
        # A plain symlink does not protect it from Nix garbage collection.
        subprocess.run(["nix-store", "--option", "substitute", "false", "--realise",
                        "--indirect", "--add-root", link, package],
                       stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, timeout=5, check=True)
    except (OSError, subprocess.SubprocessError):
        pass  # Retention is optional. Recheck the executable before selecting it.


def cached_bindgen(repo):
    """Look up this checkout's generator without starting a Nix build during a gate."""
    if (not os.environ.get("FERREX_DEV_COMMIT") or os.environ.get("FERREX_SOURCES_DATED")
            or not (repo / ".git").exists() or not (repo / "nix/android-bindgen.nix").is_file()):
        return None
    try:
        # Git flakes omit untracked sources. Build those edits with Cargo.
        if subprocess.check_output(["git", "ls-files", "--others", "--", "crates/" + GENERATOR],
                                   cwd=repo, timeout=10):
            return None
        path = Path(subprocess.check_output(
            ["nix", "--extra-experimental-features", "nix-command flakes", "eval", "--offline",
             "--no-update-lock-file", "--raw", ".#ferrex-android-bindgen.outPath"],
            cwd=repo, text=True, timeout=15, stderr=subprocess.DEVNULL).strip())
        tool = path / "bin/uniffi-bindgen"
        if path.parent != Path("/nix/store") or not os.access(tool, os.X_OK):
            return None
        # The package is built in isolation. Compare effective versions and
        # features, ignoring only the workspace path on the first line.
        current = subprocess.check_output(
            ["cargo", "tree", "--frozen", "--color", "never", "-p", GENERATOR, "-e", "normal,build",
             "--prefix", "none", "--format", "{p}|{f}"], cwd=repo, text=True, timeout=15)
        dependencies = current.splitlines()[1:]
        if dependencies and dependencies == (path / "tree.txt").read_text().splitlines()[1:]:
            retain_bindgen(path)
            return tool if os.access(tool, os.X_OK) else None
    except (OSError, subprocess.SubprocessError):
        pass
    return None


def host_identity(repo=REPO):
    """Identity of the queue's host toolchain. Keep variable values out of Gradle reports."""
    tools = {}
    for tool in ("cargo", "rustc"):
        # In the dev shell the resolved Cargo wrapper also pins the nightly
        # toolchain and linker configuration used for host builds.
        tools[tool] = [str(Path(shutil.which(tool)).resolve()),
                       subprocess.check_output([tool, "-Vv"], cwd=repo, text=True)]
    volatile = {"CARGO_BUILD_JOBS", "CARGO_TERM_COLOR", "RUST_TEST_THREADS"}
    env = {k: v for k, v in os.environ.items() if k not in volatile and
           (k.startswith(("CARGO_", "RUST", "CC_", "CXX_", "NIX_CC", "NIX_CFLAGS", "NIX_LDFLAGS", "PKG_CONFIG"))
            or k in ("CC", "CXX", "AR", "LD", "CFLAGS", "CXXFLAGS", "LDFLAGS", "FERREX_CRANELIFT"))}
    cargo = Path(os.environ.get("CARGO_HOME", Path.home() / ".cargo"))
    configs = {name: hashlib.sha256((cargo / name).read_bytes()).hexdigest()
               for name in ("config", "config.toml") if (cargo / name).is_file()}
    # Rust can embed source paths. Keep the native cache local to this checkout.
    key = [str(repo.resolve()), sys.executable, tools, env, configs]
    return hashlib.sha256(json.dumps(key, sort_keys=True).encode()).hexdigest()


if __name__ == "__main__":
    if sys.argv[1] == "--cached-bindgen":
        print(cached_bindgen(REPO) or "")
        sys.exit(0)
    if sys.argv[1] == "--host-identity":
        print(host_identity())
        sys.exit(0)
    # Newline-delimited repo-relative paths; Gradle consumes this exact set.
    for path in input_files(module=sys.argv[1]):
        print(path.relative_to(REPO).as_posix())
