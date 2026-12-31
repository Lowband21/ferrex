#!/usr/bin/env python3
"""Queue-only Apple dependency assembly. No installation, publishing or certificate
signing; hosted simulator tests run ad-hoc signed (see simulator_signing.py).

host-bindings: real host Rust library, two independent binding generations,
C header compilation and a source/hash manifest (works on Linux).
apple: the same checks plus device/simulator XCFramework and staged Swift package.
apple-test --simulator-only: development loop, this Mac's simulator slice only.
Rust outputs are reused through apple_cache.py's content-keyed cache.
client / client-test: the product client (FerrexApp scheme) only; see client().
release: an unsigned Release FerrexApp archive with the queue's version; see release().
Outputs must be a fresh directory outside the checkout; tracked sources never change.
Each Apple suite stages only what it builds (stage_suite): the client modes leave out the
engineering app and tests, the engineering modes the product client. The landing queue
keys each suite's native evidence on the same split, so both must change together.
Every step prints an `apple_phase` line with its duration; provenance keeps them as `phases`.
client-test and apple-test keep their Xcode build state for the suite's next job; see warm_xcode.py.
With mobile/ios/trial.txt they only try the simulator tests it names; see trial.py.
apple-test leaves out the real-time playback tests while playback code is unchanged; see playback_tests.py.
"""
import argparse
import atexit
import contextlib
import hashlib
import json
import os
from pathlib import Path
import platform
import plistlib
import re
import shlex
import shutil
import subprocess
import time

from apple_cache import RustCache
from local_engine import stage_fixture_archive
from project import CLIENT_BUNDLE_ID, generate as generate_project
from release_archive import package as package_release, release_version
from fixture_decoders import generate as generate_fixture_decoders
import playback_tests
import simulator_signing
import trial
from warm_xcode import WarmXcode

ROOT = Path(__file__).resolve().parents[3]
IOS = ROOT / "mobile/ios"
MODULES = ("FerrexPresentationCore", "FerrexPresentationFfi", "FerrexConnectFfi")
REMOTE_MODULE = "FerrexRemoteCoreFfi"
TARGETS = ("aarch64-apple-ios", "aarch64-apple-ios-sim", "x86_64-apple-ios")
LIBRARY = "libferrex_apple_ffi.a"
CLIENT_MODES = ("client", "client-test", "release")
ENGINEERING_MODES = ("apple", "apple-test")
# The product app target and shared scheme scripts/project.py generates.
CLIENT_APP = "FerrexApp"
# Source modules only the product client builds (Package.swift's clientTargets).
CLIENT_SOURCES = ("FerrexClient", "FerrexDesign")
# The gates' Debug builds: the index store only serves an editor.
BUILD_SETTINGS = ("COMPILER_INDEX_STORE_ENABLE=NO",)
# Each step's duration, in order, for the log and provenance.
PHASES = []


@contextlib.contextmanager
def phase(name):
    """Time one build step: an `apple_phase` line in the log, and `phases` in provenance."""
    started = time.monotonic()
    try:
        yield
    finally:
        seconds = round(time.monotonic() - started, 1)
        PHASES.append({"phase": name, "seconds": seconds})
        print(json.dumps({"apple_phase": name, "seconds": seconds}), flush=True)


def stage_suite(mode):
    """The Apple suite a mode builds: "client", "engineering", or None for both (host checks)."""
    return "client" if mode in CLIENT_MODES else "engineering" if mode in ENGINEERING_MODES else None


def staged_switch(manifest, name):
    """Package.swift with one of its staging switches (`let NAME = true`) turned off."""
    on, off = f"\nlet {name} = true\n", f"\nlet {name} = false\n"
    if manifest.count(on) != 1:
        raise SystemExit(f"Package.swift needs exactly one `let {name} = true` staging switch")
    return manifest.replace(on, off)


def run(*args, **kwargs):
    print("+", " ".join(map(str, args)), flush=True)
    subprocess.run([str(a) for a in args], cwd=ROOT, check=True, **kwargs)


def output(*args):
    return subprocess.check_output([str(a) for a in args], cwd=ROOT, text=True).strip()


def digest(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


def hashes(directory):
    return {str(p.relative_to(directory)): digest(p) for p in sorted(directory.rglob("*")) if p.is_file() and not {".build", "DerivedData", "SourcePackages"}.intersection(p.relative_to(directory).parts)}


def cleanup_build_caches(out):
    """Keep products/evidence, discard only this fresh invocation's intermediates.

    Also runs on ordinary build failures, leaving room for the queue receipt.
    Never prune shared Rust/SwiftPM caches, another job, apps or xcresult bundles.
    """
    paths = [out / "SourcePackages"]
    for platform_name in ("device", "simulator"):
        derived = out / "DerivedData" / platform_name
        paths.extend(derived / name for name in (
            "Build/Intermediates.noindex", "ModuleCache.noindex",
            "SDKStatCaches.noindex", "Index.noindex", "SourcePackages",
        ))
    for path in paths:
        if path.exists() and not path.is_symlink() and path.resolve().is_relative_to(out.resolve()):
            shutil.rmtree(path)


def modules(out):
    return MODULES + ((REMOTE_MODULE,) if (out / "bindings-a" / (REMOTE_MODULE + ".swift")).exists() else ())


def bindings(out, target, cache=None):
    """Generated Swift and headers; returns the host library, its hash and the cache entry used, if any.

    A hit reuses sources that an identical input key generated (twice, byte for
    byte) in an earlier run; the host library is then not built at all.
    """
    build = ("cargo", "build", "--locked", "-p", "ferrex-apple-ffi", "-p", "ferrex-uniffi-bindgen")
    flags = ("--language", "swift", "--no-format", "--metadata-no-deps")
    library = target / "debug" / ("libferrex_apple_ffi.dylib" if platform.system() == "Darwin" else "libferrex_apple_ffi.so")
    key = cache and cache.key("bindings", os.environ, build=build, generate=flags, config=digest(IOS / "bindings.toml"))
    entry = cache and cache.load("bindings", key)
    if entry:
        shutil.copytree(entry.files, out / "bindings-a")
        library_sha256 = entry.meta["host_library_sha256"]
    else:
        started = time.monotonic()
        run(*build)
        for name in ("bindings-a", "bindings-b"):
            run(target / "debug/uniffi-bindgen", "generate", "--library", library, "--config", IOS / "bindings.toml",
                "--out-dir", out / name, *flags)
        if hashes(out / "bindings-a") != hashes(out / "bindings-b"):
            raise SystemExit("Swift binding generation is not reproducible")
        library_sha256 = digest(library)
        if cache:
            generated = {p.relative_to(out / "bindings-a").as_posix(): p for p in (out / "bindings-a").rglob("*") if p.is_file()}
            cache.save("bindings", key, generated, {"host_library_sha256": library_sha256},
                       [library.with_suffix(".d"), target / "debug/uniffi-bindgen.d"], time.monotonic() - started)
    first = hashes(out / "bindings-a")
    expected = {m + ".swift" for m in modules(out)} | {m + "FFI.h" for m in modules(out)}
    if set(first) != expected:
        raise SystemExit(f"Unexpected binding inventory: {sorted(first)}")
    headers = out / "Headers"
    headers.mkdir()
    for module in modules(out):
        shutil.copy2(out / "bindings-a" / (module + "FFI.h"), headers)
    (headers / "FerrexNative.h").write_text("".join(f'#include "{m}FFI.h"\n' for m in modules(out)))
    (headers / "module.modulemap").write_text('module FerrexNative {\n  header "FerrexNative.h"\n  export *\n}\n')
    run("clang", "-fsyntax-only", "-x", "c", "-Werror", "-Wno-unused-command-line-argument", headers / "FerrexNative.h")
    return library, library_sha256, entry


def package(out, suite=None):
    """The staged Swift package: both apps, or only `suite`'s ("client" or "engineering")."""
    if suite not in (None, "client", "engineering"):
        raise SystemExit(f"Unknown Apple suite: {suite}")
    stage = out / "FerrexApple"
    stage.mkdir()
    manifest = (IOS / "Package.swift").read_text()
    remote = REMOTE_MODULE in modules(out)
    manifest = manifest.replace("// REMOTE_PRODUCTS", f'.library(name: "{REMOTE_MODULE}", targets: ["{REMOTE_MODULE}"]),' if remote else "")
    manifest = manifest.replace("// REMOTE_TARGETS", f'.target(name: "{REMOTE_MODULE}", dependencies: ["FerrexNative"]),' if remote else "")
    manifest = manifest.replace("// REMOTE_DEPENDENCY", f'"{REMOTE_MODULE}",' if remote else "")
    if suite == "client":
        manifest = staged_switch(manifest, "stagesEngineeringTests")
    elif suite == "engineering":
        manifest = staged_switch(manifest, "stagesClient")
    (stage / "Package.swift").write_text(manifest)
    for source in sorted((IOS / "Sources").iterdir()):
        # Every committed native module; never a stale generated binding directory.
        if source.is_dir() and source.name not in MODULES + (REMOTE_MODULE,):
            if suite == "engineering" and source.name in CLIENT_SOURCES:
                continue
            shutil.copytree(source, stage / "Sources" / source.name)
    if suite != "client":
        shutil.copytree(IOS / "Tests", stage / "Tests")
        shutil.copytree(ROOT / "fixtures/presentation", stage / "Tests/PresentationFixtures/Corpus")
        shutil.copytree(ROOT / "fixtures/remote", stage / "Tests/ClientContracts/RemoteCorpus")
    for module in modules(out):
        path = stage / "Sources" / module
        path.mkdir(parents=True)
        source = (out / "bindings-a" / (module + ".swift")).read_text()
        # UniFFI 0.32 assumes external Swift types share a compilation module.
        # Our explicit module boundary imports their public converters instead.
        if module == "FerrexPresentationFfi":
            source = "import FerrexPresentationCore\n" + source
        (path / (module + ".swift")).write_text(source)
    if suite != "client":
        count = generate_fixture_decoders(out / "bindings-a", stage / "Tests/PresentationFixtures/GeneratedFixtureDecoders.swift")
        print(f"Generated fixture readers for {count} real Swift types", flush=True)
        shutil.copytree(IOS / "EngineeringApp", stage / "EngineeringApp")
    if suite != "engineering":
        stage_client(out, stage)
    return stage


def stage_client(out, stage):
    """Product client inputs beside the engineering ones; Tests/** is never touched."""
    reserved = ("Sources/FerrexDesign/Generated", "AppTests/Generated", "AppTests/Fixtures")
    for path in reserved:
        if (IOS / path).exists():
            raise SystemExit(f"mobile/ios/{path} is reserved for staged inputs; commit nothing there")
    tokens = stage / "Sources/FerrexDesign/Generated"
    tokens.mkdir()
    shutil.copy2(IOS / "Generated/FerrexTokens.swift", tokens)
    shutil.copytree(IOS / "App", stage / "App")
    shutil.copytree(IOS / "AppTests", stage / "AppTests")
    shutil.copytree(ROOT / "fixtures/presentation", stage / "AppTests/Fixtures/PresentationCorpus")
    shutil.copytree(ROOT / "fixtures/remote", stage / "AppTests/Fixtures/RemoteCorpus")
    shutil.copytree(ROOT / "crates/ferrex-api-types/fixtures/broadcast",
                    stage / "AppTests/Fixtures/BroadcastCorpus")
    # The same test-only typed fixture readers the engineering tests use, so
    # client tests replay the canonical corpus through the real generated types.
    readers = stage / "AppTests/Generated"
    readers.mkdir()
    shutil.copy2(IOS / "Tests/PresentationFixtures/FixtureJSON.swift", readers)
    count = generate_fixture_decoders(out / "bindings-a", readers / "GeneratedFixtureDecoders.swift")
    print(f"Generated client fixture readers for {count} real Swift types", flush=True)


def rust_slice(target, triple, env, cache):
    """One triple's static library and native link line: a verified cache entry, or Cargo (then stored)."""
    with phase("rust " + triple):
        return _rust_slice(target, triple, env, cache)


def slice_profile(triple):
    """The device library is built as it ships. A simulator library only runs tests, so it skips LTO."""
    return "apple-ffi" if triple == TARGETS[0] else "apple-ffi-simulator"


def _rust_slice(target, triple, env, cache):
    profile = slice_profile(triple)
    command = ["cargo", "rustc", "--locked", "-p", "ferrex-apple-ffi", "--lib", "--crate-type", "staticlib",
               "--profile", profile, "--target", triple, "--", "--print", "native-static-libs"]
    key = cache and cache.key("slice", env, command=command)
    entry = cache and cache.load("slice", key, triple=triple)
    if entry:
        return entry.files / LIBRARY, entry.meta["native_static_libs"]
    started = time.monotonic()
    built = subprocess.run(command, cwd=ROOT, env=env, text=True, stdout=subprocess.PIPE, stderr=subprocess.STDOUT)
    print(built.stdout, flush=True)
    built.check_returncode()
    lines = re.findall(r"native-static-libs: (.+)", built.stdout)
    if not lines:
        raise SystemExit("Rust did not report its required Apple native link dependencies")
    library = target / triple / profile / LIBRARY
    if cache:
        # Before any Swift compiles, so a Swift failure still leaves the slice reusable.
        cache.save("slice", key, {LIBRARY: library}, {"native_static_libs": lines[-1]},
                   [library.with_suffix(".d")], time.monotonic() - started, triple=triple)
    return library, lines[-1]


def apple(out, target, stage, triples=TARGETS, cache=None):
    if platform.system() != "Darwin":
        raise SystemExit("Apple SDK linking requires an isolated macOS queue runner")
    if "release: 1.92.0" not in output("rustc", "-vV"):
        raise SystemExit("Apple runner requires pinned Rust 1.92.0")
    env = dict(os.environ, IPHONEOS_DEPLOYMENT_TARGET="17.0")
    native_links = set()
    slices = {}
    for triple in triples:
        slices[triple], line = rust_slice(target, triple, env, cache)
        flags = iter(shlex.split(line))
        for flag in flags:
            if flag == "-framework":
                name = next(flags)
                if not re.fullmatch(r"[A-Za-z0-9_]+", name):
                    raise SystemExit("Invalid framework name")
                native_links.add(f'  link framework "{name}"')
            elif flag.startswith("-l") and re.fullmatch(r"[A-Za-z0-9_+.-]+", flag[2:]):
                native_links.add(f'  link "{flag[2:]}"')
            else:
                raise SystemExit(f"Unrecognized Apple link requirement: {flag}")
    modulemap = out / "Headers/module.modulemap"
    modulemap.write_text(modulemap.read_text().replace("  export *", "\n".join(sorted(native_links)) + "\n  export *"))
    libraries = []
    if TARGETS[0] in triples:
        libraries += ["-library", slices[TARGETS[0]], "-headers", out / "Headers"]
    simulators = [t for t in triples if t != TARGETS[0]]
    if simulators:
        simulator = out / "simulator" / LIBRARY
        simulator.parent.mkdir()
        run("xcrun", "lipo", "-create", *(slices[t] for t in simulators), "-output", simulator)
        libraries += ["-library", simulator, "-headers", out / "Headers"]
    (stage / "Artifacts").mkdir()
    with phase("xcframework"):
        run("xcodebuild", "-create-xcframework", *libraries, "-output", stage / "Artifacts/FerrexNative.xcframework")


def xcode_directories(args, out, target, stage, suite, tools):
    """The kept state or None, then where this job builds: package, DerivedData, SourcePackages.

    The suite's kept Xcode state when this job may use it, else this job's own fresh output.
    """
    if args.xcode_state == "fresh":
        return None, stage, out / "DerivedData", out / "SourcePackages"
    toolchain = {name: tools[name] for name in ("xcode", "swift", "iphoneos", "iphonesimulator")}
    kept = WarmXcode(target, suite, toolchain)
    with phase("xcode state"):
        return kept, kept.begin(stage), kept.derived, kept.packages


def boot_simulator(udid):
    devices = json.loads(output("xcrun", "simctl", "list", "devices", "--json"))["devices"]
    device = next((device for group in devices.values() for device in group if device["udid"] == udid), None)
    if device is None or not device.get("isAvailable"):
        raise SystemExit("The requested simulator is not available")
    if device["state"] != "Booted":
        run("xcrun", "simctl", "boot", udid, timeout=60)
    # A Booted listing can precede initial data migration by several minutes.
    # Wait for readiness explicitly; this is setup, never XCTest pass evidence.
    run("xcrun", "simctl", "bootstatus", udid, "-b", timeout=900)


def simulator_triple():
    """The Rust simulator slice for this Mac's own architecture.

    Debug builds only the active architecture, so the product loop skips the
    other simulator slice and, unless asked, the device slice.
    """
    arm64 = subprocess.run(["sysctl", "-n", "hw.optional.arm64"], text=True,
                           stdout=subprocess.PIPE, stderr=subprocess.DEVNULL).stdout.strip() == "1"
    return "aarch64-apple-ios-sim" if arm64 else "x86_64-apple-ios"


def run_logged(log, *args):
    """run(), also keeping the complete transcript as evidence."""
    print("+", " ".join(map(str, args)), flush=True)
    with log.open("x") as transcript:
        process = subprocess.Popen([str(a) for a in args], cwd=ROOT, stdout=subprocess.PIPE,
                                   stderr=subprocess.STDOUT, text=True, errors="replace", bufsize=1)
        for line in process.stdout:
            transcript.write(line)
            print(line, end="", flush=True)
        status = process.wait()
    if status:
        raise subprocess.CalledProcessError(status, [str(a) for a in args])


def simulator_tests(log, target, names, kept, *command):
    """Run a suite's simulator tests, or only the ones a trial names.

    Returns only when the whole suite passed. A failure ends the job with the failed tests' names,
    and a trial always ends it: it leaves the Xcode state for the next job, but it is no evidence.
    """
    try:
        run_logged(log, *command, *trial.TIME_LIMIT, *trial.arguments(target, names), "test")
        if not names:
            return
    except subprocess.CalledProcessError:
        pass
    text = log.read_text(errors="replace")
    if names and kept and trial.started(text):
        kept.finish()
    raise SystemExit(trial.result(text, names))


def client_tests_report(out, stage):
    """Every AppTests case passed exactly once: no failure, skip or missing case.

    Applies the engineering acceptance rule (one source for it) to the client's
    own transcript, inventory and result bundle; xcodebuild alone passes skips.
    """
    from native_acceptance_report import summarize, summary_matches
    report = summarize((out / "ClientTests.log").read_text(errors="replace"), stage / "AppTests")
    xcresult = out / "ClientTests.xcresult"
    inspected = subprocess.run(["xcrun", "xcresulttool", "get", "test-results", "summary", "--path", str(xcresult)],
                               text=True, stdout=subprocess.PIPE, stderr=subprocess.PIPE)
    try:
        result = json.loads(inspected.stdout) if inspected.returncode == 0 else None
    except ValueError:
        result = None
    report.update(schema=1, scheme=CLIENT_APP, xcresult=str(xcresult), log=str(out / "ClientTests.log"),
                  xcresult_counts={key: result.get(key) for key in (
                      "totalTestCount", "passedTests", "failedTests", "skippedTests", "expectedFailures", "result")
                  } if isinstance(result, dict) else None)
    report["complete"] = report["complete"] and summary_matches(report, result)
    (out / "ClientTests.json").write_text(json.dumps(report, indent=2, sort_keys=True) + "\n")
    summary = {key: report[key] for key in ("expected_count", "passed_count", "failed_count", "skipped_count",
                                            "missing", "failed", "skipped", "complete")}
    print(json.dumps({"client_tests": summary}), flush=True)
    if not report["complete"]:
        raise SystemExit("Client tests incomplete: every AppTests case must pass once, with no skips")
    return summary


def client(args, out, target, library_sha256, stage, tools, revision, cache=None):
    """Product client only: never the FerrexEngineering scheme or its native inventory.

    client: unsigned generic-device build of FerrexApp (device Rust slice only).
    client-test: simulator build and test of FerrexClientTests into its own
    ClientTests.xcresult, with only this Mac's simulator slice. --device-build
    also runs the unsigned device build first, in the same job, unless it is a trial.
    """
    device = args.mode == "client" or (args.device_build and not args.trial)
    simulator = args.mode == "client-test"
    triples = ((TARGETS[0],) if device else ()) + ((simulator_triple(),) if simulator else ())
    tools.update(xcode=output("xcodebuild", "-version"), swift=output("swift", "--version"),
                 iphoneos=output("xcrun", "--sdk", "iphoneos", "--show-sdk-version"),
                 iphonesimulator=output("xcrun", "--sdk", "iphonesimulator", "--show-sdk-version"))
    apple(out, target, stage, triples, cache)
    kept, package_dir, derived, packages = xcode_directories(args, out, target, stage, "client", tools)
    common = ("xcodebuild", "-project", package_dir / "FerrexEngineering.xcodeproj", "-scheme", CLIENT_APP,
              "-configuration", "Debug", "-clonedSourcePackagesDirPath", packages, *BUILD_SETTINGS)
    if device:
        with phase("device build"):
            run(*common, "-destination", "generic/platform=iOS", "-derivedDataPath", derived / "device",
                "CODE_SIGNING_ALLOWED=NO", "build")
        verify_clock_privacy(out, "device", product=CLIENT_APP, derived=derived)
    tests = None
    if simulator:
        try:
            with phase("simulator boot"):
                boot_simulator(args.simulator)
            with phase("simulator build and test"):
                simulator_tests(out / "ClientTests.log", "FerrexClientTests", args.trial, kept, *common,
                                "-destination", "platform=iOS Simulator,id=" + args.simulator,
                                "-destination-timeout", "600", "-derivedDataPath", derived / "simulator",
                                "-resultBundlePath", out / "ClientTests.xcresult", *simulator_signing.XCODEBUILD_SETTINGS)
            verify_clock_privacy(out, "simulator", product=CLIENT_APP, derived=derived)
            simulator_signing.verify(derived / "simulator/Build/Products/Debug-iphonesimulator" / (CLIENT_APP + ".app"), out)
        finally:
            run("xcrun", "simctl", "shutdown", args.simulator, timeout=60)
        tests = client_tests_report(out, stage)
    if kept:
        kept.finish()
    manifest = {"schema": 1, "commit": revision, "mode": args.mode, "scheme": CLIENT_APP, "tools": tools,
                "cargo_lock_sha256": digest(ROOT / "Cargo.lock"), "host_library_sha256": library_sha256,
                "deployment_target": "17.0", "rust_targets": list(triples), "device_build": device,
                "rust_cache": cache.report() if cache else None, "suite": "client", "phases": PHASES,
                "xcode_state": kept.report if kept else None,
                "client_tests": tests, "files": hashes(out), "simulator_tests_run": simulator,
                "physical_tests_run": False, "host_swift_tests_run": False, "signed": False,
                # "signed" means certificate signing; the simulator test host is signed ad hoc.
                "simulator_ad_hoc_signed": simulator}
    (out / "provenance.json").write_text(json.dumps(manifest, indent=2, sort_keys=True) + "\n")
    print(json.dumps({"artifact_directory": str(out), "provenance": str(out / "provenance.json"), "scheme": CLIENT_APP,
                      "device_build": device, "simulator_tests_run": simulator, "physical_tests_run": False}))


def release(args, out, target, library_sha256, stage, tools, revision, cache=None):
    """Release-configuration, unsigned FerrexApp archive for a generic iOS device.

    The landing queue's version and code become CFBundleShortVersionString and
    CFBundleVersion (as Android's versionName/versionCode). Only the device Rust
    slice is built, always from source: release never reads the Rust cache.
    Nothing is signed: release_archive.py checks the archived app
    (versions, arm64 iOS slices, the embedded VLCKit framework, dSYM UUIDs) and
    writes the bounded return set to release/ for signing outside the build.
    """
    tools.update(xcode=output("xcodebuild", "-version"), swift=output("swift", "--version"),
                 iphoneos=output("xcrun", "--sdk", "iphoneos", "--show-sdk-version"))
    apple(out, target, stage, (TARGETS[0],), cache)
    archive = out / (CLIENT_APP + ".xcarchive")
    run("xcodebuild", "-project", stage / "FerrexEngineering.xcodeproj", "-scheme", CLIENT_APP,
        "-configuration", "Release", "-destination", "generic/platform=iOS",
        "-clonedSourcePackagesDirPath", out / "SourcePackages", "-derivedDataPath", out / "DerivedData/device",
        "-archivePath", archive, "CODE_SIGNING_ALLOWED=NO", "DEBUG_INFORMATION_FORMAT=dwarf-with-dsym",
        "MARKETING_VERSION=" + args.version, "CURRENT_PROJECT_VERSION=" + str(args.version_code), "archive")
    app = archive / "Products/Applications" / (CLIENT_APP + ".app")
    verify_clock_privacy(out, "release", product=CLIENT_APP, app=app)
    summary = package_release(archive, out / "release", commit=revision, version=args.version,
                              code=args.version_code, bundle_id=CLIENT_BUNDLE_ID, product=CLIENT_APP,
                              entitlements=IOS / "App" / CLIENT_APP / (CLIENT_APP + ".entitlements"),
                              package_manifest=(IOS / "Package.swift").read_text(), tools=tools)
    manifest = {"schema": 1, "commit": revision, "mode": args.mode, "scheme": CLIENT_APP, "configuration": "Release",
                "tools": tools, "cargo_lock_sha256": digest(ROOT / "Cargo.lock"), "host_library_sha256": library_sha256,
                "deployment_target": "17.0", "rust_targets": [TARGETS[0]], "version": args.version,
                "rust_cache": cache.report() if cache else None,
                "version_code": args.version_code, "bundle_id": CLIENT_BUNDLE_ID,
                "release": {name: summary["artifacts"][name] for name in sorted(summary["artifacts"])},
                "release_manifest_sha256": digest(out / "release/release-manifest.json"),
                "files": hashes(out), "simulator_tests_run": False, "physical_tests_run": False,
                "host_swift_tests_run": False, "signed": False}
    (out / "provenance.json").write_text(json.dumps(manifest, indent=2, sort_keys=True) + "\n")
    print(json.dumps({"artifact_directory": str(out), "provenance": str(out / "provenance.json"),
                      "release_directory": str(out / "release"), "version": args.version,
                      "version_code": args.version_code, "return_bytes": summary["return_bytes"],
                      "executable_uuid": summary["app"]["executable"]["uuid"], "signed": False}))


def verify_clock_privacy(out, platform_name, product="FerrexEngineering", app=None, derived=None):
    """Inspect actual Xcode output, including the SwiftPM resource bundle."""
    app = app or (derived or out / "DerivedData") / platform_name / "Build/Products" / (
        "Debug-iphoneos" if platform_name == "device" else "Debug-iphonesimulator"
    ) / (product + ".app")
    expected = plistlib.loads((IOS / "Sources/FerrexFoundation/Resources/PrivacyInfo.xcprivacy").read_bytes())
    manifests = sorted(app.rglob("PrivacyInfo.xcprivacy"))
    matches = [p for p in manifests if plistlib.loads(p.read_bytes()) == expected]
    if not app.is_dir() or not matches:
        raise SystemExit(f"Built {platform_name} app is missing the Ferrex clock privacy manifest")
    evidence = {"app": str(app), "manifests": [
        {"path": str(p.relative_to(app)), "sha256": digest(p), "contents": plistlib.loads(p.read_bytes())}
        for p in matches
    ]}
    (out / f"clock-privacy-{platform_name}.json").write_text(json.dumps(evidence, indent=2) + "\n")
    print(json.dumps({"clock_privacy_verified": platform_name, **evidence}), flush=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("mode", choices=("host-bindings", "host-tests", "apple", "apple-test") + CLIENT_MODES)
    parser.add_argument("--out", type=Path, required=True)
    parser.add_argument("--simulator", help="Explicit simulator UUID for apple-test; never a physical device")
    parser.add_argument("--device-build", action="store_true",
                        help="client-test: also build FerrexApp unsigned for a generic iOS device")
    parser.add_argument("--simulator-only", action="store_true",
                        help="apple-test development loop: only this Mac's simulator slice, no device slice or "
                             "device build (client-test already works this way). Never acceptance or release evidence")
    parser.add_argument("--rust-cache", choices=("use", "refresh", "off"),
                        help="Apple modes: reuse and store Rust outputs (use, the default), rebuild and replace them "
                             "(refresh, always for release) or neither (off); see apple_cache.py")
    parser.add_argument("--xcode-state", choices=("keep", "fresh"),
                        help="client-test, apple-test: build in the suite's Xcode state from its last passing job and "
                             "leave it for the next (keep, the default), or in this job's own directory (fresh; every "
                             "other mode, --simulator-only and media fixtures always do); see warm_xcode.py")
    parser.add_argument("--version", help="release: the landing queue's product version X.Y.Z")
    parser.add_argument("--version-code", help="release: the landing queue's version code (its rank)")
    parser.add_argument("--media-fixtures", help="Isolated synthetic fixture archive URL")
    parser.add_argument("--media-fixtures-sha256", help="Required SHA-256 for the fixture archive")
    args = parser.parse_args()
    if bool(args.media_fixtures) != bool(args.media_fixtures_sha256):
        parser.error("media fixtures require both URL and SHA-256")
    if args.mode in ("apple-test", "client-test") and not re.fullmatch(r"[A-Fa-f0-9-]{36}", args.simulator or ""):
        parser.error(args.mode + " requires --simulator UUID")
    if args.device_build and args.mode != "client-test":
        parser.error("--device-build applies only to client-test")
    if args.simulator_only and (args.mode not in ("apple-test", "client-test") or args.device_build):
        parser.error("--simulator-only applies to apple-test and client-test, without --device-build")
    if args.mode == "release" and args.rust_cache == "use":
        parser.error("release always compiles its Rust from source; use --rust-cache refresh or off")
    may_keep = args.mode in ("client-test", "apple-test") and not args.simulator_only and not args.media_fixtures
    if args.xcode_state == "keep" and not may_keep:
        parser.error("--xcode-state keep applies to client-test and apple-test, without --simulator-only or media fixtures")
    args.xcode_state = args.xcode_state or ("keep" if may_keep else "fresh")
    args.trial = trial.tests() if args.mode in ("client-test", "apple-test") else None
    policy = args.rust_cache or ("refresh" if args.mode == "release" else "use")
    if args.mode in CLIENT_MODES and args.media_fixtures:
        parser.error("media fixtures belong to the engineering apple-test")
    if args.mode == "release":
        try:
            args.version, args.version_code = release_version(args.version, args.version_code)
        except ValueError as error:
            parser.error(str(error))
    elif args.version or args.version_code:
        parser.error("--version and --version-code apply only to release")
    revision = os.environ.get("FERREX_DEV_COMMIT")
    if not revision or output("git", "rev-parse", "HEAD") != revision:
        raise SystemExit("Run through ferrex-dev check against its exact exported revision")
    out = args.out.resolve()
    if out == ROOT or ROOT in out.parents or out.exists():
        raise SystemExit("--out must be a fresh directory outside the checkout")
    target = Path(os.environ["CARGO_TARGET_DIR"]).resolve()
    out.mkdir(parents=True)
    cache = None
    if args.mode in ("apple", "apple-test") + CLIENT_MODES:
        atexit.register(cleanup_build_caches, out)
        if platform.system() == "Darwin":
            cache = RustCache.open(ROOT, target, policy, TARGETS)
        # The pinned binary package alone expands to roughly 3 GiB. Leave room
        # for both app products, compilation, XCTest and the completion receipt.
        free = shutil.disk_usage(out).free
        print(json.dumps({"apple_build_free_bytes": free, "minimum_free_bytes": 8 * 2**30}), flush=True)
        if free < 8 * 2**30:
            raise SystemExit("Apple build needs 8 GiB free; reclaim this task's completed-job intermediates first")
    with phase("bindings"):
        library, library_sha256, cached_bindings = bindings(out, target, cache)
    suite = stage_suite(args.mode)
    with phase("stage"):
        stage = package(out, suite)
        if args.media_fixtures:
            stage_fixture_archive(args.media_fixtures, args.media_fixtures_sha256, stage, out)
        generate_project(stage, remote=REMOTE_MODULE in modules(out), suite=suite)
    tools = {"rustc": output("rustc", "-vV"), "cargo": output("cargo", "--version")}
    if args.mode == "release":
        return release(args, out, target, library_sha256, stage, tools, revision, cache)
    if args.mode in CLIENT_MODES:
        return client(args, out, target, library_sha256, stage, tools, revision, cache)
    kept = playback = None
    if args.mode == "host-tests":
        # Linux Swift execution is a supplemental ABI/fixture check, not Apple acceptance.
        manifest = stage / "Package.swift"
        manifest.write_text(manifest.read_text().replace('.binaryTarget(name: "FerrexNative", path: "Artifacts/FerrexNative.xcframework")',
                                     '.systemLibrary(name: "FerrexNative", path: "Native")'))
        shutil.copytree(out / "Headers", stage / "Native")
        modulemap = stage / "Native/module.modulemap"
        modulemap.write_text(modulemap.read_text().replace("  export *", '  link "ferrex_apple_ffi"\n  export *'))
        tools["swift"] = output("swift", "--version")
        version = re.search(r"Swift version (\d+)", tools["swift"])
        if not version or int(version.group(1)) < 6:
            raise SystemExit("host-tests requires Swift 6 or newer; use the pinned swift-host queue shell")
        run("swift", "test", "--package-path", stage, "--jobs", os.environ.get("CARGO_BUILD_JOBS", "2"),
            "-Xswiftc", "-strict-concurrency=complete", "-Xswiftc", "-enable-actor-data-race-checks",
            "-Xlinker", "-L" + str(library.parent), "-Xlinker", "-rpath", "-Xlinker", library.parent,
            env=dict(os.environ, FERREX_REMOTE_FIXTURES=str(stage / "Tests/ClientContracts/RemoteCorpus")))
    if args.mode in ("apple", "apple-test"):
        tools.update(xcode=output("xcodebuild", "-version"), swift=output("swift", "--version"),
                     iphoneos=output("xcrun", "--sdk", "iphoneos", "--show-sdk-version"),
                     iphonesimulator=output("xcrun", "--sdk", "iphonesimulator", "--show-sdk-version"))
        # Debug builds only the active architecture (project.py), so the tests
        # need just this Mac's simulator slice: the simulator-only loop builds
        # only that, as does a trial, apple-test the device slice too. `apple`
        # keeps the universal simulator slice for its XCFramework.
        if args.simulator_only or args.trial:
            triples = (simulator_triple(),)
        elif args.mode == "apple-test":
            triples = (TARGETS[0], simulator_triple())
        else:
            triples = TARGETS
        apple(out, target, stage, triples, cache)
        kept, package_dir, derived, packages = xcode_directories(args, out, target, stage, "engineering", tools)
        project = package_dir / "FerrexEngineering.xcodeproj"
        common = ("xcodebuild", "-project", project, "-scheme", "FerrexEngineering", "-configuration", "Debug",
                  "-clonedSourcePackagesDirPath", packages, *BUILD_SETTINGS)
        if TARGETS[0] in triples:
            with phase("device build"):
                run(*common, "-destination", "generic/platform=iOS", "-derivedDataPath", derived / "device",
                    "CODE_SIGNING_ALLOWED=NO", "build")
            verify_clock_privacy(out, "device", derived=derived)
        if args.mode == "apple-test":
            # A trial runs what it names, and a fresh build relies on nothing kept.
            records = cache if kept and not args.trial else None
            playback = playback_tests.decide(records, tools, ROOT)
            try:
                with phase("simulator boot"):
                    boot_simulator(args.simulator)
                with phase("simulator build and test"):
                    simulator_tests(out / "SimulatorTests.log", "FerrexFoundationTests", args.trial, kept, *common,
                                    "-destination", "platform=iOS Simulator,id=" + args.simulator,
                                    "-destination-timeout", "600", "-derivedDataPath", derived / "simulator",
                                    "-resultBundlePath", out / "SimulatorTests.xcresult", *simulator_signing.XCODEBUILD_SETTINGS,
                                    *playback_tests.arguments(playback, "FerrexFoundationTests"))
                verify_clock_privacy(out, "simulator", derived=derived)
                simulator_signing.verify(derived / "simulator/Build/Products/Debug-iphonesimulator/FerrexEngineering.app", out)
            finally:
                # Finish the simulator's writes before the controller requests a
                # clean guest shutdown. A shutdown failure must not become a pass.
                run("xcrun", "simctl", "shutdown", args.simulator, timeout=60)
            playback_tests.passed(playback, records, revision)
        if kept:
            kept.finish()
    manifest = {"schema": 1, "commit": revision, "mode": args.mode, "tools": tools,
                "cargo_lock_sha256": digest(ROOT / "Cargo.lock"), "host_library_sha256": library_sha256,
                "deployment_target": "17.0", "rust_targets": list(triples) if args.mode in ("apple", "apple-test") else [],
                "simulator_only": args.simulator_only, "rust_cache": cache.report() if cache else None,
                "suite": suite, "phases": PHASES,
                "xcode_state": kept.report if kept else None, "playback_tests": playback,
                "files": hashes(out), "simulator_tests_run": args.mode == "apple-test", "physical_tests_run": False, "host_swift_tests_run": args.mode == "host-tests", "signed": False,
                "simulator_ad_hoc_signed": args.mode == "apple-test"}
    (out / "provenance.json").write_text(json.dumps(manifest, indent=2, sort_keys=True) + "\n")
    print(json.dumps({"artifact_directory": str(out), "provenance": str(out / "provenance.json"),
                      "bindings_reproduced": cached_bindings is None, "simulator_only": args.simulator_only,
                      "simulator_tests_run": args.mode == "apple-test", "physical_tests_run": False}))


if __name__ == "__main__":
    main()
