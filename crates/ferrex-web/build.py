"""Writes the folder that a server shows to browsers.

usage: build.py CONSOLE.wasm INTER.woff2 FOLDER

Every file but the page gets a name that changes with its content, so that a
browser can keep it for ever. Text and code are also written compressed.
"""

import gzip
import subprocess
import sys
import tempfile
from hashlib import sha256
from pathlib import Path

HERE = Path(__file__).parent


def bind(wasm, folder):
    """The module as browsers load it, and the script that loads it. The scripts of
    packages, which that one names, are below `snippets`."""
    subprocess.run(
        ["wasm-bindgen", "--target", "web", "--no-typescript"]
        + ["--out-dir", folder, "--out-name", "console", wasm],
        check=True,
    )
    whole = folder / "console_bg.wasm"
    small = folder / "small.wasm"
    subprocess.run(["wasm-opt", "-Oz", "--all-features", "-o", small, whole], check=True)
    return (folder / "console.js").read_text(), small.read_bytes()


def build(wasm, font, out):
    assets = out / "assets"
    assets.mkdir(parents=True)
    addresses = {}

    def fill_in(text):
        for name, address in addresses.items():
            text = text.replace("{" + name + "}", address)
        return text.encode()

    def put(name, content):
        stem, _, end = name.partition(".")
        named = f"{stem}-{sha256(content).hexdigest()[:16]}.{end}"
        write(assets / named, content)
        addresses[name] = f"/assets/{named}"

    with tempfile.TemporaryDirectory() as work:
        work = Path(work)
        script, module = bind(wasm, work)
        for file in sorted(work.glob("snippets/**/*.js")):
            put(file.name, file.read_bytes())
            script = script.replace(f"./{file.relative_to(work)}", addresses[file.name])
    assert "snippets/" not in script, "a script names one that is not there"
    put("inter.woff2", font.read_bytes())
    put("icon.svg", (HERE / "assets/icon.svg").read_bytes())
    put("console.wasm", module)
    put("console.js", script.encode())
    # These name the ones above.
    put("console.css", fill_in((HERE / "assets/console.css").read_text()))
    put("start.js", fill_in((HERE / "assets/start.js").read_text()))
    page = fill_in((HERE / "index.html").read_text())
    left = [line for line in page.decode().splitlines() if '="{' in line]
    assert not left, f"the page names files that are not there: {left}"
    write(out / "index.html", page)


def write(path, content):
    path.write_bytes(content)
    if path.suffix != ".woff2":
        path.with_name(path.name + ".gz").write_bytes(gzip.compress(content, 9, mtime=0))
        subprocess.run(["brotli", "-q", "11", "--keep", "--force", path], check=True)


if __name__ == "__main__":
    build(Path(sys.argv[1]), Path(sys.argv[2]), Path(sys.argv[3]))
