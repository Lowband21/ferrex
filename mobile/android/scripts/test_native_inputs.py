#!/usr/bin/env python3
"""Exercise the Android host build and Cargo resolver on an isolated local workspace."""
import ctypes
import os
from pathlib import Path
import shutil
import subprocess
import tempfile
import unittest
from unittest.mock import patch

import host_ffi
from native_inputs import cached_bindgen, fingerprint, host_identity, input_files, retain_bindgen


class NativeInputsTest(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory()
        self.addCleanup(self.temp.cleanup)
        self.repo = Path(self.temp.name)
        self.write("Cargo.toml", '''[workspace]
resolver = "3"
exclude = ["vendor/patched"]
members = ["ffi", "generator", "remote", "build-helper", "platform", "unrelated"]
[workspace.dependencies]
wire = { package = "remote", path = "remote" }
''')
        self.package("ffi", "ferrex-presentation-ffi", '''[dependencies]
wire.workspace = true
[build-dependencies]
build-helper = { path = "../build-helper" }
[target.'cfg(target_os = "android")'.dependencies]
platform = { path = "../platform" }
''')
        self.package("generator", "ferrex-uniffi-bindgen")
        for name in ("remote", "build-helper", "platform", "unrelated"):
            self.package(name, name)
        self.write("remote/uniffi.toml", '[bindings.kotlin]\npackage_name = "example.remote"\n')
        self.write("remote/wire.bin", "fixture")
        self.write(".cargo/config.toml", "[build]\njobs = 1\n")
        self.write("mobile/android/decoder-ffmpeg/native-config.json", '{"minSdk": 28}')
        self.write("mobile/android/scripts/host_ffi.py", "# host builder")
        self.write("mobile/android/scripts/native_inputs.py", "# dependency discovery")
        self.write("mobile/android/presentation-ffi/scripts/build-rust.py", "# generator driver")
        subprocess.run(["cargo", "generate-lockfile", "--offline"], cwd=self.repo, check=True)

    def write(self, name, text):
        path = self.repo / name
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(text)
        return path

    def package(self, directory, name, dependencies=""):
        self.write(f"{directory}/Cargo.toml", f'[package]\nname = "{name}"\nversion = "0.1.0"\nedition = "2021"\n' + dependencies)
        self.write(f"{directory}/src/lib.rs", "pub fn probe() {}\n")

    def identity(self):
        return fingerprint(input_files(self.repo), self.repo)

    def test_resolves_renamed_workspace_build_and_android_dependencies(self):
        paths = {p.relative_to(self.repo).as_posix() for p in input_files(self.repo)}
        for name in ("remote/src/lib.rs", "build-helper/src/lib.rs", "platform/src/lib.rs",
                     "generator/src/lib.rs", "remote/uniffi.toml", "remote/wire.bin",
                     "Cargo.lock", "Cargo.toml", ".cargo/config.toml"):
            self.assertIn(name, paths)
        self.assertNotIn("unrelated/src/lib.rs", paths)

    def test_source_manifest_config_and_generator_content_invalidate(self):
        for name in ("remote/src/lib.rs", "remote/Cargo.toml", "Cargo.toml", "Cargo.lock",
                     "remote/uniffi.toml", ".cargo/config.toml", "mobile/android/scripts/host_ffi.py",
                     "mobile/android/scripts/native_inputs.py",
                     "mobile/android/presentation-ffi/scripts/build-rust.py"):
            with self.subTest(name=name):
                before = self.identity()
                path = self.repo / name
                path.write_text(path.read_text() + "\n# changed\n" if path.suffix != ".rs"
                                else path.read_text() + "// changed\n")
                self.assertNotEqual(before, self.identity())
                self.assertEqual(self.identity(), self.identity())

    def test_addition_deletion_and_timestamps(self):
        before = self.identity()
        for path in input_files(self.repo):
            path.touch()
        self.assertEqual(before, self.identity())
        added = self.write("remote/new-schema.bin", "new wire format")
        self.assertNotEqual(before, self.identity())
        with_schema = self.identity()
        renamed = added.rename(added.with_name("renamed-schema.bin"))
        self.assertNotEqual(with_schema, self.identity())
        renamed.unlink()
        self.assertEqual(before, self.identity())
        self.write("remote/target/generated.rs", "ignored build output")
        self.assertEqual(before, self.identity())

    def test_local_registry_patch_is_part_of_the_closure(self):
        self.package("vendor/patched", "patched")
        workspace = self.repo / "Cargo.toml"
        workspace.write_text(workspace.read_text() + '\n[patch.crates-io]\npatched = { path = "vendor/patched" }\n')
        remote = self.repo / "remote/Cargo.toml"
        remote.write_text(remote.read_text() + '\n[dependencies]\npatched = "=0.1.0"\n')
        subprocess.run(["cargo", "generate-lockfile", "--offline"], cwd=self.repo, check=True)
        self.assertIn(self.repo / "vendor/patched/src/lib.rs", input_files(self.repo))

    def test_manifest_dependency_change_updates_closure(self):
        before = self.identity()
        manifest = self.repo / "remote/Cargo.toml"
        manifest.write_text(manifest.read_text() + '\n[dependencies]\nunrelated = { path = "../unrelated" }\n')
        subprocess.run(["cargo", "generate-lockfile", "--offline"], cwd=self.repo, check=True)
        self.assertNotEqual(before, self.identity())
        self.assertIn(self.repo / "unrelated/src/lib.rs", input_files(self.repo))

    def test_connectivity_resolves_its_own_closure_and_shares_only_the_generator(self):
        self.package("unrelated", "ferrex-connect-ffi", '[dependencies]\nplatform = { path = "../platform" }\n')
        subprocess.run(["cargo", "generate-lockfile", "--offline"], cwd=self.repo, check=True)
        paths = {p.relative_to(self.repo).as_posix() for p in input_files(self.repo, "connectivity-ffi")}
        self.assertIn("platform/src/lib.rs", paths)
        self.assertIn("generator/src/lib.rs", paths)
        self.assertIn("unrelated/src/lib.rs", paths)
        self.assertNotIn("remote/src/lib.rs", paths)
        self.assertNotIn("mobile/android/presentation-ffi/scripts/build-rust.py", paths)

    def test_host_cache_uses_compiler_inputs_across_queue_runs(self):
        with patch.dict(os.environ, CARGO_HOME=str(self.repo / "cargo"), CARGO_BUILD_JOBS="2"):
            before = host_identity(self.repo)
            os.environ["CARGO_BUILD_JOBS"] = "4"
            os.environ["FERREX_DEV_COMMIT"] = "different-checkout-same-inputs"
            self.assertEqual(before, host_identity(self.repo))
            with patch.dict(os.environ, RUSTFLAGS="-C debuginfo=1"):
                self.assertNotEqual(before, host_identity(self.repo))
            self.write("cargo/config.toml", "[profile.dev]\ndebug = false\n")
            self.assertNotEqual(before, host_identity(self.repo))

    def test_prebuilt_generator_requires_the_same_locked_features(self):
        (self.repo / ".git").mkdir()
        self.write("nix/android-bindgen.nix", "# package")
        path = Path("/nix/store/example-ferrex-uniffi-bindgen")
        tree = "ferrex-uniffi-bindgen (/checkout)|\nuniffi v1|cli\n"
        with patch.dict(os.environ, FERREX_DEV_COMMIT="snapshot", FERREX_SOURCES_DATED=""), \
                patch("subprocess.check_output") as lookup, patch("os.access", return_value=True), \
                patch.object(Path, "read_text", return_value=tree.replace("/checkout", "/build")), \
                patch("native_inputs.retain_bindgen") as keep:
            lookup.side_effect = [b"", str(path), tree]
            self.assertEqual(cached_bindgen(self.repo), path / "bin/uniffi-bindgen")
            lookup.side_effect = [b"", str(path), tree.replace("cli", "other")]
            self.assertIsNone(cached_bindgen(self.repo))
            lookup.side_effect = [b"crates/ferrex-uniffi-bindgen/new.rs"]
            self.assertIsNone(cached_bindgen(self.repo))
            lookup.side_effect = [b"", FileNotFoundError("nix")]
            self.assertIsNone(cached_bindgen(self.repo))
            with patch.dict(os.environ, FERREX_SOURCES_DATED="1"):
                self.assertIsNone(cached_bindgen(self.repo))
            with patch.dict(os.environ, FERREX_DEV_COMMIT=""):
                self.assertIsNone(cached_bindgen(self.repo))
            keep.assert_called_once_with(path)
            lookup.side_effect = [b"", str(path), tree]
            with patch("os.access", side_effect=[True, False]):
                self.assertIsNone(cached_bindgen(self.repo))

    def test_generator_retention_is_optional_and_scoped_to_one_slot(self):
        cache = self.repo / "cache"
        link = cache / "ferrex/android-bindgen"
        package = Path("/nix/store/example-ferrex-uniffi-bindgen")
        with patch("subprocess.run") as root, patch.dict(os.environ, XDG_CACHE_HOME=""):
            retain_bindgen(package)
            root.assert_not_called()
            os.environ["XDG_CACHE_HOME"] = str(cache)
            retain_bindgen(package)
            root.assert_called_once_with(
                ["nix-store", "--option", "substitute", "false", "--realise", "--indirect",
                 "--add-root", link, package],
                stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, timeout=5, check=True)
            link.symlink_to(package)
            root.reset_mock()
            retain_bindgen(package)
            root.assert_not_called()
            root.side_effect = subprocess.TimeoutExpired("nix-store", 5)
            retain_bindgen(Path("/nix/store/new-ferrex-uniffi-bindgen"))
            self.assertEqual(root.call_args.args[0][-2], link)

    def test_partial_build_discards_stamps_and_reuses_unchanged_packages_only(self):
        target = self.repo / "target"
        source, generator = self.repo / "remote/src/lib.rs", self.repo / "generator/src/lib.rs"
        with patch.dict(os.environ, FERREX_SOURCES_DATED=""):
            with host_ffi.host_target(self.repo, "presentation-ffi", target):
                pass
            generator_time = generator.stat().st_mtime_ns
            source.write_text("pub fn edited() {}")
            for path in (source, generator):
                os.utime(path, (1, 1))
            with self.assertRaisesRegex(RuntimeError, "interrupted"):
                with host_ffi.host_target(self.repo, "presentation-ffi", target):
                    self.assertGreater(source.stat().st_mtime, 1)
                    self.assertEqual(generator.stat().st_mtime_ns, generator_time)
                    raise RuntimeError("interrupted")
            with host_ffi.host_target(self.repo, "presentation-ffi", target):
                self.assertGreater(generator.stat().st_mtime_ns, generator_time)
        with patch.dict(os.environ, FERREX_SOURCES_DATED="1"):
            source.write_text("pub fn release() {}")
            os.utime(source, (1, 1))
            with host_ffi.host_target(self.repo, "presentation-ffi", target):
                self.assertEqual(source.stat().st_mtime, 1)

    def test_backdated_native_and_generator_changes_cannot_reuse_stale_outputs(self):
        # Real cdylib and a small local CLI in place of the full UniFFI generator.
        # No registry dependencies, NDK or emulator required.
        manifest = self.repo / "generator/Cargo.toml"
        manifest.write_text(manifest.read_text() + '\n[[bin]]\nname = "uniffi-bindgen"\npath = "src/main.rs"\n')
        self.write("generator/src/main.rs", '''
fn main() {
    let out = std::env::args().skip_while(|s| s != "--out-dir").nth(1).unwrap();
    std::fs::write(std::path::Path::new(&out).join("Probe.kt"), include_str!("value")).unwrap();
}
''')
        # The two roots use different Cargo features of a common package.
        # Rebuilding one does not refresh the other's copy of that package.
        remote = self.repo / "remote/Cargo.toml"
        remote.write_text(remote.read_text() + '\n[features]\nother = []\n')
        self.package("unrelated", "ferrex-connect-ffi",
                     '[dependencies]\nwire = { workspace = true, features = ["other"] }\n')
        subprocess.run(["cargo", "generate-lockfile", "--offline"], cwd=self.repo, check=True)
        for root in ("ffi", "unrelated"):
            self.write(f"{root}/src/lib.rs", '''
#[unsafe(no_mangle)]
pub extern "C" fn probe() -> u32 { wire::probe() }
''')
        out = self.repo / "generated"
        with patch.object(host_ffi, "REPO", self.repo), patch.dict(os.environ, CARGO_NET_OFFLINE="true",
                CARGO_TARGET_DIR=str(self.repo / "target"), FERREX_SOURCES_DATED=""):
            builds = [("presentation", 17), ("connectivity", 42), ("presentation", 42),
                      ("presentation", 17), ("connectivity", 17)]
            for index, (module, value) in enumerate(builds):
                source = self.write("remote/src/lib.rs", f"pub fn probe() -> u32 {{ {value} }}")
                binding = self.write("generator/src/value", str(value))
                for path in (source, binding):
                    os.utime(path, (1, 1))
                host_ffi.build_host(module + "-ffi", out)
                # Use a distinct path for each load to avoid dlopen's process cache.
                crate = "connect" if module == "connectivity" else "presentation"
                library = shutil.copyfile(out / f"hostLib/libferrex_{crate}_ffi.so", out / f"lib{index}.so")
                self.assertEqual(ctypes.CDLL(str(library)).probe(), value, builds[:index + 1])
                self.assertEqual((out / "uniffi/kotlin/Probe.kt").read_text(), str(value))


if __name__ == "__main__":
    unittest.main()
