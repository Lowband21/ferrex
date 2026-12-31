# Two households, and what lies between them.
#
# Anna and Ben each look after a server. Ben shares his films with her, and
# somebody runs Dispatcharr on what a provider has, which Anna may use too.
# Dora has an account at Anna's house, and watches all of it with that.
# `shelf.json` says who has what.

import base64
import contextlib
import time
import uuid

GENERAL, SHERLOCK, STEAMBOAT, METROPOLIS, NOSFERATU = 961, 992, 25768, 19, 653
FILMS = "/srv/media/films"
EPISODE = "/srv/media/series/Les Vampires (1915)/Season 1/Les Vampires S01E{:02}.mkv"
NAMES = {
    one["id"]: f"{one['title']} ({one['year']})" for one in SHELF["films"]
}
# Dispatcharr as whoever runs it uses it, and what Anna has got from them.
DISPATCHARR = "http://localhost:9191"
RUNS_IT = {"username": "olive", "password": "a-long-Password-4-trials"}
OLIVE = {
    "kind": "xtream",
    "name": "Aunt Olive",
    "address": "http://world:9191",
    "user": "anna",
    "password": "Key-of-Anna-at-Olives",
}
# The provider itself, with a login for far too much.
EVERYTHING = {
    "kind": "xtream",
    "name": "Everything",
    "address": "http://world:8200",
    "user": "everything",
    "password": "Panel-Key-for-everything",
}
# Every device has a key of its own. These are examples of RFC 8032.
KEYS = [
    "d75a980182b10ab7d54bfed3c964073a0ee172f3daa62325af021a68f707511a",
    "3d4017c3e843895a92b70aa74d1b7ebc9c982ccf2ec4968cc0cd55f12af4660c",
    "fc51cd8e6218a1a38da47ed00230f0580816ed13ba3303ac5deb911548908025",
]
PHONE = {
    "device": {
        "players": [
            {
                "name": "player",
                "containers": ["matroska", "mp4"],
                "video": [
                    {"codec": "h264", "max_width": 1920, "max_height": 1080}
                ],
                "audio": [
                    {"codec": "ac3", "max_channels": 6},
                    {"codec": "aac", "max_channels": 2},
                ],
            }
        ],
        "screen": {"width": 1920, "height": 1080},
        "audio_channels": 2,
    }
}


@contextlib.contextmanager
def at(house):
    """What follows happens at this house."""
    global machine
    before, machine = machine, house
    try:
        yield
    finally:
        machine = before


def until(what, look, wanted=None, patience=120):
    """Waits until a look finds this, or anything at all."""
    start = time.monotonic()
    while True:
        found = look()
        if found if wanted is None else found == wanted:
            print(f"TRIAL {what}: {time.monotonic() - start:.0f} s")
            return found
        took = time.monotonic() - start
        assert took < patience, f"{what}: {found} after {took:.0f} s"
        machine.sleep(1)


def seconds(what, does):
    """What came of something, and that nobody had to wait for it."""
    start = time.monotonic()
    done = does()
    took = time.monotonic() - start
    print(f"TRIAL {what}: {took:.2f} s")
    return done, took


def video(where, path, length, tone):
    """A film with six channels of sound, which only the phone can play. It
    has six megabits a second all the time, as one with real pictures would."""
    where.succeed(
        f"mkdir -p {shlex.quote(path.rpartition('/')[0])}",
        f"ffmpeg -v error -f lavfi -i testsrc2=s=1280x720:r=24:d={length} "
        f"-f lavfi -i sine=f={tone}:b=4:r=48000:d={length} -c:v libx264 "
        "-preset ultrafast -g 48 -b:v 6M -minrate 6M -maxrate 6M -bufsize 6M "
        "-x264-params nal-hrd=cbr -c:a ac3 -ac 6 "
        f"{shlex.quote(path)}",
    )


def lies(where, film, length, tone):
    name = NAMES[film]
    video(where, f"{FILMS}/{name}/{name}.mkv", length, tone)


def checksum(where, path):
    return where.succeed(f"sha256sum {shlex.quote(path)}").split()[0]


def rows(words):
    return [tuple(row.split("|")) for row in database(words).splitlines()]


def films():
    """Every film that people see here, and who has the file that plays."""
    return rows(
        "SELECT film.title, coalesce(origin.name, 'here') "
        "FROM ferrex.movie_references film "
        "JOIN ferrex.media_files file ON file.id = film.file_id "
        "LEFT JOIN ferrex.origins origin ON origin.id = file.origin_id "
        "WHERE file.is_available AND file.tombstoned_at IS NULL ORDER BY 1"
    )


def episodes():
    return rows(
        "SELECT episode.episode_number, coalesce(origin.name, 'here') "
        "FROM ferrex.episode_references episode "
        "JOIN ferrex.media_files file ON file.id = episode.file_id "
        "LEFT JOIN ferrex.origins origin ON origin.id = file.origin_id "
        "WHERE file.is_available AND file.tombstoned_at IS NULL ORDER BY 1"
    )


def film(number):
    """The film, and the file that apps ask for."""
    [ids] = rows(
        "SELECT id, file_id FROM ferrex.movie_references "
        f"WHERE tmdb_id = {number}"
    )
    return ids


def episode(number):
    [ids] = rows(
        "SELECT id, file_id FROM ferrex.episode_references "
        f"WHERE episode_number = {number}"
    )
    return ids


def libraries():
    return {
        one["name"]: one["id"] for one in ask("GET", "/admin/libraries")["all"]
    }


def add_person(name):
    roles = ask("GET", "/admin/people")["roles"]
    user = next(role["id"] for role in roles if role["name"] == "user")
    person = {
        "username": name,
        "name": name.title(),
        "password": PASSWORD,
        "roles": [user],
        "libraries": None,
        "active": True,
    }
    ask("POST", "/admin/people", person)
    accounts = ask("GET", "/admin/people")["accounts"]
    return next(one["id"] for one in accounts if one["username"] == name)


def source(name):
    every = ask("GET", "/admin/origins")
    return next(one for one in every if one["name"] == name)


def looked_through(name):
    """A source once a look through its catalogue has come to its end."""

    def look():
        one = source(name)
        return one.get("refresh", {}).get("ended_at") and one

    return until(f"a look through {name}", look, patience=300)


def refresh(name):
    looked_through(name)
    ask("POST", f"/admin/origins/{source(name)['id']}/refresh")
    return looked_through(name)


class App:
    """An app on a device, signed in at Anna's."""

    def __init__(self, person, name, device):
        self.device = device
        self.bearer = None
        login = {
            "username": person,
            "password": PASSWORD,
            "device_info": {
                "device_id": str(uuid.uuid4()),
                "device_name": name,
                "platform": "android",
                "app_version": "1.0.0",
                "hardware_id": None,
            },
            "remember_device": False,
            "device_public_key": base64.b64encode(
                bytes.fromhex(KEYS.pop())
            ).decode(),
            "device_key_alg": "ed25519",
        }
        signed_in = self.ask("POST", "/auth/device/login", login)
        self.bearer = signed_in["access_token"]

    def shown(self):
        return shlex.quote(f"Authorization: Bearer {self.bearer}")

    def ask(self, method, path, body=None, wanted=200):
        sent = "" if body is None else f"--json {shlex.quote(json.dumps(body))}"
        who = f"-H {self.shown()}" if self.bearer else ""
        said = machine.succeed(
            f"curl -sS -X {method} {who} -w '\\n%{{http_code}}' {sent} "
            f"'{API}{path}'"
        )
        text, code = said.rsplit("\n", 1)
        assert int(code) in (wanted, 204), f"{method} {path}: {code} {text}"
        said = json.loads(text) if text.strip() else {}
        return said if int(code) >= 400 else said.get("data")

    def plan(self, file, wanted=200, **more):
        """How to play a file, or why not. Every app gets a ticket first."""
        self.ask("GET", f"/stream/{file}/ticket")
        path = f"/stream/{file}/playback"
        return self.ask("POST", path, self.device | more, wanted)

    def refused(self, file, **more):
        return self.plan(file, 422, **more)["error"]

    def loads(self, file):
        """Reads the original from end to end. Returns its checksum."""
        return machine.succeed(
            f"curl -fsS -H {self.shown()} {API}/stream/{file} | sha256sum"
        ).split()[0]

    def slowly(self, file):
        """Begins to read it no faster than somebody watches. The file /tmp/end
        says how that ended."""
        machine.succeed(
            "rm -f /tmp/end",
            f"(curl -fsS --limit-rate 700k -H {self.shown()} "
            f"{API}/stream/{file} && echo 0 >/tmp/end || echo $? >/tmp/end) "
            ">/dev/null 2>&1 &",
        )
        machine.sleep(3)

    def shows(self, file, plan, start):
        """Has a real player show a converted film from there on. Returns the
        codecs that it got."""
        address = shlex.quote(f"{API}/stream/{file}{plan['stream']}")
        machine.succeed(
            f"ffmpeg -v error -y -headers {self.shown()} -ss {start} "
            f"-i {address} -t 4 -c copy /tmp/shown.mkv"
        )
        codecs = "ffprobe -v error -show_entries stream=codec_name -of csv=p=0"
        return machine.succeed(f"{codecs} /tmp/shown.mkv").split()

    def stops_at(self, title, position, length, kind="Movie"):
        place = {
            "media_id": title,
            "media_type": kind,
            "position": position,
            "duration": length,
        }
        self.ask("POST", "/watch/progress", place)

    def goes_on(self, title):
        """Where Continue Watching has a title, or nothing."""
        every = self.ask("GET", "/watch/continue")
        mine = [one["position"] for one in every if one["media_id"] == title]
        if not mine:
            print(f"TRIAL Continue Watching has {every}, and not {title}")
        return next(iter(mine), None)


def plays(plan):
    """Who has the file that plays."""
    return next(
        (one["name"] for one in plan.get("sources", []) if one["plays"]), None
    )


def connected(app, start, wanted):
    """Follows Connections from a film to whoever made it, and from each of
    them to their other work, until that shows the film."""
    path = "/discovery/connections"
    question = {"source": {"work": {"Movie": start}}}
    about = app.ask("POST", path, question)
    groups = about.get("groups") or []
    ways = [*about["actions"], *(way for one in groups for way in one["items"])]
    for way in ways:
        if way.get("request"):
            there = app.ask("POST", path, way["request"])
            if wanted in json.dumps(there):
                return True
    return False


def dispatcharr(method, path, body=None, token=None):
    sent = "" if body is None else f"--json {shlex.quote(json.dumps(body))}"
    who = f"-H 'Authorization: Bearer {token}'" if token else ""
    said = world.succeed(
        f"curl -sS --fail-with-body -X {method} {who} {sent} "
        f"'{DISPATCHARR}{path}'"
    )
    return json.loads(said) if said.strip() else None


start_all()

with subtest("Everybody has a few films"):
    lies(machine, GENERAL, 60, 440)
    lies(machine, METROPOLIS, 50, 220)
    lies(friend, SHERLOCK, 60, 330)
    lies(friend, GENERAL, 60, 440)
    video(machine, EPISODE.format(1), 30, 501)
    video(machine, EPISODE.format(2), 30, 502)
    video(friend, EPISODE.format(5), 30, 505)
    # This cut of Metropolis is longer than Anna's.
    for key, length in {11: 60, 12: 90, 13: 60, 33: 30, 34: 30}.items():
        video(world, f"/srv/provider/{key}.mkv", length, 600 + key)
        world.succeed(f"echo {length} > /srv/provider/{key}.seconds")
    general, metropolis = [
        ("The General", "here"),
        ("Metropolis", "here"),
    ]
    for house, theirs, parts in [
        (machine, [metropolis, general], ["1", "2"]),
        (friend, [("Sherlock Jr.", "here"), general], ["5"]),
    ]:
        with at(house):
            is_up()
            first_account()
            add_library("Films", regular=False)
            add_library("Series", regular=False)
            until(f"the films of {owner()}", films, theirs)
            here = [(part, "here") for part in parts]
            until(f"the series of {owner()}", episodes, here)
    dora, tim = add_person("dora"), add_person("tim")
    phone = App("dora", "Dora's phone", PHONE)
    television = App("dora", "Television", TELEVISION)
    tablet = App("tim", "Tim's tablet", PHONE)

with subtest("Somebody runs Dispatcharr on what a provider has"):
    begin = "/api/accounts/initialize-superuser/"
    world.wait_for_unit("podman-dispatcharr.service", timeout=1200)
    world.wait_until_succeeds(
        f"curl -fsS --json {shlex.quote(json.dumps(RUNS_IT))} "
        f"{DISPATCHARR}{begin} | grep true",
        timeout=900,
    )
    token = dispatcharr("POST", "/api/accounts/token/", RUNS_IT)["access"]
    provider = {
        "name": "Provider",
        "account_type": "XC",
        "server_url": "http://localhost:8200",
        "username": "reseller",
        "password": "Panel-Key-of-the-reseller",
        "max_streams": 3,
        "is_active": True,
        "enable_vod": True,
        "refresh_interval": 0,
    }
    provider = dispatcharr("POST", "/api/m3u/accounts/", provider, token)
    look = f"/api/m3u/accounts/{provider['id']}/refresh-vod/"
    dispatcharr("POST", look, {}, token)

    def listed(kind):
        path = f"/api/vod/{kind}/?page_size=10"
        return dispatcharr("GET", path, token=token)["count"]

    until("films in Dispatcharr", lambda: listed("movies"), 3, 300)
    until("series in Dispatcharr", lambda: listed("series"), 1, 300)
    client = {
        "username": OLIVE["user"],
        "password": "another-long-Password",
        "user_level": 1,
        "stream_limit": 2,
        "custom_properties": {"xc_password": OLIVE["password"]},
    }
    dispatcharr("POST", "/api/accounts/users/", client, token)

with subtest("To connect it changes nothing, and rules take titles in"):
    account = ask("POST", "/admin/origins/try", OLIVE)
    assert account["allowed_streams"] == 2, account
    wrong = OLIVE | {"password": "Not-the-key"}
    ask("POST", "/admin/origins/try", wrong, range(400, 500))
    ask("POST", "/admin/origins", OLIVE)
    olive = looked_through("Aunt Olive")
    assert olive["titles"]["films"] == 3, olive
    assert films() == [metropolis, general]
    path = f"/admin/origins/{olive['id']}"
    sections = {
        one["name"]: one["key"] for one in ask("GET", f"{path}/sections")
    }
    here = libraries()
    # Nosferatu is in another section, and waits until somebody picks it.
    rules = [
        {
            "series": False,
            "library": here["Films"],
            "sections": [sections["Comedies"]],
        },
        {"series": True, "library": here["Series"]},
    ]
    preview = ask("POST", f"{path}/rules/preview", rules)
    assert (preview["taken"], preview["doubtful"]) == (2, 0), preview
    ask("PUT", f"{path}/rules", rules)
    steamboat = ("Steamboat Bill, Jr.", "Aunt Olive")
    until("the comedies", films, [metropolis, steamboat, general])
    from_olive = [("3", "Aunt Olive"), ("4", "Aunt Olive")]
    until("the series", episodes, [("1", "here"), ("2", "here"), *from_olive])
    for title in ["Nosferatu", "Metropolis"]:
        [offer] = ask("GET", f"{path}/offers?words={title}")
        ask("PUT", f"{path}/offers/{offer['id']}", {"take": True})
    nosferatu = ("Nosferatu", "Aunt Olive")
    # Metropolis is there once, and Anna's file plays as before.
    until(
        "what somebody picked",
        films,
        [metropolis, nosferatu, steamboat, general],
    )

with subtest("Ben shares his films, and both owners see the same digits"):
    with at(friend):
        theirs = libraries()
        wanted = {
            "name": "For Anna",
            "own_name": "Ben's films",
            "limits": {"streams": 1},
            "content": {"libraries": list(theirs.values())},
        }
        invited = ask("POST", "/admin/shares", wanted)
    share = f"/admin/shares/{invited['share']['id']}"
    invitation = {"link": invited["link"], "own_name": "Anna's house"}
    asking = ask("POST", "/admin/origins/accept", invitation)
    with at(friend):
        [asked] = ask("GET", "/admin/shares")
        assert asked["stage"] == "asked", asked
        assert asked["code"] == asking["code"], (asked, asking)
        assert asked["caller_name"] == "Anna's house", asked
    waits = refresh("Ben's films")
    assert waits["trouble"]["code"] == "source-waiting", waits
    with at(friend):
        ask("POST", f"{share}/agree")
    ben = refresh("Ben's films")
    assert (ben.get("trouble"), ben["titles"]["films"]) == (None, 2), ben
    # They get a library of their own, which needs no folder.
    add_library("Borrowed", kind="films", folders=[], regular=False)
    here = libraries()
    rules = [
        {"series": False, "library": here["Borrowed"]},
        {"series": True, "library": here["Series"]},
    ]
    ask("PUT", f"/admin/origins/{ben['id']}/rules", rules)
    sherlock = ("Sherlock Jr.", "Ben's films")
    every = [metropolis, nosferatu, sherlock, steamboat, general]
    until("what Ben shares", films, every)
    until("his part of the series", lambda: len(episodes()), 5)

with subtest("Dora finds a film of Ben's through whoever made another one"):
    begun, _ = film(GENERAL)
    title, file = film(SHERLOCK)
    until("Connections", lambda: connected(phone, begun, title))
    found = phone.ask("POST", "/search", {"text": "Sherlock"})
    assert title in json.dumps(found), found

with subtest("She begins on her phone and goes on at the television"):
    plan = phone.plan(file)
    assert plan["method"] == "original", plan
    source_of_it = {"label": "Source", "value": "Ben's films"}
    assert source_of_it in plan["details"], plan
    name = NAMES[SHERLOCK]
    original = checksum(friend, f"{FILMS}/{name}/{name}.mkv")
    assert phone.loads(file) == original
    phone.stops_at(title, 25, 60)
    plan = television.plan(file, position=25)
    assert plan["method"] == "audio_converted", plan
    assert television.shows(file, plan, 25) == ["h264", "aac"]
    television.stops_at(title, 35, 60)
    with at(friend):
        used = ask("GET", f"{share}/use")
        assert [one["title"] for one in used["plays"]] == ["Sherlock Jr."]
        assert "dora" not in json.dumps(used).lower(), used

with subtest("Another day she goes on with her ordinary account"):
    machine.succeed("systemctl restart ferrex-server")
    is_up()
    assert television.goes_on(title) == 35
    plan = television.plan(file, position=35)
    assert television.shows(file, plan, 35) == ["h264", "aac"]

with subtest("A series goes on from one source to the next"):
    where = ["here", "here", "Aunt Olive", "Aunt Olive", "Ben's films"]
    assert episodes() == [(str(n), who) for n, who in enumerate(where, 1)]
    files = {
        1: (machine, EPISODE.format(1)),
        2: (machine, EPISODE.format(2)),
        3: (world, "/srv/provider/33.mkv"),
        4: (world, "/srv/provider/34.mkv"),
        5: (friend, EPISODE.format(5)),
    }
    for number, (house, path) in files.items():
        part, plays_it = episode(number)
        if number > 1:
            # It is next by itself.
            assert television.goes_on(part) is not None, number
        phone.plan(plays_it)
        assert phone.loads(plays_it) == checksum(house, path), number
        television.stops_at(part, 30, 30, "Episode")

with subtest("Another cut is a choice, with a place of its own"):
    title, file = film(METROPOLIS)
    television.stops_at(title, 20, 50)
    plan = television.plan(file)
    assert plays(plan) == "This server", plan
    [longer] = [
        one["file"] for one in plan["sources"] if one["name"] == "Aunt Olive"
    ]
    plan = television.plan(file, pick=longer)
    assert (plays(plan), plan["starts_at"]) == ("Aunt Olive", 0), plan
    cuts = [one["cut"] for one in plan["sources"]]
    assert len(set(cuts)) == 2, cuts
    # Anna's ends before that.
    assert television.shows(file, plan, 70) == ["h264", "aac"]
    television.stops_at(title, 75, 90)
    # With others she sees what they see.
    plan = phone.plan(file, together=True)
    assert plays(plan) == "This server", plan
    [own] = [
        one["file"] for one in plan["sources"] if one["name"] == "This server"
    ]
    plan = television.plan(file, pick=own)
    assert (plays(plan), plan["starts_at"]) == ("This server", 20), plan

with subtest("When Anna's disk is away, Ben has the same film"):
    name = NAMES[GENERAL]
    _, file = film(GENERAL)
    assert plays(phone.plan(file)) == "This server"
    lost = shlex.quote(f"{FILMS}/{name}/{name}.mkv")
    machine.succeed(f"mv {lost} /srv/lost.mkv")
    plan = phone.plan(file)
    assert plan["note"] == "Plays from Ben's films", plan
    copy = checksum(friend, f"{FILMS}/{name}/{name}.mkv")
    assert phone.loads(file) == copy
    machine.succeed(f"mv /srv/lost.mkv {lost}")
    assert plays(phone.plan(file)) == "This server"

with subtest("Anna shares in return, and only what is hers"):
    here = libraries()
    wanted = {
        "name": "For Ben",
        "own_name": "Anna's films",
        "limits": {"streams": 2},
        "content": {"libraries": [here["Films"], here["Borrowed"]]},
    }
    back = ask("POST", "/admin/shares", wanted)
    with at(friend):
        invitation = {"link": back["link"], "own_name": "Ben's house"}
        ask("POST", "/admin/origins/accept", invitation)
    ask("POST", f"/admin/shares/{back['share']['id']}/agree")
    with at(friend):
        anna = refresh("Anna's films")
        # Neither his own film nor one of Aunt Olive's comes along.
        assert anna["titles"]["films"] == 2, anna
        rules = [{"series": False, "library": libraries()["Films"]}]
        ask("PUT", f"/admin/origins/{anna['id']}/rules", rules)
        theirs = [("Metropolis", "Anna's films"), ("Sherlock Jr.", "here")]
        until("what Anna shares", films, [*theirs, general])

with subtest("Limits hold on both sides"):
    title, file = film(SHERLOCK)
    phone.plan(file)
    phone.slowly(file)
    assert "Every stream that Ben's films allows" in tablet.refused(file)
    # Whoever watches already may jump, and keeps the only stream.
    phone.plan(file, position=30)
    machine.succeed("pkill curl || true")
    until("the stream is free", lambda: source("Ben's films")["streams_in_use"], 0)
    tablet.plan(file)
    audience = f"/admin/origins/{ben['id']}/audience"
    ask("PUT", audience, {"viewers": [dora]})
    assert "may not watch from Ben's films" in tablet.refused(file)
    phone.plan(file)
    ask("PUT", audience, {"viewers": None})

with subtest("Ben's house is cut off, and nobody at Anna's waits for it"):
    phone.plan(file)
    friend.block()
    # Her app asks again once nothing comes.
    machine.fail(
        f"curl -fsS -o /dev/null -H {phone.shown()} {API}/stream/{file}"
    )
    why = phone.refused(file)
    assert "Ben's films, which does not answer" in why, why
    # From now on that is known, and she soon hears it.
    why, took = seconds("a title that is away", lambda: phone.refused(file))
    assert took < 8, why
    _, own = film(METROPOLIS)
    _, took = seconds("a film of Anna's", lambda: phone.plan(own))
    assert took < 3
    _, took = seconds("Home", lambda: phone.ask("GET", "/home"))
    assert took < 3
    assert films() == every, "an outage takes nothing out of the lists"
    friend.unblock()

with subtest("Ben ends it while Dora watches"):
    until(
        "Ben's house is back",
        lambda: refresh("Ben's films").get("trouble") is None,
    )
    phone.plan(file)
    phone.slowly(file)
    with at(friend):
        ask("DELETE", share)
    ended = "cat /tmp/end 2>/dev/null || true"
    code = until("the film stops", lambda: machine.succeed(ended).strip())
    assert code != "0", "she has seen all of it"
    assert "has no access to Ben's films" in phone.refused(file)
    refresh("Ben's films")
    every.remove(sherlock)
    until("his titles leave", films, every)
    kept = (
        "SELECT count(*) FROM ferrex.user_watch_progress "
        f"WHERE media_uuid = '{title}'"
    )
    assert database(kept) == "1", "Dora's place in it is still known"

with subtest("Anna buys a copy, and Dora notices nothing"):
    title, file = film(STEAMBOAT)
    phone.stops_at(title, 40, 60)
    lies(machine, STEAMBOAT, 60, 770)
    scan = f"/admin/libraries/{libraries()['Films']}/scan"
    ask("POST", scan, {"do": "start"})
    every[every.index(steamboat)] = ("Steamboat Bill, Jr.", "here")
    until("a copy of her own", films, every)
    now, file = film(STEAMBOAT)
    assert now == title, "the film is the same one"
    assert phone.goes_on(title) == 40
    assert plays(phone.plan(file)) == "This server"
    # Dora has seen this part, as Aunt Olive had it.
    part, _ = episode(3)
    video(machine, EPISODE.format(3), 30, 503)
    scan = f"/admin/libraries/{libraries()['Series']}/scan"
    ask("POST", scan, {"do": "start"})
    until("a part of her own", lambda: dict(episodes())["3"], "here")
    assert episode(3)[0] == part, "it is the same part"
    assert part in phone.ask("GET", "/watch/state")["completed"]

with subtest("A catalogue of 100000 films keeps nobody waiting"):
    begin = time.monotonic()
    ask("POST", "/admin/origins", EVERYTHING)
    slowest = 0
    while not source("Everything").get("refresh", {}).get("ended_at"):
        start = time.monotonic()
        phone.ask("GET", "/home")
        slowest = max(slowest, time.monotonic() - start)
    took = time.monotonic() - begin
    print(f"TRIAL 100000 films: {took:.0f} s, Home {slowest:.2f} s at most")
    everything = source("Everything")
    assert everything["titles"]["films"] == 100_000, everything
    assert slowest < 3
    path = f"/admin/origins/{everything['id']}/offers?words=99999"
    found, took = seconds("a search in it", lambda: ask("GET", path))
    assert len(found) == 1 and took < 2, found
    assert films() == every, "nothing of it is in the library"
    ask("DELETE", f"/admin/origins/{everything['id']}")

with subtest("A source leaves without a trace of its login"):
    secrets = [OLIVE["password"], EVERYTHING["password"]]
    said = json.dumps(ask("GET", "/admin/origins"))
    for secret in secrets:
        assert secret not in said
        machine.fail(f"journalctl -u ferrex-server | grep -F {secret}")
        machine.fail(f"sudo -u postgres pg_dump ferrex | grep -F {secret}")
        machine.fail(f"grep -rF {secret} /var/lib/ferrex")
    ask("DELETE", f"/admin/origins/{olive['id']}")
    here = [metropolis, ("Steamboat Bill, Jr.", "here"), general]
    until("only Anna's own films are left", films, here)

for house in (machine, friend):
    house.fail("journalctl -u ferrex-server -o cat | grep -i 'panicked'")
