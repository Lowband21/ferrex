"""Keep one Apple suite's Xcode build state between queue jobs.

Every job builds from a fresh directory, so Xcode used to recompile every Swift
module, and unpack the 3 GiB VLCKit package, even for a one-line change.
Xcode rebuilds only what changed when its inputs keep their path, inode and
mtime. So the staged package is synchronized into one stable directory, where a
file is rewritten only when its bytes differ, and DerivedData and SourcePackages
stay beside it.

The state lives under the job's Cargo target: the guest keeps that for the
current Rust closure and evicts it under disk pressure. Each suite has its own.
A job takes it only when nothing casts doubt on it, and starts clean otherwise:

- the last job that used it finished and passed (one that failed, was cancelled
  or died leaves its `in-use` mark);
- the toolchain and this module's layout are the ones that built it;
- its last clean build is under a day old, so no stale output can outlive that.

Release and owner acceptance builds never use it. Python 3.9 compatible.
"""
import filecmp
import json
import os
from pathlib import Path
import shutil
import time

SCHEMA = 1
MAX_AGE = 24 * 3600
LIMIT = 14 * 2**30
# What Xcode itself writes beside the project; it is not staged, so it is not stale.
XCODE_OWNED = {"project.xcworkspace", "xcuserdata", ".swiftpm", ".build"}


def sync(fresh, kept):
    """Make `kept` hold exactly `fresh`'s files, touching only those whose bytes differ."""
    counts = {"same": 0, "changed": 0, "removed": 0}
    wanted = {path.relative_to(fresh) for path in fresh.rglob("*")}
    if kept.is_dir():
        for path in sorted(kept.rglob("*"), reverse=True):  # children before their directory
            inner = path.relative_to(kept)
            if XCODE_OWNED.intersection(inner.parts):
                continue
            source = fresh / inner
            directory = path.is_dir() and not path.is_symlink()
            if inner in wanted and not path.is_symlink() and directory == source.is_dir():
                continue
            if not directory:
                path.unlink()
                counts["removed"] += 1
            elif source.exists() or not any(path.iterdir()):
                shutil.rmtree(path)
    for inner in sorted(wanted):
        source, path = fresh / inner, kept / inner
        if source.is_dir():
            path.mkdir(parents=True, exist_ok=True)
            continue
        if path.is_file() and filecmp.cmp(source, path, shallow=False):
            counts["same"] += 1
        else:
            path.parent.mkdir(parents=True, exist_ok=True)
            with source.open("rb") as data, path.open("wb") as sink:  # in place: the inode stays
                shutil.copyfileobj(data, sink)
            counts["changed"] += 1
        shutil.copymode(source, path)
    return counts


def allocated(root):
    total = 0
    for directory, _, files in os.walk(root):
        for name in files:
            total += os.lstat(os.path.join(directory, name)).st_blocks * 512
    return total


class WarmXcode:
    def __init__(self, target, suite, toolchain, now=time.time):
        self.root = Path(target) / "apple-xcode" / suite
        self.stage = self.root / "FerrexApple"
        self.derived = self.root / "DerivedData"
        self.packages = self.root / "SourcePackages"
        self.toolchain, self.now = toolchain, now
        self.record, self.in_use = self.root / "state.json", self.root / "in-use"
        self.report = None

    def doubt(self):
        """Why the kept state cannot be used, or None."""
        if not self.root.is_dir():
            return "none kept"
        if self.in_use.exists():
            return "the last job that used it did not pass"
        try:
            state = json.loads(self.record.read_text())
        except (OSError, ValueError):
            return "its record is unreadable"
        if state.get("schema") != SCHEMA or state.get("toolchain") != self.toolchain:
            return "another toolchain or layout built it"
        if not 0 <= self.now() - state.get("clean_at", 0) < MAX_AGE:
            return "its last clean build is over a day old"
        self.clean_at = state["clean_at"]
        return None

    def begin(self, fresh):
        """Take the state for this job and stage `fresh` into it; clean when in doubt."""
        doubt = self.doubt()
        if doubt:
            if self.root.is_symlink():
                raise SystemExit("Refusing a symlinked Xcode state directory")
            shutil.rmtree(self.root, ignore_errors=True)
            self.root.mkdir(parents=True)
            self.clean_at = self.now()
        self.in_use.touch()
        self.report = {"warm": doubt is None, "clean_because": doubt, "files": sync(fresh, self.stage)}
        print(json.dumps({"apple_xcode_state": self.report}), flush=True)
        return self.stage

    def finish(self):
        """Only after the suite passed: leave the state for the next job, within its limit."""
        shutil.rmtree(self.derived / "device/Logs", ignore_errors=True)
        shutil.rmtree(self.derived / "simulator/Logs", ignore_errors=True)
        size = allocated(self.root)
        self.report["bytes"], self.report["kept"] = size, size <= LIMIT
        if size > LIMIT:
            shutil.rmtree(self.root)
        else:
            self.record.write_text(json.dumps({"schema": SCHEMA, "toolchain": self.toolchain,
                                               "clean_at": self.clean_at}) + "\n")
            self.in_use.unlink()
        print(json.dumps({"apple_xcode_state": {"bytes": size, "kept": size <= LIMIT}}), flush=True)
