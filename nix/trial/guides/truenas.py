# TrueNAS has no image that a trial could start. But what it does with an app
# from YAML is short: it writes the text into a file and runs Compose. So this
# does the same, with real datasets.

guide = Guide("truenas")
APP = "/mnt/.ix-apps/app_configs/ferrex"
COMPOSE = f"docker --config /etc/docker compose -p ix-ferrex -f {APP}/app.yaml"


def stop():
    server.succeed(f"{COMPOSE} down --remove-orphans")


def start():
    """Starts the app. Returns its container."""
    server.succeed(f"{COMPOSE} up -d --force-recreate --remove-orphans")
    return server.succeed(f"{COMPOSE} ps -q").strip()


with subtest("Datasets"):
    generic = "-o acltype=posix -o xattr=sa"
    server.succeed("zpool create -m /mnt/tank tank /dev/vdb")
    guide.says("add a dataset for Ferrex, such as `tank/ferrex`, with the")
    server.succeed(f"zfs create {generic} tank/ferrex")
    server.succeed(f"zfs create {generic} tank/media")
    bring_films("/mnt/tank/media")
    server.succeed("chmod -R o= /mnt/tank/media")
    guide.says("Let the user `apps` read the dataset with your films")
    guide.says("grant read and directory traversal access.")
    server.succeed("setfacl -R -m u:568:rX,d:u:568:rX /mnt/tank/media")

with subtest("Install via YAML"):
    publish(IMAGE)
    guide.says("open the menu with three dots and choose [Install via YAML]")
    guide.says("Call the app `ferrex` and paste this")
    server.succeed(f"mkdir -p {APP}")
    # The datasets are those that it names.
    write(f"{APP}/app.yaml", guide.block())
    app = start()
    opens()
    guide.says("Once the app is running, its log under **Workloads** shows")
    first_evening(code_in(logs(app)))
    all_is_well()
    guide.says("Ferrex takes ownership of it when it starts.")
    assert owners("/mnt/tank/ferrex") == ["568:568"]

with subtest("Update"):
    publish(NEXT_IMAGE)
    guide.says("Stop the app and start it again. It gets the latest image")
    stop()
    assert version(start()) == "next"
    everything_is_there()

with subtest("Back to a snapshot"):
    guide.says("take snapshots of it. A snapshot holds everything at one")
    # The database is at work, and what comes back is not from a backup.
    server.succeed("rm -f /mnt/tank/ferrex/backups/*.tar")
    server.succeed("zfs snapshot tank/ferrex@evening")
    stop()
    server.succeed(
        "find /mnt/tank/ferrex -mindepth 1 -delete",
        "zfs rollback tank/ferrex@evening",
    )
    start()
    everything_is_there()

with subtest("Graphics"):
    guide.says("add this block alongside `ports`.")
    ports = "    ports:\n      - 3000:3000\n"
    edit(f"{APP}/app.yaml", {ports: ports + guide.block("Graphics")})
    app = start()
    opens()
    may_use_the_graphics(app)

guide.is_done()
