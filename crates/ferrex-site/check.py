"""Check the output of ferrex-site without a browser or network."""

import argparse
import json
from html.parser import HTMLParser
from pathlib import Path
from urllib.parse import unquote, urlsplit
from xml.etree import ElementTree

SITE = Path(__file__).resolve().parent / "dist"
PUBLIC = "https://ferrexmedia.org"
PAGES = {"/": "index.html", "/get-started/": "get-started/index.html", "/404.html": "404.html"}


class Document(HTMLParser):
    def __init__(self, file):
        super().__init__()
        self.file = file
        self.items = []
        self.ids = set()
        self.links = []
        self.feed(file.read_text(encoding="utf-8"))
        self.close()

    def handle_starttag(self, tag, attrs):
        a = dict(attrs)
        self.items.append((tag, a))
        if "id" in a:
            assert a["id"] and a["id"] not in self.ids, (self.file, a)
            self.ids.add(a["id"])
        if tag == "img":
            assert all(k in a for k in ("width", "height", "alt", "src")), a
        if tag == "a":
            assert a.get("href"), a
        if tag == "video":
            assert "autoplay" not in a and a.get("preload") == "none", a
        for key in ["href", "src", "poster", "data-portrait", "data-wide", "data-tall", "data-captions"]:
            if key in a:
                self.links.append(a[key])
        for entry in a.get("srcset", "").split(","):
            if entry.strip():
                self.links.append(entry.split()[0])

    def elements(self, tag):
        return [a for t, a in self.items if t == tag]


def verify_pages_config():
    # These guide families were originally served from ferrexmedia.org.
    rules = {}
    for line in (SITE / "_redirects").read_text().splitlines():
        if line and not line.startswith("#"):
            path, destination, status = line.split()
            assert path not in rules and path not in PAGES, path
            assert status == "301" and destination.startswith("https://docs.ferrexmedia.org/")
            rules[path] = destination
    for group in ("developer", "install", "operator", "reference", "release", "start"):
        guide = f"https://docs.ferrexmedia.org/{group}/"
        assert rules["/" + group] == guide
        assert rules[f"/{group}/*"] == guide + ":splat"
    assert rules["/changelog.md"] == "https://docs.ferrexmedia.org/changelog.md"
    headers = (SITE / "_headers").read_text()
    assert "X-Robots-Tag" not in headers.split("\n\n")[0]
    assert "https://:project.pages.dev/*\n  X-Robots-Tag: noindex" in headers


def verify(pages, *, cloudflare=False):
    verify_pages_config()
    for path, page in pages.items():
        for tag in ("html", "title", "main", "h1"):
            assert len(page.elements(tag)) == 1, (path, tag)
        assert page.elements("html")[0]["lang"] == "en"
        assert any(a.get("name") == "description" and a.get("content") for a in page.elements("meta"))
        canonical = [a["href"] for a in page.elements("link") if a.get("rel") == "canonical"]
        if path == "/404.html":
            assert not canonical
            assert any(a.get("name") == "robots" and "noindex" in a["content"] for a in page.elements("meta"))
        else:
            assert canonical == [PUBLIC + path], (path, canonical)
            assert any(a.get("property") == "og:image" and a["content"] == PUBLIC + "/assets/share.jpg"
                       for a in page.elements("meta"))
        for target in page.links:
            ref = urlsplit(target)
            if ref.scheme:
                assert ref.scheme == "https" and ref.hostname in {
                    "github.com", "docs.ferrexmedia.org", "ferrexmedia.org"
                }, (path, target)
                if ref.hostname != "ferrexmedia.org":
                    continue
            assert not ref.netloc or ref.netloc == "ferrexmedia.org", target
            local = unquote(ref.path or path)
            if local.startswith("/assets/"):
                asset = (SITE / local[1:]).resolve()
                assert asset.is_relative_to(SITE / "assets") and asset.is_file(), target
            else:
                assert local in pages, target
                if ref.fragment:
                    assert unquote(ref.fragment) in pages[local].ids, target
        for label in page.elements("label"):
            assert label.get("for") in page.ids, label
    packages = [a for a in pages["/get-started/"].elements("a") if "data-package" in a]
    assert len({a["data-package"] for a in packages}) == 6
    for a in packages:
        assert "hidden" in a and a["href"] == "https://github.com/Lowband21/ferrex/releases", a
    tree = ElementTree.parse(SITE / "sitemap.xml")
    assert {node.text for node in tree.findall(".//{*}loc")} == {
        PUBLIC + path for path in PAGES if path != "/404.html"
    }
    assert "Sitemap: " + PUBLIC + "/sitemap.xml" in (SITE / "robots.txt").read_text()
    files = [file for file in SITE.rglob("*") if file.is_file()]
    host_files = {"_worker.js", "_routes.json"} if cloudflare else set()
    for file in files:
        assert file.stat().st_size > 0 and not file.is_symlink(), file
        if file.parent == SITE / "assets":
            assert file.suffix in {".webp", ".svg", ".woff2", ".txt", ".css", ".jpg", ".webm", ".mp4", ".vtt", ".js"}, file
            if file.suffix in {".mp4", ".webm"}:
                assert file.stat().st_size < 25 * 1024 * 1024, file
            else:
                assert file.stat().st_size <= 512 * 1024, file
        else:
            assert file.relative_to(SITE).as_posix() in {
                *PAGES.values(), *host_files, "robots.txt", "sitemap.xml", "_headers", "_redirects"
            }, file
    assets = SITE / "assets"
    button, = [a for a in pages["/"].elements("a") if a.get("class") == "play-scene"]
    seconds = int(button["data-seconds"])
    assert seconds > 0
    video, = pages["/"].elements("video")
    assert video["data-wide"] and video["data-tall"]
    if video.get("data-captions"):
        captions = SITE / video["data-captions"].lstrip("/")
        cues = captions.read_text(encoding="utf-8")
        assert cues.startswith("WEBVTT") and " --> " in cues
    movies = set()
    for attribute, shape in [("href", "wide"), ("data-portrait", "tall")]:
        mp4 = SITE / button[attribute].lstrip("/")
        assert mp4.name.endswith(f"-{shape}.mp4")
        assert mp4.is_file() and mp4.with_suffix(".webm").is_file()
        movies.update((mp4, mp4.with_suffix(".webm")))
    assert {f for f in files if f.suffix in {".mp4", ".webm"}} == movies
    if cloudflare:
        rules = json.loads((SITE / "_routes.json").read_text())
        assert rules["version"] == 1 and not rules["exclude"]
        assert set(rules["include"]) == {"/get-started/", *("/assets/" + m.name for m in movies)}
        worker = (SITE / "_worker.js").read_text(encoding="utf-8")
        assert all(json.dumps(a["data-package"]) in worker for a in packages)
    assert (assets / "share.jpg").is_file() and (assets / "OFL.txt").is_file()
    assert (assets / "inter.woff2").is_file()
    print(f"Verified {len(pages)} pages and {len(files)} files, {sum(f.stat().st_size for f in files):,} bytes")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--pages", action="store_true")
    args = parser.parse_args()
    verify({path: Document(SITE / file) for path, file in PAGES.items()}, cloudflare=args.pages)
