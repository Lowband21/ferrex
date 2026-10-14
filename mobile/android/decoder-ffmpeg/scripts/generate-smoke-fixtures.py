#!/usr/bin/env python3
"""Generate short centre-only 5.1 audio fixtures; never reads a media library."""
from pathlib import Path
import json
import subprocess

root = Path(__file__).resolve().parents[1] / "src/androidTest/assets"
root.mkdir(parents=True, exist_ok=True)
for codec, suffix in [("dca", "dts"), ("ac3", "ac3"), ("eac3", "eac3"), ("truehd", "truehd")]:
    subprocess.run([
        "ffmpeg", "-hide_banner", "-loglevel", "error", "-y", "-f", "lavfi", "-i",
        "aevalsrc=0|0|0.4*sin(2*PI*1000*t)|0|0|0:s=48000:c=5.1",
        "-frames:a", "4", "-c:a", codec, "-strict", "-2", "-f", suffix,
        str(root / f"centre-5.1.{suffix}"),
    ], check=True)
    # Feed compressed packets individually, as Media3's extractor does. In
    # particular, the first DTS packet contains encoder priming silence.
    packets = json.loads(subprocess.check_output([
        "ffprobe", "-v", "error", "-f", suffix, "-show_packets", "-show_entries", "packet=size",
        "-of", "json", str(root / f"centre-5.1.{suffix}"),
    ], text=True))["packets"]
    sizes = [int(packet["size"]) for packet in packets]
    assert sum(sizes) == (root / f"centre-5.1.{suffix}").stat().st_size
    (root / f"centre-5.1.{suffix}.packets").write_text("\n".join(map(str, sizes)) + "\n")
