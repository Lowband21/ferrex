"""Leave out the real-time playback tests while playback code is as it was when they last passed.

`CLASSES` play media in real time. On 24 December 2026 seven of them took 484 of the engineering
suite's 527 seconds of tests. When the whole suite passes, this records a hash of the playback code
beside the Rust cache on this Mac. For a day, a job with the same playback code leaves them out, and
its log and provenance name the commit they passed on. Without a record they run.

The list of playback code cannot name everything that could break playback. The daily run finds
the rest, and the other tests, some of which play media too, always run. Python 3.9 compatible.
"""
import hashlib
import json
import re
import subprocess
import time

CLASSES = ("FilmPlaybackAcceptanceTests", "NativeAuthorityPlaybackTests", "NativeBackgroundLifecycleTests",
           "NativeExcerptTests", "NativePlaybackProgressTests", "OwnerEngineAcceptanceTests",
           "PlaybackAuthenticationAcceptanceTests", "PlaybackRenewalRetryTests")
# Playback code: all this suite builds from mobile/ios, and the library's Rust files that decide how media plays.
IOS = ("mobile/ios", *(":(exclude,glob)mobile/ios/" + path for path in (
    "App/**", "AppTests/**", "Generated/**", "Sources/FerrexClient/**", "Sources/FerrexDesign/**",
    "scripts/test_*", "**/*.md")))
RUST = re.compile(r"/src/.*(playback|play_intent|track_selection|connection_lifecycle|access_lease)")
MAX_AGE = 24 * 3600
RECORDS = "playback-tests.json"


def recorded(cache):
    """{hash of the playback code: when and on which commit they last passed}"""
    try:
        return json.loads((cache.store.path / RECORDS).read_text())
    except (OSError, ValueError):
        return {}


def decide(cache, tools, root, now=time.time):
    """Whether this job runs them, and why. Without a cache it always does."""
    if not cache:
        return {"run": True, "because": "this job relies on no earlier pass"}
    ios = subprocess.check_output(["git", "ls-files", "-s", "--", *IOS], cwd=root, text=True)
    rust = {path: digest for path, digest in cache.inputs["files"].items() if RUST.search(path)}
    code = hashlib.sha256(json.dumps([tools, ios, rust], sort_keys=True).encode()).hexdigest()
    last = recorded(cache).get(code) if cache.read else None
    if not last:
        why = "no pass is recorded with this playback code"
    elif not 0 <= now() - last["passed_at"] < MAX_AGE:
        why = "their last pass is over a day old"
    else:
        why = None
    report = {"run": bool(why), "because": why or "they passed with this playback code within a day",
              "last_pass": last, "code": code}
    print(json.dumps({"apple_playback_tests": report}), flush=True)
    return report


def arguments(report, target):
    """xcodebuild's arguments to leave them out of a test target, unless this job runs them."""
    return [] if report["run"] else [f"-skip-testing:{target}/{name}" for name in CLASSES]


def passed(report, cache, commit, now=time.time):
    """Only after the whole suite passed: a run of them stands for the next day."""
    if cache and report["run"]:
        records = {**recorded(cache), report["code"]: {"commit": commit, "passed_at": int(now())}}
        (cache.store.path / RECORDS).write_text(json.dumps(records, indent=1) + "\n")
