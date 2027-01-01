#!/usr/bin/env python3
"""Generate short HDR fixtures, without any third-party media.

All use a moving pattern and a quiet test tone. These test packet formats,
timing and declarations. They cannot establish correct colour grading or
Atmos delivery. The profile 7 case includes a generated MEL RPU and an
empty test enhancement unit. It is consumed only after conversion to 8.1.
"""
import argparse
import json
from pathlib import Path
import re
import struct
import subprocess


def execute(*args):
    return subprocess.run(args, check=True, stdout=subprocess.PIPE).stdout


def declare(path, profile):
    # A generated HEVC MP4 has a trailing moov, one video sample entry
    # and no fragment indexes. Adding the configuration here keeps mdat
    # and all its chunk offsets intact. Confirm with a separate reader.
    raw = bytearray(path.read_bytes())
    if b"dvvC" in raw or b"dvcC" in raw:
        return
    pos = raw.index(b"hvcC") - 4
    parents = []
    for name in [b"moov", b"trak", b"mdia", b"minf", b"stbl", b"stsd", b"hvc1"]:
        box = raw.rindex(name, 0, pos) - 4
        size = struct.unpack_from(">I", raw, box)[0]
        assert 0 < box < pos < box + size <= len(raw)
        parents.append((box, size))
    assert raw.index(b"mdat") < parents[0][0]
    compat = {5: 0, 7: 6, 8: 1}[profile]
    flags = 7 if profile == 7 else 5
    record = struct.pack(">BBHB19x", 1, 0, (profile << 9) + (4 << 3) + flags, compat << 4)
    info = struct.pack(">I4s", len(record) + 8, b"dvvC" if profile == 8 else b"dvcC") + record
    for box, size in parents:
        struct.pack_into(">I", raw, box, size + len(info))
    offset = sum(parents[-1])
    raw[offset:offset] = info
    path.write_bytes(raw)


def fixtures(metadata, root, size, seconds):
    rate = 24
    base = metadata / "pq.hevc"
    video = [
        "ffmpeg", "-nostdin", "-loglevel", "error", "-f", "lavfi", "-i",
        f"testsrc2=size={size}:rate={rate}:duration={seconds}",
    ]
    sound = [
        "-f", "lavfi", "-i", "sine=frequency=505:sample_rate=48000",
        "-t", str(seconds), "-af", "volume=-18dB", "-ac", "6", "-c:a", "eac3", "-b:a", "448k",
    ]
    common = (
        "pools=none:frame-threads=2:bframes=0:open-gop=0:aud=1:repeat-headers=1:"
        "log-level=error:keyint=24:scenecut=0:colorprim=bt2020:colormatrix=bt2020nc:"
    )
    pq = (
        "transfer=smpte2084:hdr10=1:max-cll=1000,400:"
        "master-display=G(13250,34500)B(7500,3000)R(34000,16000)WP(15635,16450)L(10000000,1)"
    )

    def ten_bit(transfer):
        return [
            "-threads:v", "2", "-c:v", "libx265", "-preset", "fast", "-pix_fmt", "yuv420p10le",
            "-color_primaries", "bt2020", "-colorspace", "bt2020nc",
            "-color_trc", "smpte2084" if transfer == pq else "arib-std-b67",
            "-x265-params", common + transfer,
        ]

    execute(*video, *sound, *ten_bit(pq), root / "hdr.mkv")
    execute(*video, *sound, *ten_bit("transfer=arib-std-b67"), "-tag:v", "hvc1", root / "hlg.mp4")
    execute(*video, *ten_bit(pq), "-f", "hevc", base)
    data = base.read_bytes()
    # Each encoder access unit has an explicit HEVC AUD. Insert the RPU
    # after its picture rather than before the parameter sets.
    cuts = [m.start() for m in re.finditer(b"\x00\x00\x00?\x01\x46\x01", data)]
    assert len(cuts) == rate * seconds and cuts[0] == 0
    cuts.append(len(data))
    for profile in (5, 7, 8):
        nal = (metadata / f"profile{profile}.bin").read_bytes()
        assert nal[:2] == b"\x7c\1"
        stream = metadata / f"dv{profile}.hevc"
        with stream.open("wb") as dest:
            for left, right in zip(cuts, cuts[1:]):
                dest.write(data[left:right])
                if profile == 7:
                    dest.write(b"\0\0\0\1\x7e\1\x80")
                dest.write(b"\0\0\0\1" + nal)
        file = root / f"dv{profile}.mp4"
        execute("ffmpeg", "-nostdin", "-loglevel", "error", "-r", str(rate), "-f", "hevc", "-i",
                stream, *sound, "-c:v", "copy", "-tag:v", "hvc1", file)
        declare(file, profile)
        if profile == 7:
            output = root / "dv7.mkv"
            execute("ffmpeg", "-nostdin", "-loglevel", "error", "-i", file,
                    "-c", "copy", "-strict", "unofficial", output)
            file.unlink()
            file = output
        info = json.loads(execute("ffprobe", "-v", "error", "-show_streams", "-of", "json", file))
        track, audio = info["streams"]
        assert audio["codec_name"] == "eac3" and audio["channels"] == 6
        assert any(s.get("dv_profile") == profile for s in track["side_data_list"]), track
        print(f"Verified {file.name} profile {profile}, DD+ 5.1")


if __name__ == "__main__":
    cli = argparse.ArgumentParser()
    cli.add_argument("metadata", type=Path)
    cli.add_argument("dest", type=Path)
    cli.add_argument("--size", default="160x96")
    cli.add_argument("--seconds", default=3, type=int)
    args = cli.parse_args()
    fixtures(args.metadata, args.dest, args.size, args.seconds)
