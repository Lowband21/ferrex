#!/usr/bin/env python3
"""Queue-only Apple dependency assembly. No signing, installation or publishing.

host-bindings: real host Rust library, two independent binding generations,
C header compilation and a source/hash manifest (works on Linux).
apple: the same checks plus device/simulator XCFramework and staged Swift package.
Outputs must be a fresh directory outside the checkout; tracked sources never change.
"""
import argparse
import atexit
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

from local_engine import stage_fixture_archive
from project import generate as generate_project
from fixture_decoders import generate as generate_fixture_decoders

ROOT = Path(__file__).resolve().parents[3]
IOS = ROOT / "mobile/ios"
MODULES = ("FerrexPresentationCore", "FerrexPresentationFfi", "FerrexConnectFfi")
REMOTE_MODULE = "FerrexRemoteCoreFfi"
TARGETS = ("aarch64-apple-ios", "aarch64-apple-ios-sim", "x86_64-apple-ios")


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


def bindings(out, target):
    run("cargo", "build", "--locked", "-p", "ferrex-apple-ffi", "-p", "ferrex-uniffi-bindgen")
    library = target / "debug" / ("libferrex_apple_ffi.dylib" if platform.system() == "Darwin" else "libferrex_apple_ffi.so")
    for name in ("bindings-a", "bindings-b"):
        run(target / "debug/uniffi-bindgen", "generate", "--library", library,
            "--language", "swift", "--config", IOS / "bindings.toml", "--out-dir", out / name,
            "--no-format", "--metadata-no-deps")
    first, second = hashes(out / "bindings-a"), hashes(out / "bindings-b")
    if first != second:
        raise SystemExit("Swift binding generation is not reproducible")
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
    return library


def package(out):
    stage = out / "FerrexApple"
    stage.mkdir()
    manifest = (IOS / "Package.swift").read_text()
    remote = REMOTE_MODULE in modules(out)
    manifest = manifest.replace("// REMOTE_PRODUCTS", f'.library(name: "{REMOTE_MODULE}", targets: ["{REMOTE_MODULE}"]),' if remote else "")
    manifest = manifest.replace("// REMOTE_TARGETS", f'.target(name: "{REMOTE_MODULE}", dependencies: ["FerrexNative"]),' if remote else "")
    manifest = manifest.replace("// REMOTE_DEPENDENCY", f'"{REMOTE_MODULE}",' if remote else "")
    (stage / "Package.swift").write_text(manifest)
    shutil.copytree(IOS / "Sources/FerrexFoundation", stage / "Sources/FerrexFoundation")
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
    count = generate_fixture_decoders(out / "bindings-a", stage / "Tests/PresentationFixtures/GeneratedFixtureDecoders.swift")
    print(f"Generated fixture readers for {count} real Swift types", flush=True)
    shutil.copytree(IOS / "EngineeringApp", stage / "EngineeringApp")
    return stage


def apple(out, target, stage):
    if platform.system() != "Darwin":
        raise SystemExit("Apple SDK linking requires an isolated macOS queue runner")
    if "release: 1.92.0" not in output("rustc", "-vV"):
        raise SystemExit("Apple runner requires pinned Rust 1.92.0")
    env = dict(os.environ, IPHONEOS_DEPLOYMENT_TARGET="17.0")
    native_links = set()
    for triple in TARGETS:
        command = ["cargo", "rustc", "--locked", "-p", "ferrex-apple-ffi", "--lib", "--crate-type", "staticlib",
                   "--profile", "apple-ffi", "--target", triple, "--", "--print", "native-static-libs"]
        built = subprocess.run(command, cwd=ROOT, env=env, text=True, stdout=subprocess.PIPE, stderr=subprocess.STDOUT)
        print(built.stdout, flush=True)
        built.check_returncode()
        lines = re.findall(r"native-static-libs: (.+)", built.stdout)
        if not lines:
            raise SystemExit("Rust did not report its required Apple native link dependencies")
        flags = iter(shlex.split(lines[-1]))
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
    simulator = out / "simulator/libferrex_apple_ffi.a"
    simulator.parent.mkdir()
    run("xcrun", "lipo", "-create", *(target / t / "apple-ffi/libferrex_apple_ffi.a" for t in TARGETS[1:]),
        "-output", simulator)
    (stage / "Artifacts").mkdir()
    run("xcodebuild", "-create-xcframework", "-library", target / TARGETS[0] / "apple-ffi/libferrex_apple_ffi.a",
        "-headers", out / "Headers", "-library", simulator, "-headers", out / "Headers",
        "-output", stage / "Artifacts/FerrexNative.xcframework")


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


def verify_clock_privacy(out, platform_name):
    """Inspect actual Xcode output, including the SwiftPM resource bundle."""
    app = out / "DerivedData" / platform_name / "Build/Products" / (
        "Debug-iphoneos" if platform_name == "device" else "Debug-iphonesimulator"
    ) / "FerrexEngineering.app"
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
    parser.add_argument("mode", choices=("host-bindings", "host-tests", "apple", "apple-test"))
    parser.add_argument("--out", type=Path, required=True)
    parser.add_argument("--simulator", help="Explicit simulator UUID for apple-test; never a physical device")
    parser.add_argument("--media-fixtures", help="Isolated synthetic fixture archive URL")
    parser.add_argument("--media-fixtures-sha256", help="Required SHA-256 for the fixture archive")
    args = parser.parse_args()
    if bool(args.media_fixtures) != bool(args.media_fixtures_sha256):
        parser.error("media fixtures require both URL and SHA-256")
    if args.mode == "apple-test" and not re.fullmatch(r"[A-Fa-f0-9-]{36}", args.simulator or ""):
        parser.error("apple-test requires --simulator UUID")
    revision = os.environ.get("FERREX_DEV_COMMIT")
    if not revision or output("git", "rev-parse", "HEAD") != revision:
        raise SystemExit("Run through ferrex-dev check against its exact exported revision")
    out = args.out.resolve()
    if out == ROOT or ROOT in out.parents or out.exists():
        raise SystemExit("--out must be a fresh directory outside the checkout")
    target = Path(os.environ["CARGO_TARGET_DIR"]).resolve()
    out.mkdir(parents=True)
    if args.mode in ("apple", "apple-test"):
        atexit.register(cleanup_build_caches, out)
        # The pinned binary package alone expands to roughly 3 GiB. Leave room
        # for both app products, compilation, XCTest and the completion receipt.
        free = shutil.disk_usage(out).free
        print(json.dumps({"apple_build_free_bytes": free, "minimum_free_bytes": 8 * 2**30}), flush=True)
        if free < 8 * 2**30:
            raise SystemExit("Apple build needs 8 GiB free; reclaim this task's completed-job intermediates first")
    library = bindings(out, target)
    stage = package(out)
    if args.media_fixtures:
        stage_fixture_archive(args.media_fixtures, args.media_fixtures_sha256, stage, out)
    generate_project(stage, remote=REMOTE_MODULE in modules(out))
    tools = {"rustc": output("rustc", "-vV"), "cargo": output("cargo", "--version")}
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
        apple(out, target, stage)
        project = stage / "FerrexEngineering.xcodeproj"
        common = ("xcodebuild", "-project", project, "-scheme", "FerrexEngineering", "-configuration", "Debug",
                  "-clonedSourcePackagesDirPath", out / "SourcePackages")
        run(*common, "-destination", "generic/platform=iOS", "-derivedDataPath", out / "DerivedData/device",
            "CODE_SIGNING_ALLOWED=NO", "build")
        verify_clock_privacy(out, "device")
        if args.mode == "apple-test":
            try:
                boot_simulator(args.simulator)
                run(*common, "-destination", "platform=iOS Simulator,id=" + args.simulator,
                    "-destination-timeout", "600",
                    "-derivedDataPath", out / "DerivedData/simulator", "-resultBundlePath", out / "SimulatorTests.xcresult",
                    "CODE_SIGNING_ALLOWED=NO", "test")
                verify_clock_privacy(out, "simulator")
            finally:
                # Finish the simulator's writes before the controller requests a
                # clean guest shutdown. A shutdown failure must not become a pass.
                run("xcrun", "simctl", "shutdown", args.simulator, timeout=60)
    manifest = {"schema": 1, "commit": revision, "mode": args.mode, "tools": tools,
                "cargo_lock_sha256": digest(ROOT / "Cargo.lock"), "host_library_sha256": digest(library),
                "deployment_target": "17.0", "rust_targets": list(TARGETS) if args.mode in ("apple", "apple-test") else [],
                "files": hashes(out), "simulator_tests_run": args.mode == "apple-test", "physical_tests_run": False, "host_swift_tests_run": args.mode == "host-tests", "signed": False}
    (out / "provenance.json").write_text(json.dumps(manifest, indent=2, sort_keys=True) + "\n")
    print(json.dumps({"artifact_directory": str(out), "provenance": str(out / "provenance.json"),
                      "bindings_reproduced": True, "simulator_tests_run": args.mode == "apple-test", "physical_tests_run": False}))


if __name__ == "__main__":
    main()
