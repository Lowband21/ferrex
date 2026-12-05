#!/usr/bin/env python3
"""Fail closed on missing/skipped hosted XCTest cases in a retained native log.

Run after build.py apple-test, with its complete xcodebuild output. This evidence
index supplements the queue receipt and xcresult; it never turns a failed build,
source-only check or simulator boot into native acceptance.
"""
import argparse
import json
import os
from pathlib import Path
import re


def summarize(log, tests):
    expected = set()
    portable_only = []
    for path in sorted(tests.rglob("*.swift")):
        source = path.read_text()
        # These real HTTP socket tests are explicitly Linux-only in source.
        # Report them separately; they are never credited as native execution.
        if source.lstrip().startswith("#if os(Linux)\n") and source.rstrip().endswith("#endif"):
            portable_only.append(str(path.relative_to(tests)))
            continue
        owner = None
        for match in re.finditer(r"\bclass\s+(\w+)\s*:\s*XCTestCase|\bfunc\s+(test[A-Za-z0-9_]+)\s*\(", source):
            if match[1]:
                owner = match[1]
            else:
                if owner is None:
                    raise ValueError("Cannot identify XCTest owner: " + str(path))
                expected.add(owner + "/" + match[2])
    observed = {}
    # XCTest's serial hosted-test transcript, not xcodebuild's discovery summary.
    pattern = r"Test Case '-\[([^\] ]+)\s+(test[A-Za-z0-9_]+)\]' (passed|failed|skipped) \("
    for owner, name, state in re.findall(pattern, log):
        observed.setdefault(owner.split(".")[-1] + "/" + name, []).append(state)
    missing = sorted(expected - observed.keys())
    failed = sorted(name for name, states in observed.items() if "failed" in states)
    skipped = sorted(name for name, states in observed.items() if "skipped" in states)
    duplicates = sorted(name for name, states in observed.items() if len(states) != 1)
    passed = sorted(name for name, states in observed.items() if states == ["passed"])
    return {"expected_count": len(expected), "portable_only_sources": portable_only, "passed_count": len(passed), "failed_count": len(failed),
            "skipped_count": len(skipped), "missing": missing, "failed": failed, "skipped": skipped,
            "duplicate_results": duplicates, "passed": passed,
            "complete": bool(expected) and not (missing or failed or skipped or duplicates)
                        and "** TEST SUCCEEDED **" in log and "** TEST FAILED **" not in log}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--log", type=Path, required=True)
    parser.add_argument("--xcresult", type=Path, required=True)
    parser.add_argument("--output", type=Path, required=True)
    args = parser.parse_args()
    root = Path(__file__).resolve().parents[1]
    report = summarize(args.log.read_text(errors="replace"), root / "Tests")
    report.update(schema=1, commit=os.environ.get("FERREX_DEV_COMMIT"),
                  xcresult=str(args.xcresult), log=str(args.log), physical_device=False)
    report["complete"] = report["complete"] and args.xcresult.is_dir() and bool(report["commit"])
    args.output.write_text(json.dumps(report, indent=2, sort_keys=True) + "\n")
    print(json.dumps(report, sort_keys=True))
    if not report["complete"]:
        raise SystemExit("Native acceptance incomplete: inspect retained log, result bundle and report")


if __name__ == "__main__":
    main()
