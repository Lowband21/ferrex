#!/usr/bin/env python3
"""Run the complete queue-only Apple build and require every native case to pass.

Retains the native transcript, class-qualified inventory and actual xcresult
summary. A skipped/missing test, failed build or absent result is a failure.
Physical-device/signing and unlanded behavior are never implied by this result.
"""
import argparse
import json
from pathlib import Path
import subprocess
import sys


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--out", type=Path, required=True)
    parser.add_argument("--simulator", required=True)
    parser.add_argument("--media-fixtures")
    parser.add_argument("--media-fixtures-sha256")
    args = parser.parse_args()
    if bool(args.media_fixtures) != bool(args.media_fixtures_sha256):
        parser.error("media fixtures require both URL and SHA-256")
    out = args.out.resolve()
    scripts = Path(__file__).resolve().parent
    transcript = out.with_name(out.name + "-native.log")
    if out.exists() or transcript.exists():
        parser.error("output and transcript must be fresh")
    command = [sys.executable, str(scripts / "build.py"), "apple-test", "--xcode-state", "fresh",
               "--out", str(out), "--simulator", args.simulator]
    if args.media_fixtures:
        command += ["--media-fixtures", args.media_fixtures,
                    "--media-fixtures-sha256", args.media_fixtures_sha256]
    with transcript.open("x") as log:
        process = subprocess.Popen(command, stdout=subprocess.PIPE, stderr=subprocess.STDOUT,
                                   text=True, bufsize=1)
        for line in process.stdout:
            log.write(line)
            log.flush()
            print(line, end="", flush=True)
        build_status = process.wait()
    if not out.is_dir():
        raise SystemExit(build_status or "Native build produced no artifact directory")
    transcript.rename(out / "NativeTests.log")
    report_status = subprocess.run([
        sys.executable, str(scripts / "native_acceptance_report.py"),
        "--log", str(out / "NativeTests.log"), "--xcresult", str(out / "SimulatorTests.xcresult"),
        "--output", str(out / "Acceptance.json"),
    ]).returncode
    if build_status or report_status:
        raise SystemExit(build_status or report_status)
    report = json.loads((out / "Acceptance.json").read_text())
    expected = report["expected_count"]
    # The accepted reporter owns actual xcresult inspection and exact agreement
    # with the class-qualified inventory; keep one source for that acceptance rule.
    if not report["complete"]:
        raise SystemExit("Native acceptance report is incomplete")
    print(json.dumps({"native_acceptance": "passed", "commit": report["commit"],
                      "passed": expected, "failed": 0, "skipped": 0,
                      "xcresult": report["xcresult"], "physical_device": False}), flush=True)


if __name__ == "__main__":
    main()
