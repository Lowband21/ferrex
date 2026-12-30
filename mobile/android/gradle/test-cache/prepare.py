#!/usr/bin/env python3
"""Prepare Ferrex's read-only Android unit-test inputs. No network without --fetch."""

import argparse
import hashlib
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import tomllib
import urllib.error
import urllib.request
import xml.etree.ElementTree as ET
import zipfile

HERE = Path(__file__).resolve().parent
GRADLE = HERE.parent
GRADLE_HOME = Path(os.environ.get("GRADLE_USER_HOME", Path.home() / ".gradle"))
MAVEN_HOME = Path.home() / ".m2/repository"
MODULES = GRADLE_HOME / "caches/modules-2/files-2.1"
CENTRAL = "https://repo.maven.apache.org/maven2/"
GOOGLE = "https://dl.google.com/dl/android/maven2/"
LOCK = HERE / "maven.lock"
NAME = "ferrex-android-tests"
PIN = HERE / "cache.sha256"


def sha256(path):
    with path.open("rb") as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest()


def lock(metadata):
    """Only select the components Gradle resolved for this build, never a whole user cache."""
    paths = {}
    for component in ET.parse(metadata).iterfind(".//{*}component"):
        group, module, version = (component.attrib[key] for key in ("group", "name", "version"))
        for artifact in component.findall("{*}artifact"):
            name = artifact.attrib["name"]
            checksums = artifact.findall("{*}sha256")
            if len(checksums) != 1 or checksums[0].find("{*}also-trust") is not None:
                raise SystemExit(f"Expected exactly one SHA-256 for {name}")
            digest = checksums[0].attrib["value"]
            # A variant can reference a sibling version's file (Guava Android).
            # The verification entry uses the requesting component's version.
            actual = version
            directory = MODULES / group / module
            if not any((directory / version).glob(f"*/{name}")):
                source = next((p for p in directory.glob(f"*/*/{name}") if sha256(p) == digest), None)
                if source:
                    actual = source.parents[1].name
            paths[f"{group.replace('.', '/')}/{module}/{actual}/{name}"] = digest
    if not paths:
        raise SystemExit(f"No verified artifacts in {metadata}")
    LOCK.write_text("# SHA-256, Maven coordinates and Gradle cache filename of each Android test input.\n"
                    + "".join(f"{paths[p]}  {p}\n" for p in sorted(paths)))
    print(f"Locked {len(paths)} files in {LOCK}")


def wrapper():
    properties = dict(line.split("=", 1) for line in
                      (GRADLE / "wrapper/gradle-wrapper.properties").read_text().splitlines()
                      if "=" in line and not line.startswith("#"))
    return properties["distributionUrl"].replace(r"\:", ":"), properties["distributionSha256Sum"]


def store_path():
    return Path(PIN.read_text().split()[1])


def seed_gate():
    """Give Legion's direct Gradle launcher the same pinned distribution as gradlew."""
    if not PIN.is_file() or not (GRADLE / "wrapper/gradle-wrapper.properties").is_file():
        return
    snapshot = store_path()
    if snapshot.parent != Path("/nix/store") or not snapshot.name.endswith("-" + NAME):
        return
    archive = wrapper()[0].rsplit("/", 1)[1]
    if not archive.startswith("gradle-") or not archive.endswith("-bin.zip"):
        return
    distribution = snapshot / archive.removesuffix("-bin.zip")
    if not os.access(distribution / "bin/gradle", os.X_OK):
        return
    # Only update the link in the slot. Preserve any existing unpacked copy.
    target = GRADLE_HOME / "ferrex-gate" / archive.removesuffix(".zip") / distribution.name
    if target.is_symlink():
        if target.readlink() == distribution:
            return
        target.unlink()
    elif target.exists():
        return
    target.parent.mkdir(parents=True, exist_ok=True)
    target.symlink_to(distribution, target_is_directory=True)


def snapshot_pin(root):
    """Record both the full digest and its Nix path so Gradle needs no Nix CLI at runtime."""
    verify(root, hashes=True)
    digest = subprocess.check_output(["nix-hash", "--type", "sha256", root], text=True).strip()
    path = subprocess.check_output(
        ["nix-store", "--print-fixed-path", "--recursive", "sha256", digest, NAME],
        text=True).strip()
    return f"{digest}  {path}\n"


def verify(cache, *, hashes):
    if not cache.is_dir():
        raise SystemExit(f"Missing Android test cache {cache}. See mobile/android/README.md to prepare it.")
    archive = wrapper()[0].rsplit("/", 1)[1]
    gradle = cache / archive.removesuffix("-bin.zip") / "bin/gradle"
    if not gradle.is_file():
        raise SystemExit(f"Missing pinned Gradle distribution: {gradle}")
    for rel, digest, _, _ in requirements():
        if rel == archive:
            continue
        path = cache / rel
        if not path.is_file():
            raise SystemExit(f"Missing Android test dependency: {path}")
        if hashes and sha256(path) != digest:
            raise SystemExit(f"SHA-256 mismatch for {path}")
    return gradle


def run(args):
    override = os.environ.get("FERREX_ANDROID_TEST_CACHE")
    cache = Path(override).resolve() if override else store_path()
    # The Nix store is immutable. Recheck bytes for an explicitly supplied staging directory.
    gradle = verify(cache, hashes=bool(override))
    print(f"Using offline Android test dependencies from {cache}", flush=True)
    os.environ["FERREX_ANDROID_TEST_CACHE"] = str(cache)
    if "--offline" not in args:
        args.insert(0, "--offline")
    os.execv(gradle, [str(gradle), *args])


def publish(root):
    """Keep each tested version rooted independently so a checkout can roll back."""
    if snapshot_pin(root) != PIN.read_text():
        raise SystemExit(f"Refusing to publish {root}: snapshot does not match {PIN.name}")
    expected = store_path()
    actual = subprocess.check_output(
        ["nix", "--extra-experimental-features", "nix-command", "store", "add", "--name", NAME, root],
        text=True).strip()
    if Path(actual) != expected:
        raise SystemExit(f"Unexpected test cache content: {actual}, expected {expected}")
    home = Path(os.environ.get("XDG_CACHE_HOME", Path.home() / ".cache"))
    link = home / "ferrex" / expected.name
    link.parent.mkdir(parents=True, exist_ok=True)
    subprocess.run(["nix-store", "--realise", "--add-root", link, actual], check=True)
    print(f"Shared Android test inputs: {actual}")


def requirements():
    """Yield destination, SHA-256, local candidates and authoritative download URL."""
    url, digest = wrapper()
    archive = url.rsplit("/", 1)[1]
    yield archive, digest, (GRADLE_HOME / "wrapper/dists").glob(f"*/*/{archive}"), url
    # The decoder preBuild runs for JVM tests too. Use its existing source pin.
    decoder = GRADLE.parent / "decoder-ffmpeg"
    native = json.loads((decoder / "native-config.json").read_text())
    source = f"ffmpeg-{native['ffmpeg']}.tar.xz"
    yield source, native["sha256"], [decoder / "build/native-downloads" / source], "https://ffmpeg.org/releases/" + source
    manifest = json.loads((HERE / "sdks.json").read_text())
    versions = tomllib.loads((GRADLE / "libs.versions.toml").read_text())["versions"]
    if manifest["robolectric"] != versions["robolectric"]:
        raise SystemExit("Update the SDK pins in sdks.json for this Robolectric version.")
    for sdk in manifest["sdks"].values():
        version = sdk["version"]
        name = f"android-all-instrumented-{version}.jar"
        path = f"org/robolectric/android-all-instrumented/{version}/{name}"
        yield f"sdks/{name}", sdk["sha256"], [MAVEN_HOME / path], CENTRAL + path
    for line in LOCK.read_text().splitlines():
        if not line or line.startswith("#"):
            continue
        digest, path = line.split()
        if Path(path).is_absolute() or ".." in Path(path).parts:
            raise SystemExit(f"Invalid Maven path: {path}")
        group, artifact, version, name = path.rsplit("/", 3)
        directory = MODULES / group.replace("/", ".") / artifact / version
        # AndroidX's Gradle metadata names the local artifact e.g. ui-release.aar
        # but its repository URL ends in ui-android-1.7.6.aar.
        if artifact.endswith("-android") and name == artifact.removesuffix("-android") + "-release.aar":
            path = f"{group}/{artifact}/{version}/{artifact}-{version}.aar"
        repo = GOOGLE if path.startswith(("androidx/", "com/android/", "com/google/testing/")) else CENTRAL
        yield f"maven/{path}", digest, directory.glob(f"*/{name}"), repo + path


def stage(root, fetch):
    # Keep the previous pin while preparing a refresh. Unchanged artifacts
    # can come from that snapshot even on a completely new worker.
    previous = store_path() if PIN.is_file() and PIN.read_text().strip() else None
    missing = []
    for rel, digest, candidates, url in requirements():
        dest = root / rel
        if dest.exists():
            if sha256(dest) != digest:
                raise SystemExit(f"SHA-256 mismatch for {dest}")
            continue
        dest.parent.mkdir(parents=True, exist_ok=True)
        source = previous / rel if previous else None
        if not source or not source.is_file() or sha256(source) != digest:
            source = next((p for p in candidates if p.is_file() and sha256(p) == digest), None)
        if source is None and not rel.startswith("maven/") and shutil.which("nix-store"):
            cached = subprocess.check_output(
                ["nix-store", "--print-fixed-path", "sha256", digest, dest.name], text=True)
            if Path(cached.strip()).is_file():
                source = Path(cached.strip())
        if not source and not fetch:
            missing.append(rel)
            continue
        with tempfile.NamedTemporaryFile(dir=dest.parent) as tmp:
            if source:
                with source.open("rb") as src:
                    shutil.copyfileobj(src, tmp)
            else:
                print(f"Fetching {url}", flush=True)
                try:
                    with urllib.request.urlopen(url, timeout=120) as response:
                        shutil.copyfileobj(response, tmp)
                except urllib.error.URLError as error:
                    raise SystemExit(f"Could not fetch {rel}: {error}") from error
            tmp.flush()
            if sha256(Path(tmp.name)) != digest:
                raise SystemExit(f"SHA-256 mismatch for {rel}")
            os.link(tmp.name, dest)
    if missing:
        raise SystemExit(f"{len(missing)} files missing. First missing input: {missing[0]}")
    archive = root / wrapper()[0].rsplit("/", 1)[1]
    with zipfile.ZipFile(archive) as dist:
        dist.extractall(root)
    (root / archive.name.removesuffix("-bin.zip") / "bin/gradle").chmod(0o755)
    archive.unlink()
    print(f"Staged {root}. Run the unit tests with FERREX_ANDROID_TEST_CACHE={root}")


if __name__ == "__main__":
    if sys.argv[1:2] == ["--run"]:
        run(sys.argv[2:])
    parser = argparse.ArgumentParser(description=__doc__)
    action = parser.add_mutually_exclusive_group(required=True)
    action.add_argument("--lock", type=Path, metavar="VERIFICATION_XML")
    action.add_argument("--stage", type=Path, metavar="DIRECTORY")
    action.add_argument("--pin", type=Path, metavar="DIRECTORY")
    action.add_argument("--publish", type=Path, metavar="DIRECTORY")
    action.add_argument("--seed-gate", action="store_true", help="link the pinned Gradle distribution in a Legion slot")
    parser.add_argument("--fetch", action="store_true", help="download missing, pinned files")
    args = parser.parse_args()
    if args.fetch and not args.stage:
        parser.error("--fetch requires --stage")
    if args.seed_gate:
        seed_gate()
    elif args.lock:
        lock(args.lock)
    elif args.pin:
        PIN.write_text(snapshot_pin(args.pin.resolve()))
    elif args.publish:
        publish(args.publish.resolve())
    else:
        stage(args.stage.resolve(), args.fetch)
