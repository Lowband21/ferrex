# Several things go wrong at once. Each has to be on the console within a
# minute, with what to do about it, and to reach somebody who is not looking.

import time


def needs():
    return {one["key"]: one for one in ask("GET", "/admin/health")["needs"]}


def letters():
    said = machine.succeed("cat /var/lib/mailbox/letters 2>/dev/null || true")
    return [json.loads(line) for line in said.splitlines()]


def told(wanted, seconds, about):
    """Waits until `about` says all that is wanted. Prints when it said what."""
    seen = {}
    while missing := wanted - seen.keys():
        after = time.monotonic() - began
        assert after < seconds, f"{missing} after {after:.0f} s: {about()}"
        for one in wanted & about().keys() - seen.keys():
            seen[one] = after
        machine.sleep(1)
    for one, after in sorted(seen.items(), key=lambda one: one[1]):
        print(f"TRIAL {about.__name__} {one}: {after:.0f} s")


first_account()

with subtest("A household where all is well"):
    machine.succeed(
        "mount -t tmpfs tmpfs /srv/media/series",
        "echo Hello > /srv/media/series/about.txt",
        "echo Hello > /srv/media/films/about.txt",
    )
    add_library("Films")
    add_library("Series")
    libraries = ask("GET", "/admin/libraries")["all"]
    libraries = {one["name"]: one["id"] for one in libraries}
    # Of a long film the server converts only the beginning at first.
    film = add_film(libraries["Films"], seconds=120)
    assert play(film)() == 200
    phone = {
        "name": "Phone",
        "by": "webhook",
        "address": "http://127.0.0.1:9000/",
        "wants": ["needs", "well"],
    }
    ask("POST", "/admin/connections/notify", phone)
    ask("POST", "/admin/health/look")
    # Nobody has a key for films on the first day.
    before = needs()
    assert before.keys() <= {"metadata:missing"}, before

with subtest("Several things go wrong at once"):
    piece = play(film)
    began = time.monotonic()
    # Somebody pulls out the disk with the series.
    machine.succeed("umount -l /srv/media/series")
    # The disk with everything else fills up.
    left = int(machine.succeed("df --output=avail -B1 /var/lib | tail -n 1"))
    machine.succeed(f"fallocate -l {left - (3 << 30)} /var/filler")
    # A job crashes, because the database lacks something.
    database("ALTER TABLE ferrex.file_watch_events RENAME TO mislaid")
    ask("POST", "/admin/jobs/regular/upkeep/run")
    # A film is gone while somebody watches it. The television gets nothing
    # of its end, and opens the stream once more.
    machine.succeed(f"mv {FILM} {FILM}.away")
    assert piece(-1) >= 500
    assert piece() >= 500
    faults = {
        "conversion:broken",
        f"folder:{libraries['Series']}:0",
        "jobs:upkeep",
        "room:/var/lib/ferrex",
    }

    def console():
        return needs()

    def messages():
        return {one["about"]: one for one in letters()}

    told(faults, 60, console)
    for key in faults:
        one = needs()[key]
        print("TRIAL", one["title"], "|", one["detail"], "|", one["remedy"])
        assert one["detail"] and one["remedy"], one
    told(faults, 150, messages)
    for key in faults:
        assert messages()[key]["title"] == needs()[key]["title"]

with subtest("Somebody repairs all of it"):
    machine.succeed(
        "mount -t tmpfs tmpfs /srv/media/series",
        "echo Hello > /srv/media/series/about.txt",
        "rm /var/filler",
        f"mv {FILM}.away {FILM}",
    )
    database("ALTER TABLE ferrex.mislaid RENAME TO file_watch_events")
    ask("POST", "/admin/jobs/regular/upkeep/run")
    assert play(film)() == 200
    with machine.nested("waiting until the console is content"):
        for _ in range(60):
            after = needs()
            if after.keys() <= before.keys():
                break
            machine.sleep(1)
    assert after.keys() <= before.keys(), after
    # A film that plays at the second try was not repaired by anybody, nor was
    # a job that ran again. So nobody hears that these are over.
    passed = {"conversion:broken", "jobs:upkeep"}
    with machine.nested("waiting to hear that it is over"):
        for _ in range(240):
            said = [one for one in letters() if one["event"] == "well"]
            over = {one["about"] for one in said}
            if faults - passed <= over:
                break
            machine.sleep(1)
    assert faults - passed <= over, letters()
    assert not passed & over, said

machine.fail("journalctl -u ferrex-server -o cat | grep -i 'panicked'")
