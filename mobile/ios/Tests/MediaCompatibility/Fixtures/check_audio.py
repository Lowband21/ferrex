"""Check only the synthetic playback comparison, without a device or library.

Run this file through a queue check with FFmpeg and FFprobe. The application
and its free Xcode build have no generator or FFmpeg dependency.
"""
from array import array
import json
import math
from pathlib import Path
import subprocess
import sys
from tempfile import TemporaryDirectory
import unittest


def run(*args):
    result = subprocess.run(args, capture_output=True, check=False)
    if result.returncode:
        raise RuntimeError("Synthetic fixture operation failed") from None
    return result.stdout


def audio_count(path):
    report = run("ffprobe", "-v", "error", "-select_streams", "a",
                 "-show_entries", "stream=index", "-of", "json", path)
    return len(json.loads(report)["streams"])


def payload(path):
    return run("ffmpeg", "-nostdin", "-v", "error", "-i", path, "-map", "0:a:0",
               "-c:a", "copy", "-f", "data", "-")


def channels(path):
    # Compare steady state away from encoder priming, using two seconds
    # of PCM. Do not assume MP4 and Matroska use identical time origins.
    samples = array("h", run("ffmpeg", "-nostdin", "-v", "error", "-i", path,
                            "-ss", "2", "-t", "2", "-map", "0:a:0", "-ar", "48000",
                            "-ac", "2", "-f", "s16le", "-"))
    if sys.byteorder != "little":
        samples.byteswap()
    return samples[::2], samples[1::2]


class SyntheticAudioControls(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        directory = TemporaryDirectory()
        cls.addClassCleanup(directory.cleanup)
        cls.root = Path(directory.name) / "matrix"
        run(sys.executable, Path(__file__).with_name("generate.py"), "--output", cls.root)

    def test_same_encoded_audio_and_both_tones(self):
        primary = self.root / "direct-aac.mp4"
        local = self.root / "remux-aac.mkv"
        source = payload(primary)
        self.assertGreater(len(source), 0)
        self.assertTrue(source == payload(local), "Remux changed the AAC packets")
        for clip in (primary, local):
            self.assertEqual(audio_count(clip), 1)
            for channel, tone in zip(channels(clip), (440, 880)):
                self.assertEqual(len(channel), 96_000)
                level = math.sqrt(sum(x * x for x in channel) / len(channel)) / 32_768
                self.assertTrue(0.04 < level < 0.08)
                frequency = sum(a <= 0 < b for a, b in zip(channel, channel[1:])) / 2
                self.assertAlmostEqual(frequency, tone, delta=12)

    def test_absent_multiple_and_decodable_silence_are_distinct(self):
        video = self.root / "video.mp4"
        self.assertEqual(audio_count(video), 0)
        self.assertEqual(audio_count(self.root / "alternate-audio.mkv"), 2)
        silent = self.root / "silent.mp4"
        run("ffmpeg", "-nostdin", "-n", "-v", "error", "-i", video, "-f", "lavfi",
            "-i", "anullsrc=channel_layout=stereo:sample_rate=48000:duration=6",
            "-map", "0:v", "-map", "1:a", "-c:v", "copy", "-c:a", "aac", "-t", "6", silent)
        self.assertEqual(audio_count(silent), 1)
        self.assertGreater(len(payload(silent)), 0)
        for channel in channels(silent):
            self.assertEqual(len(channel), 96_000)
            self.assertFalse(any(channel), "The silence control contains a signal")


if __name__ == "__main__":
    unittest.main()
