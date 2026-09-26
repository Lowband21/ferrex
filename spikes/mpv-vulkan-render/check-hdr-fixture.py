#!/usr/bin/env python3
"""Fail-closed semantic verifier for Ferrex's decoded HDR vector frames."""

from __future__ import annotations

import array
import hashlib
import math
import pathlib
import sys


WIDTH = 1280
HEIGHT = 720
CHROMA_WIDTH = WIDTH // 2
CHROMA_HEIGHT = HEIGHT // 2
TOP_PATCH_HEIGHT = 240

FIXTURES = {
    "pq": {
        "decoded_sha256": "98fc02372b527d0d9cebf1a44b132fab2ff4e0cf2e5bc4fd0fb6a0826174bcf3",
        "top_luma": 573,
        "neutral_luma": (64, 283, 490, 573, 722),
    },
    "hlg": {
        "decoded_sha256": "8776555c6e542a11c210cd764d9a0c75c3b6aee836a603098683f4a2da0c63d7",
        "top_luma": 721,
        "neutral_luma": (64, 283, 502, 721, 940),
    },
}


def fail(message: str) -> None:
    raise SystemExit(f"HDR fixture semantic check failed: {message}")


def require_constant(values: array.array[int], expected: int, label: str) -> None:
    if any(value != expected for value in values):
        fail(f"{label} is not uniformly {expected}")


def verify(transfer: str, path: pathlib.Path) -> None:
    fixture = FIXTURES.get(transfer)
    if fixture is None:
        fail(f"unknown transfer {transfer!r}; expected pq or hlg")

    raw = path.read_bytes()
    expected_size = WIDTH * HEIGHT * 3
    if len(raw) != expected_size:
        fail(
            f"{transfer} decoded byte length is {len(raw)}, expected {expected_size}"
        )

    digest = hashlib.sha256(raw).hexdigest()
    if digest != fixture["decoded_sha256"]:
        fail(
            f"{transfer} decoded SHA-256 is {digest}, expected "
            f"{fixture['decoded_sha256']}"
        )

    samples = array.array("H")
    samples.frombytes(raw)
    if sys.byteorder != "little":
        samples.byteswap()

    y_size = WIDTH * HEIGHT
    c_size = CHROMA_WIDTH * CHROMA_HEIGHT
    luma = samples[:y_size]
    cb = samples[y_size : y_size + c_size]
    cr = samples[y_size + c_size :]

    top_luma = int(fixture["top_luma"])
    neutral_luma = tuple(int(value) for value in fixture["neutral_luma"])
    luma_boundaries = tuple(index * (WIDTH // 5) for index in range(6))

    for row_index in range(HEIGHT):
        row = luma[row_index * WIDTH : (row_index + 1) * WIDTH]
        if row_index < TOP_PATCH_HEIGHT:
            require_constant(row, top_luma, f"{transfer} top luma row {row_index}")
            continue
        for band, expected in enumerate(neutral_luma):
            require_constant(
                row[luma_boundaries[band] : luma_boundaries[band + 1]],
                expected,
                f"{transfer} neutral luma band {band} row {row_index}",
            )

    first_chroma_end = math.ceil(CHROMA_WIDTH / 3)
    second_chroma_end = math.ceil(2 * CHROMA_WIDTH / 3)
    chroma_boundaries = (0, first_chroma_end, second_chroma_end, CHROMA_WIDTH)
    top_cb = (544, 512, 480)
    top_cr = (512, 544, 480)
    top_chroma_rows = TOP_PATCH_HEIGHT // 2

    for row_index in range(CHROMA_HEIGHT):
        row_start = row_index * CHROMA_WIDTH
        cb_row = cb[row_start : row_start + CHROMA_WIDTH]
        cr_row = cr[row_start : row_start + CHROMA_WIDTH]
        if row_index >= top_chroma_rows:
            require_constant(cb_row, 512, f"{transfer} neutral Cb row {row_index}")
            require_constant(cr_row, 512, f"{transfer} neutral Cr row {row_index}")
            continue
        for patch in range(3):
            start = chroma_boundaries[patch]
            end = chroma_boundaries[patch + 1]
            require_constant(
                cb_row[start:end],
                top_cb[patch],
                f"{transfer} chromatic Cb patch {patch} row {row_index}",
            )
            require_constant(
                cr_row[start:end],
                top_cr[patch],
                f"{transfer} chromatic Cr patch {patch} row {row_index}",
            )

    print(f"{transfer}.decoded_yuv420p10le_sha256={digest}")
    print(f"{transfer}.decoded_semantic_layout=passed")


def main() -> None:
    if len(sys.argv) != 3:
        fail("usage: check-hdr-fixture.py TRANSFER DECODED_YUV420P10LE")
    verify(sys.argv[1], pathlib.Path(sys.argv[2]))


if __name__ == "__main__":
    main()
