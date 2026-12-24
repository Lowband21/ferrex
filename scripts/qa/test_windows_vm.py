"""Tests for the parts of windows_vm.py that run without a VM:
    legion-queue check --shell windows-vm -- python3 -m unittest scripts/qa/test_windows_vm.py
"""
import contextlib
import io
import sys
import tempfile
import unittest
from unittest.mock import patch
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))

import windows_vm  # noqa: E402


class Closure(unittest.TestCase):
    def test_bundles_what_is_imported_and_leaves_windows_own(self):
        with tempfile.TemporaryDirectory() as scratch:
            bin_dir = Path(scratch)
            for name in ("libmpv-2.dll", "avcodec-62.dll", "libdav1d-7.dll", "unused.dll"):
                (bin_dir / name).write_bytes(b"")
            imports = {
                "app.exe": ["KERNEL32.dll", "SHCORE.dll", "bcryptprimitives.dll", "libmpv-2.dll", "api-ms-win-crt-runtime-l1-1-0.dll", "d3d11.dll"],
                "libmpv-2.dll": ["avcodec-62.dll", "USER32.dll"],
                "avcodec-62.dll": ["libdav1d-7.dll", "libmpv-2.dll", "mystery.dll"],
                "libdav1d-7.dll": [],
            }
            found, missing = windows_vm.pe_closure(["app.exe"], [bin_dir], lambda path: imports[Path(path).name])
            self.assertEqual(sorted(found), ["avcodec-62.dll", "libdav1d-7.dll", "libmpv-2.dll"])
            self.assertEqual(missing, ["mystery.dll"])

    def test_packaging_rejects_a_transitive_library_missing_from_the_sysroot(self):
        with tempfile.TemporaryDirectory() as scratch:
            root = Path(scratch)
            exe = root / "ferrex-player.exe"
            exe.touch()
            (root / "libmpv-2.dll").touch()
            imports = {exe.name: ["libmpv-2.dll"], "libmpv-2.dll": ["avcodec-62.dll"]}
            with patch("vm.imports_of", side_effect=lambda file, _: imports[file.name]):
                with self.assertRaisesRegex(windows_vm.Failure, "avcodec-62.dll"):
                    windows_vm.stage(root / "out", [exe], [root], "objdump", strict=True)


class Job(unittest.TestCase):
    def test_each_scene_runs_and_a_failure_does_not_stop_the_next(self):
        scenes = [windows_vm.SCENES[name] for name in windows_vm.DEFAULT_SCENES]
        script = windows_vm.job_script(scenes)
        for scene in scenes:
            self.assertIn(f"Log 'scene {scene.name}'\ntry {{", script)
            self.assertIn(f"$failures += '{scene.name}: '", script)
        self.assertIn("--gpu-api=d3d11", script)
        self.assertIn("lvp_icd.x86_64.json", script)
        # lavapipe is registered around the Vulkan scenes only, and removed after each.
        vulkan_scenes = sum(scene.vulkan for scene in scenes)
        self.assertEqual(script.count("New-ItemProperty -Path 'HKLM:\\SOFTWARE\\Khronos\\Vulkan\\Drivers'"), vulkan_scenes)
        self.assertEqual(script.count("Remove-ItemProperty -Path 'HKLM:\\SOFTWARE\\Khronos\\Vulkan\\Drivers'"), vulkan_scenes)
        self.assertIn('"--log-file=$Out\\mpv-d3d11.mpv.log"', script)
        # libplacebo takes a software device only by name: the Vulkan scene asks mpv for lavapipe's.
        self.assertIn("--vulkan-device=help", script)
        self.assertIn('"--vulkan-device=$device"', script)
        self.assertTrue(script.rstrip().endswith("if ($failures.Count) { throw ($failures -join '; ') }"))

    def test_a_scene_passes_only_on_a_drawn_screenshot_its_log_line_and_its_colours(self):
        scene = windows_vm.SCENES["mpv-d3d11"]
        bars = windows_vm.TESTSRC2_BARS
        drawn = {"mpv-d3d11": {"stddev": 40.0, "colours": 300, "alive": True, "bars": bars}}
        log = {"mpv-d3d11.mpv.log": "[vo/gpu-next] VO: [gpu-next] 1280x720 yuv420p\n"}
        self.assertEqual(windows_vm.judge(scene, drawn, log), [])
        flat = {"mpv-d3d11": {"stddev": 0.5, "colours": 2, "alive": True, "bars": bars}}
        self.assertTrue(any("nearly one colour" in problem for problem in windows_vm.judge(scene, flat, log)))
        self.assertTrue(any("no line matching" in problem for problem in windows_vm.judge(scene, drawn, {"mpv-d3d11.mpv.log": ""})))
        swapped = {"mpv-d3d11": dict(drawn["mpv-d3d11"], bars=windows_vm.SWAPPED_BARS)}
        self.assertTrue(any("where it should show red green" in problem
                            for problem in windows_vm.judge(scene, swapped, log)))
        # lavapipe's presentation swaps red and blue, and the Vulkan scene says so.
        vulkan = windows_vm.SCENES["mpv-vulkan"]
        shown = {"mpv-vulkan": dict(drawn["mpv-d3d11"], bars=windows_vm.SWAPPED_BARS)}
        self.assertEqual(windows_vm.judge(vulkan, shown, {"mpv-vulkan.mpv.log": log["mpv-d3d11.mpv.log"]}), [])

    def test_the_bars_are_read_from_the_window_through_what_moves_over_them(self):
        from PIL import Image, ImageDraw
        client = (81, 91, 1361, 811)
        width = client[2] - client[0]
        rgb = {"red": (250, 10, 0), "green": (0, 210, 0), "yellow": (255, 240, 0), "blue": (0, 20, 250),
               "magenta": (250, 40, 250), "cyan": (0, 230, 255)}
        image = Image.new("RGB", (1920, 1080), (32, 32, 32))
        draw = ImageDraw.Draw(image)
        for bar, colour in enumerate(windows_vm.TESTSRC2_BARS):
            left = client[0] + bar * width // 6
            draw.rectangle((left, client[1], client[0] + (bar + 1) * width // 6 - 1, client[3] - 1), fill=rgb[colour])
        draw.rectangle((client[0], client[1] + 30, client[0] + 103, client[1] + 70), fill=(60, 0, 0))  # the counter
        draw.line((client[0], client[1] + 300, client[2], client[1] + 120), fill=(255, 255, 255), width=16)
        for dot in range(12):  # the clock's dots, down the middle of the fifth bar
            middle = client[0] + 9 * width // 12
            draw.rectangle((middle - 4, client[1] + 80 + 24 * dot, middle + 4, client[1] + 88 + 24 * dot), fill=(90, 90, 90))
        png = io.BytesIO()
        image.save(png, "PNG")
        self.assertEqual(windows_vm.bar_colours(png.getvalue(), client), windows_vm.TESTSRC2_BARS)
        swapped = Image.merge("RGB", image.split()[::-1])
        png = io.BytesIO()
        swapped.save(png, "PNG")
        self.assertEqual(windows_vm.bar_colours(png.getvalue(), client), windows_vm.SWAPPED_BARS)


class Shots(unittest.TestCase):
    def test_control_bands_ignore_the_moving_stripe_but_detect_the_overlay(self):
        from PIL import Image, ImageDraw
        image = Image.new("L", (1280, 720), 190)

        def bands():
            png = io.BytesIO()
            image.save(png, "PNG")
            return windows_vm.lower_band(png.getvalue(), (0, 0, *image.size))

        idle = bands()
        draw = ImageDraw.Draw(image)
        draw.line((0, 300, 1100, 720, 1280, 640), fill=10, width=24)
        moving = bands()
        self.assertLess(windows_vm.band_difference(moving, idle), windows_vm.BAND_DIFFERENCE)
        draw.rectangle((0, 636, 1279, 719), fill=85)
        self.assertGreater(windows_vm.band_difference(bands(), moving), windows_vm.BAND_DIFFERENCE)

    def test_a_screenshot_is_measured_in_its_box(self):
        from PIL import Image
        image = Image.new("RGB", (160, 90), (0, 0, 0))
        image.paste((255, 255, 255), (80, 0, 160, 90))
        png = io.BytesIO()
        image.save(png, "PNG")
        mean, _, colours = windows_vm.image_stats(png.getvalue())
        self.assertEqual(colours, 2)
        self.assertAlmostEqual(mean, 127.5, delta=0.5)
        self.assertEqual(windows_vm.image_stats(png.getvalue(), (0, 0, 80, 90))[2], 1)

    def test_shots_survive_the_log(self):
        shots = [("first", "png", bytes(range(256)) * 10), ("second-failed", "jpg", b"\xff\xd8" + b"x" * 999)]
        printed = io.StringIO()
        with contextlib.redirect_stdout(printed):
            windows_vm.print_shots(shots)
        lines = printed.getvalue().splitlines()
        self.assertTrue(all(len(line) <= 300 for line in lines))
        self.assertLess(lines.index("SHOT first.png"), lines.index("SHOT second-failed.jpg"))  # in the order taken
        with tempfile.TemporaryDirectory() as scratch, contextlib.redirect_stdout(io.StringIO()):
            windows_vm.unpack(scratch, io.StringIO(printed.getvalue()))
            self.assertEqual((Path(scratch) / "first.png").read_bytes(), shots[0][2])
            self.assertEqual((Path(scratch) / "second-failed.jpg").read_bytes(), shots[1][2])

    def test_what_does_not_fit_is_named_and_left_out(self):
        big = [("a", "png", b"x" * 300_000), ("b", "png", b"y" * 300_000), ("c", "png", b"z" * 300_000)]
        printed = io.StringIO()
        with contextlib.redirect_stdout(printed):
            windows_vm.print_shots(big)
        self.assertIn("left out of the log", printed.getvalue())
        self.assertLessEqual(len(printed.getvalue().splitlines()), windows_vm.SHOT_LINES + 1)


class Machine(unittest.TestCase):
    def test_a_saved_state_restores_into_the_same_devices(self):
        common = dict(code="/code.fd", runtime="/tmp/r")
        saved = windows_vm.qemu_argv("qemu", variables="/a/vars.fd", disk="/a/ready.qcow2", **common)
        restored = windows_vm.qemu_argv("qemu", variables="/b/vars.fd", disk="/b/run.qcow2", incoming="/a/state", **common)
        strip = lambda argv: [part.split(",file=")[0] for part in argv if part not in ("-incoming", "file:/a/state")]
        self.assertEqual(strip(saved), strip(restored))
        self.assertIn("-incoming", restored)
        self.assertNotIn("-netdev", saved)
        self.assertIn(f"virtio-vga,xres={windows_vm.WIDTH},yres={windows_vm.HEIGHT}", saved)


if __name__ == "__main__":
    unittest.main()
