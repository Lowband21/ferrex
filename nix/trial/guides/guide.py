# Somebody installs Ferrex with nothing but a guide. Every command and every
# file comes out of the page, so a page that changes is tried as it stands.
# What it asks for in words is done here, right after `says` made sure that
# it still asks for it.

from pathlib import Path

# They open the page on their laptop.
machine = world
API = "http://192.168.1.1:3000/api/v1"
PUBLISHED = "lowband21/ferrex-server:latest"
VERSION = '{{index .Config.Labels "org.opencontainers.image.version"}}'


class Guide:
    def __init__(self, name):
        text = Path(GUIDES, f"{name}.md").read_text()
        lines = iter(text.split("\n---\n", 1)[1].splitlines())
        self.name, self.blocks, words, heading = name, [], [], ""
        for line in lines:
            if begin := re.fullmatch(r"( *)```\w+", line):
                indent, block = begin[1], ""
                while (line := next(lines)) != f"{indent}```":
                    block += line.removeprefix(indent) + "\n"
                self.blocks.append((heading, block))
            elif line.startswith("#"):
                heading = line.lstrip("#").strip()
            else:
                words.append(line)
        self.words = " ".join(" ".join(words).split())

    def block(self, heading=""):
        """The next commands or file below a heading. Each comes only once."""
        for one in self.blocks:
            if one[0] == heading:
                self.blocks.remove(one)
                return one[1]
        raise AssertionError(f"{self.name}: no block left below '{heading}'")

    def says(self, words):
        assert words in self.words, f"{self.name} does not say: {words}"
        self.words = self.words.replace(words, "[...]")

    def is_done(self):
        """Everything that it prints was used. Shows what nobody tried."""
        assert not self.blocks, f"nobody used {self.blocks}"
        print(f"TRIAL {self.name} also says: {self.words}")


index = Guide("index")
# What the log says, with any code.
LINE = index.block("The first account").strip()
EXAMPLE = re.search(r"\w{4}(-\w{4})+", LINE)[0]
CODE = re.escape(LINE).replace(re.escape(EXAMPLE), r"([\w-]+)")
LEFT_OUT = re.search(
    r"leave out two folders in it: `(\w+)` .*? and `(\w+)` ", index.words
)


def code_in(log):
    codes = re.findall(CODE, log)
    assert codes, f"there is no setup code in:\n{log}"
    return codes[-1]


def publish(image, name=PUBLISHED):
    """Puts an image where the whole world gets it."""
    world.succeed(
        f"{image} | skopeo --insecure-policy copy --dest-tls-verify=false "
        f"docker-archive:/dev/stdin docker://127.0.0.1:5000/{name}"
    )


def version(container="ferrex"):
    label = f"docker inspect -f '{VERSION}' {container}"
    return server.succeed(label).strip()


def logs(container="ferrex"):
    return server.succeed(f"docker logs {container} 2>&1")


def owners(folder):
    found = f"find {folder} -printf '%U:%G\\n' | sort -u"
    return server.succeed(found).split()


def edit(file, changes):
    """Replaces parts of a file, as somebody does in an editor."""
    text = server.succeed(f"cat {file}")
    for old, new in changes.items():
        assert text.count(old) == 1, f"{old!r} is not there once:\n{text}"
        text = text.replace(old, new)
    write(file, text)


def write(file, text):
    server.succeed(f"printf %s {shlex.quote(text)} > {file}")


def bring_films(folder):
    server.succeed(
        f"mkdir -p '{folder}/films/Metropolis (1927)'",
        f"echo A film > '{folder}/films/Metropolis (1927)/Metropolis.mkv'",
    )


def opens():
    machine.wait_until_succeeds(f"curl -fsS {API}/setup/status", timeout=300)


def first_evening(code):
    """From the setup code to a library, in the browser on the laptop."""
    opens()
    visit("first-evening", code)
    sign_in("anna")


def everything_is_there():
    """What the first evening left, for somebody who knows the password."""
    opens()
    visit("finds-everything")
    sign_in("anna")


def needs():
    """What the console says that the server needs."""
    said = ask("POST", "/admin/health/look")["needs"]
    # Without the internet nobody has a key, nor a title for the film.
    known = ["metadata", "match"]
    return [one for one in said if one["key"].split(":")[0] not in known]


def all_is_well():
    """Whoever followed the guide has nothing left to install or to map."""
    assert not needs(), needs()


def may_use_the_graphics(container):
    group = server.succeed("stat -c %g /dev/dri/renderD128").strip()
    status = server.succeed(f"docker exec {container} cat /proc/1/status")
    groups = re.search("^Groups:(.*)$", status, re.MULTILINE)[1].split()
    assert group in groups, f"{group} is not in {groups}"


def back_up(folder):
    """Copies the folder for /config to /srv/copy, while the server runs."""
    visit("backs-up")
    left_out = " ".join(f"! -name {name}" for name in LEFT_OUT.groups())
    server.succeed(
        "mkdir /srv/copy",
        f"find {folder} -mindepth 1 -maxdepth 1 {left_out} "
        "-exec cp -a -t /srv/copy {} +",
    )


start_all()
world.wait_for_unit("multi-user.target")
server.wait_for_unit("multi-user.target")
