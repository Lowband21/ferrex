# Synology has no image that a trial could start either. Container Manager
# runs Compose in the folder of the project.

guide = Guide("synology")
PROJECT = "/volume1/docker/ferrex"
COMPOSE = f"docker compose -p ferrex -f {PROJECT}/compose.yaml"


def build():
    server.succeed(f"{COMPOSE} up -d --build")


with subtest("Folders"):
    guide.says("make a folder `ferrex` with a folder `config` in it.")
    guide.says("run `id NAME` to find the numeric user and group IDs.")
    server.succeed(
        # Shared folders let everybody in, and leave the rest to their ACLs.
        "install -d -m 777 /volume1/docker /volume1/video",
        f"install -d -o 1026 -g 100 {PROJECT} {PROJECT}/config",
    )
    bring_films("/volume1/video")

with subtest("A new project"):
    publish(IMAGE)
    guide.says("and paste this with your own IDs, folders and time zone.")
    # They are the usual ones.
    write(f"{PROJECT}/compose.yaml", guide.block())
    build()
    opens()
    guide.says("open **ferrex** and then **Log** to see the setup code.")
    first_evening(code_in(logs()))
    all_is_well()
    assert owners(f"{PROJECT}/config") == ["1026:100"]

with subtest("Update"):
    publish(NEXT_IMAGE)
    guide.says("press **Action → Stop** and then **Action → Build**. It gets")
    server.succeed(f"{COMPOSE} stop")
    guide.says("the latest image and starts the project.")
    build()
    assert version() == "next"
    everything_is_there()

with subtest("Everything is lost but a copy"):
    guide.says("Include `docker/ferrex/config` in Hyper Backup.")
    back_up(f"{PROJECT}/config")
    server.succeed(
        f"{COMPOSE} down",
        f"rm -r {PROJECT}/config",
        f"mv /srv/copy {PROJECT}/config",
    )
    build()
    everything_is_there()

with subtest("Graphics"):
    guide.says("Add this block alongside `ports`.")
    ports = "    ports:\n      - 3000:3000\n"
    more = {ports: ports + guide.block("Graphics")}
    edit(f"{PROJECT}/compose.yaml", more)
    build()
    opens()
    may_use_the_graphics("ferrex")

guide.is_done()
