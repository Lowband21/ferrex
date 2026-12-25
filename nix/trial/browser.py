# Somebody looks after a server from its first minute, in a real browser.

code = setup_code()

with subtest("From an empty server to its first library"):
    machine.succeed(
        "mkdir -p '/srv/media/films/Metropolis (1927)'",
        "echo A film > '/srv/media/films/Metropolis (1927)/Metropolis.mkv'",
    )
    visit("first-evening", code)
    sign_in("anna")
    library = ask("GET", "/admin/libraries")["all"][0]
    assert library["name"] == "Films", library

with subtest("Somebody who watches is seen, and can be stopped"):
    first_piece = play(add_film(library["id"]))
    assert first_piece() == 200
    visit("stops-a-film")
    assert first_piece() >= 400

with subtest("A setting that NixOS declares is changed, unless it is locked"):
    visit("changes-a-setting")
    every = setting("scanning.watch.every")
    assert (every["value"], every["origin"]) == ("5m", "set"), every

with subtest("A person, a place for messages and a key"):
    visit("adds-a-person")
    assert not sign_in("ben")["access"]["everything"]
    key = visit("connects")
    # The page has it on several lines if it is narrow.
    key = "".join(key.split())
    opened = f"curl -fsS -H 'X-Api-Key: {key}' {API}/admin/health"
    assert "needs" in json.loads(machine.succeed(opened))["data"]
    machine.succeed("grep -q title /var/lib/mailbox/letters")

with subtest("The way back"):
    visit("goes-back")
    visit("reads-the-record")
    machine.succeed("rm /tmp/ben")
    assert not sign_in("ben")["access"]["everything"]

with subtest("The page outlives the server"):
    visit("outlives-the-server")
    visit("every-page")

with subtest("From nothing"):
    visit("starts-from-nothing")
    visit("first-evening", code)

machine.fail("journalctl -u ferrex-server -o cat | grep -i 'panicked'")
