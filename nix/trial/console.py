# Looking after the server over its API, as the console in a browser does.
# What follows this file in a trial can use all of it.

import itertools
import json
import re
import shlex

API = "http://127.0.0.1:3000/api/v1"
PASSWORD = "a long Password 4 trials"
# It lies outside the libraries, so that no scan asks for its title.
FILM = "/srv/shelf/film.mkv"
# This television plays the picture as it is, but the sound has to be converted.
TELEVISION = {
    "device": {
        "players": [
            {
                "name": "player",
                "containers": ["matroska", "mp4"],
                "video": [
                    {"codec": "h264", "max_width": 1920, "max_height": 1080}
                ],
                "audio": [{"codec": "aac", "max_channels": 6}],
                "stream": {
                    "video": ["h264"],
                    "audio": ["aac"],
                    "adaptive": True,
                },
            }
        ],
        "screen": {"width": 1920, "height": 1080},
        "audio_channels": 2,
    }
}


def owner():
    """Who looks after this server. Another household is that of a friend."""
    return "ben" if machine.name == "friend" else "anna"


def answer(method, path, body=None, jar=None, at=None):
    """Asks the server, as a browser does that has it open at this address.
    Returns the status and the text."""
    jar = jar or f"/tmp/{owner()}"
    sent = "" if body is None else f"--json {shlex.quote(json.dumps(body))}"
    host = f"-H 'Host: {at}'" if at else ""
    said = machine.succeed(
        f"curl -sS -X {method} -b {jar} -c {jar} -H 'x-ferrex-console: 1' "
        f"-w '\\n%{{http_code}}' {host} {sent} '{API}{path}'"
    )
    text, code = said.rsplit("\n", 1)
    return int(code), text


def ask(method, path, body=None, wanted=range(200, 300), jar=None, at=None):
    """Asks the server and returns what it says."""
    code, text = answer(method, path, body, jar, at)
    assert code in wanted, f"{method} {path}: {code} {text}"
    return json.loads(text).get("data") if text.strip() else None


def why_not(method, path, body=None):
    """Asks the server for something that it refuses, and returns why."""
    code, text = answer(method, path, body)
    assert code == 422, f"{method} {path}: {code} {text}"
    return json.loads(text)["error"]["message"]


def sign_in(name, at=None):
    login = {"username": name, "password": PASSWORD}
    jar = f"/tmp/{name}"
    return ask("POST", "/auth/browser/login", login, jar=jar, at=at)


def setting(key):
    sections = ask("GET", "/admin/settings")["sections"]
    every = [one for section in sections for one in section["settings"]]
    return next(one for one in every if one["key"] == key)


def a_library(name, **other):
    """One as somebody wants it, with the folder of its name."""
    return {
        "name": name,
        "kind": name.lower(),
        "folders": [f"/srv/media/{name.lower()}"],
        "on": True,
        "watches": False,
        "regular": True,
        "every_minutes": 60,
    } | other


def add_library(name, **other):
    ask("POST", "/admin/libraries", a_library(name, **other))


def database(words):
    said = machine.succeed(
        f"sudo -u postgres psql -d ferrex -qtAc {shlex.quote(words)}"
    )
    return said.strip()


def add_film(library, seconds=20):
    """Makes a film and puts it into the library, as if it had a title."""
    machine.succeed(
        f"mkdir -p $(dirname {FILM})",
        f"ffmpeg -v error -f lavfi -i testsrc2=s=640x360:r=24:d={seconds} "
        f"-f lavfi -i sine=f=440:b=4:r=48000:d={seconds} -c:v libx264 "
        f"-preset veryfast -g 48 -c:a ac3 -ac 6 {FILM}",
    )
    return database(
        "INSERT INTO ferrex.media_files (id, library_id, media_id, "
        "media_type, file_path, filename, file_size) VALUES "
        f"(gen_random_uuid(), '{library}', gen_random_uuid(), 'movie', "
        f"'{FILM}', 'film.mkv', 1) RETURNING id"
    )


def play(film):
    """Opens the film on the television. Returns what asks for a piece of
    it, and tells how the server answers."""
    # A player shows this and not somebody's sign-in.
    ticket = ask("GET", f"/stream/{film}/ticket")["access_token"]

    def get(address):
        place = shlex.quote(f"{API}/stream/{film}{address}")
        shown = shlex.quote(f"Authorization: Bearer {ticket}")
        how = "curl -sS -o /tmp/piece -w '%{http_code}'"
        return int(machine.succeed(f"{how} -H {shown} {place}"))

    def addresses():
        text = machine.succeed("cat /tmp/piece")
        lines = [line for line in text.splitlines() if line.startswith("?")]
        return re.findall('URI="([^"]*)"', text) + lines

    main = ask("POST", f"/stream/{film}/playback", TELEVISION)["stream"]

    def piece(which=0):
        address = main
        # The first playlist is that of the sound, the second of the picture.
        for one in (1, which):
            code = get(address)
            if code != 200:
                return code
            address = addresses()[one]
        return get(address)

    return piece


def is_up():
    machine.wait_for_unit("ferrex-server.service")
    machine.wait_until_succeeds(f"curl -fsS {API}/setup/status", timeout=180)


def setup_code():
    secrets = "/var/lib/ferrex/secrets.env"
    code = f"sed -n 's/^FERREX_SETUP_TOKEN=//p' {secrets}"
    return machine.succeed(code).strip()


def first_account():
    """Somebody looks after the server. For that they need the setup code."""
    claim = ask("POST", "/setup/claim/start", {"device_name": "Trial"})
    given = {"claim_code": claim["claim_code"]}
    claim = ask("POST", "/setup/claim/confirm", given)
    account = {
        "username": owner(),
        "display_name": owner().title(),
        "password": PASSWORD,
        "setup_token": "NOT-THE-CODE",
        "claim_token": claim["claim_token"],
    }
    ask("POST", "/setup/admin", account, range(400, 500))
    ask("POST", "/setup/admin", {**account, "setup_token": setup_code()})
    assert sign_in(owner())["access"]["everything"]


visits = itertools.count(1)


def visit(part, *words):
    """Does something in a browser, where laptop.nix put one. Returns what
    that says in the end."""
    try:
        return machine.succeed(shlex.join(["visit", part, *words])).strip()
    finally:
        # The pictures lie in the order in which they were made.
        place = f"pictures/{next(visits):02}"
        machine.copy_from_vm(f"/tmp/pictures/{part}", place)
