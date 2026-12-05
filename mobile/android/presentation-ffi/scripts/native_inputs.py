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
import subprocess

REPO = Path(__file__).resolve().parents[4]
ROOT_PACKAGES = ("ferrex-presentation-ffi", "ferrex-uniffi-bindgen")
IGNORED_DIRS = {"target", ".git", ".jj", "__pycache__"}


def local_package_dirs(metadata, repo):
    packages = {p["id"]: p for p in metadata["packages"]}
    nodes = {n["id"]: n for n in metadata["resolve"]["nodes"]}
    pending = []
    for name in ROOT_PACKAGES:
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


def input_files(repo=REPO):
    repo = repo.resolve()
    metadata = json.loads(subprocess.check_output(
        ["cargo", "metadata", "--locked", "--format-version", "1"], cwd=repo, text=True))
    files = set()
    for directory in local_package_dirs(metadata, repo):
        files.update(tree_files(directory))
    # These affect resolution, profiles, compiler/linker options, the devShell,
    # Android ABI/minSdk/NDK selection, or how bindings/libraries are generated.
    for name in ("Cargo.toml", "Cargo.lock", "flake.nix", "flake.lock",
                 "rust-toolchain", "rust-toolchain.toml", "nix/dev-toolchain.nix",
                 "mobile/android/decoder-ffmpeg/native-config.json",
                 "mobile/android/presentation-ffi/build.gradle.kts"):
        if (repo / name).is_file():
            files.add(repo / name)
    for name in (".cargo", "mobile/android/presentation-ffi/scripts"):
        files.update(tree_files(repo / name))
    return sorted(files, key=lambda p: p.relative_to(repo).as_posix())


def fingerprint(files, repo=REPO):
    digest = hashlib.sha256()
    for path in files:
        name = path.relative_to(repo).as_posix().encode()
        content = path.read_bytes()
        for value in (name, content):
            digest.update(len(value).to_bytes(8, "big"))
            digest.update(value)
    return digest.hexdigest()


if __name__ == "__main__":
    # Newline-delimited repo-relative paths; Gradle consumes this exact set.
    for path in input_files():
        print(path.relative_to(REPO).as_posix())
