"""Add the Pages download and video routes to an otherwise static site."""

import hashlib
import json
import re
from pathlib import Path

HERE = Path(__file__).resolve().parent
DIST = HERE.parent / "dist"


def main():
    # Pages can omit Content-Length. A digest also gives each edit its own
    # edge cache key, even when the browser-facing filename stays the same.
    movies = {}
    for path in sorted((DIST / "assets").iterdir()):
        if path.suffix in {".mp4", ".webm"}:
            movies["/" + path.relative_to(DIST).as_posix()] = {
                "size": path.stat().st_size,
                "digest": hashlib.sha256(path.read_bytes()).hexdigest(),
            }
    setup = (DIST / "get-started/index.html").read_text(encoding="utf-8")
    players = re.findall(r'data-package="(ferrex-[a-z0-9._-]+)"', setup)
    routes = {"version": 1, "include": ["/get-started/", *movies], "exclude": []}
    (DIST / "_routes.json").write_text(json.dumps(routes, indent=2) + "\n")
    source = (HERE / "video.js").read_text(encoding="utf-8")
    downloads = (HERE / "releases.js").read_text(encoding="utf-8")
    worker = (
        f"const movies = {json.dumps(movies)};\n"
        f"const playerFiles = {json.dumps(players)};\n"
        f"{downloads}\n{source}"
    )
    (DIST / "_worker.js").write_text(worker, encoding="utf-8")


if __name__ == "__main__":
    main()
