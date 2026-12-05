"""Regression coverage for bounded per-job cleanup, not shared cache pruning."""
from pathlib import Path
import tempfile
import unittest

from build import cleanup_build_caches


class ArtifactRetentionTests(unittest.TestCase):
    def test_cleanup_preserves_deliverables_and_other_jobs(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            out = root / "this-job"
            disposable = ["SourcePackages/artifacts/download.zip"]
            for platform in ("device", "simulator"):
                disposable += [f"DerivedData/{platform}/{part}/cache" for part in (
                    "Build/Intermediates.noindex", "ModuleCache.noindex",
                    "SDKStatCaches.noindex", "Index.noindex", "SourcePackages",
                )]
            retained = [
                "DerivedData/device/Build/Products/Debug-iphoneos/FerrexEngineering.app/FerrexEngineering",
                "DerivedData/simulator/Build/Products/Debug-iphonesimulator/FerrexFoundationTests.xctest/tests",
                "SimulatorTests.xcresult/Data/result", "provenance.json", "clock-privacy-device.json",
                "FerrexApple/Artifacts/FerrexNative.xcframework/library", "bindings-a/Core.swift",
                "DerivedData/device/Logs/Build/activity", "unknown/future-artifact",
            ]
            for name in disposable + retained:
                path = out / name
                path.parent.mkdir(parents=True, exist_ok=True)
                path.write_text("evidence")
            other = root / "other-job" / "SourcePackages" / "cache"
            other.parent.mkdir(parents=True)
            other.write_text("other owner")
            cleanup_build_caches(out)
            cleanup_build_caches(out)  # Failure cleanup can be retried safely.
            self.assertTrue(all(not (out / name).exists() for name in disposable))
            self.assertTrue(all((out / name).read_text() == "evidence" for name in retained))
            self.assertEqual(other.read_text(), "other owner")

    def test_cleanup_does_not_follow_redirected_cache_paths(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            out = root / "this-job"
            outside = root / "outside"
            out.mkdir()
            outside.mkdir()
            (outside / "sentinel").write_text("keep")
            (out / "SourcePackages").symlink_to(outside, target_is_directory=True)
            (out / "DerivedData").symlink_to(outside, target_is_directory=True)
            nested = outside / "device/Build/Intermediates.noindex/sentinel"
            nested.parent.mkdir(parents=True)
            nested.write_text("keep nested")
            cleanup_build_caches(out)
            self.assertEqual((outside / "sentinel").read_text(), "keep")
            self.assertEqual(nested.read_text(), "keep nested")


if __name__ == "__main__":
    unittest.main()
