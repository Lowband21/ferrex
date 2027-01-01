"""Local tests for the TV controller. No network or device required."""
import io
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch

from PIL import Image

import device as d


def log():
    for page in d.PAGES:
        yield f"FRAME page={page} bright=3333"
    for name, signal in d.SIGNALS.items():
        yield f"MOVIE begin={name}"
        yield f"DECODER load=1 signal={signal}"
        yield "PLANE transparent=2000000 controls=9000"
        loads, stage = 1, 0
        if name == "avc.mp4":
            loads, stage = 2, 5
            yield "PAUSE drift_ms=2"
            yield "DECODER load=2 signal=SDR"
            yield "JUMP ms=2080"
        if name == "hevc.mkv":
            loads, stage = 2, 3
            yield "DECODER load=2 signal=SDR"
            yield "STANDBY before_ms=1500 after_ms=1030 releases=1"
        if name == "tracks.mkv":
            loads = 2
            for kind in ("text", "styled", "picture"):
                yield f"CAPTION kind={kind} pixels=500"
            yield "CAPTION cleared=1"
            yield "DECODER load=2 signal=SDR"
            yield "SOUND before_ms=4550 after_ms=4000 loads=2"
        yield (f"MOVIE end={name} loads={loads} releases={loads} video=72 audio=94 "
               f"picture=1 sound=1 drains=1 stage={stage} buffer=8320 stalls=0 drops=0")
    yield "MOVIES finished=8"
    yield "RESULT ok=1 cleanup=1 elapsed_ms=55000 rss_kib=345600"


class TestDevice(unittest.TestCase):
    def test_rehearsal_uses_the_same_protocol_but_cannot_attest_cleanup(self):
        events = list(log())[:-1]
        data = ("unrelated log output\n" + "\n".join(events)).encode()
        found = d.measurements(data)
        self.assertEqual(found, events)
        d.assess_scenes(iter(found))
        with self.assertRaises(d.Error):
            d.assess(found)

    def test_all_scenes_must_finish_in_order(self):
        rows = list(log())
        self.assertEqual(d.assess(rows)["films"], 8)
        self.assertEqual(d.assess(rows)["pages"], 17)
        for i in range(len(rows)):
            with self.subTest(row=i), self.assertRaises(d.Error):
                d.assess(rows[:i] + rows[i+1:])
        for before, after in [
            ("releases=1 video", "releases=0 video"), ("cleanup=1", "cleanup=0"),
            ("DV8", "DV7"), ("drift_ms=2", "drift_ms=200"), ("after_ms=4000", "after_ms=9000"),
            ("controls=9000", "controls=20"), ("picture pixels=500", "picture pixels=0"),
        ]:
            with self.subTest(change=before), self.assertRaises(d.Error):
                d.assess([row.replace(before, after) for row in rows])

    def test_sandbox_identity(self):
        lines = ["91 91 91 91", "92 92 92 92", "000", "000", "READY pid=42"]
        d.identity(lines, 42)
        for index, value in enumerate(["0 0 0 0", "92 93 92 92", "001", "100", "READY pid=43"]):
            with self.subTest(index=index), self.assertRaises(d.Error):
                d.identity(lines[:index] + [value] + lines[index + 1:], 42)

    def test_a_second_driver_cannot_claim_the_set(self):
        with tempfile.TemporaryDirectory() as root, patch.dict("os.environ", XDG_RUNTIME_DIR=root):
            with d.exclusive():
                with self.assertRaises(d.Error), d.exclusive():
                    self.fail("double entry")
            with d.exclusive():
                self.assertTrue(Path(root).is_dir())

    def test_only_the_matching_app_can_be_removed(self):
        tv = d.Television([])
        calls = []

        def run(command, **kwargs):
            if "cat >" in command:
                return d.digest(kwargs["data"]).encode() + b"  tmp\n"
            return b"clear"

        with patch.object(tv, "run", side_effect=run), patch.object(tv, "application", return_value={}), \
                patch.object(tv, "install", side_effect=lambda remove=False: calls.append(remove)), \
                patch.object(tv, "matches", side_effect=[True, True, True, False]):
            with self.assertRaisesRegex(d.Error, "interrupted"), tv.installed(b"fixture", {}):
                raise d.Error("interrupted")
            self.assertEqual(calls, [False, True])
            with self.assertRaisesRegex(d.Error, "different installation"), tv.installed(b"fixture", {}):
                pass
            self.assertEqual(calls, [False, True, False])

    def test_an_existing_app_is_never_replaced(self):
        tv = d.Television([])
        with patch.object(tv, "run", return_value=b"clear"), \
                patch.object(tv, "application", return_value={"appInfo": {"id": d.TEST_ID}}), \
                patch.object(tv, "install") as request:
            with self.assertRaisesRegex(d.Error, "existing app"), tv.installed(b"fixture", {}):
                self.fail("replaced")
            request.assert_not_called()

    def test_screens_and_transparent_controls(self):
        def png(frame):
            stream = io.BytesIO()
            frame.save(stream, "PNG")
            return stream.getvalue()

        page = Image.new("RGBA", (1920, 1080), "red")
        d.screenshot(png(page), False)
        with self.assertRaises(d.Error):
            d.screenshot(png(page), True)
        page.paste((0, 0, 0, 0), (0, 0, 1920, 1000))
        d.screenshot(png(page), True)


if __name__ == "__main__":
    unittest.main()
