#!/usr/bin/env python3
"""Regression checks using Cargo's real resolver on an isolated local workspace."""
from pathlib import Path
import subprocess
import tempfile
import unittest

from native_inputs import fingerprint, input_files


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
                     "remote/uniffi.toml", ".cargo/config.toml",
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
        added.unlink()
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


if __name__ == "__main__":
    unittest.main()
