"""Add the Pages download and video routes to an otherwise static site."""

import json
import re
from pathlib import Path

HERE = Path(__file__).resolve().parent
DIST = HERE.parent / "dist"


def main():
    # The asset binding does not always report Content-Length. Use the exact
    # lengths from this build so a seek never has to buffer the whole movie.
    sizes = {
        "/" + path.relative_to(DIST).as_posix(): path.stat().st_size
        for path in sorted((DIST / "assets").iterdir())
        if path.suffix in {".mp4", ".webm"}
    }
    setup = (DIST / "get-started/index.html").read_text(encoding="utf-8")
    players = re.findall(r'data-package="(ferrex-[a-z0-9._-]+)"', setup)
    routes = {"version": 1, "include": ["/get-started/", *sizes], "exclude": []}
    (DIST / "_routes.json").write_text(json.dumps(routes, indent=2) + "\n")
    source = (HERE / "video.js").read_text(encoding="utf-8")
    downloads = (HERE / "releases.js").read_text(encoding="utf-8")
    worker = (
        f"const movieSizes = {json.dumps(sizes)};\n"
        f"const playerFiles = {json.dumps(players)};\n"
        f"{downloads}\n{source}"
    )
    (DIST / "_worker.js").write_text(worker, encoding="utf-8")


if __name__ == "__main__":
    main()
