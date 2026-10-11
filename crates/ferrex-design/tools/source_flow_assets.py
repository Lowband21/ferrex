#!/usr/bin/env python3
"""Recreate immutable source-flow-v1 pixels and high-precision integer tables.

No runtime image library or libm dependency. Run with --source-png pointing to
the frozen design teal.png. Tables must quantize identically at 60/90 digits.
"""
import argparse
from decimal import Decimal, ROUND_HALF_EVEN, localcontext
import hashlib
import json
from pathlib import Path
import struct
import zlib

SOURCE_PNG_SHA256 = 'b358fe867881b96d8b3db1d5086d8c72b83f9674f8d079034eef7b7c6000b822'
DESIGN_REVISION = '34e16f7be40bdf320024cacac0f0f9975df6bfb1'
PI = Decimal('3.1415926535897932384626433832795028841971693993751058209749445923078164062862089986280348253421170679')
WIDTH, HEIGHT = 1536, 1024


def decode_source(data):
    assert hashlib.sha256(data).hexdigest() == SOURCE_PNG_SHA256, 'unexpected design source'
    assert data[:8] == b'\x89PNG\r\n\x1a\n'
    assert struct.unpack('>IIBBBBB', data[16:29]) == (WIDTH, HEIGHT, 8, 2, 0, 0, 0)
    compressed = bytearray()
    pos = 8
    while pos < len(data):
        length = int.from_bytes(data[pos:pos+4], 'big')
        kind = data[pos+4:pos+8]
        payload = data[pos+8:pos+8+length]
        assert zlib.crc32(kind+payload) & 0xffffffff == int.from_bytes(data[pos+8+length:pos+12+length], 'big')
        if kind == b'IDAT':
            compressed.extend(payload)
        pos += 12+length
    raw = zlib.decompress(compressed)
    stride = WIDTH*3
    assert len(raw) == HEIGHT*(stride+1)
    previous = bytearray(stride)
    rgba = bytearray()
    for y in range(HEIGHT):
        offset = y*(stride+1)
        filter_kind = raw[offset]
        row = bytearray(raw[offset+1:offset+1+stride])
        for x in range(stride):
            left = row[x-3] if x >= 3 else 0
            upper_left = previous[x-3] if x >= 3 else 0
            up = previous[x]
            if filter_kind == 0:
                predictor = 0
            elif filter_kind == 1:
                predictor = left
            elif filter_kind == 2:
                predictor = up
            elif filter_kind == 3:
                predictor = (left+up)//2
            else:
                assert filter_kind == 4
                p = left+up-upper_left
                a, b, c = abs(p-left), abs(p-up), abs(p-upper_left)
                predictor = left if a <= b and a <= c else up if b <= c else upper_left
            row[x] = (row[x]+predictor) & 255
        for x in range(0, stride, 3):
            rgba.extend(row[x:x+3])
            rgba.append(255)
        previous = row
    return bytes(rgba)


def sine(value):
    term = total = value
    square = value*value
    n = 1
    threshold = Decimal(10)**(-__import__('decimal').getcontext().prec+5)
    while True:
        term *= -square / Decimal((2*n)*(2*n+1))
        total += term
        if abs(term) < threshold:
            return total
        n += 1


def quantize(value, scale):
    return int((value*scale).to_integral_value(rounding=ROUND_HALF_EVEN))


def tables(precision):
    with localcontext() as context:
        context.prec = precision
        exp = [quantize((-Decimal(i)/256).exp(), 65536) for i in range(4097)]
        taper_x = [quantize(sine(PI*i/(WIDTH-1)), 65536) for i in range(WIDTH)]
        taper_y = [quantize(sine(PI*i/(HEIGHT-1)), 65536) for i in range(HEIGHT)]
        taper_x[0] = taper_x[-1] = taper_y[0] = taper_y[-1] = 0
        quarter = [quantize(sine(PI*i/32768), 1 << 30) for i in range(16385)]
        quarter[0], quarter[-1] = 0, 1 << 30
        trig = []
        for i in range(65536):
            quadrant, offset = divmod(i, 16384)
            trig.append((quarter[offset], quarter[16384-offset], -quarter[offset], -quarter[16384-offset])[quadrant])
        return {
            'exp-q16.u32le': struct.pack('<4097I', *exp),
            'taper-x-q16.u32le': struct.pack(f'<{WIDTH}I', *taper_x),
            'taper-y-q16.u32le': struct.pack(f'<{HEIGHT}I', *taper_y),
            'trig-q30.i32le': struct.pack('<65536i', *trig),
        }


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--source-png', type=Path, required=True)
    parser.add_argument('--output', type=Path, default=Path(__file__).resolve().parents[1]/'assets/background/source-flow-fixed-v1')
    args = parser.parse_args()
    assets = tables(60)
    assert assets == tables(90), 'precision did not stabilize quantized tables'
    assets['source.rgba'] = decode_source(args.source_png.read_bytes())
    args.output.mkdir(parents=True, exist_ok=True)
    records = {}
    for name, data in sorted(assets.items()):
        (args.output/name).write_bytes(data)
        records[name] = {'bytes': len(data), 'sha256': hashlib.sha256(data).hexdigest()}
    manifest = {
        'schema': 1, 'algorithm': 'ferrex-source-flow-fixed-v1',
        'design_revision': DESIGN_REVISION,
        'source_path': 'design/assets/atmosphere-001/teal.png',
        'source_png_sha256': SOURCE_PNG_SHA256,
        'source_dimensions': [WIDTH, HEIGHT], 'source_format': 'rgba8-srgb-opaque',
        'tables': {'rounding': 'nearest ties even', 'decimal_precisions_verified': [60, 90],
                   'exp': 'round(exp(-i/256)*65536), i=0..4096',
                   'taper': 'round(sin(pi*i/(axis_size-1))*65536); endpoints exactly zero',
                   'trig': 'round(sin(2*pi*i/65536)*2^30), i=0..65535; quadrant symmetry'},
        'files': records,
    }
    (args.output/'manifest.json').write_text(json.dumps(manifest, indent=2)+'\n')
    print(json.dumps({'output': str(args.output), 'source_rgba_sha256': records['source.rgba']['sha256'], 'tables_precision_match': True}))


if __name__ == '__main__':
    main()
