#!/usr/bin/env python3
"""One film with three subtitle formats and two different sound formats."""
import argparse
import json
from pathlib import Path
from struct import pack
import subprocess
import tempfile


def segment(pts, kind, data=b""):
    return b"PG" + pack(">IIBH", pts * 90, 0, kind, len(data)) + data


def composition(index, visible):
    record = pack(">HHBHBBBB", 1920, 1080, 0x20, index, 0x80 if visible else 0, 0, 0, int(visible))
    if visible:
        record += pack(">HBBHH", 0, 0, 0, 790, 392)
    return record


def picture():
    # Draw two green square C glyphs directly in PGS scanline syntax.
    # Palette 0 is transparent. The END segment completes each display set.
    width, height = 340, 120
    raster = bytearray()
    for y in range(height):
        ink = 130 if y < 24 or y >= 96 else 24
        for _ in range(2):
            # Ten clear pixels, a green stroke, then the rest clear.
            raster.extend((0, 10, 0, 0xc0, ink, 1, 0, 0x40, 160 - ink))
        raster.extend(b"\0\0")
    assert len(raster) + 11 < 65536
    dimensions = pack(">HH", width, height)
    obj = pack(">HBB", 0, 0, 0xc0) + (len(raster) + 4).to_bytes(3, "big") + dimensions + raster
    region = pack(">BBHHHH", 1, 0, 790, 392, width, height)
    palette = bytes([0, 0, 0, 16, 128, 128, 0, 1, 170, 40, 45, 255])
    data = bytearray()
    for i in range(10):
        start = i * 1000 + 30
        for kind, body in [
            (0x16, composition(2 * i, True)), (0x17, region), (0x14, palette), (0x15, obj), (0x80, b""),
        ]:
            data.extend(segment(start, kind, body))
        data.extend(segment(start + 940, 0x16, composition(2 * i + 1, False)))
        data.extend(segment(start + 940, 0x80))
    return data


STYLE = """[Script Info]
ScriptType: v4.00+
PlayResX: 1920
PlayResY: 1080

[V4+ Styles]
Format: Name, Fontname, Fontsize, PrimaryColour, SecondaryColour, OutlineColour, BackColour, Bold, Italic, Underline, StrikeOut, ScaleX, ScaleY, Spacing, Angle, BorderStyle, Outline, Shadow, Alignment, MarginL, MarginR, MarginV, Encoding
Style: Title,Inter,90,&H000000FF,&H000000FF,&H00000000,&H00000000,-1,0,0,0,100,100,0,0,1,4,0,5,80,80,40,1

[Events]
Format: Layer, Start, End, Style, Name, MarginL, MarginR, MarginV, Effect, Text
"""


def build(dest, size):
    with tempfile.TemporaryDirectory() as folder:
        plain, styled, image = (Path(folder) / name for name in ("text.srt", "styled.ass", "image.sup"))
        plain.write_text("".join(
            f"{t+1}\n00:00:{t:02},030 --> 00:00:{t:02},970\nFerrex • Text {t}\n\n"
            for t in range(10)
        ))
        styled.write_text(STYLE + "".join(
            f"Dialogue: 0,0:00:{t:02}.03,0:00:{t:02}.97,Title,,0,0,0,,Ferrex Styled {t}\n"
            for t in range(10)
        ))
        image.write_bytes(picture())
        subprocess.run([
            "ffmpeg", "-loglevel", "error", "-nostdin", "-f", "lavfi", "-i",
            f"testsrc2=size={size}:rate=24:duration=10", "-f", "lavfi", "-i",
            "sine=frequency=330:sample_rate=48000:duration=10", "-f", "lavfi", "-i",
            "sine=frequency=660:sample_rate=48000:duration=10",
            "-i", plain, "-i", styled, "-f", "sup", "-i", image,
            "-map", "0:v", "-map", "1:a", "-map", "2:a",
            "-map", "3:s", "-map", "4:s", "-map", "5:s",
            "-c:v", "libx264", "-pix_fmt", "yuv420p", "-threads:v", "2", "-g", "24",
            "-bf", "2", "-sc_threshold", "0", "-ac", "2", "-af", "volume=-18dB",
            "-c:a:0", "aac", "-c:a:1", "eac3", "-c:s", "copy",
            "-disposition:a:0", "default", "-disposition:s:0", "default",
            "-metadata:s:s:0", "title=Text", "-metadata:s:s:1", "title=Styled",
            "-metadata:s:s:2", "title=Picture", dest,
        ], check=True)
    details = json.loads(subprocess.check_output([
        "ffprobe", "-loglevel", "error", "-show_streams", "-of", "json", dest
    ]))
    assert [t["codec_name"] for t in details["streams"]] == [
        "h264", "aac", "eac3", "subrip", "ass", "hdmv_pgs_subtitle",
    ]


if __name__ == "__main__":
    cli = argparse.ArgumentParser()
    cli.add_argument("dest", type=Path)
    cli.add_argument("--size", default="160x96")
    args = cli.parse_args()
    build(args.dest, args.size)
