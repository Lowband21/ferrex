"""Only a whole suite that passed may count, and any other run says what failed (runs on Linux)."""
from pathlib import Path
import subprocess
import tempfile
import unittest
from unittest import mock

import build
import trial

BUILT = "\nTest Suite 'All tests' started\n"
PASSED = "Test Case '-[FerrexClientTests.Library testSort]' started.\nTest Case '-[FerrexClientTests.Library testSort]' passed (0.1 seconds).\n"
FAILED = ("Test Case '-[FerrexClientTests.Library testLoad]' started.\n"
          "/a/Library.swift:7: error: -[FerrexClientTests.Library testLoad] : XCTAssertTrue failed\n"
          "Test Case '-[FerrexClientTests.Library testLoad]' failed (0.1 seconds).\n")
CRASHED = "Test Case '-[FerrexClientTests.Player testSeek]' started.\n"
HUNG = ("Test Case '-[FerrexClientTests.Player testPause]' started.\n"
        "Test Case '-[FerrexClientTests.Player testPause]' exceeded execution time allowance of 5 minutes.\n")


class SimulatorTestsTests(unittest.TestCase):
    def run_tests(self, output, names=None, status=0):
        """What simulator_tests ran, how it ended (None: the suite passed) and whether it kept the Xcode state."""
        kept, commands = mock.Mock(), []

        def run_logged(log, *command):
            commands.append(command)
            log.write_text(output)
            if status:
                raise subprocess.CalledProcessError(status, command)

        with tempfile.TemporaryDirectory() as directory, mock.patch("build.run_logged", run_logged):
            try:
                build.simulator_tests(Path(directory) / "Tests.log", "FerrexClientTests", names, kept, "xcodebuild")
                ending = None
            except SystemExit as ended:
                ending = ended.code.splitlines()
        return commands[0], ending, kept.finish.called

    def test_a_whole_suite_passes_or_names_what_failed(self):
        command, ending, _ = self.run_tests(BUILT + PASSED)
        self.assertEqual((command, ending), (("xcodebuild", *trial.TIME_LIMIT, "test"), None))
        _, ending, kept = self.run_tests(BUILT + PASSED + FAILED + CRASHED + HUNG, status=65)
        self.assertEqual(ending[:-1], ["Suite: 1 passed, 3 failed, 0 skipped",
                                       "  failed: Library/testLoad (Library.swift:7: XCTAssertTrue failed)",
                                       "  hung: Player/testPause", "  crashed: Player/testSeek"])
        self.assertFalse(kept)

    def test_a_trial_runs_only_its_tests_and_never_passes(self):
        command, ending, kept = self.run_tests(BUILT + PASSED, ["Library/testSort", "Missing"])
        self.assertEqual(command[-3:], ("-only-testing:FerrexClientTests/Library/testSort",
                                        "-only-testing:FerrexClientTests/Missing", "test"))
        self.assertEqual(ending[:-1], ["Trial: 1 passed, 0 failed, 0 skipped", "  not in this suite: Missing"])
        self.assertTrue(kept)

    def test_a_trial_that_did_not_build_leaves_no_state(self):
        _, ending, kept = self.run_tests("error: no such module\n", ["Library"], status=65)
        self.assertTrue(ending[0].startswith("No test ran"))
        self.assertFalse(kept)


if __name__ == "__main__":
    unittest.main()
