"""Opens the console in real browsers, against a server that is not real.

usage: trial.py CONSOLE_FOLDER SAMPLES_FOLDER PICTURES_FOLDER [ARTWORK_FOLDER]
"""

import json
import sys
import threading
import traceback
from base64 import b64encode
from contextlib import contextmanager
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
from urllib.parse import parse_qs, urlencode, urlsplit

from playwright.sync_api import expect, sync_playwright

# A page has this long, in milliseconds, on a machine that does other things as well.
PATIENCE = 20_000
USUAL = {"width": 1440, "height": 900}
# The same window at 150% text size.
LARGE_TEXT = {"width": 960, "height": 600}
PHONE = {"width": 390, "height": 844}
# A phone held sideways. What stands between two lists is narrow there, and low.
LOW = {"width": 844, "height": 390}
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
# What the server says about a program that cannot reach it. The code is the one in
# crates/ferrex-console/src/connections.rs.
CUT_OFF = {
    "code": "program_is_cut_off",
    "message": "Film finder cannot reach this server. Under \"It finds Ferrex at\", enter an "
    "address of this server that works from where Film finder runs, such as "
    "http://192.168.1.5:3000, or http://ferrex:3000 between containers.\n"
    "At http://ferrex.tail1a2b.example.net it says: Name or service not known.\n"
    "At http://10.0.0.5:3000 it says: Connection refused.\n"
    "At https://ferrex.example.org it gets no answer",
}
SOURCES = "/api/v1/admin/origins"
LIVE_TV = "/api/v1/admin/live-tv"
SHARES = "/api/v1/admin/shares"
LOOK = "/api/v1/users/me/look"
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
    const meant = ".rail, .tabs:not(.sources *), .tiles, .states, .across, .groups .scroll";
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
# Rows of a table that do not begin where the one before them ends.
APART = """() => [...document.querySelectorAll(".table .row + .row")].filter(row => {
    const before = row.previousElementSibling.getBoundingClientRect();
    return Math.abs(row.getBoundingClientRect().top - before.bottom) > 1;
}).map(row => row.innerText).slice(0, 2)"""
# What a table does not show to its end.
CUT = """() => {
    const all = [...document.querySelectorAll(".table .row > *")];
    const cut = all.filter(one => one.scrollWidth > one.clientWidth + 1);
    return cut.map(one => one.innerText).slice(0, 2);
}"""
# Names, and what is said beside them, that end in dots on the pages of sources, and what
# somebody has to read in Review to tell two titles apart.
SHORTENED = """() => {
    const parts = ".sources :is(.bar, .tabs, .statement, .states, .law, .changes)";
    const told = ".review :is(.across :is(b, span), .file .words > span, .together .words > *)";
    const all = [...document.querySelectorAll(`${parts} :is(h1, h2, b, p, button, .note), ${told}`)];
    const cut = all.filter(one => one.clientWidth && one.scrollWidth > one.clientWidth + 1);
    return cut.map(one => `${one.innerText} is cut off`).slice(0, 3);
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
# The part of a control that somebody sees, if any, as its place and size.
SEEN = """one => {
    let { left, top, right, bottom } = one.getBoundingClientRect();
    const cut = area => {
        [left, top] = [Math.max(left, area.left), Math.max(top, area.top)];
        [right, bottom] = [Math.min(right, area.right), Math.min(bottom, area.bottom)];
    };
    cut({ left: 0, top: 0, right: innerWidth, bottom: innerHeight });
    for (let around = one.parentElement; around; around = around.parentElement) {
        if (getComputedStyle(around).overflow !== "visible") cut(around.getBoundingClientRect());
    }
    const [width, height] = [right - left, bottom - top];
    if (width <= 0 || height <= 0) return null;
    // Something else may lie over it, or over a part of it.
    const step = Math.min(8, width / 2);
    for (let x = left + step / 2; x < right; x += step) {
        for (const y of [0.2, 0.5, 0.8]) {
            const upper = document.elementFromPoint(x, top + y * height);
            if (one.contains(upper)) return [left, top, width, height];
        }
    }
    return null;
}"""
# Whether all of something can be seen at the moment, down to its last line.
WHOLE = f"""one => {{
    const seen = ({SEEN})(one);
    const {{ left, bottom, height }} = one.getBoundingClientRect();
    return seen && seen[3] > height - 1 && one.contains(document.elementFromPoint(left + 24, bottom - 3));
}}"""
# What Tab has to lead to, in this order, by its names. That is not what the details cover, and
# as in the console an edge that they leave does not count. The page keeps the list, what has
# the keyboard, and how far everything is scrolled.
STOPS = """() => {
    const all = [...document.querySelectorAll("body *")];
    const is_there = one => one.checkVisibility({ visibilityProperty: true }) && !one.closest("[inert]");
    const details = document.querySelector(".work > .details");
    const lie_over = details && is_there(details) && getComputedStyle(details).position === "absolute";
    const covered = one => {
        const { left, width } = one.getBoundingClientRect();
        const before = details.getBoundingClientRect().left - left;
        return one.closest(".work") && !details.contains(one) && before < Math.min(width, 16);
    };
    const takes = "a[href], button, input, select, textarea, [tabindex]";
    const stops = all.filter(one => one.matches(takes) && one.tabIndex >= 0 && !one.disabled
        && is_there(one) && !(lie_over && covered(one)));
    const words = one => one.getAttribute("aria-label") || one.innerText || one.id || one.className;
    const name = one => String(words(one) || one.tagName).split("\\n")[0].slice(0, 60);
    const scrolled = all.filter(one => one.scrollTop || one.scrollLeft);
    const places = new Map(scrolled.map(one => [one, [one.scrollTop, one.scrollLeft]]));
    window.trial = { stops, name, places, holder: document.activeElement };
    return stops.map(name);
}"""
# Which of them has the keyboard, by its number, with its name, its kind and what can be seen
# of it. Some browsers also stop at a part that scrolls, which is -1. Nothing else is right.
HERE = f"""() => {{
    const one = document.activeElement;
    const {{ stops, name }} = window.trial;
    const scrolls = one.scrollHeight > one.clientHeight || one.scrollWidth > one.clientWidth;
    const is_part = scrolls && one !== document.body && !one.hasAttribute("tabindex");
    const at = stops.includes(one) ? stops.indexOf(one) : is_part ? -1 : -2;
    const kind = [one.tagName, one.className, one.parentElement.className].join(" in ");
    return [at, name(one), kind, ({SEEN})(one)];
}}"""
# Where that is, in what it scrolls, and what lies over it. Only if nobody sees it.
WHERE = """() => {
    const one = document.activeElement;
    const place = one => {
        const { left, top, right, bottom } = one.getBoundingClientRect();
        return [left, top, right, bottom].map(Math.round).join(" ");
    };
    const { left, top, width, height } = one.getBoundingClientRect();
    const upper = document.elementFromPoint(left + width / 2, top + height / 2);
    const words = [place(one), `below ${upper ? upper.outerHTML.slice(0, 80) : "nothing"}`];
    for (let around = one.parentElement; around; around = around.parentElement) {
        if (getComputedStyle(around).overflow === "visible") continue;
        words.push(`in ${around.className} ${place(around)} moved by ${around.scrollLeft} ${around.scrollTop}`);
    }
    return words.join(", ");
}"""
# Everything as it was before.
BACK = """() => {
    const { holder, places } = window.trial;
    if (holder && holder !== document.body) holder.focus({ preventScroll: true });
    else document.activeElement.blur();
    for (const one of document.querySelectorAll("body *")) {
        const [top, left] = places.get(one) ?? [0, 0];
        if (one.scrollTop !== top) one.scrollTop = top;
        if (one.scrollLeft !== left) one.scrollLeft = left;
    }
}"""
# How many points of two pictures are clearly not the same.
DIFFERENCE = """async pictures => {
    const [one, other] = await Promise.all(pictures.map(async data => {
        const picture = new Image();
        picture.src = "data:image/png;base64," + data;
        await picture.decode();
        const canvas = new OffscreenCanvas(picture.width, picture.height);
        const brush = canvas.getContext("2d");
        brush.drawImage(picture, 0, 0);
        return brush.getImageData(0, 0, picture.width, picture.height).data;
    }));
    let count = 0;
    for (let at = 0; at < one.length; at += 4) {
        const by = part => Math.abs(one[at + part] - other[at + part]);
        if (by(0) + by(1) + by(2) > 60) count += 1;
    }
    return count;
}"""
# WebKit gets a style of the test's own with every picture, and refuses it. The others
# would complain in the same way about a style of the console's.
OF_THE_TEST = "Refused to apply a stylesheet because its hash"
# What WebKit says of each request that a page leaves behind. Between a page and its own server
# it means nothing else.
LEFT_BEHIND = "due to access control checks"
# What a new server writes into its log.
CODE = "K7QM-R2XD"
RENEW = "/api/v1/auth/browser/refresh"
STATUS = "/api/v1/setup/status"


def is_seen(one):
    """Whether somebody sees a control. WebKit brings it into sight a moment after the key."""
    for _ in range(20):
        if one.evaluate(SEEN):
            return True
        one.page.wait_for_timeout(50)
    return False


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
        # What the page asked for and has not got yet.
        self.awaited = set()
        self.start()

    def start(self, new=False):
        """Everything is as it is in the samples, or as in an empty folder."""
        self.changes.clear()
        self.scans_paused = False
        # Without an account, and without a library or a setting.
        self.new = self.empty = new
        self.signed_in = not new
        self.factor, self.provider = False, None
        self.linking, self.linked = False, False
        # Whether the browser keeps what it gets when somebody signs in.
        self.keeps = True
        # Whether the sign-in has run out, and what comes of going on with it.
        self.expired, self.renews = False, 200
        # The settings that somebody changed.
        self.set = {}
        # The programs that are connected, and those that have told nothing yet.
        self.programs, self.quiet = {"Series finder"}, set()
        # Whether a program cannot reach any address that the server knows.
        self.cut_off = False
        # The sources that are connected, and the shares that there are.
        self.sources = {"North TV", "Old account", "Cinema Berg"}
        self.shares = {"Mira and family", "Theo", "Dana", "Old neighbours"}
        # What somebody has changed about one of them, what is taken from it, and what becomes
        # of its titles, by their ids.
        self.changed, self.rules, self.decisions = {}, {}, {}
        # Only redacted values ever come back from the Live TV console.
        self.live_tv = {
            "revision": "initial", "configured": True, "restart": False,
            "report": "7680 MiB recorded · 94720 MiB available",
            "storage": {
                "kind": "storage", "values": {
                    "directory": "/recordings", "quota": "100", "reserve": "2048", "minutes": "60",
                    "buffer": "4096", "trash": "48",
                },
            },
            "people": [{"id": "af82219d-2b11-48a3-823e-5136f4692d50", "name": "Anna"}],
            "accounts": [], "libraries": [], "sources": [],
        }
        # What the account may do, if it is not everything.
        self.rights = None
        self.healthy = False
        # What somebody has chosen in the desktop app.
        self.look = None
        # Who signs in, if it is not the person in the samples.
        self.person = None
        # The next answer from these paths comes late.
        self.late = {}

    def hold(self, path):
        self.late[path] = late = Late()
        return late

    def sample(self, path, asked=""):
        """What an answer from there says, if there is one. Some are others for what is asked."""
        file = self.samples / (path.strip("/") + asked) / "answer.json"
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

    def refuse(self, status, message, code=None):
        self.answer(status, json.dumps({"error": {"code": code, "message": message}}).encode())

    def scans(self, path, query):
        """Status polls and library replies describe the same queue."""
        result = json.loads((self.server.samples / path.lstrip("/") / "answer.json").read_bytes())["data"]
        if path.endswith("/status"):
            status = result
        else:
            if parse_qs(query).get("failed") == ["true"]:
                result["files"] = [item for item in result["files"] if item["failed"]]
            result["policy"]["paused"] = self.server.scans_paused
            status = result.get("status")
        if status and self.server.scans_paused:
            status["policy"]["paused"] = True
            status["active"] = None
            status["waiting"] += status["leased"]
            status["leased"] = 0
            for job in status["jobs"]:
                if job["state"] == "leased":
                    job["state"] = "waiting"
        return self.tell(result)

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
        if path == "/api/v1/auth/oidc":
            return self.tell({"provider": self.server.provider})
        if not self.server.signed_in or self.server.expired:
            return self.answer(401)
        if path == LIVE_TV:
            return self.tell(self.server.live_tv)
        if path == LOOK:
            return self.tell({"chosen": self.server.look, "colors": {}, "picture": "0" * 32})
        if path == "/api/v1/auth/security":
            account = {
                "has_password": True,
                "two_factor": self.server.factor,
                "recovery_codes_left": int(self.server.factor),
                "linked_issuer": "https://identity.example" if self.server.linked else None,
            }
            return self.tell({"username": "anna", "account": account, "provider": self.server.provider,
                              "pending_link": "anna-at-provider" if self.server.linking else None})
        parts = path.strip("/").split("/")
        found = list(self.server.samples.glob("/".join(parts) + "/answer.json"))
        if not found and parts[-1] == "coverage":
            found = list(self.server.samples.rglob("coverage/answer.json"))
        if not found:
            return self.answer(404)
        if path.startswith((SOURCES, SHARES)):
            return self.tell(self.elsewhere(path, address.query))
        if path.startswith("/api/v1/admin/playback-markers/libraries/"):
            return self.scans(path, address.query)
        answer = json.loads(found[0].read_bytes())
        if "after" in parse_qs(address.query):
            nothing_new(answer["data"], int(parse_qs(address.query)["after"][0]))
        if self.server.empty:
            first_answer(path, answer["data"])
        if self.server.healthy and path == "/api/v1/admin/health":
            answer["data"]["needs"] = []
        if path == "/api/v1/admin/settings":
            apply(answer["data"], self.server.set)
        if path == CONNECTIONS:
            connected(answer["data"], self.server)
        if path == "/api/v1/auth/browser/session" and self.server.rights is not None:
            access = {"everything": False, "rights": self.server.rights}
            answer["data"]["access"] = access
        self.answer(200, json.dumps(answer).encode())

    def elsewhere(self, path, query=""):
        """What comes from other servers and goes there, with all that somebody has changed."""
        server, last = self.server, path.rsplit("/", 1)[1]
        asked = {name: some[0] for name, some in parse_qs(query).items()}
        series = asked.get("series", "false")
        if last == "numbers" and asked.get("words"):
            some = self.elsewhere(path.rsplit("/", 1)[0], urlencode(asked))
            return {
                "all": len(some),
                "taken": sum(one["is_taken"] for one in some),
                "unclear": sum(one["is_doubtful"] for one in some),
                "decided": sum(one.get("take") is not None for one in some),
            }
        if last == "numbers":
            section = f"&section={asked['section']}" if "section" in asked else ""
            return server.sample(path, f"?series={series}{section}" if section or series == "true" else "")
        data = server.sample(path)
        if last in ("origins", "shares"):
            names = server.sources if last == "origins" else server.shares
            return [one | server.changed.get(one["id"], {}) for one in data if one["name"] in names]
        if last == "titles" and "for" in asked:
            return [one for one in data if asked["for"].lower() in one["title"].lower()]
        if last == "rules":
            return server.rules.get(path, data)
        if last == "overview" and server.changed.get(path.split("/")[-2], {}).get("enabled") is False:
            # Everything that only this one has waits for it.
            data["waits"] = {"films": 549, "series": 87, "titles": data["newest"]}
        if last in ("offers", "unclear"):
            words, only = asked.get("words", "").lower(), asked.get("only")
            data = [self.decided(one) for one in data]
            # The samples are the first page, and there is nothing behind it.
            data = [one for one in data if words in one["title"].lower() and "after" not in asked]
            data = [one for one in data if str(one["series"]).lower() == series]
            if last == "unclear" or only == "doubtful":
                return [one for one in data if one["is_doubtful"]]
            has = {"taken": lambda one: one["is_taken"], "decided": lambda one: one.get("take") is not None}
            return [one for one in data if only not in has or has[only](one)]
        if isinstance(data, dict) and "offer" in data:
            data["offer"] = self.decided(data["offer"])
        return data

    def decided(self, one):
        """A title after somebody has decided about it."""
        decision = self.server.decisions.get(one["id"])
        if not decision:
            return one
        one["take"] = decision.get("take", one.get("take"))
        if "tmdb" in decision:
            one |= {"tmdb_id": decision["tmdb"], "is_doubtful": False, "doubt": None}
        if one["take"] is False:
            one |= {"is_taken": False, "standing": {"is": "left_out"}}
        elif not one["is_taken"]:
            one["standing"] = {"is": "soon"}
        return one

    def about_others(self, path, body):
        """What comes of a change to a source or to a share."""
        server = self.server
        whole = SOURCES if path.startswith(SOURCES) else SHARES
        one, _, what = path.removeprefix(whole).strip("/").partition("/")
        about = server.changed.setdefault(one, {})
        names = {each["id"]: each["name"] for each in server.sample(whole)}
        if path in (f"{SOURCES}/try", f"{SHARES}/preview"):
            return server.sample(path)
        if path == f"{SOURCES}/accept":
            server.sources.add("Cinema Berg")
            return server.sample(path)
        if path == SOURCES:
            server.sources.add("Film shelf")
        elif path == SHARES:
            server.shares.add("Dana")
            share = next(each for each in self.elsewhere(SHARES) if each["name"] == "Dana")
            return {"share": share, "link": "ferrex://share/v1/" + "eyJzZXJ2ZXIiOiJh" * 12}
        elif what == "rules":
            server.rules[path] = body
            about["rules"] = len(body)
            return body
        elif what == "rules/preview":
            is_same = body == self.elsewhere(path.removesuffix("/preview"))
            return server.sample(path, "?now" if is_same else "")
        elif what == "rules/preview/titles":
            part = parse_qs(urlsplit(self.path).query)["part"][0]
            return server.sample(path, f"?part={part}")
        elif what == "offers":
            # Whoever takes all that fit names those that are not meant.
            if body.get("all"):
                return {"titles": 1_840 - len(body["offers"])}
            for each in body["offers"]:
                server.decisions.setdefault(each, {}).update(take=body["take"])
            return {"titles": len(body["offers"])}
        elif what.startswith("offers/"):
            server.decisions.setdefault(what.removeprefix("offers/"), {}).update(body)
            return None
        elif what == "enabled":
            about["enabled"] = body["enabled"]
        elif what == "audience":
            about["viewers"] = body["viewers"]
        elif what == "agree":
            about.update(stage="active", agreed_at="2026-12-25T18:58:00Z")
        elif what == "paused":
            about["stage"] = "paused" if body["paused"] else "active"
        elif not what and self.command == "DELETE":
            if whole == SOURCES:
                server.sources.discard(names[one])
            else:
                about.update(stage="ended", ended_at="2026-12-25T18:58:00Z", ended_by_them=False)
        elif not what and whole == SOURCES:
            # Whoever enters another password can use it again.
            about.update(trouble=None, name=body["name"])
        elif what.startswith("viewers/"):
            return None
        return self.elsewhere(whole)

    def change(self):
        size = int(self.headers.get("content-length") or 0)
        body = self.rfile.read(size)
        path = urlsplit(self.path).path
        assert self.headers.get(OURS), f"{self.path} without our header"
        if path == "/api/v1/admin/backups/upload":
            self.server.changes.append((self.command, path, body))
            if body == b"not a backup":
                return self.refuse(403, "This backup cannot be imported")
            backups = self.server.samples / "api/v1/admin/backups/answer.json"
            return self.answer(200, backups.read_bytes())
        body = json.loads(body or b"null")
        # To ask what would become of something changes nothing.
        if "/preview" not in path:
            self.server.changes.append((self.command, path, body))
        if path.startswith("/api/v1/admin/playback-markers/libraries/"):
            assert self.command == "POST" and body == {"action": "pause", "paused": not self.server.scans_paused}
            self.server.scans_paused = body["paused"]
            return self.scans(path, urlsplit(self.path).query)
        if path == LIVE_TV:
            assert self.command == "PUT" and body["revision"] == self.server.live_tv["revision"]
            form = body["form"]
            visible = {key: value for key, value in form["values"].items() if key not in ("location", "guide")}
            source = {
                "form": form | {"source": "home", "values": visible},
                "guide_saved": False, "status": "Apply saved settings to start this source",
                "corrections": [],
            }
            self.server.live_tv.update(revision="saved", restart=True, sources=[source])
            return self.tell(self.server.live_tv)
        if path == LIVE_TV + "/activate":
            assert self.command == "POST" and body == {"revision": self.server.live_tv["revision"]}
            self.server.live_tv["restart"] = False
            self.server.live_tv["sources"][0]["status"] = "12 channels · 10 with listings · 0 of 2 streams in use"
            return self.tell(self.server.live_tv)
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
            return self.tell(None)
        if path == "/api/v1/auth/browser/login":
            if body["password"] != "right" or self.server.new:
                return self.refuse(401, "Invalid username or password")
            if self.server.factor:
                if not body.get("two_factor_code"):
                    return self.refuse(428, "Enter an authenticator or recovery code")
                if body["two_factor_code"] != "ONE-TIME-CODE":
                    return self.refuse(401, "Invalid credentials")
            self.server.signed_in = self.server.keeps
            person = self.server.sample("api/v1/auth/browser/session")
            person["name"] = self.server.person or person["name"]
            if self.server.rights is not None:
                person["access"] = {"everything": False, "rights": self.server.rights}
            return self.tell(person)
        if path == "/api/v1/auth/oidc/link":
            assert self.server.signed_in and not self.server.linked
            self.server.linking = True
            # Mock a provider round trip with a fresh page on the same server.
            return self.tell({"url": self.server.url + "?returned=link#security"})
        if path == "/api/v1/auth/oidc/login":
            assert self.server.linked and not self.server.signed_in
            self.server.signed_in = True
            return self.tell({"url": self.server.url + "?returned=login"})
        if path == "/api/v1/auth/security/enroll":
            assert self.server.signed_in
            image = b64encode(b'<svg xmlns="http://www.w3.org/2000/svg"/>').decode()
            return self.tell({"ticket": "enrollment", "secret": "EXAMPLE",
                              "qr": f"data:image/svg+xml;base64,{image}"})
        if path == "/api/v1/auth/security":
            assert self.server.signed_in
            if self.server.factor:
                assert body["ticket"] is None and body["password"] == "right", body
                assert body["two_factor_code"] == "123456", body
                if body["action"] == "replace_codes":
                    return self.tell({"recovery_codes": ["REPLACEMENT"], "signed_out": False})
                if body["action"] == "link":
                    assert self.server.linking and not self.server.linked
                    self.server.linking, self.server.linked = False, True
                    return self.tell({"recovery_codes": [], "signed_out": False})
                assert body["action"] == "unlink" and self.server.linked
                self.server.linked, self.server.signed_in = False, False
                return self.tell({"recovery_codes": [], "signed_out": True})
            assert body == {"action": "enable", "ticket": "enrollment",
                            "password": "right", "two_factor_code": "012345"}, body
            self.server.factor, self.server.signed_in = True, False
            return self.tell({"recovery_codes": ["ONE-TIME-CODE"], "signed_out": True})
        # Only a program that Ferrex sets up tries the way back before it is saved.
        tries = path == f"{CONNECTIONS}/programs" and body["address"] and not body["reach"]
        if tries and self.server.cut_off:
            return self.refuse(422, **CUT_OFF)
        if path.startswith(CONNECTIONS):
            return self.tell(self.connections(path, body))
        if path.startswith((SOURCES, SHARES)):
            return self.tell(self.about_others(path, body))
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
        # The server asks a program for its name if nobody chose one.
        name = body["name"] or "Film finder"
        server.programs.add(name)
        if is_new and not body["address"]:
            server.quiet.add(name)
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
    server.awaited.clear()
    # Playwright leaves a mark on each function it is given, which a built-in one refuses.
    page.on("request", lambda one: server.awaited.add(one))
    page.on("requestfinished", lambda one: server.awaited.discard(one))
    page.on("requestfailed", lambda one: server.awaited.discard(one))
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
    known = ("401", "403", "404", "410", "422", "428", "503", OF_THE_TEST)
    faults = [line for line in said if not any(one in line for one in known)]
    own = urlsplit(server.url).netloc
    faults = [line for line in faults if not (own in line and LEFT_BEHIND in line)]
    assert not faults + server.missing, faults + server.missing


def load_again(page, server):
    """Loads the page anew, as soon as it has everything that it asked for if that comes soon."""
    for _ in range(100):
        page.wait_for_timeout(50)
        if not server.awaited:
            break
    page.reload()


class Album:
    """Takes pictures of a page, and looks each time whether everything is in its place and in
    reach. With large text it goes through all of it with the keyboard as well."""

    # The kinds of controls that were seen to change once they have the keyboard.
    rings = set()

    def __init__(self, page, pictures, engine, sizes=()):
        self.page, self.pictures, self.engine = page, pictures, engine
        self.sizes = [("large-text", LARGE_TEXT), ("phone", PHONE), *sizes]
        # The names of the pictures where something is wrong.
        self.wrong = []

    def keep(self, name):
        page = self.page
        # Buttons change their colour within a tenth of a second.
        page.wait_for_timeout(150)
        page.screenshot(path=self.pictures / f"{self.engine}-{name}.png")
        wrong = [f"the keyboard does not get to {one}" for one in page.evaluate(OUT_OF_REACH)]
        wrong += page.evaluate(TOO_WIDE) + page.evaluate(UNEVEN) + page.evaluate(APART)
        wrong += page.evaluate(SHORTENED)
        if name.startswith("wide"):
            wrong += page.evaluate(CUT)
        if page.viewport_size == LARGE_TEXT:
            wrong += self.walk(self.pictures / f"{self.engine}-{name}-unseen.png")
        if wrong:
            print(f"--- wrong in {self.engine}-{name}", *wrong, sep="\n", flush=True)
            self.wrong.append(name)

    def keep_all(self, name):
        """Also with large text and on a phone, where some of it lies over the rest."""
        self.keep(name)
        for size, area in self.sizes:
            self.page.set_viewport_size(area)
            self.keep(f"{name}-{size}")
        self.page.set_viewport_size(USUAL)

    def walk(self, picture):
        """Goes from the first control to the last one with Tab, and back. Tells where the
        keyboard does not come once, or where nobody would see it. The last such place gets a
        picture."""
        page, wrong = self.page, []
        names = page.evaluate(STOPS)
        there = list(range(len(names)))
        for key, way in [("Tab", there), ("Shift+Tab", there[::-1])]:
            if not way:
                break
            page.evaluate("first => trial.stops[first].focus()", way[0])
            passed = []
            for presses in range(2 * len(names) + 20):
                for _ in range(20):
                    at, name, kind, seen = page.evaluate(HERE)
                    if seen:
                        break
                    # WebKit brings it into sight a moment after the key.
                    page.wait_for_timeout(50)
                passed.append(at)
                if not seen:
                    wrong.append(f"{key} leads to {name}, which nobody sees: {page.evaluate(WHERE)}")
                    page.screenshot(path=picture)
                elif at == -2:
                    wrong.append(f"{key} leads to {name}, which is no stop")
                # A browser may only show it to somebody who came there with a key.
                elif at >= 0 and presses and self.engine == "chromium" and kind not in self.rings:
                    self.rings.add(kind)
                    if self.ring(seen) < 40:
                        wrong.append(f"nobody sees that {name} has the keyboard ({kind})")
                if at == way[-1]:
                    break
                page.keyboard.press(key)
            passed = [at for at in passed if at >= 0]
            if passed != way:
                lost = [names[at] for at in way if at not in passed]
                twice = [names[at] for at in way if passed.count(at) > 1]
                wrong.append(f"{key} does not lead through all: without {lost}, and twice to {twice}")
        page.evaluate(BACK)
        return wrong

    def ring(self, seen):
        """How much of the picture changes when a control loses the keyboard."""
        left, top, width, height = seen
        left, top = max(left - 6, 0), max(top - 6, 0)
        area = self.page.viewport_size
        clip = {
            "x": left,
            "y": top,
            "width": min(width + 12, area["width"] - left),
            "height": min(height + 12, area["height"] - top),
        }
        with_it = self.page.screenshot(clip=clip, animations="disabled")
        self.page.evaluate("() => (trial.held = document.activeElement).blur()")
        without = self.page.screenshot(clip=clip, animations="disabled")
        self.page.evaluate("() => trial.held.focus()")
        pictures = [b64encode(one).decode() for one in (with_it, without)]
        return self.page.evaluate(DIFFERENCE, pictures)

    def close(self):
        assert not self.wrong, self.wrong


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


def open_page(page, name):
    # Titles omit changing counts and distinguish Playback from Playback markers.
    page.get_by_label("Pages").get_by_title(name, exact=True).click()


def choose(page, name):
    reach(page, name)
    page.keyboard.press("Enter")


def heard(page, words):
    """Dismisses a message that would go by itself, maybe while the keyboard is on its way through
    the page."""
    toast = page.locator(".toast").filter(has_text=words)
    toast.get_by_role("button", name="Dismiss").click()


def changed(page, server, method, end):
    """Waits until the server has heard of a change at an address with this end."""
    for _ in range(PATIENCE // 50):
        if [one for one in server.changes[-1:] if one[0] == method and one[1].endswith(end)]:
            return
        page.wait_for_timeout(50)
    raise AssertionError(f"{server.changes[-1:]} and no {method} at {end}")


def write(page, name, text):
    reach(page, name, field=True)
    page.keyboard.press("Control+a")
    page.keyboard.type(text)


def first_day(page, server, pictures, engine):
    """From a server that nobody has used to its first library, without the pointer."""
    server.start(new=True)
    album = Album(page, pictures, engine)
    page.goto(server.url)
    expect(page.get_by_role("heading", name="This server is new")).to_be_visible()
    expect(page.get_by_label("Setup code")).to_be_focused()
    write(page, "Setup code", "GUESSED")
    write(page, "Name", "Anna")
    write(page, "Password", "right")
    page.keyboard.press("Enter")
    expect(page.get_by_text("That is not the setup code.")).to_be_visible()
    album.keep("first-account")
    write(page, "Setup code", CODE)
    page.keyboard.press("Enter")
    expect(page.get_by_text("Two steps to the first film")).to_be_visible()
    album.keep("first-steps")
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
    album.close()


def connect(page, server, pictures, engine):
    """A program, a place for messages and a key, as somebody adds them."""
    server.start()
    page.clock.install(time=NOW / 1000)
    album = Album(page, pictures, engine)
    details = page.get_by_label("Details")

    def press(name):
        details.get_by_role("button", name=name, exact=True).click()

    page.goto(f"{server.url}#connections")
    page.get_by_role("button", name="Series finder").click()
    expect(details.get_by_text("Nobody knows what /lessons is called here")).to_be_visible()
    album.keep_all("connections-program")

    # A program is looked at before it can be connected, and nobody needs the pointer for it.
    choose(page, "Connect one")
    write(page, "Address", "nas:8080")
    write(page, "API key", "0123456789abcdef")
    expect(details.get_by_role("button", name="Connect", exact=True)).to_be_disabled()
    page.keyboard.press("Enter")
    expect(details.get_by_text("Film finder 3.14.2 answers")).to_be_visible()
    album.keep_all("connections-found")
    write(page, "What /movies-4k is called here", "/mnt/media/uhd")
    expect(details.get_by_text("In no library.")).to_be_visible()

    # It may not be able to reach the server. Nobody has to scroll to read why and what to do,
    # or to find the field for it, on any screen.
    server.cut_off = True
    why = details.locator(".form-guidance")
    place = details.get_by_label("It finds Ferrex at")
    words = f"It does not work yet. {CUT_OFF['message']}."
    for size, area in [("phone", PHONE), ("large-text", LARGE_TEXT), ("", USUAL)]:
        page.set_viewport_size(area)
        choose(page, "Connect")
        expect(why).to_have_text(words, use_inner_text=True)
        # First what to do, and then a line for each address.
        expect(why.locator("span")).to_have_count(3)
        hidden = why.evaluate("one => one.scrollHeight - one.clientHeight")
        assert hidden <= 1, f"{hidden} pixels of the message are out of sight {size}"
        expect(place).to_have_attribute("aria-invalid", "true")
        assert is_seen(place), f"the field that helps is out of sight {size}"
        album.keep("-".join(filter(None, ["connections-cut-off", size])))
    write(page, "It finds Ferrex at", "http://192.168.1.5:3000")
    expect(why).to_have_text("")
    expect(place).to_have_attribute("aria-invalid", "false")
    choose(page, "Connect")
    # Its details take the place of the form.
    expect(details.get_by_role("button", name="Disconnect")).to_be_visible()
    expect(details.get_by_text("By Ferrex", exact=True)).to_be_visible()
    heard(page, "Film finder is connected")
    method, path, body = server.changes[-1]
    assert (method, path) == ("POST", f"{CONNECTIONS}/programs"), path
    folders = {"/movies": "/mnt/media/films", "/movies-4k": "/mnt/media/uhd"}
    assert (body["key"], body["folders"]) == ("0123456789abcdef", folders), body
    assert body["reach"] == "http://192.168.1.5:3000", body

    # One that Ferrex cannot set up gets an address, and that can be seen once.
    choose(page, "Connect one")
    expect(details.get_by_role("heading", name="It is set up")).to_be_visible()
    expect(details.get_by_text("a program that has an API key in its settings")).to_be_visible()
    details.get_by_role("radio", name="By hand").click()
    expect(details.get_by_text("may call that a webhook")).to_be_visible()
    expect(details.get_by_label("API key")).to_have_count(0)
    expect(place).to_have_attribute("placeholder", "http://192.168.1.5:3000")
    expect(details.get_by_text("You see the address once")).to_be_visible()
    album.keep_all("connections-name")
    write(page, "Name", "TV recorder")
    page.keyboard.press("Enter")
    expect(details.get_by_text("Nobody can see it again")).to_be_visible()
    expect(details.get_by_text("curl --data-urlencode")).to_be_visible()
    # Once alone, and once in the line for a script.
    secret = page.get_by_text("apikey=")
    expect(secret).to_have_count(2)
    album.keep_all("connections-address")
    method, path, body = server.changes[-1]
    assert (method, path) == ("POST", f"{CONNECTIONS}/programs"), path
    assert (body["name"], body["address"], body["key"]) == ("TV recorder", "", None), body
    choose(page, "Done")
    expect(secret).to_have_count(0)

    # Its details say what to do until it tells something, and then what that was.
    expect(page.get_by_text("Waits for its first message")).to_be_visible()
    expect(details.get_by_text("None yet. Have it send a test.")).to_be_visible()
    album.keep_all("connections-waits")
    server.quiet.clear()
    expect(details.get_by_text("Stalker (1979)")).to_be_visible()
    album.keep_all("connections-by-hand")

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
    album.keep("connections-messages")
    page.get_by_role("button", name="Add a place").click()
    details.get_by_role("radio", name="Discord").click()
    expect(details.get_by_label("Password or token")).to_have_count(0)
    press("Send a test")
    expect(details.get_by_text("Enter the address.")).to_be_visible()
    webhook = "https://discord.com/api/webhooks/2237/secret"
    details.get_by_label("Address of the webhook").fill(webhook)
    press("Send a test")
    sent = page.locator(".toast").filter(has_text="See whether it arrives")
    expect(sent).to_be_visible()
    sent.get_by_role("button", name="Dismiss").click()
    expect(sent).to_have_count(0)
    album.keep_all("connections-place")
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
    album.keep_all("connections-key")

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
    album.close()


def visit(page, server, pictures, engine):
    """What everybody sees who looks after a server, and nothing is stopped by accident."""
    server.start()
    server.programs |= {"Film finder", "TV recorder"}
    page.clock.install(time=NOW / 1000)
    album = Album(page, pictures, engine)
    keep, keep_all = album.keep, album.keep_all

    page.goto(server.url)
    expect(page.get_by_text("Watching now")).to_be_visible()
    expect(page.get_by_text("Two things need you")).to_be_visible()
    page.wait_for_timeout(600)
    keep("overview")

    # Polling can change the count. Reading it must leave the search where it was.
    issues = page.get_by_role("button", name="Server issues")
    search = page.locator("#search")
    before = search.bounding_box()
    issues.press("Enter")
    more = page.get_by_role("dialog", name="Server issues")
    expect(more.get_by_role("button", name="Close", exact=True)).to_be_focused()
    expect(more.locator("section").first).to_be_visible()
    page.keyboard.press("Control+k")
    expect(search).not_to_be_focused()
    page.keyboard.press("Escape")
    expect(issues).to_be_focused()
    assert search.bounding_box() == before

    # The compact overview stacks health above the streams. A real poll
    # changes its contents while leaving the next panel and the keyboard alone.
    page.set_viewport_size(PHONE)
    watching = page.get_by_text("Watching now", exact=True)
    health = page.locator(".wall .pane.needs")
    expect(health).to_have_css("height", "220px")
    issues.focus()
    top = watching.bounding_box()["y"]
    panel = health.bounding_box()
    for healthy, title in [(True, "Everything is well"), (False, "Two things need you")]:
        server.healthy = healthy
        page.clock.fast_forward(12_000)
        expect(page.get_by_text(title, exact=True)).to_be_visible()
        expect(issues).to_be_focused()
        expect(page.get_by_role("alertdialog")).to_have_count(0)
        assert health.bounding_box() == panel, (panel, health.bounding_box())
        assert watching.bounding_box()["y"] == top, (top, watching.bounding_box(), title)
    page.set_viewport_size(USUAL)

    # A tile leads to its details, and nothing is stopped without a yes.
    page.get_by_role("button", name="Spirited Away").click()
    expect(page.get_by_text("Why it is not the original")).to_be_visible()
    keep_all("activity")
    choose(page, "Stop")
    dialog = page.get_by_role("alertdialog")
    cancel = dialog.get_by_role("button", name="Cancel")
    expect(cancel).to_be_focused()
    keep_all("question")
    before = len(server.changes)
    page.keyboard.press("Escape")
    expect(dialog).to_have_count(0)
    assert len(server.changes) == before, "Escape is not a yes"
    expect(page.get_by_role("button", name="Stop", exact=True)).to_be_focused()
    # Whoever still holds the key that led to the question has not answered it, and whoever
    # presses it twice has not said yes.
    page.keyboard.down("Enter")
    expect(cancel).to_be_focused()
    page.keyboard.down("Enter")
    page.wait_for_timeout(200)
    page.keyboard.up("Enter")
    expect(dialog).to_be_visible()
    page.keyboard.press("Enter")
    expect(dialog).to_have_count(0)
    assert len(server.changes) == before, "Enter pressed twice is not a yes"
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

    pages = ["Jobs", "Connections", "Playback", "Metadata", "Network", "Backups", "People"]
    for name in [*pages, "All settings"]:
        open_page(page, name)
        page.wait_for_timeout(300)
        keep(name.lower().replace(" ", "-"))
    album.close()


def libraries(page, server, pictures, engine):
    """A library tells how its scan goes, and a new one gets its folder."""
    server.start()
    page.clock.install(time=NOW / 1000)
    album = Album(page, pictures, engine)
    details = page.get_by_label("Details")

    page.goto(server.url)
    open_page(page, "Libraries")
    page.get_by_role("button", name="Films", exact=True).click()
    expect(details.get_by_text("Last scans")).to_be_visible()
    album.keep_all("libraries")
    details.get_by_role("button", name="Stop").click()
    page.wait_for_timeout(200)
    method, path, body = server.changes[-1]
    assert (method, body) == ("POST", {"do": "stop"}) and path.endswith("/scan"), path
    choose(page, "Add a library")
    choose(page, "Concerts")
    album.keep_all("library-new")
    choose(page, "Take this folder")

    # Whoever goes on from a form that they changed is asked first, whichever way they go.
    # Escape is a no, also for somebody who pressed on the words of the question.
    open_page(page, "Jobs")
    dialog = page.get_by_role("alertdialog")
    cancel = dialog.get_by_role("button", name="Cancel")
    expect(dialog.get_by_text("The new library is not saved yet")).to_be_visible()
    album.keep_all("question-leave")
    cancel.click()
    expect(dialog).to_have_count(0)
    page.go_back()
    expect(cancel).to_be_focused()
    dialog.get_by_role("heading").click()
    expect(cancel).not_to_be_focused()
    page.keyboard.press("Escape")
    expect(dialog).to_have_count(0)
    assert page.evaluate("location.hash") == "#libraries", "the address names another page"
    choose(page, "Save")
    expect(page.get_by_text("Films is there and is being scanned")).to_be_visible()
    method, path, body = server.changes[-1]
    assert (method, path) == ("POST", "/api/v1/admin/libraries"), path
    assert (body["name"], body["folders"]) == ("Films", ["/mnt/media"]), body
    album.close()


def live_tv(page, server, pictures, engine):
    """Choose an audience, stage a source and separately approve a playback interruption."""
    server.start()
    page.clock.install(time=NOW / 1000)
    album = Album(page, pictures, engine)
    page.goto(server.url)
    search = page.get_by_role("searchbox", name="Find a setting")
    expect(search).to_be_visible()
    page.set_viewport_size(PHONE)
    hint = page.locator(".cell.search .query span")
    expect(hint).to_be_visible()
    page.set_viewport_size({"width": 320, "height": 690})
    search.fill("DVR")
    expect(hint).to_be_hidden()
    assert search.bounding_box()["width"] >= 90
    result = page.get_by_role("button", name="Live TV")
    expect(result).to_be_visible()
    page.set_viewport_size(USUAL)
    album.keep_all("live-tv-search")
    result.click()
    expect(search).to_have_value("")
    expect(page.get_by_role("tab", name="Live TV")).to_have_attribute("aria-selected", "true")
    guide = page.locator(".broadcast-form")

    def button(label):
        return guide.get_by_role("button", name=label, exact=True)

    button("M3U or M3U8").click()
    name = guide.get_by_label("Name", exact=True)
    address = guide.get_by_label("Source address", exact=True)
    name.fill("Household TV")
    address.fill("https://tv.invalid/guide/list.m3u")
    expect(address).to_have_attribute("type", "password")
    button("Show").first.click()
    expect(address).to_have_attribute("type", "text")
    search.fill("M3U")
    result.click()
    expect(name).to_have_value("Household TV")
    expect(address).to_have_value("https://tv.invalid/guide/list.m3u")
    expect(address).to_have_attribute("type", "password")
    button("Stream and guide options").click()
    limit = guide.get_by_label("Maximum streams", exact=True)
    expect(limit).to_have_attribute("inputmode", "numeric")
    limit.fill("0")
    expect(limit).to_have_attribute("aria-invalid", "true")
    expect(guide.get_by_text("Set 1 to 256 streams", exact=False)).to_be_visible()
    expect(button("Review")).to_be_disabled()
    limit.fill("2")
    button("Fewer options").click()
    expect(address).to_have_attribute("type", "password")
    guide.get_by_role("switch", name="Watch · Anna").click()
    expect(button("Review")).to_be_enabled()
    album.keep_all("live-tv-source")
    button("Review").click()
    expect(guide.get_by_text("Everyone who can watch can also record.", exact=False)).to_be_visible()
    assert "Anna (with library access)" in guide.inner_text()
    assert "tv.invalid" not in guide.inner_text()
    expect(guide.locator(".broadcast-summary dd").first).to_have_text("2")
    expect(guide.get_by_text("Keep source codecs", exact=True)).to_be_visible()
    album.keep_all("live-tv-review")
    button("Save settings").click()
    button("Apply saved settings").click()
    expect(guide.get_by_text("Applying closes live players", exact=False)).to_be_visible()
    button("Back").click()
    assert server.live_tv["restart"]
    assert server.live_tv["sources"][0]["form"]["values"]["streams"] == "2"
    assert not server.live_tv["sources"][0]["form"]["access"]["everyone"]
    album.keep_all("live-tv-saved")
    button("Apply saved settings").click()
    button("Apply now").click()
    expect(guide.get_by_text("12 channels · 10 with listings", exact=False)).to_be_visible()
    assert not server.live_tv["restart"]
    button("Edit source").click()
    expect(address).to_have_value("")
    expect(address).to_have_attribute("type", "password")
    album.close()


def sources(page, server, pictures, engine):
    """What a provider brings, what becomes of its titles, who may watch, another password, and a
    new provider from its login to what comes in first."""
    server.start()
    page.clock.install(time=NOW / 1000)
    album = Album(page, pictures, engine, [("low", LOW)])
    details, dialog = page.get_by_label("Details"), page.get_by_role("alertdialog")
    main, rows = page.locator("main"), page.locator(".pane.list")

    page.goto(server.url)
    open_page(page, "Sources")
    expect(main.get_by_text("23 films need a decision")).to_be_visible()
    # On a phone the list comes first, and after that whatever somebody opens.
    album.keep_all("sources")
    rows.get_by_role("button", name="North TV").click()
    album.keep_all("source")
    main.get_by_role("radio", name="Series 1,120").click()
    main.get_by_text("On their way").scroll_into_view_if_needed()
    album.keep("source-series")
    main.get_by_role("radio", name="Films 12,340").click()
    main.get_by_role("button", name="Look again", exact=True).click()
    changed(page, server, "POST", "/refresh")
    turn = main.get_by_role("switch", name="North TV")
    turn.click()
    expect(main.get_by_text("Provider, switched off")).to_be_visible()
    method, path, body = server.changes[-1]
    assert (method, body) == ("PUT", {"enabled": False}) and path.endswith("/enabled"), path
    expect(main.get_by_text("Waits until you switch it on")).to_be_visible()
    album.keep_all("source-off")
    turn.click()
    expect(main.get_by_text("Newest from here")).to_be_visible()

    # Several titles at once, and all but one of a section.
    page.get_by_role("tab", name="Catalogue").click()
    page.get_by_label("Section", exact=True).select_option(label="4K films")
    expect(main.get_by_role("button", name="All 1,840")).to_be_visible()
    boxes = page.locator(".offer").get_by_role("checkbox")
    for at in range(3):
        boxes.nth(at).click()
    expect(main.get_by_text("3 films chosen")).to_be_visible()
    album.keep_all("source-catalogue")
    main.get_by_role("button", name="Choose all 1,840").click()
    boxes.first.click()
    main.get_by_role("button", name="Take 1,839 films").click()
    heard(page, "come in within minutes")
    method, path, body = server.changes[-1]
    assert (method, body["take"], len(body["offers"])) == ("PUT", True, 1), body
    assert path.endswith("/offers") and body["all"]["section"] == "2", body

    # One title: what plays it, and what somebody decides about it.
    page.get_by_label("Section", exact=True).select_option(label="All sections")
    page.locator(".offer").get_by_role("button", name="Annihilation").click()
    expect(details.get_by_text("Your own file, in Films")).to_be_visible()
    album.keep_all("source-title")

    # One that came in under a wrong name is compared as well, and corrected.
    details.get_by_role("button", name="Compare it").click()
    expect(page.get_by_role("heading", name="It counts as Annihilation (2018)")).to_be_visible()
    main.get_by_role("button", name="2001").click()
    page.wait_for_timeout(400)
    album.keep_all("review-source-clear")
    main.get_by_role("button", name="Use Annihilation (2001)").click()
    heard(page, "Annihilation (2018): corrected")
    method, path, body = server.changes[-1]
    assert method == "PUT" and "/offers/" in path and body["tmdb"], body
    details.get_by_role("button", name="Open North TV").click()
    page.get_by_role("tab", name="Catalogue").click()
    page.locator(".offer").get_by_role("button", name="Annihilation").click()
    details.get_by_role("radio", name="Leave it out").click()
    expect(details.get_by_role("heading", name="It is in Films")).to_have_count(0)
    method, path, body = server.changes[-1]
    assert (method, body) == ("PUT", {"take": False}) and "/offers/" in path, path

    # What nobody can name is compared with what it could be.
    write(page, "Find a film", "the fall")
    expect(page.locator(".offer")).to_have_count(1)
    expect(main.get_by_role("button", name="All 1", exact=True)).to_be_visible()
    album.keep_all("source-found")
    page.locator(".offer").get_by_role("button", name="Which film?").click()
    expect(page.get_by_role("heading", name="Two films have this title")).to_be_visible()
    expect(page.get_by_text("At North TV")).to_be_visible()
    page.wait_for_timeout(400)
    album.keep_all("review-source")
    page.get_by_role("checkbox", name="Also Solaris").click()
    expect(page.get_by_role("heading", name="2 titles")).to_be_visible()
    page.get_by_role("button", name="The Fall Two films").click()
    main.get_by_role("button", name="Use The Fall (2006)").click()
    heard(page, "The Fall: on the way into your libraries")
    method, path, body = server.changes[-1]
    assert (method, body) == ("PUT", {"take": None, "tmdb": 14784}) and "/offers/" in path, body
    details.get_by_role("button", name="Open North TV").click()

    # Nothing is applied before somebody has seen what it does, or lost without a question.
    page.get_by_role("tab", name="Rules").click()
    expect(main.get_by_text("They bring 691 titles")).to_be_visible()
    album.keep_all("source-rules")
    main.get_by_role("button", name="New releases and 4K films").click()
    choose(page, "Drama")
    details.get_by_role("radio", name="1080p").click()
    expect(main.get_by_text("214 films come in and 31 leave.")).to_be_visible()
    expect(main.get_by_text("Moonlight")).to_be_visible()
    album.keep_all("source-rules-changed")
    main.get_by_role("button", name="Show all").click()
    album.keep("source-rules-whole")
    main.get_by_role("button", name="Show fewer").click()
    open_page(page, "Jobs")
    expect(dialog.get_by_text("What you changed about the rules of North TV")).to_be_visible()
    dialog.get_by_role("button", name="Cancel").click()
    main.get_by_role("button", name="Apply", exact=True).click()
    heard(page, "Applied. Titles come and go within minutes")
    expect(main.get_by_role("button", name="Apply", exact=True)).to_have_count(0)
    method, path, body = server.changes[-1]
    assert method == "PUT" and path.endswith("/rules"), path
    assert (body[0]["sections"], body[0]["min_height"]) == (["1", "2", "4"], 1080), body

    # The next decision about somebody never waits for the last.
    page.get_by_role("tab", name="Who may watch").click()
    choose(page, "Clara")
    clara = main.get_by_role("checkbox", name="Clara")
    expect(clara).to_be_focused()
    expect(clara).not_to_be_checked()
    expect(main.get_by_role("checkbox", name="Ben")).to_be_checked()
    changed(page, server, "PUT", "/audience")
    assert len(server.changes[-1][2]["viewers"]) == 2, server.changes[-1]
    album.keep_all("source-viewers")

    # Whoever gets another password needs to enter nothing else, and nobody needs the pointer.
    rows.get_by_role("button", name="Old account").click()
    expect(main.get_by_text("It refuses the user name and the password")).to_be_visible()
    album.keep_all("source-refused")
    write(page, "Password", "another secret")
    choose(page, "Try and save")
    heard(page, "Old account works again")
    method, path, body = server.changes[-1]
    assert (method, body["user"], body["password"]) == ("PUT", "", "another secret"), body
    choose(page, "Disconnect")
    expect(dialog.get_by_text("Titles that only it has leave your libraries.")).to_be_visible()
    dialog.get_by_role("button", name="Disconnect").click()
    heard(page, "Disconnected")
    expect(rows.get_by_role("button", name="Old account")).to_have_count(0)
    method, path, body = server.changes[-1]
    assert method == "DELETE" and path.startswith(SOURCES), path

    # The link that a provider hands out is enough for a new one.
    link = "http://films.example.org:8080/get.php?username=anna&password=secret"
    choose(page, "Add")
    # Where the fields take all the room, what is wrong with them comes into view by itself.
    answer = page.locator("[id='source:answer']")
    for name, area in [("phone", PHONE), ("low", LOW)]:
        page.set_viewport_size(area)
        choose(page, "Try it")
        expect(answer).to_have_text("Something is missing. Enter its address.")
        page.wait_for_function(WHOLE, arg=answer.element_handle())
        album.keep(f"source-missing-{name}")
    page.set_viewport_size(USUAL)
    write(page, "Address", link)
    expect(main.get_by_label("Name", exact=True)).to_have_value("films.example.org")
    choose(page, "Try it")
    expect(main.get_by_text("It works. 6,210 films, 435 series, 2 streams at once")).to_be_visible()
    method, path, body = server.changes[-1]
    assert (method, path, body["address"]) == ("POST", f"{SOURCES}/try", link), path
    # Whoever pastes it sees the password go where nobody can read it.
    address = main.get_by_label("Address", exact=True)
    address.fill("")
    address.fill(link)
    expect(address).to_have_value("http://films.example.org:8080")
    expect(main.get_by_label("User name", exact=True)).to_have_value("anna")
    expect(main.get_by_label("Password", exact=True)).to_have_value("secret")
    choose(page, "Try it")
    expect(main.get_by_text("It works. 6,210 films, 435 series, 2 streams at once")).to_be_visible()
    method, path, body = server.changes[-1]
    words = [body[name] for name in ("address", "user", "password")]
    assert words == ["http://films.example.org:8080", "anna", "secret"], words
    album.keep_all("source-new")
    choose(page, "Connect")
    heard(page, "Film shelf is connected")
    assert server.changes[-1][:2] == ("POST", SOURCES), server.changes[-1]
    # Nothing comes in from it before somebody has said what should.
    take = main.get_by_role("button", name="Take them in")
    expect(main.get_by_text("Nothing is chosen yet")).to_be_visible()
    expect(take).to_be_disabled()
    for name in ("Neu auf Deutsch", "Klassiker"):
        main.get_by_role("checkbox", name=name).click()
    details.get_by_label("Library", exact=True).select_option(label="Films")
    expect(main.get_by_text("802 films would come into Films so far.")).to_be_visible()
    album.keep_all("source-first")
    take.click()
    heard(page, "Applied. Titles come and go within minutes")
    method, path, body = server.changes[-1]
    assert (method, body[0]["sections"]) == ("PUT", ["1", "4"]) and path.endswith("/rules"), body

    # Before there is anything, the page says what there can be.
    server.sources.clear()
    server.shares.clear()
    load_again(page, server)
    expect(page.get_by_role("heading", name="Only your own files so far")).to_be_visible()
    album.keep_all("sources-none")

    # A library for nothing but its titles needs no folder.
    open_page(page, "Libraries")
    choose(page, "Add a library")
    expect(details.get_by_text("Without a folder, only titles from sources")).to_be_visible()
    write(page, "Name", "From North TV")
    choose(page, "Save")
    expect(page.get_by_text("From North TV is there")).to_be_visible()
    method, path, body = server.changes[-1]
    assert (method, path) == ("POST", "/api/v1/admin/libraries"), path
    assert (body["folders"], body["scan"]) == ([], False), body
    album.close()


def friends(page, server, pictures, engine):
    """The invitation of a friend is used, another friend is let in, and a third one gets an
    invitation from here."""
    server.start()
    server.sources.discard("Cinema Berg")
    server.shares.discard("Dana")
    page.clock.install(time=NOW / 1000)
    album = Album(page, pictures, engine, [("low", LOW)])
    details, dialog = page.get_by_label("Details"), page.get_by_role("alertdialog")
    main, rows = page.locator("main"), page.locator(".pane.list")

    page.goto(server.url)
    open_page(page, "Sources")
    choose(page, "Add")
    choose(page, "Friend\u2019s server")
    write(page, "Invitation", "ferrex://share/v1/eyJzZXJ2ZXIiOiJiZXJnIn0")
    write(page, "Name of this server", "Attic")
    album.keep_all("friend-new")
    choose(page, "Use it")
    # Both owners see the same digits.
    expect(main.get_by_role("img", name="314 159")).to_be_visible()
    heard(page, "The other owner has to agree now")
    method, path, body = server.changes[-1]
    assert (method, path, body["own_name"]) == ("POST", f"{SOURCES}/accept", "Attic"), path
    # Before the owner has agreed there is nothing in it to choose from.
    expect(page.get_by_role("switch", name="Cinema Berg")).to_have_count(0)
    expect(page.get_by_role("tab")).to_have_count(0)
    album.keep_all("friend")
    choose(page, "Ask again now")
    changed(page, server, "POST", "/refresh")

    # Whoever is about to refuse somebody can still think better of it.
    rows.get_by_role("button", name="Theo").click()
    expect(main.get_by_role("img", name="271 828")).to_be_visible()
    album.keep_all("share-asks")
    choose(page, "Refuse")
    expect(dialog.get_by_role("heading", name="Refuse Theo?")).to_be_visible()
    dialog.get_by_role("button", name="Cancel").click()
    choose(page, "They are the same, let Theo in")
    heard(page, "They can play from here now")
    method, path, body = server.changes[-1]
    assert method == "POST" and path.startswith(SHARES) and path.endswith("/agree"), path
    # Its switch stops it for a while, and what ends for good asks first.
    page.get_by_role("switch", name="Theo").click()
    changed(page, server, "PUT", "/paused")
    assert server.changes[-1][2] == {"paused": True}, server.changes[-1]
    choose(page, "End it")
    expect(dialog.get_by_role("heading", name="End the share Theo for good?")).to_be_visible()
    dialog.get_by_role("button", name="End it").click()
    again = main.get_by_role("button", name="Invite again")
    expect(again).to_be_visible()
    method, path, body = server.changes[-1]
    assert method == "DELETE" and path.startswith(SHARES), path
    # Another invitation begins with what this one allowed.
    again.click()
    expect(main.get_by_label("For", exact=True)).to_have_value("Theo")
    expect(main.get_by_role("checkbox", name="Films").first).to_be_checked()
    choose(page, "Cancel")

    # What somebody there watches, and what there is for them.
    rows.get_by_role("button", name="Mira and family").click()
    expect(main.get_by_text("Quiet Owl", exact=True).first).to_be_visible()
    album.keep_all("share")
    page.get_by_role("tab", name="What is shared").click()
    expect(main.get_by_text("What Mira and family see")).to_be_visible()
    album.keep_all("share-given")
    main.get_by_role("checkbox", name="Children 318 films").click()
    expect(details.get_by_label("Last day")).to_have_value("2027-01-31")
    write(page, "Add or leave out a title", "shining")
    page.keyboard.press("Enter")
    main.get_by_role("checkbox", name="The Shining").click()
    expect(main.get_by_text("Left out of Films")).to_be_visible()
    album.keep_all("share-change")
    choose(page, "Save")
    heard(page, "Saved")
    method, path, body = server.changes[-1]
    assert (method, len(body["content"]["libraries"])) == ("PUT", 3), body
    assert [is_in for _, is_in in body["content"]["films"]] == [False], body

    # An invitation is there once, and waits for whoever goes on without it.
    choose(page, "Share")
    write(page, "For", "Dana")
    main.get_by_role("checkbox", name="Films").first.click()
    expect(main.get_by_text("What Dana sees")).to_be_visible()
    album.keep_all("share-new")
    choose(page, "Make the invitation")
    link = main.get_by_text("ferrex://share/v1/")
    expect(link).to_be_visible()
    expect(page.get_by_role("button", name="Copy the link")).to_be_focused()
    album.keep_all("share-link")
    open_page(page, "Jobs")
    open_page(page, "Sources")
    rows.get_by_role("button", name="Dana").click()
    expect(link).to_be_visible()
    choose(page, "Copy the link")
    expect(page.locator(".toast")).to_be_visible()
    album.close()


def playback_markers(page, server, pictures, engine):
    """Manage a running scan in two consoles and find a failed file."""
    server.start()
    page.clock.install(time=NOW / 1000)
    album = Album(page, pictures, engine)
    page.goto(server.url)
    # Playback markers have their own address and library selection.
    open_page(page, "Playback markers")
    expect(page.locator(".work.playback-markers")).to_be_visible()
    assert page.evaluate("location.hash") == "#playback-markers"
    expect(page.get_by_role("button", name="Analyze library", exact=True)).to_be_visible()
    expect(page.get_by_role("progressbar", name="Files processed")).to_have_attribute("max", "318")
    album.keep_all("playback-markers-library")
    page.get_by_role("button", name="Pause scans", exact=True).click()
    expect(page.locator(".marker-status h3")).to_have_text("Scans paused")
    expect(page.locator(".marker-status")).not_to_contain_text("Analyzing credits")
    album.keep("playback-markers-paused")
    page.get_by_role("button", name="Resume scans", exact=True).click()
    expect(page.locator(".marker-status h3")).to_have_text("Analyzing media")
    # A second console opens the bookmark directly. Its pause must appear
    # here without a navigation or a manual refresh, even while the
    # operator is adjusting the schedule in the first tab.
    hour = page.get_by_label("From hour (UTC)", exact=True)
    saved = hour.input_value()
    draft = "12" if saved != "12" else "18"
    hour.fill(draft)
    expect(page.get_by_text("Unsaved changes", exact=True)).to_be_visible()
    other = page.context.new_page()
    try:
        other.goto(server.url + "#playback-markers")
        other.get_by_role("button", name="Pause scans", exact=True).click()
        expect(other.locator(".marker-status h3")).to_have_text("Scans paused")
    finally:
        other.close()
        page.bring_to_front()
    expect(page.locator(".marker-status h3")).to_have_text("Scans paused", timeout=PATIENCE)
    expect(hour).to_have_value(draft)
    resume = page.get_by_role("button", name="Resume scans", exact=True)
    expect(resume).to_have_attribute("aria-disabled", "true")
    hour.fill(saved)
    expect(resume).to_be_enabled()
    resume.click()
    expect(page.locator(".marker-status h3")).to_have_text("Analyzing media")
    picker = page.locator(".playback-markers .pane.list")
    expect(page.get_by_role("button", name="Show failed", exact=True)).to_have_count(1)
    picker.get_by_role("button", name="Show failed").click()
    expect(picker.get_by_role("button", name="The Last Reel")).to_have_count(0)
    picker.get_by_role("button", name="Summer Crossing.mkv").click()
    expect(page.locator(".marker-status")).to_contain_text("Scan failed")
    expect(page.locator(".marker-status")).to_contain_text("Attempt 4 of 4")
    album.keep("playback-markers-failure")
    picker.get_by_role("button", name="Show all files").click()
    picker.get_by_role("button", name="Midnight Expressway.mkv").click()
    expect(page.locator(".marker-status h3")).to_have_text("Analyzing credits")
    page.get_by_role("button", name="The Last Reel").click()
    expect(page.get_by_role("button", name="Analyze file", exact=True)).to_be_visible()
    album.keep("playback-markers-file")
    album.close()


def decide(page, server, pictures, engine):
    """A backup of another server, a file that could be several titles, and what somebody may
    do."""
    server.start()
    server.programs |= {"Film finder"}
    page.clock.install(time=NOW / 1000)
    album = Album(page, pictures, engine)
    details, keep_all = page.get_by_label("Details"), album.keep_all

    page.goto(server.url)
    open_page(page, "Backups")
    with page.expect_file_chooser() as chosen:
        page.get_by_role("button", name="Bring one in").click()
    chosen.value.set_files({"name": "a.tar", "mimeType": "application/x-tar", "buffer": b"all of it"})
    toast = page.locator(".toast").filter(has_text="The backup is with the others")
    expect(toast).to_be_visible()
    assert server.changes[-1] == ("POST", "/api/v1/admin/backups/upload", b"all of it")
    bring = page.get_by_role("button", name="Bring one in")
    before = bring.bounding_box()
    toast.get_by_role("button", name="Dismiss").click()
    expect(toast).to_have_count(0)
    assert before == bring.bounding_box()

    # A refusal stays until dismissed. Neither Tab nor the search shortcut can
    # move behind it, and dismissal never repeats the upload.
    with page.expect_file_chooser() as chosen:
        bring.press("Enter")
    chosen.value.set_files({"name": "b.tar", "mimeType": "application/x-tar", "buffer": b"not a backup"})
    popup = page.get_by_role("alertdialog", name="Action failed")
    dismiss = popup.get_by_role("button", name="Dismiss")
    expect(dismiss).to_be_focused()
    assert popup.evaluate("""one => {
        const r = one.getBoundingClientRect();
        return Math.abs(r.left + r.right - innerWidth) < 2 && Math.abs(r.top + r.bottom - innerHeight) < 2;
    }""")
    count = len(server.changes)
    popup.get_by_role("heading").click()
    page.keyboard.press("Shift+Tab")
    expect(dismiss).to_be_focused()
    for key in ("Tab", "Shift+Tab", "Control+k"):
        page.keyboard.press(key)
        expect(dismiss).to_be_focused()
    page.keyboard.press("Escape")
    expect(popup).to_have_count(0)
    expect(bring).to_be_focused()
    assert before == bring.bounding_box() and len(server.changes) == count

    # A file is compared with the titles it could be, alone or with others.
    open_page(page, "Review")
    expect(page.get_by_text("The length points to 2006")).to_be_visible()
    expect(details.get_by_text("Name the folder like this in Film finder:")).to_be_visible()
    page.wait_for_timeout(400)
    keep_all("review")
    page.get_by_role("checkbox", name="Also holiday_export_final").click()
    expect(page.get_by_role("heading", name="2 files")).to_be_visible()
    keep_all("review-together")
    page.get_by_role("button", name="The Fall Two films").click()
    page.get_by_role("button", name="Jonathan Glazer").click()
    page.get_by_role("button", name="Use The Fall (2019)").click()
    heard(page, "The Fall: corrected")
    method, path, body = server.changes[-1]
    assert (method, path) == ("POST", "/api/v1/admin/review/decide"), path
    verdict = {"do": "choose", "tmdb": 652004}
    assert body == {"ids": ["the-fall"], "verdict": verdict}, body

    # What was decided about somebody stands first, and more can be decided.
    open_page(page, "People")
    page.get_by_role("button", name="Clara").click()
    expect(details.get_by_text("Allowed by Anna: Shares with Ben")).to_be_visible()
    expect(details.get_by_text("Run jobs")).to_have_count(0)
    details.get_by_role("button", name="All rights").click()
    expect(details.get_by_text("Run jobs")).to_be_visible()
    keep_all("people-rights")
    details.get_by_role("button", name="Change", exact=True).click()
    scans = details.get_by_role("group", name="Scan libraries")
    scans.get_by_role("radio", name="Allow", exact=True).click()
    scans.get_by_role("textbox").fill("Helps with the scans")
    keep_all("people-change")
    details.get_by_role("button", name="Save").click()
    expect(page.get_by_text("Clara is saved")).to_be_visible()
    method, path, body = server.changes[-1]
    assert method == "PUT" and path.startswith("/api/v1/admin/people/"), path
    scan = {"right": "libraries:scan", "allowed": True, "reason": "Helps with the scans"}
    assert len(body["exceptions"]) == 3 and scan in body["exceptions"], body
    album.close()


def everywhere(page, server, pictures, engine):
    """A setting, the search and the log, and then every page in every width."""
    server.start()
    server.programs |= {"Film finder", "TV recorder"}
    page.clock.install(time=NOW / 1000)
    album = Album(page, pictures, engine)
    keep, keep_all = album.keep, album.keep_all
    details = page.get_by_label("Details")

    # A change waits until it is applied.
    page.goto(server.url)
    open_page(page, "People")
    open_page(page, "Libraries")
    page.get_by_role("tab", name="Folders and scanning").click()
    field = page.get_by_label("Time between checks", exact=True)
    apply = page.get_by_role("button", name="Apply", exact=True)
    discard = page.get_by_role("button", name="Discard", exact=True)
    expect(apply).to_be_disabled()
    expect(discard).to_be_disabled()
    top = apply.bounding_box()["y"]
    field.fill("soon")
    expect(field).to_be_focused()
    expect(apply).to_be_disabled()
    expect(discard).to_be_enabled()
    assert top == apply.bounding_box()["y"]
    field.fill("5")
    expect(page.get_by_text("1 change not applied yet")).to_be_visible()
    expect(apply).to_be_enabled()
    assert top == apply.bounding_box()["y"]
    expect(page.get_by_text("Keep it in your flake")).to_be_visible()
    keep_all("change")
    page.get_by_role("button", name="Apply").click()
    expect(page.get_by_text("Applied", exact=True)).to_be_visible()
    heard(page, "Applied")
    expect(apply).to_be_disabled()
    expect(discard).to_be_disabled()
    assert top == apply.bounding_box()["y"]
    method, path, body = server.changes[-1]
    assert (method, path) == ("PUT", "/api/v1/admin/settings"), path
    assert body["changes"] == [{"key": "scanning.watch.every", "value": "5m"}], body

    # The way back works as everywhere else, also to the page that was there first, and the
    # search finds settings.
    page.go_back()
    expect(page.get_by_role("button", name="Add a person")).to_be_visible()
    page.go_back()
    expect(page.get_by_text("Watching now")).to_be_visible()
    page.keyboard.press("Control+k")
    page.keyboard.type("time")
    expect(page.get_by_role("heading", name="Found")).to_be_visible()
    keep_all("search")
    page.get_by_label("Find a setting, person, title or log line").fill("")

    # Only what can be seen of the log is there.
    open_page(page, "Log")
    rows = page.locator(".table .row")
    expect(rows.nth(3)).to_be_visible()
    assert rows.count() < 120, rows.count()
    page.locator(".table").evaluate("table => table.scrollTop = 4000")
    page.wait_for_timeout(300)
    assert page.locator(".table .row:visible").count() > 10
    page.locator(".table").evaluate("table => table.scrollTop = 0")
    page.get_by_text("3 titles have new artwork").first.click()
    expect(page.get_by_text("The whole line")).to_be_visible()
    keep_all("log")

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
    load_again(page, server)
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
    sizes = [("wide", {"width": 3440, "height": 1440}), ("large-text", LARGE_TEXT), ("phone", PHONE)]
    for name, area in sizes:
        page.set_viewport_size(area)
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
                # How much is in it is none of its name.
                part = tab.inner_text().strip().lower().rstrip("0123456789,").strip()
                keep(f"{name}-{place}-{part.replace(' ', '-')}")

    # Whoever is signed out signs in again and is back.
    page.set_viewport_size(USUAL)
    server.signed_in = False
    load_again(page, server)
    expect(page.get_by_role("heading", name="Sign in")).to_be_visible()
    keep_all("sign-in")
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
        # Only the address changes. A page that opens would ask, and be left at once.
        page.evaluate("place => history.replaceState(null, '', place)", f"#{absent.lower()}")
        load_again(page, server)
        expect(page.get_by_text("Your account may not see this")).to_be_visible()
        expect(sections.filter(has_text=absent)).to_have_count(0)
        for section in sections.all():
            section.click()
            page.wait_for_timeout(300)
            keep(f"{who}-{page.evaluate('location.hash.slice(1)')}")
        expect(page.get_by_text("Your account may not see this")).to_have_count(0)
    album.close()


def beside(page, server, pictures, engine):
    """What lies beside a page, or over it in a narrow window, and is not opened above."""
    server.start()
    page.clock.install(time=NOW / 1000)
    album = Album(page, pictures, engine)
    details = page.get_by_label("Details")

    page.goto(server.url)
    for name, sign in [
        ("Jobs", details.get_by_role("button", name="Try again")),
        ("Playback", details.get_by_role("heading", name="Why files are not played")),
        ("Backups", details.get_by_role("button", name="Restore")),
    ]:
        open_page(page, name)
        page.locator("main button.entry").first.click()
        expect(sign).to_be_visible()
        album.keep_all(f"{name.lower()}-chosen")
    open_page(page, "People")
    page.get_by_role("tab", name="Changes").click()
    page.get_by_text("Changed the library Films").click()
    expect(details.get_by_text("/mnt/archive/films").first).to_be_visible()
    album.keep_all("changes-chosen")
    page.locator(".foot button").click()
    expect(page.locator(".strip .row").nth(3)).to_be_visible()
    album.keep_all("log-below")
    album.close()


def by_keyboard(page, server, pictures, engine):
    """With large text the details lie over the work. Nobody loses the keyboard there, or sight
    of it."""
    server.start()
    album = Album(page, pictures, engine)
    details, held = page.get_by_label("Details"), page.locator(":focus")

    # An explanation that comes by itself does not cover the setting it is about.
    page.goto(f"{server.url}#libraries")
    expect(page.get_by_role("tab", name="Folders and scanning")).to_be_visible()
    choose(page, "Folders and scanning")
    write(page, "Time between checks", "soon")
    expect(page.locator(".problem:not(:empty)").first).to_be_visible()
    expect(page.get_by_label("Time between checks", exact=True)).to_be_focused()
    album.keep("wrong-value")
    # With a plain number the unit is back that stood beside the field.
    write(page, "Time between checks", "5")
    lead = page.get_by_role("button", name="Apply", exact=True)
    expect(lead).to_be_enabled()
    expect(details).to_be_hidden()
    assert is_seen(held) and is_seen(lead), "something lies over them"

    # One that somebody wants to see does. Escape closes it, and so does its button.
    choose(page, "Time between checks")
    expect(details.get_by_text("Keep it in your flake")).to_be_visible()
    album.keep("explained")
    page.keyboard.press("Escape")
    expect(details).to_have_count(0)
    expect(held).to_contain_text("Time between checks")
    page.keyboard.press("Enter")
    expect(details).to_be_visible()
    choose(page, "Close")
    expect(details).to_have_count(0)
    expect(page.locator("main :focus")).to_have_count(1)
    assert is_seen(held), "nobody sees where the keyboard is"
    # The footer stays in place and keeps the keyboard after Apply.
    choose(page, "Apply")
    expect(page.get_by_text("Applied", exact=True)).to_be_visible()
    expect(page.locator("main :focus")).to_have_count(1)

    # A button that works keeps the keyboard, and does not do the same twice.
    page.goto(f"{server.url}#jobs")
    run = page.get_by_role("button", name="Run now")
    expect(run).to_be_visible()
    path = "/api/v1/admin/jobs/regular/backup/run"
    late = server.hold(path)
    choose(page, "Run now")
    assert late.asked.wait(PATIENCE / 1000), "nobody asks for it"
    expect(run).to_be_disabled()
    page.keyboard.press("Enter")
    page.wait_for_timeout(200)
    expect(run).to_be_focused()
    late.arrives.set()
    expect(run).to_be_enabled()
    expect(run).to_be_focused()
    assert [asked for _, asked, _ in server.changes].count(path) == 1, server.changes

    # All rows of a table are one stop, and the keys lead from one to the next.
    page.goto(f"{server.url}#log")
    expect(page.locator("main .leads").nth(3)).to_be_visible()
    table, chosen = page.locator("main .table"), page.locator("main .row.selected")
    row = page.locator("main .leads:focus")
    page.evaluate(FIRST)
    for _ in range(60):
        if row.count():
            break
        page.keyboard.press("Tab")
    expect(row).to_have_attribute("aria-rowindex", "1")
    last = table.get_attribute("aria-rowcount")
    for key, wanted in [("ArrowDown", "2"), ("End", last), ("Home", "1"), ("ArrowDown", "2")]:
        page.keyboard.press(key)
        expect(chosen).to_have_attribute("aria-rowindex", wanted)
        expect(chosen).to_be_focused()
        assert is_seen(chosen), f"{key} leads out of sight"
    expect(details.get_by_text("The whole line")).to_be_visible()
    page.keyboard.press("PageDown")
    expect(chosen).not_to_have_attribute("aria-rowindex", "2")
    expect(chosen).to_be_focused()
    page.keyboard.press("Tab")
    expect(row).to_have_count(0)
    page.keyboard.press("Shift+Tab")
    expect(chosen).to_be_focused()
    page.keyboard.press("Escape")
    expect(details).to_have_count(0)
    # The pointer may scroll that row away. The keys go on from it all the same.
    before = int(row.get_attribute("aria-rowindex"))
    table.evaluate("table => table.scrollTop = table.scrollHeight")
    expect(table).to_be_focused()
    page.keyboard.press("ArrowDown")
    expect(chosen).to_have_attribute("aria-rowindex", str(before + 1))
    expect(chosen).to_be_focused()
    album.close()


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

    # Whoever signs out is out, even with a sign-in that has run out. What they changed and did not
    # apply goes with it, so they are asked first.
    dialog = page.get_by_role("alertdialog")
    leave = page.get_by_role("button", name="Sign out", exact=True)
    leave.click()
    expect(dialog.get_by_text("What you changed in the settings is not applied")).to_be_visible()
    dialog.get_by_role("button", name="Cancel").click()
    expect(dialog).to_have_count(0)
    expect(waiting).to_be_visible()
    leave.click()
    server.expired = True
    dialog.get_by_role("button", name="Leave").click()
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

    # What somebody typed does not go away without a question.
    page.get_by_role("button", name="Add a library").first.click()
    expect(page.get_by_role("button", name="Take this folder")).to_be_visible()
    page.locator("#library-name").fill("Old films")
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


def account_colours(page, server, pictures, engine):
    """The page has the colours that somebody has chosen in the desktop app. It keeps them
    until another account has others."""
    def colours():
        return page.evaluate("""() => {
            const page = getComputedStyle(document.documentElement);
            const around = document.querySelector("meta[name=theme-color]").content;
            return [page.getPropertyValue("--live").trim(), page.getPropertyValue("--track").trim(), around,
                    getComputedStyle(document.body).backgroundColor];
        }""")

    server.start()
    with page.expect_response(lambda answer: LOOK in answer.url):
        page.goto(server.url)
    expect(page.get_by_label("Pages")).to_be_visible()
    usual = colours()
    assert usual == ["#85c6c8", "#0d171e", "#0d171e", "rgb(10, 17, 23)"], usual

    def look(hue):
        seed = {"hue": hue, "strength": 60.0, "light": 78.0}
        return {"colors": {"seed": seed, "pairing": "Opposite", "panels": 100.0}, "wallpaper": 0,
                "wallpaper_shows": 50.0}

    server.look = look(290.0)
    with page.expect_response(lambda answer: LOOK in answer.url):
        load_again(page, server)
    expect(page.locator("body")).not_to_have_css("background-color", usual[3])
    violet = colours()
    assert violet[1] == violet[2] and not set(violet) & set(usual), violet
    for name in ("Overview", "Activity", "Settings"):
        open_page(page, "All settings" if name == "Settings" else name)
        page.screenshot(path=pictures / f"{engine}-colours-{name.lower()}.png")
    page.get_by_role("button", name="Server issues").click()
    expect(page.get_by_role("dialog", name="Server issues")).to_be_visible()
    page.screenshot(path=pictures / f"{engine}-colours-issues.png")
    page.keyboard.press("Escape")

    # The page has them from the start, even without an answer.
    late = server.hold(LOOK)
    load_again(page, server)
    expect(page.get_by_label("Pages")).to_be_visible()
    assert late.asked.wait(PATIENCE / 1000), "nobody asks for the colours"
    assert colours() == violet, colours()
    late.arrives.set()

    # Whoever signs out leaves them there. The next person has the usual ones until the
    # server says which are theirs.
    page.get_by_role("button", name="Sign out", exact=True).click()
    expect(page.get_by_role("heading", name="Sign in")).to_be_visible()
    assert colours() == violet, colours()
    page.screenshot(path=pictures / f"{engine}-colours-sign-in.png")
    server.look, server.person = look(130.0), "Ben"
    late = server.hold(LOOK)
    page.get_by_label("Name").fill("ben")
    page.get_by_label("Password").fill("right")
    page.get_by_role("button", name="Sign in").click()
    expect(page.locator("body")).to_have_css("background-color", usual[3])
    assert colours() == usual, colours()
    assert late.asked.wait(PATIENCE / 1000), "nobody asks for the colours"
    late.arrives.set()
    expect(page.locator("body")).not_to_have_css("background-color", usual[3])
    green = colours()
    assert not set(green) & set(usual + violet), green


def account_security(page, server, pictures, engine):
    """A viewer needs no console rights to protect their account."""
    server.start()
    server.rights = []
    server.provider = {"name": "Example", "origin": server.url.rstrip("/"),
                       "player_url": server.url + "api/v1/auth/oidc/player"}
    page.goto(server.url)
    expect(page.get_by_role("button", name="Link Example")).to_be_visible()
    expect(page.get_by_label("Pages")).to_have_count(0)
    page.get_by_role("button", name="Set up two-factor authentication").click()
    expect(page.get_by_text("EXAMPLE", exact=True)).to_be_visible()
    page.get_by_label("Ferrex password").fill("right")
    page.get_by_label("Six-digit authenticator code").fill("012345")
    page.get_by_role("button", name="Verify and turn on").click()
    expect(page.get_by_text("ONE-TIME-CODE")).to_be_visible()
    expect(page.get_by_text("EXAMPLE", exact=True)).to_have_count(0)
    # A copy result must never move the button that discards the only copy.
    finished = page.get_by_role("button", name="I’ve saved my codes")
    copy = page.get_by_role("button", name="Copy all codes")
    copy.focus()
    before = finished.bounding_box()
    copy.press("Enter")
    receipt = page.locator(".toast")
    expect(receipt).to_be_visible()
    expect(copy).to_be_focused()
    assert finished.bounding_box() == before
    receipt.get_by_role("button", name="Dismiss").click()
    expect(receipt).to_have_count(0)
    assert finished.bounding_box() == before
    # An inadvertent change of page must not destroy the only copy.
    page.evaluate("location.hash = 'people'")
    expect(page).to_have_url(server.url + "#security")
    expect(page.get_by_text("ONE-TIME-CODE")).to_be_visible()
    page.get_by_role("button", name="I’ve saved my codes").click()
    expect(page.get_by_text("ONE-TIME-CODE")).to_have_count(0)
    expect(page.get_by_role("button", name="Continue with Example")).to_be_visible()
    expect(page.get_by_role("link", name="Get a player sign-in code")).to_have_attribute(
        "href", server.provider["player_url"])
    page.get_by_label("Name").fill("anna")
    page.get_by_label("Password").fill("right")
    page.get_by_role("button", name="Sign in", exact=True).click()
    factor = page.get_by_label("Authenticator or recovery code")
    expect(factor).to_be_focused()
    expect(page.get_by_label("Password")).to_have_count(0)
    factor.fill("999999")
    factor.press("Enter")
    expect(page.locator(".form-guidance").filter(has_text="fresh code")).to_be_visible()
    expect(factor).to_be_focused()
    expect(factor).to_have_value("")
    factor.fill("ONE-TIME-CODE")
    factor.press("Enter")
    expect(page.get_by_role("button", name="Replace recovery codes")).to_be_visible()
    expect(page.get_by_role("button", name="Back to console")).to_have_count(0)

    def confirm(command):
        page.get_by_label("Ferrex password").fill("right")
        page.get_by_label("Authenticator or recovery code").fill("123456")
        page.get_by_role("button", name=command, exact=True).click()

    page.get_by_role("button", name="Replace recovery codes").click()
    confirm("Replace recovery codes")
    expect(page.get_by_text("REPLACEMENT", exact=True)).to_be_visible()
    page.get_by_role("button", name="I’ve saved my codes").click()
    page.get_by_role("button", name="Link Example").click()
    expect(page.get_by_text("anna-at-provider", exact=True)).to_be_visible()
    confirm("Link this identity")
    expect(page.get_by_role("button", name="Unlink identity")).to_be_visible()
    page.get_by_role("button", name="Sign out").click()
    page.get_by_role("button", name="Continue with Example").click()
    # An already verified provider login goes straight to the account.
    expect(page.get_by_label("Authenticator or recovery code")).to_have_count(0)
    page.get_by_role("button", name="Unlink identity").click()
    confirm("Unlink this identity")
    expect(page.get_by_role("heading", name="Sign in")).to_be_visible()
    assert server.factor and not server.linked and not server.signed_in

    # People with a console can come back to it after visiting their account.
    server.start()
    page.goto(server.url)
    page.get_by_role("button", name="Account security").click()
    page.get_by_role("button", name="Back to console").click()
    expect(page.get_by_label("Pages")).to_be_visible()


def main(console, samples, pictures, artwork=None):
    pictures.mkdir(parents=True, exist_ok=True)
    expect.set_options(timeout=PATIENCE)
    server = Server(console, samples, artwork)
    threading.Thread(target=server.serve_forever, daemon=True).start()
    small = {"viewport": {"width": 1280, "height": 800}}
    usual = {"viewport": USUAL, "timezone_id": "Europe/Berlin"}
    large_text = {"viewport": LARGE_TEXT}
    parts = [(first_day, large_text), (account_security, {"viewport": PHONE})]
    pages = (visit, libraries, live_tv, sources, friends, playback_markers, decide, everywhere,
             connect, beside, account_colours)
    parts += [(part, usual) for part in pages]
    parts += [(by_keyboard, large_text)]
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
    seen = f"for {len(Album.rings)} kinds of controls, and in Chromium only"
    print(f"Whether one shows that it has the keyboard was looked at {seen}.")
    assert not failed, failed


if __name__ == "__main__":
    main(*map(Path, sys.argv[1:]))
