"""A provider with films and series, as somebody could resell them.

One login has a handful of titles, whose files lie in /srv/provider. Another
one has a catalogue that nobody could ever watch.
"""

import json
import sys
import threading
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
from urllib.parse import parse_qs, urlparse

SHELF = json.load(open(sys.argv[1]))
FILES = Path("/srv/provider")
# The password of each login, and the streams that it allows at once.
LOGINS = {
    "reseller": ("Panel-Key-of-the-reseller", 3),
    "everything": ("Panel-Key-for-everything", 1),
}
MANY = 100_000
SHELVES = 40


def sections(*wanted):
    return [
        {"category_id": key, "category_name": name, "parent_id": 0}
        for key, name in SHELF["sections"].items()
        if key in wanted
    ]


def film(key, name, section, tmdb=""):
    # The numbers are strings here and there, as with the real ones.
    return {
        "num": key,
        "name": name,
        "stream_type": "movie",
        "stream_id": key,
        "stream_icon": "",
        "rating": "7",
        "rating_5based": 3.5,
        "added": "1700000000",
        "category_id": section,
        "container_extension": "mkv",
        "tmdb": str(tmdb),
        "custom_sid": "",
        "direct_source": "",
    }


def everything():
    return [
        film(
            1_000_000 + one,
            f"Film No. {one} ({1950 + one % 70})",
            str(100 + one % SHELVES),
        )
        for one in range(MANY)
    ]


EVERYTHING = {
    "get_vod_categories": [
        {
            "category_id": str(100 + one),
            "category_name": f"Shelf {one}",
            "parent_id": 0,
        }
        for one in range(SHELVES)
    ],
    "get_vod_streams": everything(),
}


def films():
    return [
        film(int(key), one["name"], one["section"], one["id"])
        for key, one in SHELF["panel"]["films"].items()
    ]


def seconds(key):
    beside = FILES / f"{key}.seconds"
    return int(beside.read_text()) if beside.exists() else 0


def length(key):
    whole = seconds(key)
    return {
        "duration_secs": whole,
        "duration": f"00:{whole // 60:02}:{whole % 60:02}",
        "bitrate": 0,
        "video": {},
        "audio": {},
    }


def about_film(key):
    one = SHELF["panel"]["films"][key]
    return {
        "info": {"name": one["name"], "tmdb_id": one["id"]} | length(key),
        "movie_data": film(int(key), one["name"], one["section"], one["id"]),
    }


def series():
    return [
        {
            "num": int(key),
            "name": one["name"],
            "series_id": int(key),
            "cover": "",
            "plot": "",
            "cast": "",
            "director": "",
            "genre": "",
            "releaseDate": "",
            "last_modified": "1700000000",
            "rating": "7",
            "category_id": one["section"],
            "tmdb": str(one["id"]),
        }
        for key, one in SHELF["panel"]["series"].items()
    ]


def about_series(key):
    one = SHELF["panel"]["series"][key]
    episodes = [
        {
            "id": key,
            "episode_num": number,
            "title": f"{one['name']} - S01E{number:02} - Part {number}",
            "container_extension": "mkv",
            "info": length(key),
            "season": 1,
            "added": "1700000000",
            "direct_source": "",
        }
        for key, number in one["episodes"].items()
    ]
    return {
        "seasons": [],
        "info": {"name": one["name"], "tmdb": str(one["id"])},
        "episodes": {"1": episodes},
    }


def answer(user, action, word):
    if user == "everything":
        return EVERYTHING.get(action, [])
    match action:
        case "get_live_categories":
            return [
                {"category_id": "9", "category_name": "News", "parent_id": 0}
            ]
        case "get_vod_categories":
            return sections("1", "2")
        case "get_vod_streams":
            return films()
        case "get_vod_info":
            return about_film(word("vod_id"))
        case "get_series_categories":
            return sections("3")
        case "get_series":
            return series()
        case "get_series_info":
            return about_series(word("series_id"))
    return []


class Streams:
    """Those that run now, and the most that ever did at once."""

    def __init__(self):
        self.lock = threading.Lock()
        self.running = 0
        self.most = 0

    def __enter__(self):
        with self.lock:
            self.running += 1
            self.most = max(self.most, self.running)

    def __exit__(self, *_):
        with self.lock:
            self.running -= 1


STREAMS = {name: Streams() for name in LOGINS}


class Panel(BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"

    def says(self, said, code=200):
        body = json.dumps(said).encode()
        self.send_response(code)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        if self.command != "HEAD":
            self.wfile.write(body)

    def do_HEAD(self):
        self.do_GET()

    def do_GET(self):
        address = urlparse(self.path)
        match address.path.strip("/").split("/"):
            case ["player_api.php"]:
                self.lists(parse_qs(address.query))
            case ["streams", user]:
                one = STREAMS[user]
                self.says({"running": one.running, "most": one.most})
            case ["movie" | "series", user, password, file]:
                if LOGINS.get(user, (None,))[0] != password:
                    return self.says({"error": "Forbidden"}, 403)
                self.sends(user, FILES / file)
            case _:
                self.says({"error": "Not found"}, 404)

    def lists(self, query):
        def word(name):
            return query.get(name, [""])[0]

        user = word("username")
        password, streams = LOGINS.get(user, (None, 0))
        if password is None or word("password") != password:
            return self.says({"user_info": {"auth": 0}})
        action = word("action")
        if action:
            try:
                return self.says(answer(user, action, word))
            except KeyError:
                return self.says([])
        self.says(
            {
                "user_info": {
                    "username": user,
                    "password": password,
                    "message": "",
                    "auth": 1,
                    "status": "Active",
                    "exp_date": "4102444800",
                    "is_trial": "0",
                    "active_cons": str(STREAMS[user].running),
                    "created_at": "1700000000",
                    "max_connections": str(streams),
                    "allowed_output_formats": ["m3u8", "ts"],
                },
                "server_info": {
                    "url": "world",
                    "port": sys.argv[2],
                    "https_port": "",
                    "server_protocol": "http",
                    "timezone": "UTC",
                },
            }
        )

    def sends(self, user, path):
        if not path.is_file():
            return self.says({"error": "Not found"}, 404)
        size = path.stat().st_size
        first, last = 0, size - 1
        wanted = self.headers.get("Range", "")
        if wanted.startswith("bytes="):
            begin, end = wanted[len("bytes="):].split("-")[:2]
            first = int(begin) if begin else size - int(end)
            last = min(int(end), last) if begin and end else last
            if first >= size:
                self.send_response(416)
                self.send_header("Content-Range", f"bytes */{size}")
                self.send_header("Content-Length", "0")
                return self.end_headers()
            self.send_response(206)
            self.send_header("Content-Range", f"bytes {first}-{last}/{size}")
        else:
            self.send_response(200)
        self.send_header("Content-Type", "video/x-matroska")
        self.send_header("Content-Length", str(last - first + 1))
        self.send_header("Accept-Ranges", "bytes")
        self.end_headers()
        if self.command == "HEAD":
            return
        with STREAMS[user], path.open("rb") as file:
            file.seek(first)
            left = last - first + 1
            try:
                while left > 0 and (part := file.read(min(left, 1 << 16))):
                    self.wfile.write(part)
                    left -= len(part)
            except ConnectionError:
                self.close_connection = True


ThreadingHTTPServer(("", int(sys.argv[2])), Panel).serve_forever()
