"""Build the two JVM test libraries and their Kotlin bindings in a shared, host-only Cargo target."""
import contextlib
import fcntl
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import time

from native_inputs import GENERATOR, LIBRARIES, REPO, fingerprint, input_groups


@contextlib.contextmanager
def host_target(repo, module, target):
    """Guard both the build and bindgen's read of Cargo's output across checkouts."""
    target.mkdir(parents=True, exist_ok=True)
    with (target / ".build-lock").open("a") as lock:
        fcntl.flock(lock, fcntl.LOCK_EX)
        stamp = target / ".inputs.json"
        try:
            previous = json.loads(stamp.read_text())
        except (FileNotFoundError, ValueError):
            previous = {}
        if not isinstance(previous, dict):
            previous = {}
        common, packages = input_groups(repo, module)
        # The per-module driver is a Gradle input. Cargo sees its command-line
        # choices directly. Only workspace-wide inputs affect both compiles.
        shared = fingerprint([p for p in common if not p.is_relative_to(repo / "mobile")], repo)
        changed = []
        # Never trust an identity after a partial build, including a failed
        # generator. Another checkout may share only some of these packages.
        stamp.unlink(missing_ok=True)
        now = time.time_ns()
        for directory, files in sorted(packages.items()):
            identity = [shared, fingerprint(files, repo)]
            record = previous.get(directory)
            if (not isinstance(record, dict) or record.get("identity") != identity or
                    not isinstance(record.get("changed_ns"), int)):
                changed.append(directory)
                record = previous[directory] = {"identity": identity, "changed_ns": now}
            if not os.environ.get("FERREX_SOURCES_DATED"):
                # Cargo checks mtimes per feature set. One module may have
                # rebuilt this package while the other still has old objects.
                # Restore its last change time even on a backdated checkout,
                # without making unchanged crates newer than their artifacts.
                for path in files:
                    info = path.stat()
                    if info.st_mtime_ns < record["changed_ns"]:
                        os.utime(path, ns=(info.st_atime_ns, record["changed_ns"]))
        print(f"{module} host: changed packages: {', '.join(changed) or 'none'}", flush=True)
        yield
        stamp.write_text(json.dumps(previous, sort_keys=True))


def build_host(module, out):
    crate = LIBRARIES[module]
    target = Path(os.environ.get("CARGO_TARGET_DIR", REPO / "target")).resolve() / "android-host-ffi"
    env = dict(os.environ, CARGO_TARGET_DIR=str(target))
    env.pop("CARGO_BUILD_BUILD_DIR", None)
    triple = re.search(r"^host: (\S+)$", subprocess.check_output(["rustc", "-vV"], text=True), re.M)[1]

    def cargo(*args):
        # The dev shell normally optimizes third-party crates at level 3. The
        # host libraries and CLI never ship. Keep dev assertions and unwinding.
        command = ["cargo", "--config", 'profile.dev.package."*".opt-level=0',
                   "--config", 'profile.dev.package."*".debug="none"',
                   "--config", 'profile.dev.debug="none"', *args, "--locked", "--target", triple]
        print("+", *command, flush=True)
        subprocess.run(command, cwd=REPO, env=env, check=True)

    with host_target(REPO, module, target):
        # Keep CLI features out of the library, and skip unused staticlibs and rlibs.
        cargo("rustc", "-p", crate, "--lib", "--crate-type", "cdylib")
        debug = target / triple / "debug"
        generator = env.get("FERREX_HOST_BINDGEN")
        if not generator or not env.get("FERREX_DEV_COMMIT") or env.get("FERREX_SOURCES_DATED"):
            cargo("build", "-p", GENERATOR, "--bin", "uniffi-bindgen")
            generator = debug / "uniffi-bindgen"
        else:
            print(f"{module} host: using {generator}", flush=True)
        library = out / "hostLib" / ("lib" + crate.replace("-", "_") + ".so")
        library.parent.mkdir(parents=True, exist_ok=True)
        temporary = library.with_suffix(".so.tmp")
        shutil.copyfile(debug / library.name, temporary)
        temporary.replace(library)
        kotlin = out / "uniffi" / "kotlin"
        if kotlin.exists():
            shutil.rmtree(kotlin)
        kotlin.mkdir(parents=True)
        subprocess.run([generator, "generate", "--library", library, "--language", "kotlin",
                        "--out-dir", kotlin, "--no-format", "--metadata-no-deps"], cwd=REPO, env=env, check=True)
        if not any(kotlin.rglob("*.kt")):
            raise SystemExit("uniffi-bindgen produced no Kotlin bindings")
