"""The playback tests may be left out only for a day after they passed with the same playback code (runs on Linux)."""
from pathlib import Path
import subprocess
import tempfile
from types import SimpleNamespace
import unittest

import playback_tests

PLAYER = "mobile/ios/Sources/FerrexFoundation/Lifecycle/NativePlayback.swift"
RUST_PLAYER = "crates/ferrex-client-core/src/channels/playback/control.rs"
RUST_CATALOG = "crates/ferrex-client-core/src/catalog/view.rs"
TOOLS = {"xcode": "26.2"}


class PlaybackTestsTests(unittest.TestCase):
    def setUp(self):
        scratch = tempfile.TemporaryDirectory()
        self.addCleanup(scratch.cleanup)
        self.root = Path(scratch.name) / "checkout"
        subprocess.run(["git", "init", "-q", str(self.root)], check=True)
        for path in (PLAYER, "mobile/ios/Package.swift", "mobile/ios/README.md", "mobile/ios/App/App.swift"):
            self.write(path, "first")
        self.cache = SimpleNamespace(store=SimpleNamespace(path=Path(scratch.name)), read=True, inputs={"files": {
            RUST_PLAYER: "first", RUST_CATALOG: "first", "Cargo.toml": "first"}})
        self.time = 1_000_000

    def write(self, path, text):
        (self.root / path).parent.mkdir(parents=True, exist_ok=True)
        (self.root / path).write_text(text)
        subprocess.run(["git", "add", path], cwd=self.root, check=True)

    def job(self, commit=None, tools=TOOLS):
        """One job's decision; its whole suite passes when it has a commit."""
        report = playback_tests.decide(self.cache, tools, self.root, now=lambda: self.time)
        if commit:
            playback_tests.passed(report, self.cache, commit, now=lambda: self.time)
        return report

    def test_a_pass_stands_for_a_day_and_relying_on_it_does_not_extend_it(self):
        self.assertTrue(self.job()["run"])
        first = self.job("a")
        self.assertEqual(playback_tests.arguments(first, "Tests"), [])
        self.time += playback_tests.MAX_AGE - 1
        second = self.job("b")
        self.assertEqual((second["run"], second["last_pass"]["commit"]), (False, "a"))
        self.assertIn("-skip-testing:Tests/FilmPlaybackAcceptanceTests", playback_tests.arguments(second, "Tests"))
        self.time += 1
        self.assertTrue(self.job("c")["run"])
        self.assertEqual(self.job()["last_pass"]["commit"], "c")

    def test_playback_code_makes_them_run_and_other_code_does_not(self):
        self.job("a")
        self.write("mobile/ios/README.md", "second")
        self.write("mobile/ios/App/App.swift", "second")
        self.cache.inputs["files"].update({RUST_CATALOG: "second", "Cargo.toml": "second"})
        self.assertFalse(self.job()["run"])
        self.assertTrue(self.job(tools={"xcode": "27"})["run"])
        for path in (PLAYER, "mobile/ios/Package.swift"):
            self.write(path, "second")
            self.assertTrue(self.job()["run"], path)
            self.write(path, "first")
        self.assertFalse(self.job()["run"])
        self.cache.inputs["files"][RUST_PLAYER] = "second"
        self.assertTrue(self.job()["run"])

    def test_a_job_that_relies_on_nothing_kept_runs_them(self):
        self.job("a")
        self.cache.read = False
        self.assertTrue(self.job()["run"])
        self.cache = None
        self.assertTrue(self.job("b")["run"])


if __name__ == "__main__":
    unittest.main()
