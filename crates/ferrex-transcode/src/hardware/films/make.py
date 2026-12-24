"""Makes the films that a conversion is tried on (see ../trial.rs).

usage: make.py DIRECTORY [FFMPEG]

Each is ten seconds of two rows of eight patches in known colours, above a bar
that moves to the right. FFmpeg needs libx264, libx265 and libsvtav1.
"""

import array
import pathlib
import subprocess
import sys

BT709 = (0.2126, 0.0722)  # What red and blue add to the brightness.
BT2020 = (0.2627, 0.0593)
TO_BT2020 = (
    (0.6274, 0.3293, 0.0433),
    (0.0691, 0.9195, 0.0114),
    (0.0164, 0.0880, 0.8956),
)

HD_PATCHES = (
    (
        (0.75, 0.75, 0.75),
        (0.75, 0.75, 0),
        (0, 0.75, 0.75),
        (0, 0.75, 0),
        (0.75, 0, 0.75),
        (0.75, 0, 0),
        (0, 0, 0.75),
        (0.25, 0.25, 0.25),
    ),
    (
        (0, 0, 0),
        (0.1, 0.1, 0.1),
        (0.5, 0.5, 0.5),
        (1, 1, 1),
        (0.8, 0.6, 0.5),
        (0.4, 0.25, 0.2),
        (0.2, 0.4, 0.3),
        (0.3, 0.3, 0.6),
    ),
)
# Light in cd/m² of BT.709's red, green and blue.
HDR_PATCHES = (
    tuple((nits,) * 3 for nits in (0.5, 5, 20, 50, 100, 203, 600, 1000)),
    (
        (100, 0, 0),
        (0, 100, 0),
        (0, 0, 100),
        (100, 100, 0),
        (0, 100, 100),
        (100, 0, 100),
        (203, 120, 90),
        (60, 30, 20),
    ),
)

HD_LABELS = "bt709:color_trc=bt709:colorspace=bt709"
HDR_LABELS = "bt2020:color_trc=smpte2084:colorspace=bt2020nc"
# What a Blu-ray uses, which every decoder knows.
X264 = "-c:v libx264 -crf 23 -bf 2 -profile:v high -level 4.1 -sc_threshold 0"
X265 = (
    "-c:v libx265 -preset medium -crf 24 -x265-params log-level=error:"
    "keyint=48:min-keyint=48:scenecut=0:bframes=3:repeat-headers=1:hdr10=1:"
    "master-display=G(13250,34500)B(7500,3000)R(34000,16000)WP(15635,16450)"
    "L(10000000,1):max-cll=1000,203:info=0"
)
AV1 = "-c:v libsvtav1 -preset 4 -crf 35 -g 48"


def pq(nits):
    """SMPTE ST 2084, from light to a signal of 0 to 1."""
    light = (max(nits, 0) / 10000) ** 0.1593017578125
    return ((0.8359375 + 18.8515625 * light) / (1 + 18.6875 * light)) ** 78.84375


def hdr(rgb):
    return [pq(sum(a * b for a, b in zip(row, rgb))) for row in TO_BT2020]


def ycc(rgb, matrix, bits):
    """Studio range, from red, green and blue of 0 to 1."""
    (r, g, b), (kr, kb), step = rgb, matrix, 1 << (bits - 8)
    y = kr * r + (1 - kr - kb) * g + kb * b
    cb, cr = (b - y) / (2 * (1 - kb)), (r - y) / (2 * (1 - kr))
    return [round((16 + 219 * y) * step)] + [round((128 + 224 * c) * step) for c in (cb, cr)]


class Film:
    def __init__(self, name, width, height, rate, bits, encoder):
        self.name, self.width, self.height = name, width, height
        self.rate, self.bits, self.encoder = rate, bits, encoder
        self.fields = 2 if name == "interlaced" else 1
        if bits == 8:
            colour = lambda rgb: ycc(rgb, BT709, bits)
            patches, back, bar = HD_PATCHES, (0.2,) * 3, (0.8,) * 3
        else:
            colour = lambda rgb: ycc(hdr(rgb), BT2020, bits)
            patches, back, bar = HDR_PATCHES, (20,) * 3, (203,) * 3
        self.patches = [[colour(rgb) for rgb in row] for row in patches]
        self.back, self.bar = colour(back), colour(bar)

    def line(self, runs):
        """A line of a picture from pairs of a value and how often it comes."""
        values = array.array("B" if self.bits == 8 else "H")
        for value, count in runs:
            values.extend([value] * count)
        return values.tobytes()

    def rows(self, plane):
        part = 1 if plane == 0 else 2
        for row in self.patches:
            line = self.line((colour[plane], self.width // 8 // part) for colour in row)
            yield line * (self.height // 3 // part)

    def moving(self, plane, picture):
        """The bar. The two fields of an interlaced picture differ."""
        part = 1 if plane == 0 else 2
        width, bar = self.width // part, self.width // 8 // part
        back, front = self.back[plane], self.bar[plane]
        lines = []
        for field in range(self.fields):
            step = (picture * self.fields + field) * self.width // 120
            at = step % (self.width * 7 // 8) // 2 * 2 // part
            lines.append(self.line([(back, at), (front, bar), (back, width - at - bar)]))
        count = self.height // 3 // part
        return b"".join(lines[n % self.fields] for n in range(count))

    def make(self, directory, ffmpeg):
        pixels = "yuv420p" if self.bits == 8 else "yuv420p10le"
        labels = HD_LABELS if self.bits == 8 else HDR_LABELS
        filters = f"setparams=range=tv:color_primaries={labels}"
        if self.fields == 2:
            filters += ",setfield=tff"
        command = [ffmpeg, "-v", "error", "-y", "-f", "rawvideo"]
        command += ["-pix_fmt", pixels, "-s", f"{self.width}x{self.height}"]
        command += ["-r", str(self.rate), "-i", "-", "-vf", filters]
        command += [*self.encoder.split(), "-fflags", "+bitexact"]
        command += ["-flags:v", "+bitexact" + ("+ilme+ildct" if self.fields == 2 else "")]
        command.append(str(directory / f"{self.name}.mkv"))
        fixed = [b"".join(self.rows(plane)) for plane in range(3)]
        with subprocess.Popen(command, stdin=subprocess.PIPE) as encoder:
            for picture in range(10 * self.rate):
                for plane in range(3):
                    encoder.stdin.write(fixed[plane])
                    encoder.stdin.write(self.moving(plane, picture))
            encoder.stdin.close()
        if encoder.returncode:
            sys.exit(f"{self.name}: FFmpeg failed")


FILMS = (
    Film("hd", 1920, 1080, 24, 8, f"{X264} -preset veryslow -g 48"),
    Film("interlaced", 1920, 1080, 25, 8, f"{X264} -preset slow -g 50"),
    Film("av1", 1920, 1080, 24, 8, AV1),
    Film("uhd", 3840, 2160, 24, 10, X265),
)

if __name__ == "__main__":
    for film in FILMS:
        film.make(pathlib.Path(sys.argv[1]), *(sys.argv[2:] or ["ffmpeg"]))
