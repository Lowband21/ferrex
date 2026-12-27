# Settings that NixOS declares and the console changes, and what is left of a
# household when its database is lost.

import time


def set_to(key, value, **how):
    change = {"revision": None, "changes": [{"key": key, "value": value}]}
    return ask("PUT", "/admin/settings", change, **how)


def names(path, group):
    return sorted(one["name"] for one in ask("GET", path)[group])


def waits():
    """What the console says about changes that count after a restart."""
    said = ask("POST", "/admin/health/look")["needs"]
    return [one["detail"] for one in said if one["key"] == "settings:restart"]


# The module keeps the key of the server in this folder.
KEY = "/var/lib/ferrex/direct"
REPORT = f"{KEY}/identity.status.json"


def identity():
    """What devices away from home know this server by."""
    for _ in range(60):
        said = machine.succeed(f"cat {REPORT} 2>/dev/null || echo null")
        report = json.loads(said)
        if report and report["running"]:
            return report["server_id"], report["endpoint_key"]
        machine.sleep(1)
    raise AssertionError("no device can reach it")


def lose_the_database(also=REPORT):
    """Returns after how many seconds the server answers again."""
    machine.succeed(
        "systemctl stop ferrex-server ferrex-db-migrate ferrex-db-extensions",
        f"rm -r {also}",
        "sudo -u postgres dropdb ferrex",
        "sudo -u postgres createdb -O ferrex ferrex",
    )
    began = time.monotonic()
    machine.succeed("systemctl start ferrex-server")
    is_up()
    return time.monotonic() - began


def back_up():
    ask("POST", "/admin/backups")
    with machine.nested("waiting for the backup"):
        for _ in range(60):
            backups = ask("GET", "/admin/backups")
            if backups["list"] and not backups["busy"]:
                break
            machine.sleep(1)
    assert backups["list"][0]["holds"]["people"] == 2, backups


def everything_is_back(*libraries):
    # The browser is still signed out, but the password is the old one.
    machine.succeed("rm -f /tmp/anna /tmp/ben")
    assert sign_in("anna")["access"]["everything"]
    assert not sign_in("ben")["access"]["everything"]
    assert names("/admin/people", "accounts") == ["Anna", "Ben"]
    assert names("/admin/libraries", "all") == list(libraries)
    every = setting("scanning.watch.every")
    assert (every["value"], every["origin"]) == ("4m", "set"), every
    assert identity() == known


first_account()

with subtest("The console overrides what NixOS declares, unless it is locked"):
    every = setting("scanning.watch.every")
    assert (every["value"], every["origin"]) == ("2m", "declared"), every
    set_to("scanning.watch.every", "5m")
    every = setting("scanning.watch.every")
    assert (every["value"], every["origin"]) == ("5m", "set"), every
    set_to("conversion.at_once", 3, wanted=range(400, 500))
    assert setting("conversion.at_once")["value"] == 1

with subtest("A rebuild changes only what nobody has set in the console"):
    machine.succeed(
        "/run/current-system/specialisation/rebuilt/bin/"
        "switch-to-configuration test"
    )
    is_up()
    every = setting("scanning.watch.every")
    assert (every["value"], every["declared"]) == ("5m", "3m"), every
    set_to("conversion.at_once", 3, wanted=range(400, 500))
    assert setting("conversion.at_once")["value"] == 2
    # Without what was set here, the new declaration counts.
    set_to("scanning.watch.every", None)
    every = setting("scanning.watch.every")
    assert (every["value"], every["origin"]) == ("3m", "declared"), every
    set_to("scanning.watch.every", "5m")

with subtest("Devices reach it from away"):
    assert not waits(), waits()
    set_to("remote.enabled", True)
    assert len(waits()) == 1, "nobody knows that it is not in use yet"
    machine.succeed("systemctl restart ferrex-server")
    is_up()
    assert not waits(), waits()
    known = identity()

with subtest("A library, a person and a backup"):
    add_library("Films")
    roles = ask("GET", "/admin/people")["roles"]
    user = next(role["id"] for role in roles if role["name"] == "user")
    ben = {
        "username": "ben",
        "name": "Ben",
        "password": PASSWORD,
        "roles": [user],
        "libraries": None,
        "active": True,
    }
    ask("POST", "/admin/people", ben)
    library = ask("GET", "/admin/libraries")["all"][0]["id"]
    database(
        "INSERT INTO ferrex.playback_history (user_id, library_id, "
        "media_file_id, title, seconds, plays, converted) "
        f"SELECT id, '{library}', gen_random_uuid(), 'Metropolis', 600, "
        "'As it is', false FROM ferrex.users WHERE username = 'ben'"
    )
    back_up()

# Both are newer than the backup, so they only lie in the server's files.
add_library("Series")
set_to("scanning.watch.every", "4m")
machine.sleep(3)

with subtest("Without its database the server takes the last backup"):
    # The backup has the key for remote access in it, too.
    took = lose_the_database(also=KEY)
    everything_is_back("Films", "Series")
    watched = "SELECT title FROM ferrex.playback_history"
    assert database(watched) == "Metropolis"
    print(f"TRIAL the server is back after {took:.0f} s with a backup")

with subtest("Without backups it still has its files"):
    machine.succeed("rm -rf /var/lib/ferrex/backups")
    took = lose_the_database()
    everything_is_back("Films", "Series")
    assert database("SELECT count(*) FROM ferrex.playback_history") == "0"
    print(f"TRIAL the server is back after {took:.0f} s without a backup")

with subtest("What used to need Redis does not"):
    machine.fail("systemctl is-active redis-ferrex")

with subtest("A choice goes along when a folder changes its library"):
    more = "/srv/media/more"
    machine.succeed(f"mkdir -p {more}/Dune", f"echo Hi > {more}/Dune/a.mkv")
    libraries = ask("GET", "/admin/libraries")["all"]
    [films] = [one["id"] for one in libraries if one["name"] == "Films"]
    both = a_library("Films", folders=["/srv/media/films", more])
    ask("PUT", f"/admin/libraries/{films}", both)
    # Without the internet nobody can look up a title to choose it.
    database(
        "INSERT INTO ferrex.match_verdicts "
        "(library_id, place, path, verdict, subject, tmdb_id, title) VALUES "
        f"('{films}', 'Dune/a.mkv', '{more}/Dune/a.mkv', "
        "'choose', 'film', 841, 'Dune')"
    )
    back_up()
    ask("PUT", f"/admin/libraries/{films}", a_library("Films"))
    add_library("Evening", kind="films", folders=[more])
    chosen = (
        "SELECT l.name, v.place, v.tmdb_id FROM ferrex.match_verdicts v "
        "JOIN ferrex.libraries l ON l.id = v.library_id"
    )
    assert database(chosen) == "Evening|Dune/a.mkv|841", database(chosen)
    machine.sleep(3)
    # In the backup it is still in the first library.
    lose_the_database()
    everything_is_back("Evening", "Films", "Series")
    restored = "SELECT summary FROM ferrex.server_changes ORDER BY changed_at"
    assert "restored the backup" in database(restored), database(restored)
    assert database(chosen) == "Evening|Dune/a.mkv|841", database(chosen)

machine.fail("journalctl -u ferrex-server -o cat | grep -i 'panicked'")
