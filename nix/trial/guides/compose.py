# Anna has a machine with Docker, and later one with Podman.

guide = Guide("compose")
HOME = "/home/anna"
FILMS = "/srv/media"
COMPOSE = "docker compose"

bring_films(FILMS)
publish(IMAGE)
for name, image in OTHERS.items():
    publish(image, f"library/{name}")


def types(commands, folder="."):
    """She types commands into a terminal, just as they are printed."""
    words = f"set -e\ncd {HOME}/{folder}\n{commands}"
    return server.succeed(f"su -l anna -c {shlex.quote(words)} 2>&1")


def reads_the_log(commands, folder):
    """The last of the commands shows the log. She leaves it with Ctrl+C when
    the setup code is there."""
    words = f"cd {HOME}/{folder}\n{commands}"
    server.succeed(
        "systemd-run --unit=terminal --uid=anna -p KillSignal=SIGINT "
        f"/run/current-system/sw/bin/bash -lec {shlex.quote(words)}"
    )
    said = "journalctl -u terminal -o cat"
    server.wait_until_succeeds(
        f"{said} | grep 'setup code' || ! systemctl is-active terminal"
    )
    server.execute("systemctl stop terminal")
    return server.succeed(said)


def fill_in(file):
    """What the second step asks for."""
    changes = {"./media:/media": f"{FILMS}:/media"}
    for name, who in [("PUID", "id -u"), ("PGID", "id -g")]:
        changes[f"{name}: 1000"] = f"{name}: {types(who).strip()}"
    edit(file, changes)


with subtest("From an empty folder to the first evening"):
    get, start = guide.block(), guide.block()
    types("mkdir ferrex")
    guide.says("In an empty folder, get the file:")
    types(get, "ferrex")
    guide.says("put the folder with your films and series in the place of")
    guide.says("If `id` prints other numbers than 1000 for you, change")
    fill_in(f"{HOME}/ferrex/docker-compose.yml")
    guide.says("Start it, and wait for the setup code. Ctrl+C then leaves")
    code = code_in(reads_the_log(start, "ferrex"))
    guide.says("Open `http://localhost:3000`, or the address of the machine")
    server.wait_until_succeeds("curl -fsS http://localhost:3000")
    first_evening(code)
    all_is_well()
    assert owners(f"{HOME}/ferrex/config") == ["1000:100"]

with subtest("Without power"):
    server.crash()
    server.start()
    everything_is_there()

with subtest("Update"):
    publish(NEXT_IMAGE)
    types(guide.block("Update"), "ferrex")
    assert version() == "next"
    everything_is_there()

with subtest("Everything is lost but a copy"):
    guide.says("Back up the folder `config`.")
    index.says("Back up the folder that you mapped to `/config`.")
    index.says("so you can copy the folder while the server is running")
    back_up(f"{HOME}/ferrex/config")
    types(f"{COMPOSE} down\nrm -r config", "ferrex")
    server.succeed(f"mv /srv/copy {HOME}/ferrex/config")
    types(f"{COMPOSE} up -d", "ferrex")
    index.says("Ferrex restores the latest backup by itself.")
    everything_is_there()

with subtest("A PostgreSQL that is there already, and the way back"):
    place = f"{HOME}/ferrex/docker-compose.yml"
    index.says("Make a user that owns its database:")
    words = shlex.quote(index.block("A PostgreSQL of yours"))
    world.succeed(
        f"echo {words} | sudo -u postgres psql -v ON_ERROR_STOP=1"
    )
    index.says("Make a backup in the console first")
    visit("backs-up")
    address = re.search(r"set `DATABASE_URL` to `(\S+)`", index.words)[1]
    zone = "      TZ: Etc/UTC\n"
    edit(place, {zone: f"{zone}      DATABASE_URL: {address}\n"})
    types(f"{COMPOSE} up -d", "ferrex")
    everything_is_there()
    index.says("The database inside the container stays off.")
    assert "postgres" not in server.succeed("docker top ferrex")

    # Only the other database knows who did this.
    change = {"key": "scanning.watch.every", "value": "4m"}
    ask("PUT", "/admin/settings", {"revision": None, "changes": [change]})
    visit("backs-up")
    index.says("delete its folder `postgres` in `/config`")
    edit(place, {f"      DATABASE_URL: {address}\n": ""})
    types("rm -r config/postgres", "ferrex")
    types(f"{COMPOSE} up -d", "ferrex")
    opens()
    visit("finds-everything", "Time between checks")
    assert "postgres" in server.succeed("docker top ferrex")
    types(f"{COMPOSE} down", "ferrex")

with subtest("With a separate PostgreSQL"):
    types("mkdir apart")
    guide.says("It works from an empty folder in the same way:")
    types(guide.block("With a separate PostgreSQL"), "apart")
    opens()
    fill_in(f"{HOME}/apart/docker-compose.postgres.yml")
    apart = f"{COMPOSE} -f docker-compose.postgres.yml"
    types(f"{apart} up -d", "apart")
    opens()
    first_evening(code_in(logs()))
    all_is_well()
    guide.says("Its data is in the folder `database`.")
    server.succeed(f"test -e {HOME}/apart/database/PG_VERSION")
    guide.says("The backups in `config` include it.")
    visit("backs-up")
    types(f"{apart} down", "apart")
    server.succeed(f"rm -r {HOME}/apart/database")
    types(f"{apart} up -d", "apart")
    everything_is_there()
    types(f"{apart} down", "apart")

with subtest("Without Compose"):
    run = guide.block("Without Compose")
    types(run)
    opens()
    first_evening(code_in(logs()))
    all_is_well()
    publish(IMAGE)
    guide.says("To update, do this and then run the same command again:")
    types(guide.block("Without Compose"))
    types(run)
    assert version() != "next"
    everything_is_there()
    types("docker rm -f ferrex")

with subtest("Podman without root"):
    podman = "export XDG_RUNTIME_DIR=/run/user/1000\npodman"
    types("mkdir podman")
    types(get, "podman")
    place = f"{HOME}/podman/docker-compose.yml"
    image = f"    image: ghcr.io/{PUBLISHED}\n"
    guide.says("Add `userns_mode: keep-id` below `image`")
    guide.says("write `./config:/config:Z` and `./media:/media:ro,z`")
    edit(
        place,
        {
            image: f"{image}    userns_mode: keep-id\n",
            "./config:/config": "./config:/config:Z",
            "./media:/media:ro": f"{FILMS}:/media:ro,z",
        },
    )
    guide.says("`podman-compose` also needs this at the end of the file:")
    end = shlex.quote(guide.block("Podman without root"))
    types(f"echo {end} >> docker-compose.yml", "podman")
    guide.says("A firewall on the machine has to let port 3000 through.")
    server.succeed("iptables -I nixos-fw -p tcp --dport 3000 -j ACCEPT")
    types(f"{podman} compose up -d", "podman")
    opens()
    first_evening(code_in(types(f"{podman} logs ferrex")))
    all_is_well()
    guide.says("Ferrex then runs as you, owns its files as you, and ignores")
    assert owners(f"{HOME}/podman/config") == ["1000:100"]
    publish(NEXT_IMAGE)
    guide.says("To update, use `up -d --force-recreate` after `pull`.")
    types(f"{podman} compose pull", "podman")
    types(f"{podman} compose up -d --force-recreate", "podman")
    label = types(f"{podman} inspect -f '{VERSION}' ferrex", "podman")
    assert label.split()[-1] == "next", label
    everything_is_there()
    types(f"{podman} compose down", "podman")

    guide.says("or `--userns keep-id` to `podman run`")
    types("mkdir alone")
    run = run.replace("docker run", f"{podman} run --userns keep-id")
    types(run.replace("/srv/ferrex", f"{HOME}/alone"))
    opens()
    code_in(types(f"{podman} logs ferrex"))
    assert owners(f"{HOME}/alone") == ["1000:100"]
    types(f"{podman} rm -f ferrex")

with subtest("Another user, and a folder that Docker looks after"):
    types("mkdir -p chosen/config")
    types(get, "chosen")
    guide.says("with `user: 1000:1000` instead of `PUID` and `PGID`")
    guide.says("The folder for `/config` has to belong to that user then.")
    edit(
        f"{HOME}/chosen/docker-compose.yml",
        {
            image: f"{image}    user: 1000:1000\n",
            "      PUID: 1000\n": "",
            "      PGID: 1000\n": "",
        },
    )
    types(f"{COMPOSE} up -d", "chosen")
    opens()
    code_in(logs())
    assert owners(f"{HOME}/chosen/config") == ["1000:100", "1000:1000"]
    types(f"{COMPOSE} down", "chosen")

    types("mkdir desktop")
    types(get, "desktop")
    guide.says("write `ferrex:/config` in the place of `./config:/config`")
    guide.says("and add this at the end of the file.")
    place = f"{HOME}/desktop/docker-compose.yml"
    edit(place, {"./config:/config": "ferrex:/config"})
    end = shlex.quote(guide.block("Docker Desktop on Windows"))
    types(f"echo {end} >> docker-compose.yml", "desktop")
    types(f"{COMPOSE} up -d", "desktop")
    opens()
    code_in(logs())
    server.succeed("docker volume inspect desktop_ferrex")
    types(f"{COMPOSE} down", "desktop")

with subtest("From an older version"):
    types("mkdir -p older/docker")
    types(f"cp {OLDER}/docker-compose.yml .", "older")
    types(f"cp {OLDER}/env .env", "older")
    types(f"cp -r {INITDB} docker/initdb", "older")
    place = f"{HOME}/older/docker-compose.yml"
    server.succeed(f"chmod -R u+w {HOME}/older")
    guide.says("Earlier files started three containers. They still work, but")
    types(f"{COMPOSE} up -d", "older")
    # At that time people chose the code themselves.
    first_evening("older-setup-code")
    assert "home:container" in [one["key"] for one in needs()], needs()
    change = {"key": "scanning.watch.every", "value": "4m"}
    ask("PUT", "/admin/settings", {"revision": None, "changes": [change]})
    guide.says("If you updated already, copy them out of it first:")
    types(guide.block("From an older version"), "older")
    guide.says("Then add the folder below `volumes` of `ferrex`, and run")
    cache = "      - ${CACHE_ROOT:-./cache}:/app/cache:rw\n"
    edit(place, {cache: guide.block("From an older version") + cache})
    types(f"{COMPOSE} up -d", "older")
    everything_is_there()
    all_is_well()
    assert setting("scanning.watch.every")["value"] == "4m"
    guide.says("The artwork stays in the folder `cache`.")
    server.succeed(f"test -d {HOME}/older/cache/images")
    guide.says("remove the service `cache`, and its name below `depends_on`")
    text = server.succeed(f"cat {place}")
    service = re.search(r"  # Redis for caching\n(.+\n)+\n", text)[0]
    name = "      cache:\n        condition: service_started\n"
    edit(place, {service: "", name: ""})
    guide.says("`docker compose up -d --remove-orphans` then removes")
    types(f"{COMPOSE} up -d --remove-orphans", "older")
    everything_is_there()
    left = server.succeed("docker ps --format '{{.Names}}'").split()
    assert sorted(left) == ["ferrex_media_db", "ferrex_media_server"], left

guide.is_done()
index.is_done()
