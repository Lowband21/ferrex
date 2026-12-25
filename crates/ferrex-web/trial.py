"""Opens the console in real browsers, against a server that is not real.

usage: trial.py CONSOLE_FOLDER SAMPLES_FOLDER PICTURES_FOLDER [ARTWORK_FOLDER]
"""

import json
import sys
import threading
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
from urllib.parse import parse_qs, urlsplit

from playwright.sync_api import expect, sync_playwright

# As in crates/ferrex-server/src/infra/web.rs. A test there compares them.
POLICY = (
    "default-src 'none'; script-src 'self' 'wasm-unsafe-eval'; style-src 'self'; "
    "img-src 'self' data:; font-src 'self'; connect-src 'self'; "
    "manifest-src 'self'; form-action 'self'; base-uri 'none'; "
    "frame-ancestors 'none'"
)
KINDS = {
    ".html": "text/html; charset=utf-8",
    ".css": "text/css; charset=utf-8",
    ".js": "text/javascript; charset=utf-8",
    ".wasm": "application/wasm",
    ".svg": "image/svg+xml",
    ".woff2": "font/woff2",
}
# Friday, 25 December 2026, 19:58 in a place one hour ahead of UTC.
NOW = 1_798_225_080_000
OURS = "x-ferrex-console"
# WebKit gets a style of the test's own with every picture, and refuses it. The others
# would complain in the same way about a style of the console's.
OF_THE_TEST = "Refused to apply a stylesheet because its hash"


class Server(ThreadingHTTPServer):
    """What the console asked for, and what it changed."""

    def __init__(self, console, samples, artwork):
        super().__init__(("127.0.0.1", 0), Handler)
        self.console, self.samples, self.artwork = console, samples, artwork
        self.changes = []
        self.signed_in = True

    @property
    def url(self):
        return f"http://127.0.0.1:{self.server_address[1]}/"


class Handler(BaseHTTPRequestHandler):
    def log_message(self, *_):
        pass

    def answer(self, status, content=b"", kind="application/json"):
        self.send_response(status)
        self.send_header("content-type", kind)
        self.send_header("content-length", str(len(content)))
        self.send_header("content-security-policy", POLICY)
        self.end_headers()
        self.wfile.write(content)

    def do_GET(self):
        address = urlsplit(self.path)
        path = address.path
        if not path.startswith("/api/"):
            file = self.server.console / (path.lstrip("/") or "index.html")
            if not file.is_file():
                return self.answer(404)
            return self.answer(200, file.read_bytes(), KINDS[file.suffix])
        if path.startswith("/api/v1/images/iid/"):
            artwork = self.server.artwork
            file = artwork and artwork / f"{int(path.rsplit('-', 1)[1], 16)}.jpg"
            if not file or not file.is_file():
                return self.answer(404)
            return self.answer(200, file.read_bytes(), "image/jpeg")
        if path == "/api/v1/setup/status":
            status = {"status": "success", "data": {"needs_setup": False}}
            return self.answer(200, json.dumps(status).encode())
        if not self.server.signed_in:
            return self.answer(401)
        parts = path.strip("/").split("/")
        found = list(self.server.samples.glob("/".join(parts) + "/answer.json"))
        if not found and parts[-1] == "coverage":
            found = list(self.server.samples.rglob("coverage/answer.json"))
        if not found:
            return self.answer(404)
        answer = json.loads(found[0].read_bytes())
        if "after" in parse_qs(address.query):
            nothing_new(answer["data"], int(parse_qs(address.query)["after"][0]))
        self.answer(200, json.dumps(answer).encode())

    def change(self):
        size = int(self.headers.get("content-length") or 0)
        body = self.rfile.read(size)
        path = urlsplit(self.path).path
        assert self.headers.get(OURS), f"{self.path} without our header"
        if path == "/api/v1/admin/backups/upload":
            self.server.changes.append((self.command, path, body))
            backups = self.server.samples / "api/v1/admin/backups/answer.json"
            return self.answer(200, backups.read_bytes())
        body = json.loads(body or b"null")
        self.server.changes.append((self.command, path, body))
        if path == "/api/v1/auth/browser/refresh":
            return self.answer(401)
        if path == "/api/v1/auth/browser/login":
            self.server.signed_in = body["password"] == "right"
            if not self.server.signed_in:
                wrong = {"error": {"message": "Invalid username or password"}}
                return self.answer(401, json.dumps(wrong).encode())
            person = {"name": "Anna", "looks_after": True}
            person = {"status": "success", "data": person}
            return self.answer(200, json.dumps(person).encode())
        if path == "/api/v1/admin/settings":
            settings = self.server.samples / path.strip("/") / "answer.json"
            answer = json.loads(settings.read_bytes())
            wanted = {one["key"]: one["value"] for one in body["changes"]}
            for section in answer["data"]["sections"]:
                for one in section["settings"]:
                    if one["key"] in wanted:
                        one.update(value=wanted[one["key"]], set=wanted[one["key"]], origin="set")
            return self.answer(200, json.dumps(answer).encode())
        if path == "/api/v1/admin/review/decide":
            done = {"status": "success", "data": {"done": body["ids"], "refused": []}}
            return self.answer(200, json.dumps(done).encode())
        self.answer(200, b'{"status":"success","data":null}')

    do_POST = do_PUT = do_DELETE = change


def nothing_new(data, after):
    if after and "lanes" in data:
        for lane in data["lanes"]:
            lane["values"] = []
    if after and "lines" in data:
        data["lines"] = [line for line in data["lines"] if line["id"] > after]


def visit(browser, server, pictures, engine):
    context = browser.new_context(
        viewport={"width": 1440, "height": 900}, timezone_id="Europe/Berlin", locale="en-GB"
    )
    page = context.new_page()
    page.set_default_timeout(15_000)
    page.clock.install(time=NOW / 1000)
    said = []
    page.on("pageerror", lambda error: said.append(str(error)))
    page.on("console", lambda line: said.append(line.text) if line.type == "error" else None)

    def keep(name):
        page.screenshot(path=pictures / f"{engine}-{name}.png")

    def open_page(name):
        page.get_by_label("Pages").get_by_role("button", name=name).click()

    page.goto(server.url)
    expect(page.get_by_text("Watching now")).to_be_visible()
    expect(page.get_by_text("Two things need you")).to_be_visible()
    page.wait_for_timeout(600)
    keep("overview")

    # A tile leads to its details, and nothing is stopped without a yes.
    page.get_by_role("button", name="Spirited Away").click()
    expect(page.get_by_text("Why it is not the original")).to_be_visible()
    keep("activity")
    page.get_by_role("button", name="Stop", exact=True).click()
    dialog = page.get_by_role("alertdialog")
    expect(dialog.get_by_role("button", name="Stop")).to_be_focused()
    keep("question")
    before = len(server.changes)
    page.keyboard.press("Escape")
    expect(dialog).to_have_count(0)
    assert len(server.changes) == before, "Escape is not a yes"
    page.get_by_role("tab", name="Statistics").click()
    expect(page.get_by_text("Hours of the week")).to_be_visible()
    keep("statistics")
    page.get_by_role("tab", name="History").click()
    expect(page.get_by_text("Arrival").first).to_be_visible()
    keep("history")

    for name in ["Jobs", "Playback", "Metadata", "Network", "Backups", "People", "All settings"]:
        open_page(name)
        page.wait_for_timeout(300)
        keep(name.lower().replace(" ", "-"))

    # A library tells how its scan goes, and a new one gets its folder.
    open_page("Libraries")
    page.get_by_role("button", name="Films", exact=True).click()
    details = page.get_by_label("Details")
    expect(details.get_by_text("Last scans")).to_be_visible()
    keep("libraries")
    details.get_by_role("button", name="Stop").click()
    page.wait_for_timeout(200)
    method, path, body = server.changes[-1]
    assert (method, body) == ("POST", {"do": "stop"}) and path.endswith("/scan"), path
    page.get_by_role("button", name="Add a library").click()
    details.get_by_role("button", name="Concerts").click()
    keep("library-new")
    details.get_by_role("button", name="Take this folder").click()
    details.get_by_role("button", name="Save").click()
    expect(page.get_by_text("Films is there and is being scanned")).to_be_visible()
    method, path, body = server.changes[-1]
    assert (method, path) == ("POST", "/api/v1/admin/libraries"), path
    assert (body["name"], body["folders"]) == ("Films", ["/mnt/media"]), body

    # A backup of another server is brought in.
    open_page("Backups")
    with page.expect_file_chooser() as chosen:
        page.get_by_role("button", name="Bring one in").click()
    chosen.value.set_files({"name": "a.tar", "mimeType": "application/x-tar", "buffer": b"all of it"})
    expect(page.get_by_text("The backup is with the others")).to_be_visible()
    assert server.changes[-1] == ("POST", "/api/v1/admin/backups/upload", b"all of it")

    # A file is compared with the titles it could be, alone or with others.
    open_page("Review")
    expect(page.get_by_text("The length points to 2006")).to_be_visible()
    expect(details.get_by_text("Name the folder like this in Film finder:")).to_be_visible()
    page.wait_for_timeout(400)
    keep("review")
    page.get_by_role("checkbox", name="Also holiday_export_final").click()
    expect(page.get_by_role("heading", name="2 files")).to_be_visible()
    keep("review-together")
    page.get_by_role("button", name="The Fall Two films").click()
    page.get_by_role("button", name="Jonathan Glazer").click()
    page.get_by_role("button", name="Use The Fall (2019)").click()
    expect(page.get_by_text("The Fall: corrected")).to_be_visible()
    method, path, body = server.changes[-1]
    assert (method, path) == ("POST", "/api/v1/admin/review/decide"), path
    verdict = {"do": "choose", "tmdb": 652004}
    assert body == {"ids": ["the-fall"], "verdict": verdict}, body

    # A change waits until it is applied.
    open_page("Libraries")
    page.get_by_role("tab", name="Folders and scanning").click()
    field = page.get_by_label("Time between checks", exact=True)
    field.fill("5")
    expect(page.get_by_text("1 change not applied yet")).to_be_visible()
    expect(page.get_by_text("Keep it in your flake")).to_be_visible()
    keep("change")
    page.get_by_role("button", name="Apply").click()
    expect(page.get_by_text("Applied", exact=True)).to_be_visible()
    method, path, body = server.changes[-1]
    assert (method, path) == ("PUT", "/api/v1/admin/settings"), path
    assert body["changes"] == [{"key": "scanning.watch.every", "value": "5m"}], body

    # The way back works as everywhere else, and the search finds settings.
    page.go_back()
    expect(page.get_by_role("heading", name="Review", exact=True)).to_be_visible()
    page.keyboard.press("Control+k")
    page.keyboard.type("time")
    expect(page.get_by_role("heading", name="Found")).to_be_visible()
    keep("search")
    page.get_by_label("Find a setting, person, title or log line").fill("")

    # Only what can be seen of the log is there.
    open_page("Log")
    rows = page.locator(".table .row")
    expect(rows.nth(3)).to_be_visible()
    assert rows.count() < 120, rows.count()
    page.locator(".table").evaluate("table => table.scrollTop = 4000")
    page.wait_for_timeout(300)
    assert page.locator(".table .row:visible").count() > 10
    page.locator(".table").evaluate("table => table.scrollTop = 0")
    page.get_by_text("3 titles have new artwork").first.click()
    expect(page.get_by_text("The whole line")).to_be_visible()
    keep("log")

    # A pane remembers its size.
    seam = page.get_by_role("separator").first.bounding_box()
    page.mouse.move(seam["x"] + 3, 400)
    page.mouse.down()
    page.mouse.move(seam["x"] + 63, 400, steps=4)
    page.mouse.up()
    wide = page.locator(".rail").bounding_box()["width"]
    assert 250 < wide < 262, wide
    page.reload()
    expect(page.locator(".rail")).to_be_visible()
    assert abs(page.locator(".rail").bounding_box()["width"] - wide) < 1

    for name, width, height in [("tablet", 900, 700), ("phone", 390, 844)]:
        page.set_viewport_size({"width": width, "height": height})
        for place in ["overview", "activity", "libraries", "review", "backups", "log"]:
            page.goto(f"{server.url}#{place}")
            page.wait_for_timeout(400)
            keep(f"{name}-{place}")
            fits = page.evaluate("document.documentElement.scrollWidth <= innerWidth")
            assert fits, f"{place} is wider than a {name}"

    # Whoever is signed out signs in again and is back.
    page.set_viewport_size({"width": 1440, "height": 900})
    server.signed_in = False
    page.reload()
    expect(page.get_by_role("heading", name="Sign in")).to_be_visible()
    keep("sign-in")
    page.get_by_label("Name").fill("anna")
    page.get_by_label("Password").fill("wrong")
    page.get_by_role("button", name="Sign in").click()
    expect(page.get_by_text("Invalid username or password.")).to_be_visible()
    page.get_by_label("Password").fill("right")
    page.get_by_role("button", name="Sign in").click()
    expect(page.get_by_label("Pages")).to_be_visible()

    # Refused requests are expected above. Everything else is a fault.
    known = ("401", "404", OF_THE_TEST)
    faults = [line for line in said if not any(one in line for one in known)]
    assert not faults, faults
    context.close()


def main(console, samples, pictures, artwork=None):
    pictures.mkdir(parents=True, exist_ok=True)
    server = Server(console, samples, artwork)
    threading.Thread(target=server.serve_forever, daemon=True).start()
    with sync_playwright() as playwright:
        for engine in (playwright.chromium, playwright.firefox, playwright.webkit):
            with engine.launch() as browser:
                print(engine.name, browser.version, flush=True)
                server.signed_in = True
                visit(browser, server, pictures, engine.name)
    server.shutdown()


if __name__ == "__main__":
    main(*map(Path, sys.argv[1:]))
