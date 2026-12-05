"""The Rust output cache: what its key covers, dep-info coverage and the bounded store (runs on Linux)."""
import os
from pathlib import Path
import subprocess
import tempfile
import unittest

import apple_cache as ac

REGISTRY = 'source = "registry+https://github.com/rust-lang/crates.io-index"\n'
LOCK = ('version = 4\n\n[[package]]\nname = "core"\nversion = "0.1.0"\ndependencies = ["serde"]\n\n'
        '[[package]]\nname = "ffi"\nversion = "0.1.0"\n\n'
        '[[package]]\nname = "serde"\nversion = "1.0.0"\n' + REGISTRY + 'checksum = "aaaa"\n\n'
        '[[package]]\nname = "serde_derive"\nversion = "1.0.0"\n' + REGISTRY + 'checksum = "cccc"\n\n'
        '[[package]]\nname = "server-only"\nversion = "2.0.0"\n' + REGISTRY + 'checksum = "bbbb"\n')
FILES = {
    "Cargo.toml": "[workspace]\n", "Cargo.lock": LOCK,
    "ffi/Cargo.toml": '[package]\nname = "ffi"\n', "ffi/src/lib.rs": "pub use core;\n",
    "crates/core/Cargo.toml": '[package]\nname = "core"\n', "crates/core/src/lib.rs": "pub fn f() {}\n",
    "crates/core/tests/t.rs": "#[test]\nfn t() {}\n",
    "crates/server/Cargo.toml": '[package]\nname = "server"\n', "crates/server/src/main.rs": "fn main() {}\n",
    "mobile/ios/Sources/App.swift": "struct App {}\n", "fixtures/data.json": "{}\n",
}
TOOLS = {"rustc": "rustc 1.92.0\nhost: x86_64-unknown-linux-gnu\nrelease: 1.92.0", "cargo": "cargo 1.92.0"}


def tree(root, targets=None):
    """What `cargo tree --format '{p}|{f}'` prints for the fixture closure (ffi -> core -> serde)."""
    return ("ffi v0.1.0 ({0}/ffi)|\ncore v0.1.0 ({0}/crates/core)|default\nserde v1.0.0|default,std\n"
            "serde_derive v1.0.0 (proc-macro)|\nserde v1.0.0|default,std (*)\n\n").format(root)


class Workspace:
    def __init__(self, path):
        self.root = path / "checkout"
        for name, text in FILES.items():
            self.write(name, text)
        subprocess.run(["git", "init", "-q", str(self.root)], check=True)
        subprocess.run(["git", "add", "-A"], cwd=self.root, check=True)

    def write(self, name, text):
        path = self.root / name
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(text)

    def key(self, triple="aarch64-apple-ios"):
        inputs = ac.closure_inputs(self.root, tree(self.root), (self.root / "Cargo.lock").read_text())
        inputs["toolchain"] = TOOLS
        return ac.RustCache(self.root, self.root.parent / "target", None, inputs, True).key(
            "slice", {"IPHONEOS_DEPLOYMENT_TARGET": "17.0"}, triple=triple)


class KeyTests(unittest.TestCase):
    def test_key_follows_exactly_the_rust_closure(self):
        with tempfile.TemporaryDirectory() as temporary:
            workspace = Workspace(Path(temporary))
            base = workspace.key()
            self.assertEqual(base, workspace.key())
            self.assertNotEqual(base, workspace.key("aarch64-apple-ios-sim"))
            unchanged = {
                "mobile/ios/Sources/App.swift": "struct App { let changed = true }\n",
                "crates/server/src/main.rs": "fn main() { println!() }\n",
                "crates/core/tests/t.rs": "#[test]\nfn t() { assert!(true) }\n",
                "fixtures/data.json": "[]\n",
                "Cargo.lock": LOCK.replace('checksum = "bbbb"', 'checksum = "dddd"'),
            }
            for name, text in unchanged.items():
                original = (workspace.root / name).read_text()
                workspace.write(name, text)
                self.assertEqual(base, workspace.key(), name + " is not a Rust closure input")
                workspace.write(name, original)
            changed = {
                "crates/core/src/lib.rs": "pub fn f() { let _ = 1; }\n",
                "ffi/Cargo.toml": '[package]\nname = "ffi"\nedition = "2024"\n',
                "Cargo.toml": "[workspace]\n[profile.release]\nlto = false\n",
                "Cargo.lock": LOCK.replace('checksum = "aaaa"', 'checksum = "eeee"'),
            }
            for name, text in changed.items():
                original = (workspace.root / name).read_text()
                workspace.write(name, text)
                self.assertNotEqual(base, workspace.key(), name + " is a Rust closure input")
                workspace.write(name, original)
            self.assertEqual(base, workspace.key())
            workspace.write("crates/core/src/new.rs", "// untracked but unignored\n")
            self.assertNotEqual(base, workspace.key())
            # A build script may read anything in its package, tests/ included.
            workspace.write("crates/core/build.rs", "fn main() {}\n")
            scripted = workspace.key()
            workspace.write("crates/core/tests/t.rs", "#[test]\nfn t() { assert!(false) }\n")
            self.assertNotEqual(scripted, workspace.key())

    def test_closure_must_stay_in_the_checkout_and_the_lockfile(self):
        with tempfile.TemporaryDirectory() as temporary:
            workspace = Workspace(Path(temporary))
            with self.assertRaises(ValueError):
                ac.parse_tree("ffi v0.1.0 (/elsewhere/ffi)|\n", workspace.root)
            with self.assertRaises(ValueError):
                ac.closure_inputs(workspace.root, tree(workspace.root) + "rand v0.9.0|\n", LOCK)

    def test_environment_is_build_relevant_only(self):
        environment = ac.build_environment({
            "RUSTFLAGS": "-C x", "RUSTUP_TOOLCHAIN": "1.92.0", "CARGO_PROFILE_RELEASE_LTO": "fat",
            "CC_aarch64_apple_ios": "clang", "IPHONEOS_DEPLOYMENT_TARGET": "17.0", "SDKROOT": "/sdk",
            "CARGO_TARGET_DIR": "/t/1", "CARGO_BUILD_JOBS": "8", "CARGO_TERM_COLOR": "never",
            "FERREX_DEV_COMMIT": "abc", "FERREX_APPLE_OUTPUT": "/r/1", "SSH_CONNECTION": "1 2 3 4",
            "PATH": "/bin", "ARCHFLAGS": "-arch arm64"})
        self.assertEqual(sorted(environment), ["CARGO_PROFILE_RELEASE_LTO", "CC_aarch64_apple_ios",
                                               "IPHONEOS_DEPLOYMENT_TARGET", "RUSTFLAGS", "RUSTUP_TOOLCHAIN", "SDKROOT"])


class CacheTests(unittest.TestCase):
    def open(self, workspace, policy="use", location=None):
        events = []
        environ = {"FERREX_APPLE_CACHE_DIR": str(location or workspace.root.parent / "cache")}
        cache = ac.RustCache.open(workspace.root, workspace.root.parent / "target", policy, ("aarch64-apple-ios",),
                                  environ=environ, log=events.append, tree=tree, tools=lambda: dict(TOOLS))
        return cache, events

    def product(self, workspace, *inputs):
        target = workspace.root.parent / "target/aarch64-apple-ios/apple-ffi"
        target.mkdir(parents=True, exist_ok=True)
        (target / "libferrex_apple_ffi.a").write_bytes(b"archive")
        generated = workspace.root.parent / "target/build/out/generated.rs"
        generated.parent.mkdir(parents=True, exist_ok=True)
        generated.write_text("// generated\n")
        deps = [str(workspace.root / name).replace(" ", "\\ ") for name in inputs] + [str(generated), "/rustlib/core.rs"]
        (target / "libferrex_apple_ffi.d").write_text("{}: {}\n".format(target / "libferrex_apple_ffi.a", " ".join(deps)))
        return target / "libferrex_apple_ffi.a", target / "libferrex_apple_ffi.d"

    def test_store_then_hit_from_a_later_run(self):
        with tempfile.TemporaryDirectory() as temporary:
            workspace = Workspace(Path(temporary))
            cache, _ = self.open(workspace)
            environ = {"IPHONEOS_DEPLOYMENT_TARGET": "17.0"}
            key = cache.key("slice", environ, command=["cargo", "rustc"])
            self.assertIsNone(cache.load("slice", key))
            library, dep_info = self.product(workspace, "ffi/src/lib.rs", "crates/core/src/lib.rs")
            cache.save("slice", key, {"libferrex_apple_ffi.a": library}, {"native_static_libs": "-lSystem"}, [dep_info], 1.0)
            self.assertEqual(cache.events[-1]["stored"], "stored")
            cache.store.close()

            later, _ = self.open(workspace)
            self.assertEqual(later.key("slice", environ, command=["cargo", "rustc"]), key)
            entry = later.load("slice", key)
            self.assertEqual((entry.files / "libferrex_apple_ffi.a").read_bytes(), b"archive")
            self.assertEqual(entry.meta["native_static_libs"], "-lSystem")
            self.assertEqual(later.events[-1]["result"], "hit")
            later.store.close()

            refresh, _ = self.open(workspace, policy="refresh")
            self.assertIsNone(refresh.load("slice", key))
            self.assertEqual(refresh.events[-1]["result"], "not read")
            library.write_bytes(b"rebuilt")
            refresh.save("slice", key, {"libferrex_apple_ffi.a": library}, {"native_static_libs": "-lc"}, [dep_info], 1.0)
            self.assertEqual(refresh.events[-1]["stored"], "replaced")
            refresh.store.close()
            replaced, _ = self.open(workspace)
            self.assertEqual((replaced.load("slice", key).files / "libferrex_apple_ffi.a").read_bytes(), b"rebuilt")
            replaced.store.close()
            self.assertIsNone(self.open(workspace, policy="off")[0])

    def test_inputs_outside_the_key_are_never_stored(self):
        with tempfile.TemporaryDirectory() as temporary:
            workspace = Workspace(Path(temporary))
            workspace.write("ffi/src/with space.rs", "// escaped in dep-info\n")
            cache, _ = self.open(workspace)
            key = cache.key("slice", {}, command=[])
            library, dep_info = self.product(workspace, "ffi/src/with space.rs", "fixtures/data.json")
            cache.save("slice", key, {"libferrex_apple_ffi.a": library}, {}, [dep_info], 1.0)
            self.assertEqual(cache.events[-1]["uncovered"], ["fixtures/data.json"])
            cache.save("slice", key, {"libferrex_apple_ffi.a": library}, {}, [dep_info.with_name("absent.d")], 1.0)
            self.assertTrue(cache.events[-1]["stored"].startswith("skipped: no dep-info"))
            self.assertIsNone(cache.load("slice", key))
            cache.store.close()

    def test_cache_inside_the_checkout_or_in_use_is_disabled(self):
        with tempfile.TemporaryDirectory() as temporary:
            workspace = Workspace(Path(temporary))
            cache, events = self.open(workspace, location=workspace.root / "cache")
            self.assertIsNone(cache)
            self.assertIn("outside the checkout", events[-1]["disabled"])
            first, _ = self.open(workspace)
            second, events = self.open(workspace)
            self.assertIsNone(second)
            self.assertIn("holds the cache", events[-1]["disabled"])
            first.store.close()


class StoreTests(unittest.TestCase):
    def source(self, directory, name, size):
        path = directory / name
        path.write_bytes(bytes(size))
        return path

    def test_corrupt_entries_are_misses_and_removed(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            store = ac.Store(root / "cache", disk_usage=lambda path: Free(2**40))
            store.save("slice", "a", {"lib.a": self.source(root, "lib.a", 64)}, {}, {})
            (store.path / "slice/a/files/lib.a").write_bytes(bytes(63) + b"x")
            self.assertIsNone(store.load("slice", "a"))
            self.assertFalse((store.path / "slice/a").exists())
            store.close()

    def test_least_recently_used_eviction_within_cap_and_reserve(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            free = {"bytes": 2**40}
            limits = dict(max_bytes=25000, reserve=10**6, disk_usage=lambda path: Free(free["bytes"]))
            first = ac.Store(root / "cache", **limits)
            for index, name in enumerate(("a", "b")):
                self.assertEqual(first.save("slice", name, {"lib.a": self.source(root, name, 10000)}, {}, {}), "stored")
                os.utime(first.path / "slice" / name, (index + 1, index + 1))
            first.close()
            second = ac.Store(root / "cache", **limits)
            self.assertIsNotNone(second.load("slice", "a"))  # used: now the newest, and pinned
            self.assertEqual(second.save("slice", "c", {"lib.a": self.source(root, "c", 10000)}, {}, {}), "stored")
            self.assertEqual(sorted(p.name for p in (second.path / "slice").iterdir()), ["a", "c"])
            second.close()
            free["bytes"] = 10**6 + 15000
            third = ac.Store(root / "cache", **limits)
            self.assertEqual(third.save("slice", "d", {"lib.a": self.source(root, "d", 20000)}, {}, {}),
                             "skipped: cap or disk reserve")
            self.assertEqual(list((third.path / "slice").iterdir()), [])
            third.close()


class Free:
    def __init__(self, free):
        self.free = free


if __name__ == "__main__":
    unittest.main()
