# Programs that bring films and series, connected in both ways.
#
# Ferrex sets the first two up itself. They are real, but only examples: it
# knows neither of them, and any program with the same interface would do. The
# third one is a script that sends messages of its own to an address that
# somebody copied. What they bring has to be looked at within 15 seconds, and
# what one of them deletes has to be gone by then.

import time

# As in default.nix.
KEY = "0123456789abcdef0123456789abcdef"
# The machine has this address in its network, but nothing answers at the port.
NOWHERE = "192.168.1.1:4000"
# What each of them brings, its service, its port, and what makes it take in a
# download.
EXAMPLES = {
    "films": ("radarr", 7878, "DownloadedMoviesScan"),
    "series": ("sonarr", 8989, "DownloadedEpisodesScan"),
}


def finder(brings, method, path, body=None):
    """Asks one of the programs, as its own pages do."""
    sent = "" if body is None else f"--json {shlex.quote(json.dumps(body))}"
    address = f"http://127.0.0.1:{EXAMPLES[brings][1]}/api/v3{path}"
    code, said = machine.execute(
        f"curl -sS --fail-with-body -X {method} "
        f"-H 'X-Api-Key: {KEY}' {sent} '{address}'"
    )
    assert code == 0, f"{brings}: {method} {path}: {said}"
    return json.loads(said) if said.strip() else None


def starts(brings):
    service, port, _ = EXAMPLES[brings]
    machine.succeed(f"systemctl start {service}")
    address = f"http://127.0.0.1:{port}/api/v3/system/status"
    ask_it = f"curl -fsS -H 'X-Api-Key: {KEY}' {address}"
    machine.wait_until_succeeds(ask_it, timeout=180)


def connected(name):
    programs = ask("GET", "/admin/connections")["programs"]
    return next(one for one in programs if one["name"] == name)


def soon(what, look, wanted):
    """Waits for as long as a message may take, until a look finds this."""
    start = time.monotonic()
    while (found := look()) != wanted:
        took = time.monotonic() - start
        assert took < 15, f"{what}: {found} after {took:.0f} s"
        machine.sleep(1)
    print(f"TRIAL {what}: {time.monotonic() - start:.0f} s")


def told_last(name, title):
    """Waits until this is what the program told of last."""
    last = {"title": title, "found": True}
    what = f"{name} tells of {title}"
    soon(what, lambda: connected(name)["heard_of"], last)


def video(path):
    folder = shlex.quote(path.rsplit("/", 1)[0])
    machine.succeed(
        f"mkdir -p {folder}",
        "ffmpeg -v error -f lavfi -i testsrc2=s=1920x1080:r=24:d=40 "
        "-f lavfi -i sine=f=440:r=48000:d=40 -c:v libx264 "
        f"-preset ultrafast -c:a aac {shlex.quote(path)}",
    )


def looks_at(title):
    """How often the scanner had to look at something with this name."""
    return int(
        database(
            "SELECT count(*) FROM ferrex.orchestrator_jobs "
            f"WHERE payload::text LIKE '%{title}%'"
        )
    )


def is_looked_at(title, before):
    soon(f"{title} is looked at", lambda: looks_at(title) > before, True)


def takes_in(brings, download, title):
    """Has the program take in a download, and waits until Ferrex looks."""
    folder = f"/srv/downloads/{download}"
    video(f"{folder}/{download}.mkv")
    machine.succeed("chmod -R a+rwX /srv/downloads")
    before = looks_at(title)
    service, _, command = EXAMPLES[brings]
    how = {"name": command, "path": folder, "importMode": "Copy"}
    finder(brings, "POST", "/command", how)
    find = f"find /srv/media/{brings} -name '*.mkv' | grep -F '{title}'"
    try:
        machine.wait_until_succeeds(find, timeout=60)
    except Exception:
        journal = f"journalctl -u {service} -o cat --no-pager"
        print(machine.succeed(f"{journal} | tail -n 60"))
        raise
    is_looked_at(title, before)


def known_titles():
    """The numbers that programs have told of titles."""
    numbers = "unnest(ARRAY[tmdb_id, tvdb_id])"
    return set(
        database(f"SELECT {numbers} FROM ferrex.match_hints").split()
    )


first_account()

with subtest("Two programs have a folder that is a library here"):
    for brings, (service, _, _) in EXAMPLES.items():
        starts(brings)
        machine.succeed(f"chown {service} /srv/media/{brings}")
        folder = {"path": f"/srv/media/{brings}"}
        finder(brings, "POST", "/rootfolder", folder)
        # They would ask the internet about a title that somebody adds.
        machine.succeed(
            f"systemctl stop {service}",
            f"runuser -u {service} -- shelve {brings}",
        )
        starts(brings)
        # Nobody scans it by the clock, so only what a program tells counts.
        add_library(brings.title(), regular=False)

# What they call themselves.
names = {
    brings: finder(brings, "GET", "/system/status")["instanceName"]
    for brings in EXAMPLES
}

with subtest("An address and a key are enough"):
    # As in a browser, a session belongs to the address that is open.
    sign_in(owner(), at=NOWHERE)
    for brings, (_, port, _) in EXAMPLES.items():
        program = {"address": f"127.0.0.1:{port}", "key": KEY}
        visit = {"id": None, "program": program}
        sight = ask("POST", "/admin/connections/programs/look", visit)
        assert sight["brings"] == [brings], sight
        assert sight["name"] == names[brings], sight
        [folder] = sight["folders"]
        here = f"/srv/media/{brings}"
        assert folder["here"] == folder["there"] == here, folder
        assert folder["library"], folder
        assert finder(brings, "GET", "/notification") == [], "it was a look"
        # Such a program only says that it fails if it cannot reach Ferrex.
        lost = program | {"reach": f"http://{NOWHERE}"}
        why = why_not("POST", "/admin/connections/programs", lost)
        print(f"TRIAL {brings}: {why}")
        assert why.startswith(f"{names[brings]} cannot reach this server"), why
        assert "It finds Ferrex at" in why, why
        says = f"At http://{NOWHERE} it says: Connection refused"
        assert why.splitlines()[-1] == says, why
        assert finder(brings, "GET", "/notification") == [], "it was refused"
        # Somebody has the console open at such an address, and enters none.
        # Ferrex goes on to the next one that it knows.
        done = ask("POST", "/admin/connections/programs", program, at=NOWHERE)
        assert connected(names[brings])["reach"] == "http://127.0.0.1:3000"
        assert done["enter"] is None, "nobody has to enter anything there"
        [hook] = finder(brings, "GET", "/notification")
        events = {name for name in hook if name.startswith("on")}
        on = {name for name in events if hook[name]}
        deletes = {name for name in events if name.endswith("Delete")}
        assert deletes, hook
        assert {"onDownload", "onUpgrade", "onRename"} | deletes <= on, hook
        # What takes the place of a file is told anyway.
        replaced = {name for name in events if name.endswith("ForUpgrade")}
        assert not on & (replaced | {"onGrab", "onHealthIssue"}), hook
        # Somebody presses the button there that tries it.
        finder(brings, "POST", "/notification/test", hook)
        told_last(names[brings], "a test")
        program = connected(names[brings])
        assert program["problem"] is None, program

with subtest("What they take in is looked at within 15 seconds"):
    takes_in(
        "films",
        "Metropolis.1927.1080p.BluRay.x264-TRIAL",
        "Metropolis (1927)",
    )
    takes_in("series", "Dark.S01E01.1080p.WEB-DL.x264-TRIAL", "Dark")
    assert {"19", "334824"} <= known_titles(), known_titles()
    told_last(names["films"], "Metropolis (1927)")
    told_last(names["series"], "Dark")

with subtest("What one of them deletes leaves the library at once"):
    [film] = finder("films", "GET", "/movie")
    [file] = finder("films", "GET", f"/moviefile?movieId={film['id']}")
    libraries = ask("GET", "/admin/libraries")["all"]
    [library] = [one["id"] for one in libraries if one["name"] == "Films"]
    # Without a key for TMDB no file gets a title by itself.
    row = database(
        "INSERT INTO ferrex.media_files (id, library_id, media_id, "
        "media_type, file_path, filename, file_size) VALUES "
        f"(gen_random_uuid(), '{library}', gen_random_uuid(), 'movie', "
        f"'{file['path']}', 'film.mkv', 1) RETURNING id"
    )
    finder("films", "DELETE", f"/moviefile/{file['id']}")
    # One that the scanner only misses would stay available for a while.
    there = f"SELECT is_available FROM ferrex.media_files WHERE id = '{row}'"
    soon("A deleted film is gone", lambda: database(there), "f")

with subtest("Any other program only needs an address to send to"):
    wanted = {"name": "Recorder", "reach": "http://127.0.0.1:3000"}
    done = ask("POST", "/admin/connections/programs", wanted)
    address = shlex.quote(done["enter"])
    # It calls the folders something else, and nobody has said so.
    film = "Night Train Home (1961)/film.mkv"
    form = shlex.quote(f"path=/data/cinema/{film}")
    episode = "Lantern Street/Season 1/Lantern Street S01E01.mkv"
    story = {
        "what": "recorded",
        "show": {"at": "/data/shows/Lantern Street", "refs": {"TVDB": 91975}},
        "new": [f"/data/shows/{episode}"],
    }
    for title, path, message in [
        (
            "Night Train Home",
            f"films/{film}",
            f"--data-urlencode {form} -d tmdb=91961",
        ),
        (
            "Lantern Street",
            f"series/{episode}",
            f"--json {shlex.quote(json.dumps(story))}",
        ),
    ]:
        video(f"/srv/media/{path}")
        # Nothing happens before a message.
        machine.sleep(5)
        assert looks_at(title) == 0, f"{title} is looked at too early"
        machine.succeed(f"curl -fsS {message} {address}")
        is_looked_at(title, 0)
    recorder = connected("Recorder")
    folders = {one["there"]: one["here"] for one in recorder["folders"]}
    assert folders == {
        "/data/cinema": "/srv/media/films",
        "/data/shows": "/srv/media/series",
    }, folders
    heard = {"title": "Lantern Street", "found": True}
    assert recorder["heard_of"] == heard, recorder
    assert {"91961", "91975"} <= known_titles(), known_titles()

with subtest("Try puts a lost webhook back, and they end on both sides"):
    for brings, name in names.items():
        [hook] = finder(brings, "GET", "/notification")
        finder(brings, "DELETE", f"/notification/{hook['id']}")
        one = f"/admin/connections/programs/{connected(name)['id']}"
        ask("POST", f"{one}/try")
        assert len(finder(brings, "GET", "/notification")) == 1
        assert ask("DELETE", one)["left"] is None
        assert finder(brings, "GET", "/notification") == []
    # Only somebody else can tell a script.
    one = f"/admin/connections/programs/{connected('Recorder')['id']}"
    assert "Delete the address" in ask("DELETE", one)["left"]
    machine.fail(f"curl -fsS --json '{{}}' {address}")
    assert known_titles() == set(), known_titles()

machine.fail("journalctl -u ferrex-server -o cat | grep -i 'panicked'")
