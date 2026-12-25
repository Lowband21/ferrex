"""Opens the console in real browsers, against a server that is not real.

usage: trial.py CONSOLE_FOLDER SAMPLES_FOLDER PICTURES_FOLDER [ARTWORK_FOLDER]
"""

import json
import sys
import threading
import traceback
from contextlib import contextmanager
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
from urllib.parse import parse_qs, urlsplit

from playwright.sync_api import expect, sync_playwright

# A page has this long, in milliseconds, on a machine that does other things as well.
PATIENCE = 20_000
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
CONNECTIONS = "/api/v1/admin/connections"
# What looks as if it could be pressed, but takes no keyboard. The cells of a table and the
# row of a library only repeat a button.
OUT_OF_REACH = """() => {
    const takes = "button, a[href], input, select, textarea, label, td, .shelf, [tabindex]";
    const all = [...document.querySelectorAll("body *")];
    const lost = all.filter(one => getComputedStyle(one).cursor === "pointer" && !one.closest(takes));
    return lost.map(one => one.outerHTML.slice(0, 160));
}"""
# Whatever is wider than its place although nothing says that it goes on there.
TOO_WIDE = """() => {
    const meant = ".rail, .tabs, .tiles, .across, .groups .scroll";
    const all = [...document.querySelectorAll("body *")].filter(one => !one.matches(meant));
    const moves = one => ["auto", "scroll"].includes(getComputedStyle(one).overflowX);
    const wide = all.filter(one => one.scrollWidth > one.clientWidth + 1 && moves(one));
    return wide.map(one => one.className);
}"""
# Rows of a table that end before their place does, or behind it.
UNEVEN = """() => [...document.querySelectorAll(".table .row")].filter(row => {
    const last = [...row.children].findLast(one => one.getClientRects().length);
    const place = row.getBoundingClientRect().right - parseFloat(getComputedStyle(row).paddingRight);
    return Math.abs(last.getBoundingClientRect().right - place) > 1;
}).map(row => row.innerText).slice(0, 2)"""
# What a table does not show to its end.
CUT = """() => {
    const all = [...document.querySelectorAll(".table .row > *")];
    const cut = all.filter(one => one.scrollWidth > one.clientWidth + 1);
    return cut.map(one => one.innerText).slice(0, 2);
}"""
# What has the keyboard, as somebody hears it who does not see it, whether it takes text,
# and where it stands. In some browsers that can be a part that scrolls. It has no name.
FOCUSED = """() => {
    const one = document.activeElement;
    if (one === document.body) return ["", false, -1];
    const label = one.labels && one.labels.length ? one.labels[0].innerText : "";
    const words = one.matches("button, a") ? one.innerText : "";
    const name = one.getAttribute("aria-label") || label || words;
    const place = [...document.querySelectorAll("*")].indexOf(one);
    return [name, one.matches("input, textarea"), place];
}"""
# What gets it when it comes from the browser's own controls.
FIRST = """() => {
    for (const one of document.querySelectorAll("a[href], button, input, select, [tabindex]")) {
        one.focus();
        if (document.activeElement === one) return;
    }
}"""
# WebKit gets a style of the test's own with every picture, and refuses it. The others
# would complain in the same way about a style of the console's.
OF_THE_TEST = "Refused to apply a stylesheet because its hash"
# What a new server writes into its log.
CODE = "K7QM-R2XD"
RENEW = "/api/v1/auth/browser/refresh"
STATUS = "/api/v1/setup/status"


class Late:
    """An answer that is on its way until the trial lets it arrive. It says what was true
    when somebody asked."""

    def __init__(self):
        self.asked, self.arrives = threading.Event(), threading.Event()


class Server(ThreadingHTTPServer):
    """What the console asked for, and what it changed."""

    def __init__(self, console, samples, artwork):
        super().__init__(("127.0.0.1", 0), Handler)
        self.console, self.samples, self.artwork = console, samples, artwork
        self.changes = []
        # Files that the page named and that are not in the folder.
        self.missing = []
        self.start()

    def start(self, new=False):
        """Everything is as it is in the samples, or as in an empty folder."""
        self.changes.clear()
        # Without an account, and without a library or a setting.
        self.new = self.empty = new
        self.signed_in = not new
        # Whether the browser keeps what it gets when somebody signs in.
        self.keeps = True
        # Whether the sign-in has run out, and what comes of going on with it.
        self.expired, self.renews = False, 200
        # The settings that somebody changed.
        self.set = {}
        # The programs that are connected, and those that have told nothing yet.
        self.programs, self.quiet = {"Series finder"}, set()
        # What the account may do, if it is not everything.
        self.rights = None
        # The next answer from these paths comes late.
        self.late = {}

    def hold(self, path):
        self.late[path] = late = Late()
        return late

    def sample(self, path):
        """What an answer from there says, if there is one."""
        file = self.samples / path.strip("/") / "answer.json"
        return json.loads(file.read_bytes())["data"] if file.is_file() else None

    @property
    def url(self):
        return f"http://127.0.0.1:{self.server_address[1]}/"


class Handler(BaseHTTPRequestHandler):
    def log_message(self, *_):
        pass

    def answer(self, status, content=b"", kind="application/json"):
        late = self.server.late.pop(urlsplit(self.path).path, None)
        if late:
            late.asked.set()
            late.arrives.wait()
        self.send_response(status)
        self.send_header("content-type", kind)
        self.send_header("content-length", str(len(content)))
        self.send_header("content-security-policy", POLICY)
        self.end_headers()
        self.wfile.write(content)

    def tell(self, data):
        self.answer(200, json.dumps({"status": "success", "data": data}).encode())

    def refuse(self, status, message):
        self.answer(status, json.dumps({"error": {"message": message}}).encode())

    def do_GET(self):
        address = urlsplit(self.path)
        path = address.path
        if not path.startswith("/api/"):
            file = self.server.console / (path.lstrip("/") or "index.html")
            if not file.is_file():
                self.server.missing.append(path)
                return self.answer(404)
            return self.answer(200, file.read_bytes(), KINDS[file.suffix])
        if path.startswith("/api/v1/images/iid/"):
            artwork = self.server.artwork
            file = artwork and artwork / f"{int(path.rsplit('-', 1)[1], 16)}.jpg"
            if not file or not file.is_file():
                return self.answer(404)
            return self.answer(200, file.read_bytes(), "image/jpeg")
        if path == STATUS:
            return self.tell({"needs_setup": self.server.new})
        if not self.server.signed_in or self.server.expired:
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
        if self.server.empty:
            first_answer(path, answer["data"])
        if path == "/api/v1/admin/settings":
            apply(answer["data"], self.server.set)
        if path == CONNECTIONS:
            connected(answer["data"], self.server)
        if path == "/api/v1/auth/browser/session" and self.server.rights:
            access = {"everything": False, "rights": self.server.rights}
            answer["data"]["access"] = access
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
        if path == RENEW:
            status = self.server.renews if self.server.signed_in else 401
            self.server.expired &= status != 200
            return self.answer(status)
        if path == "/api/v1/auth/browser/session":
            if self.server.expired:
                return self.answer(401)
            self.server.signed_in = False
            return self.answer(204)
        if path == "/api/v1/setup/claim/start":
            if not self.server.new:
                return self.refuse(410, "Setup has already been completed")
            return self.tell({"claim_code": "AB12CD"})
        if path == "/api/v1/setup/claim/confirm":
            assert body == {"claim_code": "AB12CD"}, body
            return self.tell({"claim_token": "claimed"})
        if path == "/api/v1/setup/admin":
            if body["setup_token"] != CODE:
                return self.refuse(403, "That is not the setup code")
            self.server.new = False
            return self.tell({})
        if path == "/api/v1/auth/browser/login":
            if body["password"] != "right" or self.server.new:
                return self.refuse(401, "Invalid username or password")
            self.server.signed_in = self.server.keeps
            person = self.server.samples / "api/v1/auth/browser/session/answer.json"
            return self.answer(200, person.read_bytes())
        if path.startswith(CONNECTIONS):
            return self.tell(self.connections(path, body))
        if path == "/api/v1/admin/settings":
            self.server.set |= {one["key"]: one["value"] for one in body["changes"]}
            return self.do_GET()
        if path == "/api/v1/admin/review/decide":
            return self.tell({"done": body["ids"], "refused": []})
        if path == "/api/v1/admin/libraries":
            self.server.empty = False
        self.tell(None)

    do_POST = do_PUT = do_DELETE = change

    def connections(self, path, body):
        """What comes of a change to the connections. A look at a program and a new key have
        answers of their own. All others tell what is connected."""
        server, programs = self.server, f"{CONNECTIONS}/programs"
        is_new = path == programs
        if not is_new and not (self.command == "PUT" and path.startswith(programs)):
            return server.sample(path) or connected(server.sample(CONNECTIONS), server)
        server.programs.add(body["name"])
        if is_new and not body["address"]:
            server.quiet.add(body["name"])
        answer = server.sample(programs)
        connected(answer["connections"], server)
        # Only whoever has to enter an address by hand gets one.
        if body["address"] or not (is_new or body["renew"]):
            answer["enter"] = None
        return answer


def settings(data):
    return [one for section in data["sections"] for one in section["settings"]]


def apply(data, wanted):
    """Puts what somebody set into the settings. A secret only tells how it ends."""
    for one in settings(data):
        if one["key"] not in wanted:
            continue
        value = wanted[one["key"]]
        if one["secret"]:
            one["secret"], value = {"present": True, "ends_with": value[-4:]}, None
        one.update(value=value, set=value, origin="set")


def connected(data, server):
    """Leaves out the programs that nobody has connected yet. One that somebody set up by hand
    is there, but nobody knows anything about it before its first message."""
    data["programs"] = [one for one in data["programs"] if one["name"] in server.programs]
    for one in data["programs"]:
        if one["name"] in server.quiet:
            one.update(brings=[], folders=[], heard_at=None, heard_of=None)
    return data


def first_answer(path, data):
    """Changes an answer into that of a server that has no library yet, and no key."""
    if path == "/api/v1/admin/settings":
        for one in settings(data):
            if one["secret"]:
                one.update(secret={"present": False, "ends_with": None}, origin="default")
    if path == "/api/v1/admin/libraries":
        data["all"] = []
    if path == "/api/v1/admin/health":
        data["needs"] = [
            {
                "key": "metadata:missing",
                "weight": "attention",
                "since": "2026-12-25T18:50:00Z",
                "title": "There is no key for titles and artwork",
                "detail": "It is free.",
                "remedy": {"do": "open_setting", "key": "metadata.tmdb_key"},
            }
        ]


def nothing_new(data, after):
    if after and "lanes" in data:
        for lane in data["lanes"]:
            lane["values"] = []
    if after and "lines" in data:
        data["lines"] = [line for line in data["lines"] if line["id"] > after]


@contextmanager
def visitor(browser, server, picture, **device):
    """A page for somebody who comes for the first time. If something fails there, the
    trial tells what the page showed and what it complained about."""
    context = browser.new_context(locale="en-GB", **device)
    page = context.new_page()
    page.set_default_timeout(PATIENCE)
    server.missing.clear()
    said = []
    page.on("pageerror", lambda error: said.append(str(error)))
    page.on("console", lambda line: said.append(line.text) if line.type == "error" else None)
    try:
        yield page
    except Exception:
        page.screenshot(path=picture)
        print("--- shown", page.inner_text("body"), "--- said", *said, sep="\n")
        print("--- missing", *server.missing, sep="\n", flush=True)
        raise
    finally:
        context.close()
    # Some requests are refused on purpose, and nobody here has artwork. Everything else is
    # a fault.
    known = ("401", "403", "404", "410", "503", OF_THE_TEST)
    faults = [line for line in said if not any(one in line for one in known)]
    assert not faults + server.missing, faults + server.missing


def reach(page, name, field=False):
    """Goes there with the keyboard alone. What explains a setting has the name of its field."""
    before = None
    for _ in range(400):
        said, takes_text, place = page.evaluate(FOCUSED)
        if name in said.split("\n") and takes_text == field:
            return
        # The browser's own controls come after the last one here. Not every browser comes
        # back from them in a test.
        if place in (-1, before):
            page.evaluate(FIRST)
        else:
            page.keyboard.press("Tab")
        before = place
    raise AssertionError(f"the keyboard does not get to {name}")


def choose(page, name):
    reach(page, name)
    page.keyboard.press("Enter")


def write(page, name, text):
    reach(page, name, field=True)
    page.keyboard.press("Control+a")
    page.keyboard.type(text)


def first_day(page, server, pictures, engine):
    """From a server that nobody has used to its first library, without the pointer."""
    server.start(new=True)
    page.goto(server.url)
    expect(page.get_by_role("heading", name="This server is new")).to_be_visible()
    expect(page.get_by_label("Setup code")).to_be_focused()
    write(page, "Setup code", "GUESSED")
    write(page, "Name", "Anna")
    write(page, "Password", "right")
    page.keyboard.press("Enter")
    expect(page.get_by_text("That is not the setup code.")).to_be_visible()
    page.screenshot(path=pictures / f"{engine}-first-account.png")
    write(page, "Setup code", CODE)
    page.keyboard.press("Enter")
    expect(page.get_by_text("Two steps to the first film")).to_be_visible()
    page.screenshot(path=pictures / f"{engine}-first-steps.png")
    account = next(body for _, path, body in reversed(server.changes) if path == "/api/v1/setup/admin")
    expected = {"username": "anna", "display_name": "Anna", "password": "right"}
    assert account == expected | {"setup_token": CODE, "claim_token": "claimed"}, account
    # The one of the first attempt could be too old by now.
    claims = [path for _, path, _ in server.changes].count("/api/v1/setup/claim/start")
    assert claims == 2, claims

    # The way to a setting ends in its field.
    choose(page, "Open setting")
    expect(page.locator(":focus")).to_have_attribute("aria-label", "TMDB key")
    page.keyboard.type("fedcba9876543210fedcba9876543210")
    choose(page, "Apply")
    expect(page.get_by_text("Applied", exact=True)).to_be_visible()
    choose(page, "Overview")
    choose(page, "Add a library")
    choose(page, "Concerts")
    choose(page, "Take this folder")
    choose(page, "Save")
    expect(page.get_by_text("Films is there and is being scanned")).to_be_visible()
    choose(page, "Overview")
    expect(page.get_by_text("Watching now")).to_be_visible()


def connect(page, server, keep):
    """A program, a place for messages and a key, as somebody adds them."""
    details = page.get_by_label("Details")

    def press(name):
        details.get_by_role("button", name=name, exact=True).click()

    def keep_all(name):
        """Also where the details lie over the list, and where they take its place."""
        keep(name)
        for size, across, down in [("tablet", 900, 700), ("phone", 390, 844)]:
            page.set_viewport_size({"width": across, "height": down})
            keep(f"{size}-{name}")
        page.set_viewport_size({"width": 1440, "height": 900})

    keep("connections")
    page.get_by_role("button", name="Series finder").click()
    expect(details.get_by_text("Nobody knows what /lessons is called here")).to_be_visible()
    keep_all("connections-program")

    # A program is looked at before it can be connected, and nobody needs the pointer for it.
    choose(page, "Connect one")
    write(page, "Address", "nas:8080")
    write(page, "API key", "0123456789abcdef")
    expect(details.get_by_role("button", name="Connect", exact=True)).to_be_disabled()
    page.keyboard.press("Enter")
    expect(details.get_by_text("Film finder 3.14.2 answers")).to_be_visible()
    keep_all("connections-found")
    write(page, "What /movies-4k is called here", "/mnt/media/uhd")
    expect(details.get_by_text("In no library.")).to_be_visible()
    choose(page, "Connect")
    # Its details take the place of the form.
    expect(details.get_by_role("button", name="Disconnect")).to_be_visible()
    expect(details.get_by_text("By Ferrex", exact=True)).to_be_visible()
    method, path, body = server.changes[-1]
    assert (method, path) == ("POST", f"{CONNECTIONS}/programs"), path
    folders = {"/movies": "/mnt/media/films", "/movies-4k": "/mnt/media/uhd"}
    assert (body["key"], body["folders"]) == ("0123456789abcdef", folders), body

    # One that Ferrex cannot set up gets an address, and that can be seen once.
    choose(page, "Connect one")
    expect(details.get_by_role("heading", name="It is set up")).to_be_visible()
    expect(details.get_by_text("a program that has an API key in its settings")).to_be_visible()
    details.get_by_role("radio", name="By hand").click()
    expect(details.get_by_text("may call that a webhook")).to_be_visible()
    expect(details.get_by_label("API key")).to_have_count(0)
    place = details.get_by_label("It finds Ferrex at")
    expect(place).to_have_attribute("placeholder", "http://192.168.1.5:3000")
    expect(details.get_by_text("You see the address once")).to_be_visible()
    keep_all("connections-name")
    write(page, "Name", "TV recorder")
    page.keyboard.press("Enter")
    expect(details.get_by_text("Nobody can see it again")).to_be_visible()
    expect(details.get_by_text("curl --data-urlencode")).to_be_visible()
    # Once alone, and once in the line for a script.
    secret = page.get_by_text("apikey=")
    expect(secret).to_have_count(2)
    keep_all("connections-address")
    method, path, body = server.changes[-1]
    assert (method, path) == ("POST", f"{CONNECTIONS}/programs"), path
    assert (body["name"], body["address"], body["key"]) == ("TV recorder", "", None), body
    choose(page, "Done")
    expect(secret).to_have_count(0)

    # Its details say what to do until it tells something, and then what that was.
    expect(page.get_by_text("Waits for its first message")).to_be_visible()
    expect(details.get_by_text("None yet. Have it send a test.")).to_be_visible()
    keep_all("connections-waits")
    server.quiet.clear()
    expect(details.get_by_text("Stalker (1979)")).to_be_visible()
    keep_all("connections-by-hand")

    # Whoever lost the address gets another one.
    choose(page, "New address")
    expect(details.get_by_text("The old address stops working at once")).to_be_visible()
    choose(page, "Make a new address")
    expect(secret).to_have_count(2)
    method, path, body = server.changes[-1]
    assert (method, path) == ("PUT", f"{CONNECTIONS}/programs/tv-recorder-k2fe"), path
    assert body["renew"], body
    choose(page, "Done")
    expect(secret).to_have_count(0)

    # A test says what is missing, and then whether it went well.
    page.get_by_role("tab", name="Messages").click()
    keep("connections-messages")
    page.get_by_role("button", name="Add a place").click()
    details.get_by_role("radio", name="Discord").click()
    expect(details.get_by_label("Password or token")).to_have_count(0)
    press("Send a test")
    expect(details.get_by_text("Enter the address.")).to_be_visible()
    webhook = "https://discord.com/api/webhooks/2237/secret"
    details.get_by_label("Address of the webhook").fill(webhook)
    press("Send a test")
    expect(details.get_by_text("See whether it arrives")).to_be_visible()
    keep_all("connections-place")
    method, path, body = server.changes[-1]
    assert (method, path) == ("POST", f"{CONNECTIONS}/notify/try"), path
    assert (body["target"]["by"], body["target"]["address"]) == ("discord", webhook), body
    press("Cancel")

    # A key says before it is made that it can be seen once, and afterwards that this is it.
    page.get_by_role("tab", name="Keys").click()
    choose(page, "Make a key")
    expect(details.get_by_text("You see the key once")).to_be_visible()
    write(page, "Name", "Homepage")
    page.keyboard.press("Enter")
    expect(details.get_by_text("Nobody can see it again")).to_be_visible()
    key = "ferrex_q7m2xk5vtd4hn3wza6bcpf2jre5ysg7u"
    expect(details.get_by_text(key)).to_be_visible()
    keep_all("connections-key")

    # At home most people come over plain HTTP, where a page has no clipboard. It copies all
    # the same, and the keyboard stays on the button.
    page.evaluate("() => { Object.defineProperty(window, 'isSecureContext', { value: false }); }")
    choose(page, "Copy")
    expect(page.get_by_text("Copied", exact=True)).to_be_visible()
    expect(details.get_by_role("button", name="Copy")).to_be_focused()
    choose(page, "Done")
    expect(details).to_have_count(0)
    choose(page, "Make a key")
    reach(page, "Name", field=True)
    page.keyboard.press("Control+v")
    expect(details.get_by_label("Name")).to_have_value(key)
    choose(page, "Cancel")
    expect(details).to_have_count(0)


def visit(page, server, pictures, engine):
    server.start()
    page.clock.install(time=NOW / 1000)

    misplaced = {}

    def keep(name):
        # Buttons change their colour within a tenth of a second.
        page.wait_for_timeout(150)
        page.screenshot(path=pictures / f"{engine}-{name}.png")
        lost = page.evaluate(OUT_OF_REACH)
        assert not lost, f"{name}: the keyboard does not get to {lost}"
        wrong = page.evaluate(TOO_WIDE) + page.evaluate(UNEVEN)
        if name.startswith("wide"):
            wrong += page.evaluate(CUT)
        if wrong:
            misplaced[name] = wrong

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
    choose(page, "Stop")
    dialog = page.get_by_role("alertdialog")
    expect(dialog.get_by_role("button", name="Stop")).to_be_focused()
    keep("question")
    before = len(server.changes)
    page.keyboard.press("Escape")
    expect(dialog).to_have_count(0)
    assert len(server.changes) == before, "Escape is not a yes"
    expect(page.get_by_role("button", name="Stop", exact=True)).to_be_focused()
    # Neither is the key that led to the question, if somebody still holds it.
    page.keyboard.down("Enter")
    expect(dialog.get_by_role("button", name="Stop")).to_be_focused()
    page.keyboard.down("Enter")
    page.wait_for_timeout(200)
    page.keyboard.up("Enter")
    expect(dialog).to_be_visible()
    assert len(server.changes) == before, "a held key is not a yes"
    page.keyboard.press("Escape")
    expect(dialog).to_have_count(0)
    page.get_by_role("tab", name="Statistics").click()
    expect(page.get_by_text("Hours of the week")).to_be_visible()
    keep("statistics")
    # A drawing is one stop, and the arrow keys tell what it says.
    bars = page.locator(".days .values > i")
    hours = page.locator(".day").first.locator(".values > i")
    bars.first.focus()
    page.keyboard.press("ArrowRight")
    expect(bars.nth(1)).to_be_focused()
    words = page.evaluate("getComputedStyle(document.activeElement, '::after').content")
    assert words not in ("none", "normal"), words
    page.keyboard.press("Tab")
    expect(hours.first).to_be_focused()
    page.keyboard.press("End")
    expect(hours.last).to_be_focused()
    page.keyboard.press("Shift+Tab")
    expect(bars.nth(1)).to_be_focused()
    page.get_by_role("tab", name="History").click()
    expect(page.get_by_text("Arrival").first).to_be_visible()
    keep("history")
    page.locator(".table").focus()
    expect(page.locator(".table")).to_be_focused()

    open_page("Connections")
    connect(page, server, keep)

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
    choose(page, "Add a library")
    choose(page, "Concerts")
    keep("library-new")
    choose(page, "Take this folder")
    choose(page, "Save")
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

    # What was decided about somebody stands first, and more can be decided.
    open_page("People")
    page.get_by_role("button", name="Clara").click()
    expect(details.get_by_text("Allowed by Anna: Shares with Ben")).to_be_visible()
    expect(details.get_by_text("Run jobs")).to_have_count(0)
    details.get_by_role("button", name="All rights").click()
    expect(details.get_by_text("Run jobs")).to_be_visible()
    keep("people-rights")
    details.get_by_role("button", name="Change", exact=True).click()
    scans = details.get_by_role("group", name="Scan libraries")
    scans.get_by_role("radio", name="Allow", exact=True).click()
    scans.get_by_role("textbox").fill("Helps with the scans")
    keep("people-change")
    details.get_by_role("button", name="Save").click()
    expect(page.get_by_text("Clara is saved")).to_be_visible()
    method, path, body = server.changes[-1]
    assert method == "PUT" and path.startswith("/api/v1/admin/people/"), path
    scan = {"right": "libraries:scan", "allowed": True, "reason": "Helps with the scans"}
    assert len(body["exceptions"]) == 3 and scan in body["exceptions"], body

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
    expect(page.get_by_role("button", name="Add a person")).to_be_visible()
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

    # Details that are pushed shut close, and the next ones are as wide as those were.
    def width(pane):
        return page.locator(pane).bounding_box()["width"]

    def drag(seam, by):
        box = seam.bounding_box()
        page.mouse.move(box["x"] + 3, 400)
        page.mouse.down()
        page.mouse.move(box["x"] + 3 + by, 400, steps=8)
        page.mouse.up()
        assert not page.evaluate("String(getSelection())"), "it selects text"

    seams = page.get_by_role("separator")
    drag(seams.last, -80)
    wide = width(".details")
    assert 410 < wide < 418, wide
    drag(seams.last, 380)
    expect(details).to_have_count(0)
    page.get_by_text("3 titles have new artwork").first.click()
    expect(details).to_be_visible()
    assert abs(width(".details") - wide) < 1, width(".details")

    # The sections fold to their signs and come back, by the pointer and by the keyboard.
    drag(seams.first, 60)
    wide = width(".rail")
    assert 250 < wide < 262, wide
    drag(seams.first, -200)
    assert width(".rail") == 56, width(".rail")
    page.wait_for_timeout(200)
    keep("signs")
    page.reload()
    expect(page.locator(".rail")).to_be_visible()
    assert width(".rail") == 56, "a browser forgets what was folded"
    seams.first.focus()
    page.keyboard.press("Enter")
    assert abs(width(".rail") - wide) < 1, width(".rail")

    places = []
    for button in page.get_by_label("Pages").get_by_role("button").all():
        button.click()
        places.append(page.evaluate("location.hash.slice(1)"))
    assert len(set(places)) == len(places) > 10, places
    # The second is a window of 1440 to 900 at 150% text size.
    sizes = [("wide", 3440, 1440), ("large-text", 960, 600), ("phone", 390, 844)]
    for name, across, down in sizes:
        page.set_viewport_size({"width": across, "height": down})
        for place in places:
            page.goto(f"{server.url}#{place}")
            page.wait_for_timeout(400)
            keep(f"{name}-{place}")
            fits = page.evaluate("document.documentElement.scrollWidth <= innerWidth")
            assert fits, f"{place} is wider than a {name}"
            # The menu does not fit everywhere, but the open page is always in sight there.
            mark = page.get_by_label("Pages").locator("[aria-current]")
            expect(mark).to_be_in_viewport(ratio=0.9)
            for tab in page.get_by_role("tab").all()[1:]:
                tab.click()
                page.wait_for_timeout(200)
                keep(f"{name}-{place}-{tab.inner_text().strip().lower().replace(' ', '-')}")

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

    # Whoever may do less finds only that.
    sections = page.get_by_label("Pages").get_by_role("button")
    for who, rights, absent in [
        ("only-reads", ["server:read_settings", "server:read_logs", "users:read"], "Review"),
        ("only-people", ["users:read", "users:create", "users:update"], "Overview"),
    ]:
        server.rights = rights
        page.goto(f"{server.url}#{absent.lower()}")
        page.reload()
        expect(page.get_by_text("Your account may not see this")).to_be_visible()
        expect(sections.filter(has_text=absent)).to_have_count(0)
        for section in sections.all():
            section.click()
            page.wait_for_timeout(300)
            keep(f"{who}-{page.evaluate('location.hash.slice(1)')}")
        expect(page.get_by_text("Your account may not see this")).to_have_count(0)
    assert not misplaced, misplaced


def bad_moments(page, server, pictures, engine):
    """A sign-in runs out while the server starts, and somebody deletes everything."""
    server.start()
    page.goto(f"{server.url}#libraries")
    page.get_by_role("tab", name="Folders and scanning").click()
    page.get_by_label("Time between checks", exact=True).fill("5")
    waiting = page.get_by_text("1 change not applied yet")
    expect(waiting).to_be_visible()

    def wait_until(is_so):
        for _ in range(PATIENCE // 50):
            if is_so():
                return
            page.wait_for_timeout(50)
        raise AssertionError("it does not happen")

    server.expired, server.renews = True, 503
    wait_until(lambda: [path for _, path, _ in server.changes].count(RENEW) > 1)
    expect(waiting).to_be_visible()
    server.renews = 200
    wait_until(lambda: not server.expired)
    expect(waiting).to_be_visible()

    # Whoever signs out is out, even with a sign-in that has run out.
    server.expired = True
    page.get_by_role("button", name="Sign out", exact=True).click()
    expect(page.get_by_role("heading", name="Sign in")).to_be_visible()
    assert not server.signed_in
    page.get_by_label("Name").fill("anna")
    page.get_by_label("Password").fill("right")
    page.get_by_role("button", name="Sign in").click()
    expect(page.get_by_label("Pages")).to_be_visible()

    # There is no account any more that could sign in.
    server.start(new=True)
    expect(page.get_by_role("heading", name="This server is new")).to_be_visible()
    page.get_by_label("Setup code").fill(CODE)
    page.get_by_label("Name").fill("Anna")
    page.get_by_label("Password").fill("right")
    page.get_by_role("button", name="Create account").click()
    expect(page.get_by_text("Two steps to the first film")).to_be_visible()

    # A form that nobody has saved does not go away without a question.
    page.get_by_role("button", name="Add a library").first.click()
    expect(page.get_by_role("button", name="Take this folder")).to_be_visible()
    with page.expect_event("dialog") as asked:
        page.close(run_before_unload=True)
    assert asked.value.type == "beforeunload", asked.value.type
    asked.value.accept()


def other_form(page, server, pictures, engine):
    """Somebody sets the server up, or starts it over, while this page shows a form."""
    server.start(new=True)
    page.goto(server.url)
    page.get_by_label("Setup code").fill(CODE)
    page.get_by_label("Name").fill("Anna")
    page.get_by_label("Password").fill("right")
    server.new = False
    page.get_by_role("button", name="Create account").click()
    meanwhile = "This server has been set up meanwhile. Sign in with your account."
    expect(page.get_by_text(meanwhile)).to_be_visible()
    expect(page.get_by_label("Password")).to_be_focused()
    page.screenshot(path=pictures / f"{engine}-set-up-meanwhile.png")
    page.get_by_role("button", name="Sign in").click()
    expect(page.get_by_label("Pages")).to_be_visible()

    page.get_by_role("button", name="Sign out", exact=True).click()
    expect(page.get_by_role("heading", name="Sign in")).to_be_visible()
    page.get_by_label("Name").fill("Anna")
    page.get_by_label("Password").fill("right")
    server.start(new=True)
    page.get_by_role("button", name="Sign in").click()
    gone = "This server has no account any more. Create the first one."
    expect(page.get_by_text(gone)).to_be_visible()
    expect(page.get_by_label("Setup code")).to_be_focused()


def no_cookies(page, server, pictures, engine):
    """The browser does not keep the sign-in. It allows cookies, so they have to be meant for
    HTTPS."""
    server.start(new=True)
    server.keeps = False
    page.goto(server.url)
    page.get_by_label("Setup code").fill(CODE)
    page.get_by_label("Name").fill("Anna")
    page.get_by_label("Password").fill("right")
    page.get_by_role("button", name="Create account").click()
    not_kept = "Your browser did not keep the sign-in, because the server takes this address"
    expect(page.get_by_text(f"Your account is there. {not_kept}")).to_be_visible()
    page.screenshot(path=pictures / f"{engine}-no-cookies.png")
    page.get_by_role("button", name="Sign in").click()
    expect(page.get_by_text("Your account is there")).to_have_count(0)
    expect(page.get_by_text(not_kept)).to_be_visible()
    server.keeps = True
    page.get_by_role("button", name="Sign in").click()
    expect(page.get_by_label("Pages")).to_be_visible()


def late_answers(page, server, pictures, engine):
    """A bad connection brings some answers when somebody has long gone on."""
    server.start()
    draft = page.get_by_text("1 change not applied yet")

    def write_a_draft():
        page.get_by_label("Pages").get_by_role("button", name="Libraries").click()
        page.get_by_role("tab", name="Folders and scanning").click()
        page.get_by_label("Time between checks", exact=True).fill("5")
        expect(draft).to_be_visible()

    def arrive(late, path):
        with page.expect_response(lambda answer: answer.url.endswith(path)):
            late.arrives.set()
        # Whatever comes of it shows a little later.
        page.wait_for_timeout(300)
        expect(draft).to_be_visible()

    # The page looks by itself whether the server is back. One look hangs, and somebody
    # looks again.
    server.expired, server.renews = True, 503
    page.goto(server.url)
    expect(page.get_by_role("heading", name="The server does not answer")).to_be_visible()
    late = server.hold(RENEW)
    assert late.asked.wait(PATIENCE / 1000), "the page does not look by itself"
    server.renews = 200
    page.get_by_role("button", name="Try again").click()
    write_a_draft()
    with page.expect_request(lambda request: "/api/v1/admin/log" in request.url):
        pass  # What is shown stays up to date without that answer.
    arrive(late, RENEW)

    # Several requests notice that the sign-in is gone. One of them learns what that means
    # when somebody is back.
    late = server.hold(STATUS)
    server.signed_in = False
    assert late.asked.wait(PATIENCE / 1000), "nobody asks what it means"
    expect(page.get_by_role("heading", name="Sign in")).to_be_visible()
    page.get_by_label("Name").fill("anna")
    page.get_by_label("Password").fill("right")
    page.get_by_role("button", name="Sign in").click()
    write_a_draft()
    arrive(late, STATUS)


def main(console, samples, pictures, artwork=None):
    pictures.mkdir(parents=True, exist_ok=True)
    expect.set_options(timeout=PATIENCE)
    server = Server(console, samples, artwork)
    threading.Thread(target=server.serve_forever, daemon=True).start()
    small = {"viewport": {"width": 1280, "height": 800}}
    large = {"viewport": {"width": 1440, "height": 900}, "timezone_id": "Europe/Berlin"}
    parts = [(first_day, small), (visit, large)]
    parts += [(part, small) for part in (bad_moments, other_form, no_cookies, late_answers)]
    failed = []
    with sync_playwright() as playwright:
        for engine in (playwright.chromium, playwright.firefox, playwright.webkit):
            with engine.launch() as browser:
                print(engine.name, browser.version, flush=True)
                for part, device in parts:
                    name = f"{engine.name}-{part.__name__}"
                    try:
                        with visitor(browser, server, pictures / f"{name}-failed.png", **device) as page:
                            part(page, server, pictures, engine.name)
                    except Exception:
                        traceback.print_exc()
                        failed.append(name)
    server.shutdown()
    assert not failed, failed


if __name__ == "__main__":
    main(*map(Path, sys.argv[1:]))
