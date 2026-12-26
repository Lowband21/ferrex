# Anna has a machine with NixOS, and the flake for it that the page prints.

guide = Guide("nixos")
HERE = "/etc/nixos"
KEPT = "/var/lib/ferrex"


def types(commands):
    """She types commands into a terminal, just as they are printed."""
    words = shlex.quote(f"set -e\n{commands}")
    return server.succeed(f"su -l anna -c {words} 2>&1")


def github(repository, branch, archive):
    """GitHub has this archive now, as the last commit of the branch."""
    commit = Path(archive).name.split("-", 1)[1].removesuffix(".tar.gz")
    says = json.dumps({"sha": commit, "commit": {"tree": {"sha": commit}}})
    commits = f"/srv/api.github.com/repos/{repository}/commits"
    archives = f"/srv/github.com/{repository}/archive"
    world.succeed(
        f"mkdir -p {commits} {archives}",
        f"ln -s {archive} {archives}/{commit}.tar.gz",
        f"echo {shlex.quote(says)} > {commits}/{branch}",
    )
    return commit


def is_from(commit):
    said = machine.succeed("curl -fsS http://192.168.1.1:3000/health")
    revision = json.loads(said)["revision"]
    assert revision == commit, revision


with subtest("From a configuration without Ferrex to the first evening"):
    github("NixOS/nixpkgs", "nixos-unstable", NIXPKGS)
    commit = github("Lowband21/ferrex", "HEAD", RELEASES[0])
    server.succeed(
        f"cp {CERTIFICATE} /etc/world.pem",
        f"mkdir -p {HERE}",
        f"install -m 644 {CONFIGURATION} {HERE}/configuration.nix",
    )
    guide.says("Add Ferrex to your system flake. This example names the host")
    write(f"{HERE}/flake.nix", guide.block())
    bring_films("/srv/media")
    server.succeed("chmod -R o= /srv/media")
    guide.says("Apply the configuration to start Ferrex and PostgreSQL.")
    print(types(guide.block()))
    guide.says("the `ferrex` user. Grant it read access to `mediaRoot`.")
    server.succeed("chgrp -R ferrex /srv/media")
    guide.says("NixOS generates a setup token for the first account.")
    code = types(guide.block()).strip().removeprefix("FERREX_SETUP_TOKEN=")
    guide.says("Open `http://ADDRESS:3000`.")
    first_evening(code)
    all_is_well()
    is_from(commit)

with subtest("Everything is lost but a copy"):
    guide.says(f"Back up `{KEPT}`. Its `backups` folder contains database archives.")
    back_up(KEPT)
    server.succeed(
        "systemctl stop ferrex-server ferrex-db-migrate ferrex-db-extensions "
        "ferrex-secrets-init postgresql",
        f"rm -r {KEPT} /var/lib/postgresql",
        f"mv /srv/copy {KEPT}",
        # As when the machine starts.
        "systemctl start multi-user.target",
    )
    everything_is_there()

with subtest("Update, with another disk for the backups"):
    guide.says("set the backup destination in your NixOS configuration.")
    text = server.succeed(f"cat {HERE}/configuration.nix")
    more = guide.block("Storage on another disk")
    write(f"{HERE}/configuration.nix", text.removesuffix("}\n") + more + "}\n")
    folder = re.search('"(.*)"', more)[1]
    guide.says("Create the backup directory and give the `ferrex` user write access.")
    server.succeed(f"install -d -o ferrex -g ferrex {folder}")
    commit = github("Lowband21/ferrex", "HEAD", RELEASES[1])
    print(types(guide.block("Update")))
    everything_is_there()
    is_from(commit)
    all_is_well()
    visit("backs-up")
    server.succeed(f"ls {folder}/*.tar")

with subtest("The flake of Ferrex as it is"):
    server.succeed(f"{REAL}/bin/switch-to-configuration test 2>&1")
    everything_is_there()
    all_is_well()

guide.is_done()
