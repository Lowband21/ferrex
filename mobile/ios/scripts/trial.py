"""Try a few simulator tests before a whole suite, and name the tests that failed.

A whole Apple suite keeps the Mac busy for 5 to 12 minutes. `mobile/ios/trial.txt` turns the same
job into a trial: it builds for the simulator only and runs just the tests the file names, one
`Class` or `Class/testName` a line. A trial always ends as failed, since only the whole suite is
evidence. The file is an input of both suites, so a change that still has it cannot land.

Python 3.9 compatible.
"""
from pathlib import Path
import re

NAME = "mobile/ios/trial.txt"
FILE = Path(__file__).resolve().parents[3] / NAME
# A test that hangs is ended after five minutes and the others still run. On 2026-12-24 the slowest took 34 seconds.
TIME_LIMIT = ("-test-timeouts-enabled", "YES", "-default-test-execution-time-allowance", "300",
              "-maximum-test-execution-time-allowance", "300")
CASE = re.compile(r"Test Case '-\[(?:\w+\.)?(\w+) (\w+)\]' (started|passed|failed|skipped|exceeded)")
ERROR = re.compile(r"([^/\s]+:\d+): error: -\[(?:\w+\.)?(\w+) (\w+)\] : (.*)")


def tests(file=FILE):
    """The tests to try, or None when the whole suite is to run."""
    if not file.exists():
        return None
    names = file.read_text().split()
    if not names or not all(re.fullmatch(r"\w+(/\w+)?", name) for name in names):
        raise SystemExit(f"{NAME} takes one test a line, as Class or Class/testName")
    return names


def arguments(target, names):
    """xcodebuild's arguments to run only `names` of a test target, or all of it for None."""
    return [f"-only-testing:{target}/{name}" for name in names or ()]


def started(log):
    """Whether the build finished and its tests began."""
    return "\nTest Suite '" in log


def result(log, names):
    """The last lines of a failed suite (`names` is None) or of any trial."""
    states = {f"{owner}/{test}": state for owner, test, state in CASE.findall(log)}
    found = {state: [test for test, last in states.items() if last == state]
             for state in ("passed", "failed", "skipped", "started", "exceeded")}
    broken = found["failed"] + found["exceeded"] + found["started"]
    lines = [f"{'Trial' if names else 'Suite'}: {len(found['passed'])} passed, {len(broken)} failed, {len(found['skipped'])} skipped"]
    why = {f"{owner}/{test}": f" ({place}: {error[:200]})" for place, owner, test, error in reversed(ERROR.findall(log))}
    lines += ["  failed: " + test + why.get(test, "") for test in found["failed"]]
    lines += ["  hung: " + test for test in found["exceeded"]]
    lines += ["  crashed: " + test for test in found["started"]]
    lines += ["  not in this suite: " + name for name in names or ()
              if not any(test == name or test.startswith(name + "/") for test in states)]
    if not started(log):
        lines = ["No test ran: the build failed, with its errors above"]
    if names:
        lines.append(f"A trial always ends as failed. Remove {NAME} to run the whole suite.")
    elif broken:
        lines.append(f"To try only those first, name them in {NAME}, one a line, in a scratch commit and run this "
                     "check on it: that leaves out the device build and every other test.")
    return "\n".join(lines)
