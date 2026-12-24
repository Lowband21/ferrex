"""Which Cargo profile each Rust library of the Apple build uses (runs on Linux)."""
from pathlib import Path
import subprocess
import unittest
from unittest import mock

import build


class SliceProfileTests(unittest.TestCase):
    def test_only_the_device_library_uses_the_shipping_profile(self):
        device, *simulators = build.TARGETS
        built = subprocess.CompletedProcess([], 0, stdout="note: native-static-libs: -lSystem\n")
        for triple, profile in [(device, "apple-ffi")] + [(name, "apple-ffi-simulator") for name in simulators]:
            with self.subTest(triple), mock.patch("build.subprocess.run", return_value=built) as run:
                library, links = build._rust_slice(Path("/target"), triple, {}, None)
                command = run.call_args.args[0]
                self.assertEqual(command[command.index("--profile") + 1], profile)
                self.assertEqual((library, links), (Path("/target") / triple / profile / build.LIBRARY, "-lSystem"))


if __name__ == "__main__":
    unittest.main()
