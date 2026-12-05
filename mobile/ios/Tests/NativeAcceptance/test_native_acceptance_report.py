"""A gate must reject skips, filters and retries that hide an initial failure."""
import importlib.util
from pathlib import Path
import tempfile
import unittest

spec = importlib.util.spec_from_file_location("report", Path(__file__).resolve().parents[2] / "scripts/native_acceptance_report.py")
report = importlib.util.module_from_spec(spec)
spec.loader.exec_module(report)


class NativeReportTests(unittest.TestCase):
    def summarize(self, transcript):
        with tempfile.TemporaryDirectory() as folder:
            root = Path(folder)
            (root / "Sample.swift").write_text("class Tests: XCTestCase {\nfunc testDecode() {}\nfunc testRevoke() {}\n}")
            return report.summarize(transcript, root)

    def test_requires_every_case_and_successful_xcode_run(self):
        log = "Test Case '-[Tests testDecode]' passed (1.0 seconds).\nTest Case '-[Tests testRevoke]' passed (0.1 seconds).\n"
        self.assertFalse(self.summarize(log)["complete"])
        value = self.summarize(log + "** TEST SUCCEEDED **")
        self.assertTrue(value["complete"])
        self.assertEqual(value["passed_count"], 2)

    def test_skipped_filtered_and_retried_failures_do_not_pass(self):
        for tail in ("", "Test Case '-[Tests testRevoke]' skipped (0.1 seconds).\n",
                     "Test Case '-[Tests testRevoke]' failed (0.1 seconds).\nTest Case '-[Tests testRevoke]' passed (0.1 seconds).\n"):
            with self.subTest(tail=tail):
                self.assertFalse(self.summarize("Test Case '-[Tests testDecode]' passed (1.0 seconds).\n" + tail + "** TEST SUCCEEDED **")["complete"])

    def test_result_bundle_must_match_without_expected_failures_or_skips(self):
        evidence = {"expected_count": 2}
        result = {"result": "Passed", "totalTestCount": 2, "passedTests": 2,
                  "failedTests": 0, "skippedTests": 0, "expectedFailures": 0}
        self.assertTrue(report.summary_matches(evidence, result))
        for key, value in (("passedTests", 1), ("totalTestCount", 3), ("failedTests", 1),
                           ("skippedTests", 1), ("expectedFailures", 1), ("result", "Failed")):
            with self.subTest(key=key):
                self.assertFalse(report.summary_matches(evidence, {**result, key: value}))
        self.assertFalse(report.summary_matches(evidence, None))
        self.assertFalse(report.summary_matches(evidence, {}))

    def test_class_identity_and_linux_only_evidence_are_separate(self):
        with tempfile.TemporaryDirectory() as folder:
            root = Path(folder)
            (root / "Apple.swift").write_text("class A: XCTestCase { func testSame() {} }\nclass B: XCTestCase { func testSame() {} }")
            (root / "Linux.swift").write_text("#if os(Linux)\nclass Socket: XCTestCase { func testLinux() {} }\n#endif\n")
            log = "Test Case '-[Module.A testSame]' passed (1.0 seconds).\n** TEST SUCCEEDED **"
            value = report.summarize(log, root)
            self.assertFalse(value["complete"])
            self.assertEqual(value["missing"], ["B/testSame"])
            self.assertEqual(value["expected_count"], 2)
            self.assertEqual(value["portable_only_sources"], ["Linux.swift"])


if __name__ == "__main__":
    unittest.main()
