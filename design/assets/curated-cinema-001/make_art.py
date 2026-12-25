#!/usr/bin/env python3
"""Draw the abstract artwork that stands in for posters and stills in fixtures.

Everything here is computed: no photograph, still, logo or poster is read. Run
it from anywhere; it rewrites the images and their hashes in place:

    nix shell --impure --expr 'with import <nixpkgs> {}; python3.withPackages (p: [p.numpy p.pillow])' \
      -c python3 design/assets/curated-cinema-001/make_art.py [--sheet FILE]

The same seeds always give the same pictures. The encoded bytes, and so the
hashes, may differ between versions of Pillow.
"""
import hashlib
import json
import shutil
import sys
from concurrent.futures import ProcessPoolExecutor
from pathlib import Path

import numpy as np
from PIL import Image, ImageDraw, ImageFont

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[2]
FONT = ROOT / "design/assets/fonts/Inter.ttf"
PHONE = ROOT / "mobile/android/app/src/mobileDebug/assets/phone-browse-044"
SAVE = ROOT / "mobile/android/app/src/debug/assets/collection-save-001"


# Tools. Lengths are in picture heights, with the origin in the centre.
def plane(w, h):
    y, x = np.mgrid[0:h, 0:w].astype(np.float32)
    return (x - w / 2) / h, (y - h / 2) / h


def step(a, b, t):
    t = np.clip((t - a) / (b - a), 0, 1)
    return t * t * (3 - 2 * t)


def mix(a, b, t):
    return a + (b - a) * (t[..., None] if np.ndim(t) else t)


def colours(text):
    return np.array([[int(c[i:i + 2], 16) / 255 for i in (0, 2, 4)] for c in text.split()], np.float32)


def ramp(pal, t):
    t = np.clip(t, 0, 1) * (len(pal) - 1)
    i = np.minimum(t.astype(int), len(pal) - 2)
    return mix(pal[i], pal[i + 1], t - i)


def noise(rng, x, y, octaves=4):
    table, total, size = rng.random((256, 256)).astype(np.float32), 0, 1.0
    for n in range(octaves):
        u, v = x * 2 ** n + 17.3 * n + 90, y * 2 ** n + 41.7 * n + 90
        i, j = np.floor(u).astype(int), np.floor(v).astype(int)
        a, b = step(0, 1, u - i), step(0, 1, v - j)
        at = lambda p, q: table[(j + q) % 256, (i + p) % 256]
        size /= 2
        total = total + size * ((at(0, 0) * (1 - a) + at(1, 0) * a) * (1 - b) + (at(0, 1) * (1 - a) + at(1, 1) * a) * b)
    return total


# Compositions.
def ridges(rng, x, y, pal):
    out = ramp(pal[::-1], 0.15 + 0.75 * (0.5 - y) + 0.12 * noise(rng, x * 2, y * 5))
    cx, cy = rng.uniform(-0.2, 0.2), rng.uniform(-0.3, -0.12)
    out = mix(out, pal[-1], 0.85 * np.exp(-((x - cx) ** 2 + (y - cy) ** 2) * 14))
    for n in range(7):
        crest = -0.12 + 0.095 * n + (0.16 - 0.012 * n) * (noise(rng, x * (1.3 + 0.35 * n) + 9 * n, 0 * x + n) - 0.5) * 2
        depth = y - crest
        shade = mix(pal[max(0, 2 - n // 3)], pal[2 + n % 2], np.exp(-np.maximum(depth, 0) * 9) * 0.8)
        out = mix(out, shade * (1 - 0.07 * n), step(0, 0.003, depth))
    return out


def rings(rng, x, y, pal):
    cx, cy = rng.uniform(-0.45, -0.2), rng.uniform(0.15, 0.4)
    r, a = np.hypot(x - cx, y - cy) * 11, np.arctan2(y - cy, x - cx)
    i = np.floor(r).astype(int)
    pick, turn = rng.integers(0, len(pal), 64), rng.uniform(-np.pi, np.pi, 64)
    lit = 0.62 + 0.38 * np.cos(a - turn[i % 64])
    out = pal[pick[i % 64]] * lit[..., None]
    edge = step(0, 0.05, r - i) * (1 - step(0.93, 1, r - i))
    return out * (0.55 + 0.45 * edge)[..., None]


def discs(rng, x, y, pal):
    out = ramp(pal, 0.12 + 0.35 * (y + 0.5) + 0.25 * noise(rng, x * 1.5, y * 1.5))
    for n in range(15):
        cx, cy, r = rng.uniform(x.min(), x.max()), rng.uniform(-0.5, 0.5), rng.uniform(0.05, 0.24)
        d = np.hypot(x - cx, y - cy)
        soft = 0.004 if n % 3 else 0.05
        light = 0.35 + 0.6 * step(r, -r, (x - cx) * 0.6 + (y - cy))
        out = mix(out, pal[1 + n % (len(pal) - 1)], (1 - step(r - soft, r, d)) * light * 0.8)
    return out


def columns(rng, x, y, pal):
    out, left = np.zeros((*x.shape, 3), np.float32), x.min()
    while left < x.max():
        wide = rng.uniform(0.02, 0.13)
        t = (x - left) / wide
        inside = (t >= 0) & (t < 1)
        top, tone = rng.uniform(-0.45, 0.25), rng.uniform(0.25, 1)
        body = np.maximum(np.sin(np.clip(t, 0, 1) * np.pi), 0) ** 0.7
        glow = np.exp(-np.abs(y - top) * rng.uniform(3, 9))
        out[inside] = ramp(pal, (0.10 + 0.9 * tone * glow) * (0.35 + 0.65 * body))[inside]
        left += wide
    return out * (0.7 + 0.5 * noise(rng, x * 3, y * 1.2))[..., None]


def mosaic(rng, x, y, pal, cells=7):
    u, v = (x + 4) * cells, (y + 4) * cells
    i, j = np.floor(u).astype(int), np.floor(v).astype(int)
    ground, figure, kind = (rng.integers(0, n, (64, 256)) for n in (len(pal), len(pal) - 1, 5))
    g, f, k = ground[j % 64, i], figure[j % 64, i], kind[j % 64, i]
    f = (g + 1 + f) % len(pal)
    a, b = u - i, v - j
    shapes = [np.hypot(a, b) < 1, np.hypot(1 - a, 1 - b) < 1, np.hypot(a - 0.5, b - 0.5) < 0.33, a + b < 1, b < 0.5]
    return np.where(np.choose(k, shapes)[..., None], pal[f], pal[g])


def marble(rng, x, y, pal):
    a, b = noise(rng, x * 2, y * 2), noise(rng, x * 2 + 5, y * 2 + 3)
    t = noise(rng, x * 1.6 + 2.6 * a, y * 1.6 + 2.6 * b, 5)
    vein = np.exp(-np.abs(np.sin(t * 26)) * 7)
    return mix(ramp(pal, (t - 0.22) * 1.75), pal[-1], vein * 0.45)


def facets(rng, x, y, pal):
    px, py = rng.uniform(x.min() - 0.1, x.max() + 0.1, 46), rng.uniform(-0.6, 0.6, 46)
    near, second, who = np.full(x.shape, 9.0, np.float32), np.full(x.shape, 9.0, np.float32), np.zeros(x.shape, int)
    for n in range(46):
        d = np.hypot(x - px[n], y - py[n])
        closer = d < near
        second = np.where(closer, near, np.minimum(second, d))
        near, who = np.where(closer, d, near), np.where(closer, n, who)
    lean = rng.uniform(-1, 1, (46, 2))
    slope = lean[who, 0] * (x - px[who]) + lean[who, 1] * (y - py[who])
    out = ramp(pal, rng.uniform(0.05, 0.95, 46)[who] + slope * 1.6)
    return mix(out, pal[-1], (1 - step(0, 0.006, second - near)) * 0.55)


def weave(rng, x, y, pal):
    out, bands = np.broadcast_to(pal[0], (*x.shape, 3)), 9
    pick = rng.integers(1, len(pal), (2, 64))
    u, v = (x * 0.8 + y * 0.6) * bands + 20, (y * 0.8 - x * 0.6) * bands + 20
    for n, (across, along) in enumerate(((u, v), (v, u))):
        i, t = np.floor(across).astype(int), across - np.floor(across)
        over = (np.floor(along).astype(int) + i) % 2 == n
        fold = 0.72 + 0.28 * np.sin((along - np.floor(along)) * np.pi)
        out = np.where((over & (t > 0.08) & (t < 0.92))[..., None], pal[pick[n][i % 64]] * fold[..., None], out)
    return out


def halftone(rng, x, y, pal):
    out = ramp(pal[::-1], 0.1 + 0.35 * (y + 0.5) + 0.2 * noise(rng, x, y))
    for n, turn in enumerate((0.26, 1.05)):
        u, v = (x * np.cos(turn) + y * np.sin(turn)) * 26, (y * np.cos(turn) - x * np.sin(turn)) * 26
        cu, cv = np.round(u), np.round(v)
        size = noise(rng, cu / 9 + 20, cv / 9 + 20, 2) * 1.35 - 0.32
        out = mix(out, pal[n * 2], (1 - step(size - 0.06, size, np.hypot(u - cu, v - cv))) * 0.9)
    return out


# Titles.
def lettering(image, title, small, place, weight, upper):
    w, h = image.size
    draw = ImageDraw.Draw(image)

    def font(size, heavy):
        face = ImageFont.truetype(str(FONT), max(8, int(size)))
        face.set_variation_by_axes([min(32, max(14, size)), heavy])
        return face

    words, room = (title.upper() if upper else title).split(), w * 0.84
    size = h * 0.105
    while True:
        face, lines = font(size, weight), [""]
        for word in words:
            longer = f"{lines[-1]} {word}".strip()
            if lines[-1] and draw.textlength(longer, face) > room:
                lines.append(word)
            else:
                lines[-1] = longer
        if len(lines) <= 4 and max(draw.textlength(line, face) for line in lines) <= room:
            break
        size *= 0.94
    lead, note = size * 1.06, font(h * 0.021, 500)
    tall = lead * len(lines) + h * 0.045
    top = h * 0.065 if place == "top" else h * 0.94 - tall
    # A band of shade keeps every title readable on its own picture.
    pixels = np.asarray(image, np.float32) / 255
    _, y = plane(w, h)
    middle = (top + tall / 2) / h - 0.5
    region = pixels[int(top):int(top + tall)].mean()
    shade, ink = (0.04, (250, 247, 240)) if region < 0.56 else (0.97, (18, 20, 26))
    band = 0.72 * (1 - step(tall / h * 0.45, tall / h * 1.05, np.abs(y - middle)))
    image.paste(Image.fromarray((mix(pixels, np.float32(shade), band) * 255).astype(np.uint8)))
    draw = ImageDraw.Draw(image)
    for n, line in enumerate(lines):
        draw.text((w * 0.08, top + n * lead), line, ink, face)
    draw.text((w * 0.082, top + lead * len(lines) + h * 0.014), small, ink, note)


def paint(path, size, seed, make, pal, title=None, **style):
    w, h = size
    rng = np.random.default_rng(seed)
    flat = path.suffix == ".png"
    # Twice the size, then reduced, so that hard edges come out smooth.
    scale = 2 if max(size) < 1500 else 1
    x, y = plane(w * scale, h * scale)
    out = np.clip(make(rng, x, y, colours(pal)), 0, 1)
    if not flat:
        out = out * (1.06 - 0.5 * (x / x.max()) ** 2 * y ** 2 * 4)[..., None]
    image = Image.fromarray((np.clip(out, 0, 1) * 255).astype(np.uint8)).resize(size, Image.Resampling.LANCZOS)
    if not flat:
        grain = rng.normal(0, 2.2, (h, w, 1))
        image = Image.fromarray(np.clip(np.asarray(image) + grain, 0, 255).astype(np.uint8))
    if title:
        lettering(image, title, **style)
    image.save(path, **({"optimize": True} if flat else {"quality": 84, "optimize": True, "progressive": True}))


# What each title gets: composition, palette from dark to light, title style.
CURATED = {
    "lighthouse": (rings, "11161d 2a3642 51606b 8f9a9c d8d3c4", "top", 300, True),
    "arrival": (marble, "2b3330 5d6a62 95a096 c6c9bb eeebdd", "bottom", 200, True),
    "annihilation": (facets, "0d2b33 13605f 4fa58f f08a6c ffe3c2", "bottom", 600, False),
    "spirited-away": (discs, "102a43 1f6f78 d64933 f2a541 fbe8c8", "top", 700, False),
    "the-fall": (mosaic, "1b2a6b c4402f e2b04a f1e4c6 0f1530", "bottom", 800, True),
    "stalker": (ridges, "14170f 2f3a22 5f6b3a a58f4f e3d6a3", "bottom", 400, True),
    "grand-budapest-hotel": (halftone, "4a2545 7d3f5d c98b3a ecc873 fbf1da", "top", 500, False),
    "fantastic-mr-fox": (weave, "20301f 3f6b3c a8442f d9b15c f4ead0", "bottom", 800, False),
    "blade-runner-2049": (columns, "090b1a 1d2350 5a3f8f c65f7a ffd08a", "top", 200, True),
    "truman-show": (rings, "2f6f9f 6fb7d6 f4c542 f7e7b4 ffffff", "bottom", 700, False),
}
COLLECTION = {
    "movie-02": (facets, "10151c 2b3a4a 5a6f80 a9b4b8 e8e2d2", "bottom", 700, True),
    "movie-05": (columns, "1a0f14 5a1f2b a83a3a e0a070 f8ead2", "top", 600, True),
    "movie-06": (discs, "1b1636 4b3b80 9a6bb0 e8a0b0 fdebe3", "bottom", 300, False),
    "movie-07": (mosaic, "14213d 8d6b2f d9b34a efe3c2 5b1f2a", "top", 700, False),
    "movie-09": (weave, "123a5a 1d7fbf f0b429 e4572e fff3d6", "bottom", 800, False),
    "movie-10": (halftone, "3a1c71 d76d77 28a0b0 ffd57e fff6e0", "top", 800, False),
    "movie-11": CURATED["lighthouse"],
    "series-01": (ridges, "2a1a12 5e3a22 a0683a d9a566 f6e2bd", "top", 500, True),
    "series-03": (mosaic, "2f5d50 7fb069 e6aa68 ca3c25 fffbbd", "bottom", 800, True),
    "series-04": (marble, "140f2d 3a2a78 b0305c 2fb5b0 f7d8c8", "bottom", 700, True),
    "series-05": (rings, "0f2a3f 1f6e8c c8553d e9c46a f4f1de", "top", 600, False),
    "series-07": (discs, "0b1f14 1f6b3a 7ac74f d5e87a f7fbe1", "bottom", 800, True),
    "series-08": (facets, "0a1230 243b7a 5b7bc0 d9b44a fbf3d0", "top", 500, False),
    "series-09": (halftone, "3b3a36 7a6f5d b8a98a e2d7bd faf6ea", "bottom", 300, True),
    "series-10": (columns, "0c1a22 1f4450 4c8a88 d49a5a f6e6c4", "top", 500, False),
    "series-11": (weave, "3a2f3f 8a6d7c d8a48f efd3b5 faf3e8", "bottom", 400, False),
    "series-12": (marble, "274060 4f7cac c0e0de f2c14e fffcf2", "top", 800, True),
}


def main():
    jobs, made = [], []
    manifest = json.loads((HERE / "manifest.json").read_text())
    catalog = json.loads((SAVE / "catalog.json").read_text())
    with ProcessPoolExecutor(6) as pool:
        for n, item in enumerate(manifest["items"]):
            make, pal, place, weight, upper = CURATED[item["id"]]
            for role in ("poster", "backdrop"):
                entry = item[role]
                title = dict(title=item["title"], small=f"{item['director']}  ·  {item['year']}", place=place,
                             weight=weight, upper=upper) if role == "poster" else {}
                path, size = HERE / entry["path"], (entry["width"], entry["height"])
                jobs.append(pool.submit(paint, path, size, 100 + 2 * n + (role == "backdrop"), make, pal, **title))
                made.append((path, entry, "sha256", PHONE / f"{item['id']}-{path.name}"))
        for n, item in enumerate(catalog["media"]):
            make, pal, place, weight, upper = COLLECTION[item["study_ref"]]
            path = SAVE / item["asset"]
            seed = 100 if item["study_ref"] == "movie-11" else 200 + n
            jobs.append(pool.submit(paint, path, Image.open(path).size, seed, make, pal, title=item["title"],
                                    small=str(item["year"]), place=place, weight=weight, upper=upper))
            made.append((path, item, "art_sha256", None))
        for job in jobs:
            job.result()
    for path, entry, key, copy in made:
        entry[key] = hashlib.sha256(path.read_bytes()).hexdigest()
        if copy:
            shutil.copyfile(path, copy)
    for path, data in ((HERE / "manifest.json", manifest), (SAVE / "catalog.json", catalog)):
        path.write_text(json.dumps(data, indent=2) + "\n")
    if "--sheet" in sys.argv:
        sheet = Image.new("RGB", (8 * 250, 5 * 300), (40, 40, 40))
        for n, (path, *_) in enumerate(made):
            image = Image.open(path).convert("RGB")
            image.thumbnail((240, 290))
            sheet.paste(image, (n % 8 * 250 + 5, n // 8 * 300 + 5))
        sheet.save(sys.argv[sys.argv.index("--sheet") + 1])


if __name__ == "__main__":
    main()
