"""Content-keyed cache for the Rust half of the Apple build.

The Apple worker checks every job out into a new directory, so every source
file is newer than Cargo's fingerprints. Cargo then recompiles each path crate
of the ferrex-apple-ffi closure, and the fat-LTO static library after it, for
every triple in every job (about 105 s a slice), even when only Swift changed.

build.py keeps what it takes from Cargo here instead:
  slice/KEY     one triple's libferrex_apple_ffi.a and its native link line
  bindings/KEY  the generated Swift sources and C headers
KEY hashes exactly what that output is built from:
- every file of each path package in the closure (`cargo tree`, normal and
  build edges, for the host and all three Apple triples); tests/, benches/ and
  examples/ are left out of packages without a build script;
- name, version, source, features and Cargo.lock entry of every closure package;
- the workspace manifest (profiles, patches, inherited fields), rust-toolchain
  and .cargo config;
- rustc, cargo, Xcode and SDK versions, the exact Cargo command and the
  environment that changes Cargo, rustc or C compiler output.
Nothing else in the checkout is an input, so Swift-only changes and Cargo.lock
changes outside the closure reuse entries.

An entry is stored only after the build that produced it, and only when
Cargo's dep-info for that product names no checkout file outside the hashed
set. Every file is SHA-256 checked when used; a mismatch is a miss. The cache
holds at most MAX_BYTES (least recently used first) and never stores into the
Apple guest's free-space reserve. Python 3.9 compatible (the guest's build.py
runs under its Homebrew python3).
"""
import fcntl
import hashlib
import json
import os
from pathlib import Path
import platform
import re
import shutil
import subprocess
import time

SCHEMA = 1
ROOTS = ("ferrex-apple-ffi", "ferrex-uniffi-bindgen")
MAX_BYTES = 2 * 2**30
# guest-job.py recycles before each job until 30 GiB is free and fails the job
# when it cannot. It never sweeps this cache, so the cache must not eat into
# that reserve: older entries are evicted first, then storing is skipped.
RESERVE_BYTES = 30 * 2**30
ENTRY = "entry.json"
SKIPPED_PACKAGE_DIRS = ("tests", "benches", "examples")
WORKSPACE_FILES = ("Cargo.toml", "rust-toolchain", "rust-toolchain.toml", ".cargo/config", ".cargo/config.toml")
# Paths, parallelism and logging: they never change what is built.
VOLATILE = frozenset(("CARGO_TARGET_DIR", "CARGO_BUILD_JOBS", "CARGO_HOME", "CARGO_LOG", "CARGO_MAKEFLAGS",
                      "RUSTUP_HOME", "RUST_BACKTRACE", "RUST_LOG", "RUST_TEST_THREADS", "RUST_MIN_STACK"))
COMPILER = re.compile(r"((TARGET|HOST)_)?(CC|CXX|AR|RANLIB|CFLAGS|CXXFLAGS|CPPFLAGS|LDFLAGS|ARFLAGS)([_-][A-Za-z0-9_-]+)?"
                      r"|SDKROOT|DEVELOPER_DIR|[A-Z]+_DEPLOYMENT_TARGET")
PACKAGE = re.compile(r"(\S+) v(\S+)((?: \([^()]*\))*)")


def build_environment(environ):
    """The variables that change what Cargo, rustc or a build script's C compiler produce."""
    return {name: environ[name] for name in sorted(environ)
            if name not in VOLATILE and not name.startswith("CARGO_TERM_")
            and (name.startswith(("RUST", "CARGO")) or COMPILER.fullmatch(name))}


def file_digest(path):
    if not path.is_file():
        return "missing"
    digest = hashlib.sha256()
    with path.open("rb") as stream:
        for chunk in iter(lambda: stream.read(2**20), b""):
            digest.update(chunk)
    return digest.hexdigest()


def cargo_tree(root, targets):
    command = ["cargo", "tree", "--locked", "-e", "normal,build", "--prefix", "none", "--format", "{p}|{f}"]
    for name in ROOTS:
        command += ["-p", name]
    for triple in targets:
        command += ["--target", triple]
    return subprocess.run(command, cwd=root, check=True, text=True,
                          stdout=subprocess.PIPE, stderr=subprocess.PIPE).stdout


def parse_tree(text, root):
    """Closure packages from `cargo tree --format '{p}|{f}'`, and the checkout-relative path package directories."""
    root = Path(os.path.realpath(root))
    packages, directories = {}, set()
    for line in text.splitlines():
        line = line.strip()
        if line.endswith(" (*)"):
            line = line[:-4]
        if not line:
            continue
        described, _, features = line.rpartition("|")
        match = PACKAGE.fullmatch(described)
        if not match:
            raise ValueError("Unrecognized cargo tree line: " + line)
        name, version, notes = match.groups()
        notes = re.findall(r" \(([^()]*)\)", notes)
        source = next((note for note in notes if note != "proc-macro"), "")
        if source.startswith("/"):
            path = Path(os.path.realpath(source))
            if path != root and root not in path.parents:
                raise ValueError("Path package outside the checkout: " + name)
            source = "path+" + path.relative_to(root).as_posix()
            directories.add(path.relative_to(root).as_posix())
        package = packages.setdefault((name, version, source), {
            "name": name, "version": version, "source": source, "features": [], "proc_macro": False})
        package["features"] = sorted(set(package["features"]) | {features})
        package["proc_macro"] = package["proc_macro"] or "proc-macro" in notes
    if not directories:
        raise ValueError("cargo tree listed no path package")
    return [packages[key] for key in sorted(packages)], sorted(directories)


def lock_entries(text):
    """(name, version) -> the source and checksum of each matching Cargo.lock package."""
    entries = {}
    for block in re.split(r"(?m)^\[\[package\]\]\s*$", text)[1:]:
        fields = dict(re.findall(r'(?m)^(name|version|source|checksum) = "([^"]*)"\s*$', block))
        entries.setdefault((fields.get("name"), fields.get("version")), []).append(
            {key: fields[key] for key in ("source", "checksum") if key in fields})
    return {key: sorted(value, key=lambda item: json.dumps(item, sort_keys=True)) for key, value in entries.items()}


def package_files(root, directory):
    """Every tracked or unignored file of one path package (the inputs Cargo itself watches)."""
    listed = subprocess.run(["git", "ls-files", "-z", "--cached", "--others", "--exclude-standard", "--", directory],
                            cwd=root, check=True, stdout=subprocess.PIPE).stdout.decode()
    names = sorted({name for name in listed.split("\0") if name})
    manifest = root / directory / "Cargo.toml"
    if not manifest.is_file():
        raise ValueError("Path package without a manifest: " + directory)
    # Without a build script nothing but rustc reads the package, and rustc
    # never compiles tests/, benches/ or examples/ into the library. Dep-info
    # coverage (uncovered_inputs) catches a library that includes one anyway.
    if not ((root / directory / "build.rs").exists() or re.search(r"(?m)^\s*build\s*=", manifest.read_text())):
        prefix = "" if directory == "." else directory + "/"
        names = [name for name in names if name[len(prefix):].split("/", 1)[0] not in SKIPPED_PACKAGE_DIRS]
    return names


def closure_inputs(root, tree_text, lock_text):
    packages, directories = parse_tree(tree_text, root)
    lock = lock_entries(lock_text)
    for package in packages:
        entries = lock.get((package["name"], package["version"]))
        if not entries:
            raise ValueError("Closure package missing from Cargo.lock: {} {}".format(package["name"], package["version"]))
        package["lock"] = entries
    files = {}
    for directory in directories:
        for name in package_files(root, directory):
            files[name] = file_digest(root / name)
    for name in WORKSPACE_FILES:
        files[name] = file_digest(root / name)
    return {"packages": packages, "files": dict(sorted(files.items()))}


def toolchain():
    def output(*args):
        return subprocess.check_output(args, text=True, stderr=subprocess.STDOUT).strip()
    tools = {"rustc": output("rustc", "-vV"), "cargo": output("cargo", "-V")}
    if platform.system() == "Darwin":
        tools["xcode"] = output("xcodebuild", "-version")
        for sdk in ("iphoneos", "iphonesimulator", "macosx"):
            tools[sdk] = output("xcrun", "--sdk", sdk, "--show-sdk-version") + " " + \
                output("xcrun", "--sdk", sdk, "--show-sdk-build-version")
    return tools


def dep_info_paths(path):
    """The prerequisites of a Makefile-style dep-info file, unescaped."""
    paths = []
    for line in path.read_text().replace("\\\n", " ").splitlines():
        if line.startswith("#") or ": " not in line:
            continue
        for item in re.split(r"(?<!\\)\s+", line.split(": ", 1)[1].strip()):
            if item:
                paths.append(item.replace("\\ ", " "))
    return paths


def uncovered_inputs(paths, root, covered, ignore=()):
    """Checkout files a build read that the key did not hash. Generated files under `ignore` are outputs."""
    root = Path(os.path.realpath(root))
    ignore = [Path(os.path.realpath(path)) for path in ignore]
    missing = set()
    for item in paths:
        path = Path(os.path.realpath(item if os.path.isabs(item) else root / item))
        if any(path == skip or skip in path.parents for skip in ignore):
            continue
        if root in path.parents and path.relative_to(root).as_posix() not in covered:
            missing.add(path.relative_to(root).as_posix())
    return sorted(missing)


def clone(source, destination):
    """APFS clone where available (no copy, no space until either side changes), else a plain copy."""
    if platform.system() == "Darwin" and subprocess.run(
            ["cp", "-c", str(source), str(destination)], stderr=subprocess.DEVNULL).returncode == 0:
        return
    shutil.copyfile(source, destination)


class Entry:
    def __init__(self, path, record):
        self.files = path / "files"
        self.meta = record["meta"]
        self.origin = record["origin"]


class Store:
    """Entries under ROOT/v1/KIND/KEY, published by rename, evicted least recently used first."""

    def __init__(self, location, max_bytes=MAX_BYTES, reserve=RESERVE_BYTES, disk_usage=shutil.disk_usage):
        self.path = location / "v{}".format(SCHEMA)
        self.max_bytes, self.reserve, self.disk_usage = max_bytes, reserve, disk_usage
        self.pinned = set()
        if location.is_symlink() or self.path.is_symlink():
            raise ValueError("Refusing a symlinked cache directory")
        (self.path / "tmp").mkdir(parents=True, exist_ok=True)
        self.lock = (self.path / ".lock").open("a")
        try:
            fcntl.flock(self.lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
        except OSError:
            self.lock.close()
            raise ValueError("Another build holds the cache")
        for stale in (self.path / "tmp").iterdir():
            if not stale.is_symlink() and stale.is_dir():
                shutil.rmtree(stale)

    def close(self):
        self.lock.close()

    def entries(self):
        found = []
        for kind in sorted(self.path.iterdir()):
            if kind.name in ("tmp", ".lock") or kind.is_symlink() or not kind.is_dir():
                continue
            found += [entry for entry in kind.iterdir() if entry.is_dir() and not entry.is_symlink()]
        return sorted(found, key=lambda entry: entry.stat().st_mtime)

    @staticmethod
    def size(entry):
        return sum(path.lstat().st_size for path in entry.rglob("*") if path.is_file() and not path.is_symlink())

    def trim(self, need=0):
        """Evict unpinned entries until `need` more bytes fit the cap and leave the reserve free."""
        entries = self.entries()
        total = sum(self.size(entry) for entry in entries)
        for entry in entries:
            if total + need <= self.max_bytes and self.disk_usage(self.path).free - need >= self.reserve:
                break
            if entry in self.pinned:
                continue
            total -= self.size(entry)
            shutil.rmtree(entry)
        return total + need <= self.max_bytes and self.disk_usage(self.path).free - need >= self.reserve

    def load(self, kind, key):
        entry = self.path / kind / key
        if entry.is_symlink() or not entry.is_dir():
            return None
        try:
            record = json.loads((entry / ENTRY).read_text())
            if record.get("schema") != SCHEMA or record.get("kind") != kind or record.get("key") != key:
                raise ValueError("entry identity")
            for name, expected in record["files"].items():
                path = entry / "files" / name
                if path.is_symlink() or not path.is_file() or path.stat().st_size != expected["bytes"] or \
                        file_digest(path) != expected["sha256"]:
                    raise ValueError("entry file " + name)
            result = Entry(entry, record)
        except (OSError, ValueError, KeyError, TypeError):
            shutil.rmtree(entry, ignore_errors=True)
            return None
        os.utime(entry)
        self.pinned.add(entry)
        return result

    def save(self, kind, key, files, meta, origin, replace=False):
        """Store `files` ({name: source path}); returns why it was or was not stored.

        replace: a fresh build supersedes an existing entry (refresh) instead of keeping it.
        """
        final = self.path / kind / key
        if final.is_dir() and not replace:
            os.utime(final)
            self.pinned.add(final)
            return "present"
        need = sum(Path(source).stat().st_size for source in files.values())
        if not self.trim(need):
            return "skipped: cap or disk reserve"
        staging = self.path / "tmp" / "{}-{}-{}".format(kind, key, os.getpid())
        manifest = {}
        for name, source in sorted(files.items()):
            destination = staging / "files" / name
            destination.parent.mkdir(parents=True, exist_ok=True)
            clone(source, destination)
            manifest[name] = {"sha256": file_digest(destination), "bytes": destination.stat().st_size}
        (staging / ENTRY).write_text(json.dumps({"schema": SCHEMA, "kind": kind, "key": key, "files": manifest,
                                                  "meta": meta, "origin": origin}, indent=2, sort_keys=True) + "\n")
        final.parent.mkdir(exist_ok=True)
        replaced = final.is_dir()
        if replaced:
            shutil.rmtree(final)
        os.rename(staging, final)
        self.pinned.add(final)
        return "replaced" if replaced else "stored"


def cache_location(root, target_dir, environ):
    """FERREX_APPLE_CACHE_DIR, else beside the Cargo target directory.

    The Apple guest keys its target directories on Cargo.lock; a sibling (which
    its recycler never sweeps) survives Cargo.lock changes outside the closure.
    """
    configured = environ.get("FERREX_APPLE_CACHE_DIR")
    location = Path(configured) if configured else Path(target_dir).parent / "ferrex-apple-cache"
    resolved, root = Path(os.path.realpath(location)), Path(os.path.realpath(root))
    if resolved == root or root in resolved.parents:
        raise ValueError("The cache must live outside the checkout")
    return Path(os.path.abspath(location))


class RustCache:
    """One build.py run's view of the cache: its key inputs, read policy, store and report."""

    def __init__(self, root, target_dir, store, inputs, read, log=None):
        self.root, self.target_dir, self.store, self.inputs, self.read = root, target_dir, store, inputs, read
        self.log = log or (lambda event: print(json.dumps({"apple_rust_cache": event}), flush=True))
        self.events = []
        self.covered = set(inputs["files"])

    @classmethod
    def open(cls, root, target_dir, policy, targets, environ=None, log=None, tree=cargo_tree, tools=toolchain):
        """policy: use (read and store), refresh (store only) or off. None when off or unavailable."""
        log = log or (lambda event: print(json.dumps({"apple_rust_cache": event}), flush=True))
        if policy == "off":
            log({"policy": "off"})
            return None
        environ = os.environ if environ is None else environ
        started = time.monotonic()
        try:
            store = Store(cache_location(root, target_dir, environ))
            store.trim()
            versions = tools()
            host = re.search(r"(?m)^host: (\S+)$", versions["rustc"]).group(1)
            inputs = closure_inputs(root, tree(root, (host,) + tuple(targets)), (root / "Cargo.lock").read_text())
        except (OSError, ValueError, AttributeError, subprocess.CalledProcessError) as error:
            log({"policy": policy, "disabled": str(error)})
            return None
        inputs["toolchain"] = versions
        cache = cls(root, target_dir, store, inputs, policy == "use", log)
        cache.note({"policy": policy, "location": str(store.path), "closure_packages": len(inputs["packages"]),
                    "closure_files": len(inputs["files"]), "seconds": round(time.monotonic() - started, 2)})
        return cache

    def note(self, event):
        self.events.append(event)
        self.log(event)

    def key(self, kind, environ, **details):
        material = {"schema": SCHEMA, "kind": kind, "inputs": self.inputs,
                    "environment": build_environment(environ), "details": details}
        return hashlib.sha256(json.dumps(material, sort_keys=True, separators=(",", ":")).encode()).hexdigest()

    def load(self, kind, key, **labels):
        started = time.monotonic()
        entry = self.store.load(kind, key) if self.read else None
        event = dict(labels, kind=kind, key=key, result="hit" if entry else ("miss" if self.read else "not read"),
                     seconds=round(time.monotonic() - started, 2))
        if entry:
            event["origin"] = entry.origin
        self.note(event)
        return entry

    def save(self, kind, key, files, meta, dep_info, seconds, **labels):
        """Store a fresh build's output when its dep-info proves the key covered every checkout input."""
        event = dict(labels, kind=kind, key=key, build_seconds=round(seconds, 2))
        absent = [str(path) for path in dep_info if not path.is_file()]
        uncovered = [] if absent else uncovered_inputs(
            [item for path in dep_info for item in dep_info_paths(path)], self.root, self.covered, [self.target_dir])
        if absent:
            event["stored"] = "skipped: no dep-info " + ", ".join(absent)
        elif uncovered:
            event.update(stored="skipped: inputs outside the key", uncovered=uncovered[:20])
        else:
            origin = {"commit": os.environ.get("FERREX_DEV_COMMIT"), "created": time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime())}
            try:
                event["stored"] = self.store.save(kind, key, files, meta, origin, replace=not self.read)
            except OSError as error:
                event["stored"] = "skipped: " + str(error)
            event["bytes"] = sum(Path(source).stat().st_size for source in files.values())
        self.note(event)

    def report(self):
        return {"schema": SCHEMA, "read": self.read, "events": self.events}
