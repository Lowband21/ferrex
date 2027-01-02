"""Run Ferrex's separate test app over a configured TV connection.

The launcher owns the key and destination. Only this process talks to the
installer. Both sides verify the test process before starting the exercise.
"""
import argparse
from contextlib import contextmanager, suppress
import fcntl
import hashlib
import io
import json
import os
from pathlib import Path
import re
import shlex
import subprocess
import sys
import tarfile
import tempfile
import time

from PIL import Image

from package import MOVIES, PAYLOAD, TEST_ENTRY, TEST_ID, ENTRY

IPK = Path(__file__).with_name("exercise.ipk")
SAM = "com.webos.service.applicationManager"
INSTALL = "com.webos.appInstallService/dev"
DEV = "/media/developer/apps/usr/palm/applications"
APP = f"{DEV}/{TEST_ID}"
TRANSFER = "/tmp/ferrex-tv-check"
PAGES = (
    "SignIn", "TenFootHome", "HomeScrolled", "SearchTyped", "HomeRestored", "HomeTop",
    "Browse", "Collections", "Account", "TenFootDetail", "TenFootSeriesDetail",
    "TenFootEpisodeDetail", "TenFootSeasonDetailScrolled", "TenFootChannelsBrowse",
    "TenFootChannelsCreate", "TenFootChannelsLineup", "TenFootChannelsTurn",
)
SIGNALS = dict(zip(MOVIES, ("SDR", "SDR", "HDR10", "HLG", "DV5", "DV8", "DV8", "SDR"), strict=True))
FRAMES = (*PAGES, *MOVIES)
END = re.compile(
    r"MOVIE end=([a-z0-9.]+) loads=(\d+) releases=(\d+) video=(\d+) audio=(\d+) "
    r"picture=1 sound=1 drains=1 stage=(\d+) buffer=(\d+) stalls=(\d+) drops=(\d+)"
)
RESULT = re.compile(r"RESULT ok=([01]) cleanup=([01]) elapsed_ms=(\d+) rss_kib=(\d+)")


class Error(Exception):
    pass


def require(condition, message):
    if not condition:
        raise Error(message)


def digest(data):
    return hashlib.sha256(data).hexdigest()


def bundle(path=IPK):
    """Allow only the disposable app, never an arbitrary IPK or service."""
    require(path.is_file() and not path.is_symlink(), "Missing test IPK")
    data = path.read_bytes()

    def read(*args):
        return subprocess.check_output(["ar", args[0], path, *args[1:]])

    def archive(name):
        return tarfile.open(fileobj=io.BytesIO(read("p", name)), mode="r:gz")

    require(read("t").splitlines() == [b"debian-binary", b"control.tar.gz", b"data.tar.gz"]
            and read("p", "debian-binary") == b"2.0\n", "Unexpected IPK format")
    with archive("control.tar.gz") as control:
        [file] = control.getmembers()
        require(file.name == "./control" and file.isfile(), "Unexpected installer hook")
        keys = [line for line in control.extractfile(file).read().decode().splitlines()
                if line.startswith("Package:")]
        require(keys == [f"Package: {TEST_ID}"], "Wrong test ID")
    expected = ((PAYLOAD - {ENTRY}) | {TEST_ENTRY, "appinfo.json", "build-info.json"}
                | {"fixtures/" + name for name in MOVIES})
    binaries = {}
    root = f"./usr/palm/applications/{TEST_ID}/"
    with archive("data.tar.gz") as files:
        for item in files:
            name = item.name.removeprefix(root)
            require(item.name.startswith(root) and item.isfile() and name in expected
                    and item.mode == (0o755 if name == TEST_ENTRY else 0o644),
                    "Unexpected test payload")
            expected.remove(name)
            if name == "appinfo.json":
                info = json.load(files.extractfile(item))
                require(info["id"] == TEST_ID and info["main"] == TEST_ENTRY
                        and info["type"] == "native" and info["requiredACG"] == [], "Wrong application")
            if name == TEST_ENTRY or name.startswith("lib/"):
                elf = files.extractfile(item).read()
                require(elf.startswith(b"\x7fELF\x01\x01") and elf[18:20] == b"\x28\0", "Not an ARM ELF")
                if name == TEST_ENTRY:
                    require(b"FERREX_TV_QA_OUTPUT" in elf, "Missing test driver")
                binaries[name] = digest(elf)
    require(not expected and path.read_bytes() == data, "Incomplete or changed test app")
    return data, binaries


def identity(lines, pid):
    require(len(lines) == 5 and lines[-1] == f"READY pid={pid}", "No handshake with the app")
    for ids in lines[:2]:
        values = ids.split()
        require(len(values) == 4 and len(set(values)) == 1 and re.fullmatch(r"[1-9]\d*", values[0]),
                "Elevated or changing identity")
    require(all(re.fullmatch("0+", cap) for cap in lines[2:4]), "Application has capabilities")


def measurements(raw):
    """Accept the same restricted telemetry from the host rehearsal and the TV."""
    return [line for line in raw.decode("ascii", errors="replace").splitlines()
            if re.fullmatch(r"(?:FRAME|MOVIE|MOVIES|DECODER|PLANE|PAUSE|JUMP|STANDBY|CAPTION|SOUND|FAULT|RESULT)"
                            r" [A-Za-z0-9.=_() -]{1,232}", line)]


def monitor(pid, same, temp):
    """Keep the verified app's log readable even if the jail disappears."""
    log = temp + "/result.log"
    return f"""{same} && test -f {log} && test ! -L {log} || exit 1
        exec 3<{log}
        count=0
        while test "$count" -lt 112; do
            if ! ( {same} ) 2>/dev/null; then
                echo 'FAULT app=closed'
                break
            fi
            if grep -q '^RESULT ' {log} 2>/dev/null; then break; fi
            awk -v t="$count" '/^VmRSS:/ {{print "TRACE second="t" rss_kib="$2}}' /proc/{pid}/status
            sleep 1
            count=$((count + 1))
        done
        if test "$count" -eq 112; then echo 'FAULT app=timeout'; fi
        tail -c 32768 <&3"""


def record(raw, output):
    lines = measurements(raw)
    result = RESULT.fullmatch(lines[-1]) if lines else None
    if not result or result.groups()[:2] != ("1", "1") or any(row.startswith("FAULT ") for row in lines):
        # Persist just the last few memory samples and input/capture markers.
        # Never include general player logs or a panic payload.
        for pattern in (rb"second=[0-9]+ rss_kib=[0-9]+", rb"(?:saved|key)=[A-Za-z]+"):
            samples = re.findall(rb"(?m)^TRACE (" + pattern + rb")$", raw)
            lines.extend("FAULT " + sample.decode("ascii") for sample in samples[-4:])
    (output / "device.log").write_text("".join(line + "\n" for line in lines))
    return lines


def assess_scenes(rows):
    def expect(pattern):
        row = next(rows, "")
        match = re.fullmatch(pattern, row)
        require(match, f"Missing or out-of-order evidence near {row[:40] or 'end of log'}")
        return match

    for page in PAGES:
        lit = expect(rf"FRAME page={page} bright=(\d+)")
        require(1000 < int(lit[1]) <= 1920 * 1080, "Blank screen")
    for name, signal in SIGNALS.items():
        expect("MOVIE begin=" + re.escape(name))
        expect("DECODER load=1 signal=" + signal)
        plane = expect(r"PLANE transparent=(\d+) controls=(\d+)")
        require(1_600_000 < int(plane[1]) < 1920 * 1080 and int(plane[2]) > 150, "Obscured video")
        loads, stage = 1, 0
        if name == "avc.mp4":
            loads, stage = 2, 5
            require(int(expect(r"PAUSE drift_ms=(\d+)")[1]) < 50, "Clock moved during pause")
            expect("DECODER load=2 signal=SDR")
            require(1850 <= int(expect(r"JUMP ms=(\d+)")[1]) < 4000, "Seek missed")
        if name == "hevc.mkv":
            loads, stage = 2, 3
            expect("DECODER load=2 signal=SDR")
            resume = expect(r"STANDBY before_ms=(\d+) after_ms=(\d+) releases=1")
            require(abs(int(resume[1]) - int(resume[2])) < 1100, "Standby lost the position")
        if name == "tracks.mkv":
            loads = 2
            for kind in ("text", "styled", "picture"):
                caption = expect(rf"CAPTION kind={kind} pixels=(\d+)")
                require(int(caption[1]) > 100, "Missing subtitle")
            expect("CAPTION cleared=1")
            expect("DECODER load=2 signal=SDR")
            audio = expect(r"SOUND before_ms=(\d+) after_ms=(\d+) loads=2")
            require(abs(int(audio[1]) - int(audio[2])) < 1100, "Track change lost the position")
        end = expect(END)
        require(end[1] == name and int(end[2]) == int(end[3]) == loads and int(end[6]) == stage,
                "Missing release or playback action")
        require(int(end[4]) >= 48 and int(end[5]) >= 50 and 0 < int(end[7]) <= 24 * 1024**2,
                "Unexpected packet count or size")
    expect(f"MOVIES finished={len(MOVIES)}")


def assess(lines):
    rows = iter(lines)
    assess_scenes(rows)
    result = RESULT.fullmatch(next(rows, ""))
    require(result and result[1] == result[2] == "1" and int(result[4]) and next(rows, None) is None,
            "TV check did not finish cleanly")
    return dict(films=len(MOVIES), pages=len(PAGES), elapsed_ms=int(result[3]), peak_kib=int(result[4]))


def screenshot(raw, movie):
    with Image.open(io.BytesIO(raw)) as image:
        require(image.format == "PNG" and image.size == (1920, 1080) and image.mode == "RGBA",
                "Unexpected screenshot format")
        image.load()
        alpha = image.getchannel("A").histogram()
        require(sum(alpha[129:]) > 150, "Empty screen")
        if movie:
            require(alpha[0] > 1_600_000, "Film controls hide the video")
    return raw


@contextmanager
def connected(launcher, wake):
    """Multiplex only the supplied connection. Never fall back to another login."""
    with tempfile.TemporaryDirectory(prefix="ferrex-tv-") as tmp:
        socket = Path(tmp, "ssh")
        client = ["ssh", "-F", "/dev/null", "-S", str(socket), "-T", "-oProxyCommand=false",
                  "-oBatchMode=yes", "-oForwardAgent=no", "-oClearAllForwardings=yes"]
        target = ["--", "ferrex-tv.invalid"]
        if wake:
            subprocess.run([wake], timeout=20, stdin=subprocess.DEVNULL, capture_output=True)
        try:
            for wait in (0, 3, 6, 10):
                time.sleep(wait)
                try:
                    attempt = subprocess.run(
                        [launcher, "-T", "-oBatchMode=yes", "-oForwardAgent=no", "-oClearAllForwardings=yes",
                         "-oConnectTimeout=7", "-oControlMaster=yes", "-oControlPersist=30s",
                         "-S", str(socket), "true"],
                        timeout=15, stdin=subprocess.DEVNULL, capture_output=True,
                    )
                except subprocess.TimeoutExpired:
                    continue
                if not attempt.returncode and socket.is_socket():
                    break
                if socket.exists() or not wake or b"Permission denied" in attempt.stderr:
                    raise Error("The configured connection was refused")
            else:
                raise Error("TV unavailable")
            yield Television(client + target)
        finally:
            if socket.is_socket():
                with suppress(subprocess.TimeoutExpired):
                    subprocess.run(client + ["-O", "exit", *target], capture_output=True, timeout=5)


class Television:
    def __init__(self, client):
        self.client = client

    def run(self, command, *, data=b"", timeout=10, optional=False):
        result = subprocess.run([*self.client, command], input=data, timeout=timeout, capture_output=True)
        if result.returncode:
            if optional:
                return b""
            raise Error(f"Remote command failed ({result.returncode})")
        return result.stdout

    def application(self, method, optional=False):
        args = ["luna-send", "-f", "-n", "1", f"luna://{SAM}/{method}", json.dumps({"id": TEST_ID})]
        raw = self.run(shlex.join(args) + " </dev/null 2>&1")
        try:
            reply = json.loads(raw[raw.index(b"{"):raw.rindex(b"}") + 1])
        except ValueError:
            raise Error("Invalid reply from application manager") from None
        require(isinstance(reply, dict) and isinstance(reply.get("returnValue"), bool),
                "No reply from application manager")
        require(optional or reply["returnValue"], f"TV refused {method}")
        return reply

    def install(self, remove=False):
        payload = {"id": TEST_ID, "subscribe": True}
        method = "remove" if remove else "install"
        if not remove:
            payload["ipkUrl"] = f"{TRANSFER}/exercise.ipk"
        request = shlex.join(["luna-send-pub", "-n", "100", "-w", "20000", f"luna://{INSTALL}/{method}",
                              json.dumps(payload, separators=(",", ":"))])
        ready = f"test ! -e {APP} && test ! -L {APP}" if remove else f"test -f {APP}/appinfo.json"
        # Installation is a subscription. Close only this subscription once
        # its result is visible, then verify registration independently.
        self.run(f"""{request} >/dev/null 2>&1 &
          observer=$!
          count=0
          while test "$count" -lt 20; do
            if {ready}; then break; fi
            kill -0 "$observer" 2>/dev/null || break
            sleep 1
            count=$((count + 1))
          done
          kill "$observer" 2>/dev/null || :
          wait "$observer" 2>/dev/null || :""", timeout=27)
        for _ in range(20):
            if self.run(f"{ready} && echo yes", optional=True).strip() == b"yes":
                info = self.application("getAppInfo", optional=True).get("appInfo") or {}
                if (not info if remove else info.get("id") == TEST_ID):
                    return
            time.sleep(0.5)
        raise Error(f"Could not confirm {method}")

    def matches(self, binaries):
        for name, expected in binaries.items():
            path = f"{APP}/{name}"
            found = self.run(f"test -f {path} && test ! -L {path} && sha256sum {path}", optional=True)
            if found.split(b" ", 1)[0] != expected.encode():
                return False
        return True

    @contextmanager
    def installed(self, data, binaries):
        # A fixed, exclusive directory on the set serializes different hosts too.
        self.run(f"umask 022 && mkdir {TRANSFER}")
        path = f"{TRANSFER}/exercise.ipk"
        try:
            for base in (DEV, "/media/cryptofs/apps/usr/palm/applications", "/usr/palm/applications"):
                dest = f"{base}/{TEST_ID}"
                require(self.run(f"test ! -e {dest} && test ! -L {dest} && echo clear", optional=True).strip()
                        == b"clear", "A test installation already exists")
            require(not self.application("getAppInfo", optional=True).get("appInfo"),
                    "An existing app registration must be left alone")
            copied = self.run(f"umask 022; cat >{path} && sha256sum {path}", data=data, timeout=100)
            require(copied.startswith(digest(data).encode() + b" "), "Transfer checksum mismatch")
            try:
                self.install()
                require(self.matches(binaries), "Installed executable or libraries changed")
                yield
            finally:
                if self.matches(binaries):
                    self.application("closeByAppId", optional=True)
                    self.install(remove=True)
                elif self.run(f"test ! -e {APP} && echo gone", optional=True).strip() != b"gone":
                    raise Error("Cannot safely remove a different installation")
        finally:
            self.run(f"rm -f {path} && rmdir {TRANSFER}")

    def launch(self):
        self.application("launch")
        for _ in range(65):
            time.sleep(0.15)
            raw = self.run(f"pidof {TEST_ENTRY}", optional=True).strip()
            if not re.fullmatch(rb"[1-9][0-9]{0,8}", raw) or int(raw) < 2:
                continue
            pid = int(raw)
            process = f"/proc/{pid}"
            temp = f"{process}/root/tmp/ferrex-tv-{pid}"
            log = temp + "/result.log"
            same = (f"test ! -L {temp} && test -d {temp} && "
                    f"exe=$(stat -Lc '%d:%i' {process}/exe) && test -n \"$exe\" && "
                    f"test \"$exe\" = \"$(stat -Lc '%d:%i' {APP}/{TEST_ENTRY})\"")
            rows = self.run(
                f"{same} && test -f {log} && test ! -L {log} && "
                f"test \"$(stat -c '%d:%i' /.)\" != \"$(stat -c '%d:%i' {process}/root/.)\" && "
                f"awk '/^Uid:|^Gid:/ {{print $2,$3,$4,$5}} /^CapEff:|^CapPrm:/ {{print $2}}' {process}/status && "
                f"head -n1 {log}", optional=True,
            ).decode().splitlines()
            if rows and len(rows) == 5:
                identity(rows, pid)
                self.run(f"{same} && kill -USR1 {pid}")
                return pid, same, temp
        raise Error("No verified sandbox. The test did not start.")

    def capture(self, output):
        pid, same, temp = self.launch()
        lines = record(self.run(monitor(pid, same, temp), timeout=135), output)
        require("FAULT app=closed" not in lines, "TV app closed before finishing")
        require("FAULT app=timeout" not in lines, "TV exercise timed out")
        require(any(RESULT.fullmatch(row) for row in lines), "Missing TV result")
        try:
            result = assess(lines)
            # Read only images rendered by this app from synthetic fixtures.
            # The hardware video plane remains transparent in these overlays.
            for name in FRAMES:
                path = f"{temp}/frames/{name}.png"
                content = self.run(f"{same} && test ! -L {temp}/frames && test ! -L {path} && "
                                   f"test -f {path} && head -c 9000000 {path}")
                (output / f"{name}.png").write_bytes(screenshot(content, name in MOVIES))
            return result
        finally:
            self.run(f"{same} && kill -USR1 {pid}")
            for _ in range(20):
                time.sleep(0.1)
                if self.run(f"{same} && echo alive", optional=True).strip() != b"alive":
                    break


@contextmanager
def exclusive():
    directory = Path(os.environ.get("XDG_RUNTIME_DIR", tempfile.gettempdir()))
    path = directory / f"ferrex-tv-{os.getuid()}.lock"
    fd = os.open(path, os.O_CREAT | os.O_RDWR | os.O_NOFOLLOW, 0o600)
    try:
        try:
            fcntl.flock(fd, fcntl.LOCK_EX | fcntl.LOCK_NB)
        except BlockingIOError:
            raise Error("Another TV test is running") from None
        yield
    finally:
        os.close(fd)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--ssh", help="SSH launcher for one TV, with the destination already selected")
    parser.add_argument("--wake", help="optional wake command for that TV")
    parser.add_argument("--output", type=Path, help="new directory to create for this run")
    parser.add_argument("--verify-only", action="store_true", help="check the bundle without connecting")
    args = parser.parse_args()
    data, binaries = bundle()
    if args.verify_only:
        print("Verified", TEST_ID, digest(data))
        return
    if not args.ssh or args.output is None:
        parser.error("supply --ssh and --output")
    with exclusive():
        args.output.mkdir(mode=0o700)
        with connected(args.ssh, args.wake) as tv, tv.installed(data, binaries):
            result = tv.capture(args.output)
        result.update(ipk_sha256=digest(data), removed=True, screenshots=len(FRAMES))
        record = json.dumps(result, sort_keys=True)
        (args.output / "result.json").write_text(record + "\n")
        print(record)


if __name__ == "__main__":
    try:
        main()
    except (Error, OSError, ValueError, subprocess.SubprocessError) as error:
        print(f"TV check failed: {error}", file=sys.stderr)
        sys.exit(1)
