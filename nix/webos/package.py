"""Package one native application. No services, post-install hooks or host paths."""
from __future__ import annotations

import gzip
import hashlib
import io
import json
from pathlib import Path
import re
import sys
import tarfile

APP_ID = "org.ferrexmedia.player"
FILE = "ferrex-player-webos-arm.ipk"
ENTRY = "ferrex-player"
TEST_ID = "org.ferrexmedia.c6.decoder"
TEST_ENTRY = "ferrex-tv-check"
MOVIES = ("avc.mp4", "hevc.mkv", "hdr.mkv", "hlg.mp4", "dv5.mp4", "dv7.mkv", "dv8.mp4", "tracks.mkv")
SITE = "https://github.com/Lowband21/ferrex"
PAYLOAD = {
    ENTRY,
    "lib/libmpv.so.2",
    "lib/libferrex-webos.so",
    "ca-bundle.crt",
    "icon.png",
    "large.png",
    "fonts/Inter.ttf",
    "fonts/OFL.txt",
}


def encode(value):
    return (json.dumps(value, sort_keys=True, indent=2) + "\n").encode()


def archive(items):
    stream = io.BytesIO()
    with tarfile.open(fileobj=stream, mode="w", format=tarfile.GNU_FORMAT) as tar:
        for path, mode, contents in sorted(items):
            info = tarfile.TarInfo("./" + path)
            info.mode = mode
            info.size = len(contents)
            tar.addfile(info, io.BytesIO(contents))
    return gzip.compress(stream.getvalue(), compresslevel=6, mtime=0)


def member(name, payload):
    # System V ar. The size excludes the optional even-byte alignment pad.
    header = f"{name + '/':<16}{0:<12}{0:<6}{0:<6}{'100644':<8}{len(payload):<10}\x60\n"
    if len(header) != 60:
        raise ValueError("invalid IPK member")
    return header.encode() + payload + b"\n" * (len(payload) % 2)


def build(folder, version, revision, *, device_test=False):
    app_id, entry, title = APP_ID, ENTRY, "Ferrex"
    required = PAYLOAD
    if device_test:
        app_id, entry, title = TEST_ID, TEST_ENTRY, "Ferrex test"
        required = (PAYLOAD - {ENTRY}) | {entry} | {"fixtures/" + name for name in MOVIES}
    if not re.fullmatch(r"(?:0|[1-9][0-9]{0,8})(?:\.(?:0|[1-9][0-9]{0,8})){2}", version):
        raise ValueError("expected a three-part webOS version")
    files = {}
    for item in sorted(folder.rglob("*")):
        path = item.relative_to(folder).as_posix()
        if item.is_symlink():
            raise ValueError(f"symlink in app: {path}")
        if item.is_dir():
            continue
        if not item.is_file() or (path not in required and not path.startswith("licenses/")):
            raise ValueError(f"unexpected item in app: {path}")
        files[path] = item.read_bytes()
    if not required.issubset(files):
        raise ValueError(f"missing app files: {required - files.keys()}")
    files["appinfo.json"] = encode({
        "id": app_id, "title": title, "vendor": "Ferrex", "version": version,
        "main": entry, "type": "native", "icon": "icon.png", "largeIcon": "large.png",
        "resolution": "1920x1080", "transparent": True, "disableBackHistoryAPI": True,
        # No direct Luna calls or in-app services. The C6H supplies SDL and playback.
        "requiredACG": [],
    })
    files["build-info.json"] = encode({"version": version, "revision": revision})
    control = (
        f"Package: {app_id}\nVersion: {version}\nArchitecture: arm\n"
        "Section: misc\nPriority: optional\nMaintainer: Ferrex\n"
        f"Installed-Size: {(sum(map(len, files.values())) + 1023) // 1024}\n"
        "Description: Ferrex Player for LG webOS TV\n"
    ).encode()
    root = f"usr/palm/applications/{app_id}/"
    data = archive(
        (root + name, 0o755 if name == entry else 0o644, content)
        for name, content in files.items()
    )
    return b"".join([
        b"!<arch>\n", member("debian-binary", b"2.0\n"),
        member("control.tar.gz", archive([("control", 0o644, control)])),
        member("data.tar.gz", data),
    ])


def repository(version, ipk):
    # Resolve next to the list so a local test, nightly and stable release
    # each install the exact bytes matching that particular list.
    entry = {
        "id": APP_ID,
        "title": "Ferrex",
        "iconUri": "https://raw.githubusercontent.com/Lowband21/ferrex/main/flatpak/icons/"
                   "192x192/apps/io.github.lowband21.FerrexPlayer.png",
    }
    manifest = {
        **entry, "type": "native", "version": version,
        "appDescription": "Play films, series and live channels from your Ferrex server.",
        "sourceUrl": SITE, "rootRequired": False,
        "ipkUrl": FILE, "ipkSize": len(ipk),
        "ipkHash": {"sha256": hashlib.sha256(ipk).hexdigest()},
    }
    return {
        "paging": {"page": 1, "count": 1, "maxPage": 1, "itemsTotal": 1},
        "packages": [{**entry, "manifest": manifest}],
    }


def main(folder, out, version, revision):
    if version == "unversioned":
        version = "0.0.0"
    ipk = build(Path(folder), version, revision)
    (Path(out) / FILE).write_bytes(ipk)
    (Path(out) / "ferrex-webos.json").write_bytes(encode(repository(version, ipk)))


if __name__ == "__main__":
    main(*sys.argv[1:])
