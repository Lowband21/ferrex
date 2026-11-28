#!/usr/bin/env python3
"""Generate short synthetic audio fixtures; never reads a media library."""
from pathlib import Path
import json
import subprocess
import tempfile

root = Path(__file__).resolve().parents[1] / "src/androidTest/assets"
root.mkdir(parents=True, exist_ok=True)


def encode(source, codec, suffix, path):
    subprocess.run([
        "ffmpeg", "-hide_banner", "-loglevel", "error", "-y", "-f", "lavfi", "-i", source,
        "-frames:a", "4", "-c:a", codec, "-strict", "-2", "-f", suffix, str(path),
    ], check=True)


def write_packet_sizes(path, suffix):
    # Feed compressed packets individually, as Media3's extractor does. In
    # particular, the first DTS packet contains encoder priming silence.
    packets = json.loads(subprocess.check_output([
        "ffprobe", "-v", "error", "-f", suffix, "-show_packets", "-show_entries", "packet=size",
        "-of", "json", str(path),
    ], text=True))["packets"]
    sizes = [int(packet["size"]) for packet in packets]
    assert sum(sizes) == path.stat().st_size
    path.with_name(path.name + ".packets").write_text("\n".join(map(str, sizes)) + "\n")


for codec, suffix in [("dca", "dts"), ("ac3", "ac3"), ("eac3", "eac3"), ("truehd", "truehd")]:
    encode("aevalsrc=0|0|0.4*sin(2*PI*1000*t)|0|0|0:s=48000:c=5.1", codec, suffix,
           root / f"centre-5.1.{suffix}")
    write_packet_sizes(root / f"centre-5.1.{suffix}", suffix)

# AC-3 can drop from 5.1 to 2.0 mid-stream, as broadcast recordings do at the
# credits. Raw AC-3 is a sequence of self-contained syncframes, so the four 5.1
# frames followed by four left-only 2.0 frames form one stream that switches.
switch = root / "switch-5.1-2.0.ac3"
with tempfile.TemporaryDirectory() as scratch:
    stereo = Path(scratch) / "left-2.0.ac3"
    encode("aevalsrc=0.4*sin(2*PI*1000*t)|0:s=48000:c=stereo", "ac3", "ac3", stereo)
    switch.write_bytes((root / "centre-5.1.ac3").read_bytes() + stereo.read_bytes())
write_packet_sizes(switch, "ac3")
