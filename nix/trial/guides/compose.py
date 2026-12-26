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
    guide.says("Download the Compose file into an empty folder on the host.")
    types(get, "ferrex")
    guide.says("Replace `./media` with the host folder containing your films and series.")
    guide.says("Set `PUID` and `PGID` to the numeric user and group IDs.")
    fill_in(f"{HOME}/ferrex/docker-compose.yml")
    guide.says("Start Ferrex and look for the setup code. Press Ctrl+C to leave the log.")
    code = code_in(reads_the_log(start, "ferrex"))
    guide.says("Open `http://localhost:3000` on the host or use its LAN address.")
    server.wait_until_succeeds("curl -fsS http://localhost:3000")
    health = f"{COMPOSE} exec ferrex ferrex-server health"
    guide.says(f"run `{COMPOSE} ps` and `{health}`.")
    types(f"{COMPOSE} ps\n{health} < /dev/null", "ferrex")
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
    index.says("while Ferrex is running, skip `cache` (replaceable files)")
    back_up(f"{HOME}/ferrex/config")
    types(f"{COMPOSE} down\nrm -r config", "ferrex")
    server.succeed(f"mv /srv/copy {HOME}/ferrex/config")
    types(f"{COMPOSE} up -d", "ferrex")
    index.says("Ferrex restores the latest backup by itself.")
    everything_is_there()

with subtest("A PostgreSQL that is there already, and the way back"):
    place = f"{HOME}/ferrex/docker-compose.yml"
    index.says("Create a role that owns the database.")
    words = shlex.quote(index.block("External PostgreSQL"))
    world.succeed(
        f"echo {words} | sudo -u postgres psql -v ON_ERROR_STOP=1"
    )
    index.says("Before switching databases, [make and download a backup]")
    visit("backs-up")
    address = re.search(r"set `DATABASE_URL` to `(\S+)`", index.words)[1]
    zone = "      TZ: Etc/UTC\n"
    edit(place, {zone: f"{zone}      DATABASE_URL: {address}\n"})
    types(f"{COMPOSE} up -d", "ferrex")
    everything_is_there()
    index.says("The bundled database stays off when this variable is set.")
    assert "postgres" not in server.succeed("docker top ferrex")

    # Only the other database knows who did this.
    change = {"key": "scanning.watch.every", "value": "4m"}
    ask("PUT", "/admin/settings", {"revision": None, "changes": [change]})
    visit("backs-up")
    index.says("move the old `postgres` folder out of `/config` while stopped.")
    edit(place, {f"      DATABASE_URL: {address}\n": ""})
    types(f"{COMPOSE} stop", "ferrex")
    types("mv config/postgres previous-postgres", "ferrex")
    types(f"{COMPOSE} up -d", "ferrex")
    opens()
    visit("finds-everything", "Time between checks")
    assert "postgres" in server.succeed("docker top ferrex")
    types(f"{COMPOSE} down", "ferrex")

with subtest("With a separate PostgreSQL"):
    types("mkdir apart")
    guide.says("Download it into an empty folder.")
    types(guide.block("Separate database container"), "apart")
    apart_start = guide.block("Separate database container")
    # Also cover a first start with the defaults before applying the custom mount.
    types(apart_start, "apart")
    opens()
    guide.says("Adjust the media mount and IDs as above.")
    fill_in(f"{HOME}/apart/docker-compose.postgres.yml")
    apart = f"{COMPOSE} -f docker-compose.postgres.yml"
    types(apart_start, "apart")
    opens()
    first_evening(code_in(logs()))
    all_is_well()
    guide.says("The database stores its live files in `./database`.")
    server.succeed(f"test -e {HOME}/apart/database/PG_VERSION")
    guide.says("Ferrex archives include its data.")
    visit("backs-up")
    types(f"{apart} down", "apart")
    server.succeed(f"rm -r {HOME}/apart/database")
    types(apart_start, "apart")
    everything_is_there()
    types(f"{apart} down", "apart")

with subtest("Without Compose"):
    run = guide.block("Without Compose")
    types(run)
    opens()
    first_evening(code_in(logs()))
    all_is_well()
    publish(IMAGE)
    guide.says("then repeat the `docker run` command with the same mounts.")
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
    guide.says("use `./config:/config:Z` and `./media:/media:ro,z`")
    edit(
        place,
        {
            image: f"{image}    userns_mode: keep-id\n",
            "./config:/config": "./config:/config:Z",
            "./media:/media:ro": f"{FILMS}:/media:ro,z",
        },
    )
    guide.says("For `podman-compose`, add this block at the end of the file.")
    end = shlex.quote(guide.block("Podman without root"))
    types(f"echo {end} >> docker-compose.yml", "podman")
    guide.says("Allow TCP port 3000 from your network.")
    server.succeed("iptables -I nixos-fw -p tcp --dport 3000 -j ACCEPT")
    types(f"{podman}-compose up -d", "podman")
    opens()
    first_evening(code_in(types(f"{podman} logs ferrex")))
    all_is_well()
    guide.says("Ferrex runs as your user and ignores `PUID` and `PGID`.")
    assert owners(f"{HOME}/podman/config") == ["1000:100"]
    publish(NEXT_IMAGE)
    guide.says("run `podman-compose pull` and then `podman-compose up -d --force-recreate`.")
    types(f"{podman}-compose pull", "podman")
    types(f"{podman}-compose up -d --force-recreate", "podman")
    label = types(f"{podman} inspect -f '{VERSION}' ferrex", "podman")
    assert label.split()[-1] == "next", label
    everything_is_there()
    types(f"{podman}-compose down", "podman")

    guide.says("or pass `--userns keep-id` to `podman run`")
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
    guide.says("set ownership of the host config folder to that user")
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
    guide.says("Replace `./config:/config` with `ferrex:/config`")
    guide.says("and add this block at the end of the file.")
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
    guide.says("Older three-container installations used `/app/cache`")
    types(f"{COMPOSE} up -d", "older")
    # At that time people chose the code themselves.
    first_evening("older-setup-code")
    assert "home:container" in [one["key"] for one in needs()], needs()
    change = {"key": "scanning.watch.every", "value": "4m"}
    ask("PUT", "/admin/settings", {"revision": None, "changes": [change]})
    guide.says("copy the settings, keys and backups out **before recreating the container**.")
    types(guide.block("From an older version"), "older")
    guide.says("Add this mount under `volumes` in the `ferrex` service.")
    cache = "      - ${CACHE_ROOT:-./cache}:/app/cache:rw\n"
    edit(place, {cache: guide.block("From an older version") + cache})
    types(f"{COMPOSE} up -d", "older")
    everything_is_there()
    all_is_well()
    assert setting("scanning.watch.every")["value"] == "4m"
    guide.says("The artwork stays in the folder `cache`.")
    server.succeed(f"test -d {HOME}/older/cache/images")
    guide.says("remove the old Redis `cache` service and its entry in `depends_on`")
    text = server.succeed(f"cat {place}")
    service = re.search(r"  # Redis for caching\n(.+\n)+\n", text)[0]
    name = "      cache:\n        condition: service_started\n"
    edit(place, {service: "", name: ""})
    guide.says("`docker compose up -d --remove-orphans` to remove them.")
    types(f"{COMPOSE} up -d --remove-orphans", "older")
    everything_is_there()
    left = server.succeed("docker ps --format '{{.Names}}'").split()
    assert sorted(left) == ["ferrex_media_db", "ferrex_media_server"], left

guide.is_done()
index.is_done()
