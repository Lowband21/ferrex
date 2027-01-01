"""Read back the published artifacts with the system ar reader and tarfile."""
import hashlib
import io
import json
from pathlib import Path
import struct
import subprocess
import sys
import tarfile
from urllib.parse import urljoin


def check(out):
    index = json.loads((out / "ferrex-webos.json").read_bytes())
    assert index["paging"] == dict(page=1, count=1, itemsTotal=1, maxPage=1)
    [entry] = index["packages"]
    manifest = entry["manifest"]
    assert not manifest["rootRequired"]
    assert manifest["ipkUrl"] == "ferrex-player-webos-arm.ipk"
    for base in ["https://example.org/releases/latest/download/", "http://127.0.0.1:1234/"]:
        assert urljoin(base + "ferrex-webos.json", manifest["ipkUrl"]) == base + manifest["ipkUrl"]
    package = out / manifest["ipkUrl"]
    assert package.stat().st_size == manifest["ipkSize"]
    assert hashlib.sha256(package.read_bytes()).hexdigest() == manifest["ipkHash"]["sha256"]

    def read(*args):
        return subprocess.check_output(["ar", args[0], package, *args[1:]])

    assert read("t").splitlines() == [b"debian-binary", b"control.tar.gz", b"data.tar.gz"]
    assert read("p", "debian-binary") == b"2.0\n"

    def member(name):
        return tarfile.open(fileobj=io.BytesIO(read("p", name)), mode="r:gz")

    with member("control.tar.gz") as control:
        [file] = control.getmembers()
        assert file.name == "./control" and file.isfile()
        lines = dict(line.split(": ", 1) for line in control.extractfile(file).read().decode().splitlines())
        assert lines["Package"] == manifest["id"] == entry["id"] == "org.ferrexmedia.player"
        assert lines["Version"] == manifest["version"]
        assert lines["Architecture"] == "arm"
    with member("data.tar.gz") as files:
        app = {}
        root = "./usr/palm/applications/org.ferrexmedia.player/"
        for item in files:
            assert item.name.startswith(root) and ".." not in item.name.split("/")
            assert item.isfile() and not item.uid and not item.gid and not item.mtime
            name = item.name[len(root):]
            assert name not in app
            assert item.mode == (0o755 if name == "ferrex-player" else 0o644)
            app[name] = files.extractfile(item).read()
        meta = json.loads(app["appinfo.json"])
        assert all(meta[k] == manifest[k] for k in ("type", "id", "version", "title"))
        assert meta["main"] == "ferrex-player" and meta["type"] == "native"
        assert meta["transparent"] and meta["requiredACG"] == []
        assert json.loads(app["build-info.json"])["version"] == manifest["version"]
        assert app["fonts/Inter.ttf"] and app["fonts/OFL.txt"] and app["licenses/LICENSE"]
        assert b"-----BEGIN CERTIFICATE-----" in app["ca-bundle.crt"]
        for key, size in [("icon", 80), ("largeIcon", 130)]:
            png = app[meta[key]]
            assert png.startswith(b"\x89PNG\r\n\x1a\n")
            assert struct.unpack_from(">II", png, 16) == (size, size)
        binaries = {name for name, data in app.items() if data.startswith(b"\x7fELF")}
        assert binaries == {"ferrex-player", "lib/libmpv.so.2", "lib/libferrex-webos.so"}
        for name in binaries:
            elf = app[name]
            assert elf[4:6] == b"\1\1" and int.from_bytes(elf[18:20], "little") == 40
            assert not (int.from_bytes(elf[36:40], "little") & 0x400)
        assert b"FERREX_TV_QA_OUTPUT" not in app["ferrex-player"]
        assert b"READY pid=" not in app["ferrex-player"]
    print("Verified native webOS", manifest["version"], manifest["ipkHash"]["sha256"])


if __name__ == "__main__":
    check(Path(sys.argv[1]))
