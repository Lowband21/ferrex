#!/usr/bin/env python3
"""Write a macOS .icns from PNG images: png-icns.py OUT TYPE=PNG...

Current macOS reads PNG data stored directly in an icon family, so no image
conversion is needed: TYPE is the slot (ic07 = 128px, ic08 = 256px,
ic09 = 512px, ic10 = 1024px) and each PNG must already have that size.
"""
import struct
import sys

PNG = b"\x89PNG\r\n\x1a\n"
SIZES = {"ic07": 128, "ic08": 256, "ic09": 512, "ic10": 1024}


def main(out, specs):
    chunks = []
    for spec in specs:
        kind, _, path = spec.partition("=")
        if kind not in SIZES or not path:
            raise SystemExit(f"expected TYPE=PNG with TYPE in {sorted(SIZES)}: {spec}")
        data = open(path, "rb").read()
        if not data.startswith(PNG) or data[12:16] != b"IHDR":
            raise SystemExit(f"{path} is not a PNG")
        width, height = struct.unpack(">II", data[16:24])
        if width != height or width != SIZES[kind]:
            raise SystemExit(f"{path} is {width}x{height}; {kind} needs {SIZES[kind]}px")
        chunks.append(kind.encode() + struct.pack(">I", len(data) + 8) + data)
    if not chunks:
        raise SystemExit("no images")
    body = b"".join(chunks)
    with open(out, "wb") as stream:
        stream.write(b"icns" + struct.pack(">I", len(body) + 8) + body)


if __name__ == "__main__":
    if len(sys.argv) < 3:
        raise SystemExit(__doc__)
    main(sys.argv[1], sys.argv[2:])
