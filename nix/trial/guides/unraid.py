# Unraid has no image that a trial could start. Its Docker page turns a
# template into the options of `docker run`, and that is done here in the
# same way (Helpers.php in Unraid's webgui).

from xml.etree import ElementTree

guide = Guide("unraid")
TEMPLATES = "/boot/config/plugins/dockerMan/templates-user"
APPDATA = "/mnt/user/appdata/ferrex"


def apply(template, given, more=()):
    """Fills in the form of a template by the names of its fields, and presses
    Apply. A field with nothing in it is left out. Returns the address behind
    WebUI."""
    page = ElementTree.fromstring(server.succeed(f"cat {template}"))
    name = page.findtext("Name")
    network = page.findtext("Network")
    web = page.findtext("WebUI")
    options = [f"--name={name}", f"--net={network}", "--pids-limit", "2048"]
    variables = {
        "TZ": "Europe/Berlin",
        "HOST_OS": "Unraid",
        "HOST_HOSTNAME": "Tower",
        "HOST_CONTAINERNAME": name,
    }
    labels = {
        "net.unraid.docker.managed": "dockerman",
        "net.unraid.docker.webui": web,
        "net.unraid.docker.icon": page.findtext("Icon"),
    }
    fields = [dict(field.attrib) for field in page.iter("Config")] + [*more]
    names = [field["Name"] for field in fields]
    assert set(given) <= set(names), f"{given} is not in {names}"
    for field in fields:
        value = given.get(field["Name"], field.get("Default"))
        if value is None:
            continue
        needed = field.get("Required") == "true"
        assert value or not needed, f"nobody filled in {field['Name']}"
        target, mode = field["Target"], field.get("Mode")
        if field["Type"] == "Path":
            # It makes what is not there.
            server.succeed(
                f"test -e '{value}' || "
                f"install -d -m 777 -o 99 -g 100 '{value}'"
            )
            options += ["-v", f"{value}:{target}:{mode}"]
        elif field["Type"] == "Port":
            options += ["-p", f"{value}:{target}/{mode}"]
            web = web.replace(f"[PORT:{target}]", value)
        elif field["Type"] == "Device":
            options += [f"--device={value}"]
        else:
            variables[target] = value
    for key, value in variables.items():
        options += ["-e", f"{key}={value}"]
    for key, value in labels.items():
        options += ["-l", f"{key}={value}"]
    server.succeed(
        f"docker stop -t 10 {name} && docker rm {name} || true",
        shlex.join(
            ["docker", "run", "-d", *options, page.findtext("Repository")]
        ),
    )
    return web.replace("[IP]", "192.168.1.1")


def terminal(commands):
    """The root of Unraid types commands, just as they are printed."""
    return server.succeed(f"set -e\n{commands}")


with subtest("An Unraid with an array and a pool"):
    server.succeed(
        f"mkdir -p {TEMPLATES} /mnt/user /mnt/cache /mnt/disk1/media",
        # Its user shares are such a file system as well.
        "mergerfs -o allow_other,category.create=ff,cache.files=auto-full "
        "/mnt/cache:/mnt/disk1 /mnt/user",
    )
    bring_films("/mnt/disk1/media")

with subtest("Add a container"):
    publish(IMAGE)
    guide.says("Open Unraid's terminal and download the template.")
    terminal(guide.block())
    guide.says("choose **Add Container**, and then **ferrex** under")
    template = f"{TEMPLATES}/my-ferrex.xml"
    guide.says("Under **Media**, choose the share with your films and series.")
    chosen = {"Media": "/mnt/user/media"}
    page = apply(template, chosen)
    opens()
    guide.says("**Logs** shows the setup code, and **WebUI** opens Ferrex")
    machine.succeed(f"curl -fsS '{page}'")
    first_evening(code_in(logs()))
    all_is_well()
    guide.says(f"Ferrex stores the database and settings in `{APPDATA}`.")
    assert owners(APPDATA) == ["99:100"]
    # The Docker page shows it.
    icon = '{{index .Config.Labels "net.unraid.docker.icon"}}'
    icon = server.succeed(f"docker inspect -f '{icon}' ferrex").strip()
    server.succeed(f"curl -fsS {icon} | grep -ca PNG")
    index.says("Daily backups run at 04:00 in this time zone")
    next_one = ask("GET", "/admin/backups")["next_at"]
    clock = f"TZ=Europe/Berlin date -d {next_one} +%H:%M"
    assert server.succeed(clock).strip() == "04:00"

with subtest("Update"):
    publish(NEXT_IMAGE)
    guide.says("Press **Check for Updates** on the Docker page, and then")
    server.succeed(f"docker pull ghcr.io/{PUBLISHED}")
    apply(template, chosen)
    assert version() == "next"
    everything_is_there()

with subtest("Everything is lost but a copy"):
    guide.says(f"Back up `{APPDATA}`.")
    back_up(APPDATA)
    server.succeed(
        "docker rm -f ferrex", f"rm -r {APPDATA}", f"mv /srv/copy {APPDATA}"
    )
    apply(template, chosen)
    everything_is_there()

with subtest("Graphics"):
    device = {
        "Name": "Graphics",
        "Target": "",
        "Type": "Device",
        "Default": "/dev/dri",
    }
    apply(template, chosen, [device])
    opens()
    may_use_the_graphics("ferrex")

with subtest("From an older version"):
    server.succeed("docker rm -f ferrex", f"rm -r {APPDATA}")
    index.says("Create a role that owns the database.")
    words = shlex.quote(index.block("External PostgreSQL"))
    world.succeed(
        f"echo {words} | sudo -u postgres psql -v ON_ERROR_STOP=1"
    )
    older = f"{OLDER}/ferrex.xml"
    secret = "0123456789abcdef0123456789abcdef"
    chosen = {
        "Database URL": re.search(r"`(postgresql://\S+)`", index.words)[1],
        "Redis URL": "redis://192.168.1.5:6379",
        "Password Pepper": secret,
        "Token Key": secret,
        "Setup Token": "older-setup-code",
    }
    guide.says("Earlier templates have no folder for the settings, keys and")
    apply(older, chosen)
    first_evening("older-setup-code")
    assert "home:container" in [one["key"] for one in needs()], needs()
    change = {"key": "scanning.watch.every", "value": "4m"}
    ask("PUT", "/admin/settings", {"revision": None, "changes": [change]})
    guide.says("copy the files out before editing the container.")
    terminal(guide.block("From an older version"))
    guide.says("and add a path with the container path `/config` and the host")
    path = {
        "Name": "Config",
        "Target": "/config",
        "Type": "Path",
        "Mode": "rw",
        "Default": APPDATA,
    }
    apply(older, chosen, [path])
    guide.says("Verify the artwork, settings and backups. Then remove")
    everything_is_there()
    guide.says("**Cache Path** and the obsolete **Redis URL**.")
    chosen |= {"Cache Path": None, "Redis URL": None}
    apply(older, chosen, [path])
    everything_is_there()
    all_is_well()
    assert setting("scanning.watch.every")["value"] == "4m"
    server.succeed(f"test -d {APPDATA}/cache/images")

guide.is_done()
