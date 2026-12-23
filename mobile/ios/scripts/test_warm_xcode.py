"""Kept Xcode state: unchanged inputs stay untouched, and any doubt starts clean."""
from pathlib import Path
import tempfile
import unittest

import warm_xcode
from warm_xcode import WarmXcode, sync


class WarmXcodeTests(unittest.TestCase):
    def setUp(self):
        scratch = tempfile.TemporaryDirectory()
        self.addCleanup(scratch.cleanup)
        self.root = Path(scratch.name)
        self.fresh = self.root / "fresh"
        self.write(self.fresh, {"Sources/A.swift": "a", "Sources/B.swift": "b", "App.xcodeproj/project.pbxproj": "p"})
        self.time = 1000.0

    def write(self, root, files):
        for name, text in files.items():
            path = root / name
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_text(text)

    def state(self, toolchain="xcode 26.2"):
        return WarmXcode(self.root / "target", "client", toolchain, now=lambda: self.time)

    def passed(self):
        state = self.state()
        state.begin(self.fresh)
        self.write(state.derived, {"simulator/Build/A.o": "object"})
        state.finish()
        return state

    def identity(self, path):
        value = path.stat()
        return value.st_ino, value.st_mtime_ns

    def test_only_files_whose_bytes_differ_are_touched_and_unstaged_ones_go(self):
        kept = self.root / "kept"
        sync(self.fresh, kept)
        self.write(kept, {"App.xcodeproj/project.xcworkspace/swiftpm/Package.resolved": "xcode's own",
                          "Sources/Old/Gone.swift": "g", "Sources/C": "a file"})
        before = {name: self.identity(kept / name) for name in ("Sources/A.swift", "Sources/B.swift")}
        (self.fresh / "Sources/A.swift").write_text("a")                      # restaged, same bytes
        self.write(self.fresh, {"Sources/B.swift": "B", "Sources/C/D.swift": "d"})  # changed; a file became a folder
        self.assertEqual(sync(self.fresh, kept), {"same": 2, "changed": 2, "removed": 2})
        self.assertEqual(self.identity(kept / "Sources/A.swift"), before["Sources/A.swift"])
        self.assertEqual((kept / "Sources/B.swift").stat().st_ino, before["Sources/B.swift"][0])
        self.assertEqual((kept / "Sources/B.swift").read_text(), "B")
        self.assertEqual((kept / "Sources/C/D.swift").read_text(), "d")
        self.assertFalse((kept / "Sources/Old").exists())
        self.assertTrue((kept / "App.xcodeproj/project.xcworkspace/swiftpm/Package.resolved").exists())

    def test_a_passed_jobs_state_is_warm_for_the_next(self):
        self.assertFalse(self.passed().report["warm"])
        state = self.state()
        state.begin(self.fresh)
        self.assertTrue(state.report["warm"])
        self.assertTrue((state.derived / "simulator/Build/A.o").exists())

    def test_any_doubt_starts_clean(self):
        def unfinished():
            self.state().begin(self.fresh)            # failed, cancelled or killed: never finished
        def aged():
            self.time += warm_xcode.MAX_AGE
        def unreadable():
            self.state().record.write_text("{")
        for name, spoil, toolchain in (("unfinished", unfinished, "xcode 26.2"), ("aged", aged, "xcode 26.2"),
                                       ("unreadable", unreadable, "xcode 26.2"), ("toolchain", lambda: None, "xcode 27")):
            with self.subTest(name):
                self.passed()
                spoil()
                state = self.state(toolchain)
                state.begin(self.fresh)
                self.assertFalse(state.report["warm"])
                self.assertFalse(state.derived.exists())
                self.assertEqual((state.stage / "Sources/A.swift").read_text(), "a")

    def test_warm_jobs_never_postpone_the_daily_clean_build(self):
        self.passed()
        self.time += warm_xcode.MAX_AGE * 0.6
        self.passed()
        self.time += warm_xcode.MAX_AGE * 0.6
        self.assertIn("over a day old", self.state().doubt())

    def test_state_over_the_limit_is_not_kept(self):
        limit, warm_xcode.LIMIT = warm_xcode.LIMIT, 0
        try:
            state = self.passed()
        finally:
            warm_xcode.LIMIT = limit
        self.assertFalse(state.report["kept"])
        self.assertEqual(self.state().doubt(), "none kept")


if __name__ == "__main__":
    unittest.main()
