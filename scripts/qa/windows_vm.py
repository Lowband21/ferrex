#!/usr/bin/env python3
"""Ferrex's Windows test VM: build its image's stages, and run the player in it from a check.

    legion-queue check --shell windows-vm --timeout 3600 -- scripts/qa/windows-vm run [SCENE...]
    legion-queue log check-ID --tail 2000 --by HARNESS/MODEL | scripts/qa/windows-vm unpack DIR
    scripts/qa/windows-vm scenes

A run restores a GPU-less Windows 11 VM from the image's saved state (nix/windows/image) in a few
seconds, inserts a disc holding the build, generated test media and the scenes' job script, and
lets the in-guest agent (nix/windows/image/agent.ps1) run it on the desktop. At each checkpoint it
takes a screenshot of the screen as Windows composed it, through QEMU, so video drawn by any API
shows, and it can send mouse and keyboard input. Direct3D renders through WARP, Windows' software
rasterizer; Vulkan, when a scene asks for it, through Mesa's lavapipe. The VM has no network, uses
4 GiB and 4 vCPUs while the run lasts, and is thrown away at the end.

It needs KVM: /dev/kvm in the check's sandbox, which the installed policy's [build.devices]
grants only to the windows-vm shell (`legion-queue devices-policy`). docs/windows-validation.md
describes the loop. Screenshots come back in the check's log as Legion's phone emulator returns
them: `SHOT NAME.EXT`, base64 lines of 288 characters, `END-SHOT`.
"""
from __future__ import annotations

import argparse
import base64
import contextlib
import dataclasses
import hashlib
import io
import json
import os
import re
import shutil
import socket
import subprocess
import sys
import tempfile
import time
import uuid
from pathlib import Path

REPO = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(REPO / "nix" / "windows" / "image"))

from vm import (  # noqa: E402  the machine, shared with the image's stages
    CPUS, HEIGHT, MACHINE, MEMORY_MIB, WIDTH, Failure, Qmp, Agent, Vm, imports_of, pe_closure,
    qemu_argv, say, short_runtime, stage,
)

JOB_LABEL = "FERREXJOB"
RUST_TARGET = "x86_64-pc-windows-gnullvm"

# What the check's log can carry (Legion keeps 2000 lines of at most 300 characters).
SHOT_LINE = 288
SHOT_LINES = 1850
SHOT_BYTES = 150_000

@contextlib.contextmanager
def one_at_a_time(wait_seconds=1200):
    """Checks share the host's network namespace: an abstract socket keeps runs apart."""
    lock = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
    deadline = time.monotonic() + wait_seconds
    while True:
        try:
            lock.bind("\0ferrex-windows-vm")
            break
        except OSError:
            if time.monotonic() > deadline:
                raise Failure(f"another Windows VM run held the VM for {wait_seconds} s")
            time.sleep(5)
    try:
        yield
    finally:
        lock.close()


def require_kvm():
    if not os.access("/dev/kvm", os.R_OK | os.W_OK):
        raise Failure("no /dev/kvm in this sandbox: run in the windows-vm shell (legion-queue check "
                      "--shell windows-vm), which the installed policy grants KVM (legion-queue devices-policy)")


# --- Scenes -----------------------------------------------------------------------------------

@dataclasses.dataclass
class Scene:
    """One thing a run does in the VM: a job-script fragment that sets $process for a program it
    starts, and what must be true of its screenshot and logs."""
    name: str
    about: str
    script: str
    needs: tuple = ()                 # "player", "mpv", "media"
    vulkan: bool = False              # lavapipe registered with the Vulkan loader while it runs
    checks: tuple = ()                # ("shot", NAME) | ("log", FILE, REGEX) | ("bars", NAME, COLOURS)
    fetch: tuple = ()                 # files under the job's out folder whose tails the log shows


# The Vulkan loader ignores VK_DRIVER_FILES in an elevated process, as the agent and what it starts
# are, so a scene that wants lavapipe registers it where the loader looks, for the scene alone.
LAVAPIPE_ICD = "C:\\ferrex\\mesa\\lvp_icd.x86_64.json"
DRIVERS_KEY = "HKLM:\\SOFTWARE\\Khronos\\Vulkan\\Drivers"

# The test media's frame, from FFmpeg's testsrc2, is six bars of these colours, left to right, under
# shapes that move. A ("bars", NAME, COLOURS) check reads them back from the program's window.
TESTSRC2_BARS = ("red", "green", "yellow", "blue", "magenta", "cyan")
# The same bars with red and blue swapped.
SWAPPED_BARS = ("blue", "green", "cyan", "red", "magenta", "yellow")


def mpv_scene(name, api, vulkan=False, bars=TESTSRC2_BARS):
    log = f"{name}.mpv.log"
    device, device_arg = "", ""
    if vulkan:
        # libplacebo passes over software devices unless one is named, so ask mpv for lavapipe's
        # exact name (it carries the LLVM version) and name it.
        device = f"""
$probe = Start-Program '{name}-devices' "$Job\\mpv\\mpv.exe" @('--no-config', '--vo=gpu-next', '--gpu-api=vulkan',
    '--vulkan-device=help')
$null = $probe.WaitForExit(60000)
$listed = Get-Content -Raw (Join-Path $Out '{name}-devices.stdout.log')
$device = [regex]::Match($listed, "'(llvmpipe[^']*)'").Groups[1].Value
if (-not $device) {{ throw "mpv listed no lavapipe device: $listed" }}
Log "lavapipe device: $device"
"""
        device_arg = ', "--vulkan-device=$device"'
    return Scene(
        name=name,
        about=f"mpv.exe from the Windows libmpv plays generated 720p H.264 in its own window with gpu-api={api}",
        needs=("mpv", "media"),
        vulkan=vulkan,
        script=f"""{device}
$process = Start-Program '{name}' "$Job\\mpv\\mpv.exe" @('--no-config', "--log-file=$Out\\{log}",
    '--msg-level=all=v', '--vo=gpu-next', '--gpu-api={api}', '--hwdec=no', '--loop-file=inf',
    '--geometry=1280x720+80+60', '--force-window=immediate'{device_arg}, "$Job\\media\\h264-720p.mp4")
Wait-MainWindow $process 60 | Out-Null
Start-Sleep -Seconds 6
Checkpoint '{name}' $process | Out-Null
Stop-Program $process | Out-Null
""",
        checks=(("shot", name), ("log", log, r"VO: \[gpu-next\] 1280x720"), ("bars", name, bars)),
        fetch=(log, f"{name}.stderr.log", f"{name}.stdout.log") + ((f"{name}-devices.stdout.log",) if vulkan else ()),
    )


def player_scene(name, backend, environment, vulkan=False):
    return Scene(
        name=name,
        about=f"ferrex-player's first screen with wgpu on {backend}",
        needs=("player",),
        vulkan=vulkan,
        script=f"""
$process = Start-Program '{name}' "$Job\\player\\ferrex-player.exe" @() {environment}
Wait-MainWindow $process 90 | Out-Null
Start-Sleep -Seconds 10
Checkpoint '{name}' $process | Out-Null
Stop-Program $process | Out-Null
""",
        checks=(("shot", name),),
        fetch=(f"{name}.stderr.log", f"{name}.stdout.log"),
    )


SCENES = {scene.name: scene for scene in (
    Scene(
        name="probes",
        about="what Windows offers this VM: its display adapters, Direct3D (dxdiag), the Vulkan drivers "
              "and the state of its licence",
        script=r"""
Get-CimInstance Win32_VideoController | Format-List Name, DriverVersion, VideoModeDescription |
    Out-String | ForEach-Object { Save-Text 'adapters.txt' $_ }
Start-Process dxdiag.exe -ArgumentList '/whql:off', "/t $(Join-Path $Out 'dxdiag.txt')" -Wait
Get-ChildItem C:\ferrex\mesa\*.json | ForEach-Object { $_.Name } | Out-String | ForEach-Object { Save-Text 'vulkan-icds.txt' $_ }
& cscript.exe //nologo "$env:SystemRoot\System32\slmgr.vbs" /dlv | Out-String | ForEach-Object { Save-Text 'licence.txt' $_ }
Checkpoint 'probes-desktop' | Out-Null
""",
        checks=(("log", "dxdiag.txt", r"Feature Levels:.*11_1"),),
        fetch=("adapters.txt", "vulkan-icds.txt", "licence.txt"),
    ),
    mpv_scene("mpv-d3d11", "d3d11"),
    # lavapipe lists R8G8B8A8 for a window, libplacebo picks it, and lavapipe's Windows presentation
    # shows it with red and blue swapped. Direct3D 11 with the same format, and wgpu's B8G8R8A8 on
    # lavapipe (player-vulkan), show the right colours. The scene expects the swap, so a change
    # there shows up.
    mpv_scene("mpv-vulkan", "vulkan", vulkan=True, bars=SWAPPED_BARS),
    player_scene("player-dx12", "DX12 (WARP)", "@{ WGPU_BACKEND = 'dx12'; RUST_LOG = 'info' }"),
    player_scene("player-vulkan", "Vulkan (lavapipe)", "@{ WGPU_BACKEND = 'vulkan'; RUST_LOG = 'info' }", vulkan=True),
)}
DEFAULT_SCENES = ("probes", "mpv-d3d11", "mpv-vulkan", "player-dx12", "player-vulkan")


def job_script(scenes):
    """job.ps1: each scene in turn; a scene that throws is reported and the next one still runs."""
    parts = ["# Generated by scripts/qa/windows_vm.py: the scenes of one run.",
             "$failures = @()",
             f"try {{ Set-Resolution {WIDTH} {HEIGHT} }} catch {{ Log ('resolution: ' + $_.Exception.Message) }}",
             "Log ('screen ' + (Get-Screen).width + 'x' + (Get-Screen).height)"]
    for scene in scenes:
        if scene.vulkan:
            parts.append(f"New-Item -Path '{DRIVERS_KEY}' -Force | Out-Null\n"
                         f"New-ItemProperty -Path '{DRIVERS_KEY}' -Name '{LAVAPIPE_ICD}' -Value 0 "
                         f"-PropertyType DWord -Force | Out-Null")
        parts.append(f"Log 'scene {scene.name}'\ntry {{{scene.script}}} catch {{\n"
                     f"    $failures += '{scene.name}: ' + $_.Exception.Message\n"
                     f"    Log ('scene {scene.name} failed: ' + $_.Exception.Message)\n"
                     f"    if ($process -and -not $process.HasExited) {{ Checkpoint '{scene.name}-failed' $process | Out-Null; Stop-Program $process | Out-Null }}\n"
                     f"}}\n$process = $null")
        if scene.vulkan:
            parts.append(f"Remove-ItemProperty -Path '{DRIVERS_KEY}' -Name '{LAVAPIPE_ICD}' -ErrorAction SilentlyContinue")
    parts.append("if ($failures.Count) { throw ($failures -join '; ') }")
    return "\n".join(parts) + "\n"


# --- Screenshots ---------------------------------------------------------------------------

def image_stats(png, box=None):
    """(mean, standard deviation, distinct colours in a sample) of the screenshot or its box."""
    from PIL import Image, ImageStat
    image = Image.open(io.BytesIO(png)).convert("RGB")
    if box:
        image = image.crop(box)
    stat = ImageStat.Stat(image)
    sample = image.resize((min(160, image.width), min(90, image.height)))
    return (sum(stat.mean) / 3, sum(stat.stddev) / 3, len(sample.getcolors(sample.width * sample.height)))


def window_box(window, screen, part="frame"):
    """The window's DWM frame (or its "client" area) within the screen, as a crop box, or None."""
    if not window or not window.get(part):
        return None
    left, top, right, bottom = window[part]
    left, top = max(0, left), max(0, top)
    right, bottom = min(screen[0], right), min(screen[1], bottom)
    return (left, top, right, bottom) if right - left > 8 and bottom - top > 8 else None


COLOUR_NAMES = {(1, 0, 0): "red", (0, 1, 0): "green", (1, 1, 0): "yellow", (0, 0, 1): "blue",
                (1, 0, 1): "magenta", (0, 1, 1): "cyan", (0, 0, 0): "black", (1, 1, 1): "white"}


def bar_colours(png, box):
    """The colours of six equal bars across the box, left to right. Each is named by the channels lit
    in the median of a strip down the middle of the bar's upper half, which testsrc2's moving shapes
    cross only in part."""
    from PIL import Image, ImageStat
    image = Image.open(io.BytesIO(png)).convert("RGB")
    left, top, right, bottom = box
    width, height = right - left, bottom - top
    colours = []
    for bar in range(6):
        middle = left + (2 * bar + 1) * width // 12
        strip = image.crop((middle - 4, top + height // 10, middle + 4, top + height // 2))
        colours.append(COLOUR_NAMES[tuple(int(value >= 128) for value in ImageStat.Stat(strip).median)])
    return tuple(colours)


def encode_shot(png, box=None, budget=SHOT_BYTES):
    """The screenshot (or its box) small enough for the log: PNG when it fits, else JPEG,
    halving its size until it does."""
    from PIL import Image
    image = Image.open(io.BytesIO(png)).convert("RGB")
    if box:
        image = image.crop(box)
    while True:
        out = io.BytesIO()
        image.save(out, "PNG", optimize=True)
        if out.tell() <= budget:
            return "png", out.getvalue()
        for quality in (85, 70):
            out = io.BytesIO()
            image.save(out, "JPEG", quality=quality)
            if out.tell() <= budget:
                return "jpg", out.getvalue()
        if image.width <= 320:
            return "jpg", out.getvalue()
        image = image.resize((image.width // 2, image.height // 2))


def print_shots(shots, room=SHOT_LINES):
    """Each (name, ext, bytes) that fits in `room` log lines, failures first, in the order taken."""
    texts = [(name, ext, base64.b64encode(data).decode()) for name, ext, data in shots]
    order = sorted(range(len(texts)), key=lambda index: not texts[index][0].endswith("-failed"))
    chosen = set()
    for index in order:
        lines = -(-len(texts[index][2]) // SHOT_LINE) + 2
        if lines <= room:
            room -= lines
            chosen.add(index)
    for index, (name, ext, text) in enumerate(texts):
        if index in chosen:
            print(f"SHOT {name}.{ext}")
            for start in range(0, len(text), SHOT_LINE):
                print(text[start:start + SHOT_LINE])
            print("END-SHOT", flush=True)
    left = [texts[index][0] for index in range(len(texts)) if index not in chosen]
    if left:
        say("left out of the log, ask for fewer scenes:", " ".join(left))


def unpack(directory, stream=sys.stdin):
    """Writes each SHOT in a check's log to DIRECTORY/NAME.EXT."""
    directory = Path(directory)
    directory.mkdir(parents=True, exist_ok=True)
    name, lines, written = None, [], 0
    for line in stream:
        line = line.strip()
        if line.startswith("SHOT "):
            name, lines = re.sub(r"[^A-Za-z0-9_.-]+", "-", line[5:].strip())[:60], []
        elif line == "END-SHOT" and name:
            (directory / name).write_bytes(base64.b64decode("".join(lines)))
            print(directory / name)
            name, written = None, written + 1
        elif name:
            lines.append(line)
    if not written:
        raise Failure("no complete SHOT in the input")


# --- A run -------------------------------------------------------------------------------------

MEDIA = {
    "h264-720p.mp4": ["-f", "lavfi", "-i", "testsrc2=size=1280x720:rate=30:duration=20",
                      "-f", "lavfi", "-i", "sine=frequency=440:duration=20",
                      "-c:v", "libx264", "-preset", "veryfast", "-pix_fmt", "yuv420p", "-c:a", "aac", "-shortest"],
}


def make_media(directory):
    """Generated test media, cached by the command that makes it."""
    directory.mkdir(parents=True, exist_ok=True)
    for name, arguments in MEDIA.items():
        digest = hashlib.sha256(json.dumps(arguments).encode()).hexdigest()[:12]
        cached = directory / f"{digest}-{name}"
        if not cached.exists():
            subprocess.run(["ffmpeg", "-hide_banner", "-loglevel", "error", "-y", *arguments, str(cached)], check=True)
        yield name, cached


def build_player(features, release):
    command = ["cargo", "build", "--locked"]
    if "mpv-vulkan-composited" in features.replace(",", " ").split():
        command = [sys.executable, "scripts/dev/player-cargo.py", "build"]
    command += ["-p", "ferrex-player", "--target", RUST_TARGET, "--message-format", "short"]
    if features:
        command += ["--features", features]
    if release:
        command.append("--release")
    say("building:", " ".join(command))
    result = subprocess.run(command, cwd=REPO, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True)
    lines = [line for line in result.stdout.splitlines() if "warning" not in line]
    if result.returncode:
        print("\n".join(lines[-80:]), flush=True)
        raise Failure("the Windows build of ferrex-player failed (its errors are above)")
    target = Path(os.environ.get("CARGO_TARGET_DIR", REPO / "target"))
    return target / RUST_TARGET / ("release" if release else "debug") / "ferrex-player.exe"


def make_job(work, scenes, args):
    """The job disc's folder: job.ps1, and what the scenes need."""
    job = work / "job"
    if job.exists():
        shutil.rmtree(job)
    job.mkdir(parents=True)
    env = os.environ
    objdump = env.get("FERREX_WINDOWS_OBJDUMP", "llvm-objdump")
    sysroot = Path(env["FERREX_WINDOWS_SYSROOT"])
    needs = {need for scene in scenes for need in scene.needs}
    if "player" in needs:
        exe = Path(args.exe) if args.exe else build_player(args.features, args.release)
        libmpv = Path(env["FERREX_WINDOWS_LIBMPV"])
        dlls = stage(job / "player", [exe], [libmpv / "bin", sysroot / "bin"], objdump)
        if not args.keep_debug:
            # A dev build carries about 1.5 GB of DWARF; the disc and the copy into the VM need none.
            subprocess.run([env.get("FERREX_WINDOWS_STRIP", "llvm-strip"), "--strip-debug",
                            str(job / "player" / exe.name)], check=True)
        size = (job / "player" / exe.name).stat().st_size
        say("player bundle:", exe.name, f"({size >> 20} MiB)", "with", len(dlls), "DLLs")
    if "mpv" in needs:
        libmpv = Path(env["FERREX_WINDOWS_LIBMPV"])
        dlls = stage(job / "mpv", [libmpv / "bin" / "mpv.exe", libmpv / "bin" / "libmpv-2.dll"],
                     [libmpv / "bin", sysroot / "bin"], objdump)
        say("mpv bundle: mpv.exe, libmpv-2.dll with", len(dlls), "DLLs")
    if "media" in needs:
        (job / "media").mkdir()
        for name, path in make_media(work / "media"):
            shutil.copyfile(path, job / "media" / name)
    (job / "job.ps1").write_text(job_script(scenes), encoding="utf-8-sig")
    image = work / "job.iso"
    subprocess.run(["xorriso", "-as", "mkisofs", "-quiet", "-V", JOB_LABEL, "-J", "-joliet-long", "-R",
                    "-o", str(image), str(job)], check=True)
    return image


def judge(scene, shots, files):
    """The scene's failures: an empty list when it showed what it should."""
    failures = []
    for check in scene.checks:
        if check[0] == "shot":
            shot = shots.get(check[1])
            if shot is None:
                failures.append(f"no screenshot {check[1]}")
            elif shot["stddev"] < 4 or shot["colours"] < 8:
                failures.append(f"{check[1]} is nearly one colour (stddev {shot['stddev']:.1f}, "
                                f"{shot['colours']} colours): nothing was drawn there")
            elif not shot.get("alive", True):
                failures.append(f"{check[1]}: the program had exited")
        elif check[0] == "log":
            text = files.get(check[1])
            if text is None:
                failures.append(f"no {check[1]}")
            elif not re.search(check[2], text):
                failures.append(f"{check[1]} has no line matching {check[2]!r}")
        elif check[0] == "bars":
            bars = (shots.get(check[1]) or {}).get("bars")
            if bars is None:
                failures.append(f"{check[1]}: no window to read the test pattern from")
            elif tuple(bars) != tuple(check[2]):
                failures.append(f"{check[1]} shows the test pattern's bars as {' '.join(bars)}, "
                                f"where it should show {' '.join(check[2])}")
    return failures


def run(args):
    names = args.scenes or list(DEFAULT_SCENES)
    unknown = [name for name in names if name not in SCENES]
    if unknown:
        raise Failure(f"unknown scenes {', '.join(unknown)}; `scripts/qa/windows-vm scenes` lists them")
    scenes = [SCENES[name] for name in names]
    require_kvm()
    image = Path(os.environ["FERREX_WINDOWS_IMAGE"])
    code = os.environ["FERREX_WINDOWS_OVMF_CODE"]
    target = Path(os.environ.get("CARGO_TARGET_DIR", REPO / "target"))
    work = target / "windows-vm"
    work.mkdir(parents=True, exist_ok=True)
    disc = make_job(work, scenes, args)
    runtime = short_runtime()
    overlay = work / "run.qcow2"
    overlay.unlink(missing_ok=True)
    # A restore continues the saved VM on its saved disk; a cold boot starts the installed image,
    # which was shut down cleanly, and waits for the agent as the image's snapshot stage did.
    source = Path(os.environ["FERREX_WINDOWS_BASE"]) if args.cold else image
    base = source / ("base.qcow2" if args.cold else "ready.qcow2")
    subprocess.run(["qemu-img", "create", "-q", "-f", "qcow2", "-F", "qcow2", "-b", str(base), str(overlay)], check=True)
    variables = work / "vars.fd"
    shutil.copyfile(source / "vars.fd", variables)
    variables.chmod(0o644)
    argv = qemu_argv("qemu-system-x86_64", code=code, variables=variables, disk=overlay, runtime=runtime,
                     incoming=None if args.cold else image / "state")
    shots, results, files = [], {}, {}
    started = time.monotonic()
    try:
        _drive(args, scenes, argv, runtime, work, disc, shots, results, files, started)
    finally:
        # The slot's storage is shared: keep only the generated media between runs.
        for path in (overlay, variables, disc):
            path.unlink(missing_ok=True)
        shutil.rmtree(work / "job", ignore_errors=True)
        shutil.rmtree(runtime, ignore_errors=True)
    for name in sorted(files):
        tail = files[name].splitlines()[-args.tail:]
        print(f"--- {name}, last {len(tail)} lines", flush=True)
        print("\n".join(line[:290] for line in tail), flush=True)
    failed = {}
    for scene in scenes:
        problems = judge(scene, results, files)
        if problems:
            failed[scene.name] = problems
        say(f"scene {scene.name}:", "FAILED: " + "; ".join(problems) if problems else "passed")
    print_shots(shots)
    say(f"{len(scenes) - len(failed)} of {len(scenes)} scenes passed in {time.monotonic() - started:.0f} s")
    return 1 if failed else 0


def _drive(args, scenes, argv, runtime, work, disc, shots, results, files, started):
    """Restores the VM, runs the job and collects what the scenes judge."""
    read_bars = {check[1] for scene in scenes for check in scene.checks if check[0] == "bars"}
    with one_at_a_time(), Vm(argv, runtime, work / "qemu.log") as vm:
        try:
            qmp = vm.qmp()
            agent = vm.agent()
            if args.cold:
                ready = agent.expect("ready", 1200, vm.process)
                say(f"VM booted cold in {time.monotonic() - started:.0f} s:", ready.get("os"))
            else:
                # The state was saved paused, and QEMU keeps a restored VM as the source left it.
                while (status := qmp.command("query-status").get("status")) == "inmigrate":
                    time.sleep(0.1)
                if status != "running":
                    qmp.command("cont")
                say(f"VM restored in {time.monotonic() - started:.1f} s")
            agent.send(op="hello", time=time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime()))
            hello = agent.expect("hello", 60, vm.process)
            say("guest:", hello.get("os"), "build", hello.get("build"), "screen", hello.get("screen"),
                "adapters", hello.get("adapters"))
            qmp.insert_disc("cd2dev", disc)
            job_id = uuid.uuid4().hex[:8]
            agent.send(op="run", id=job_id, label=JOB_LABEL)
            deadline = time.monotonic() + args.timeout
            while True:
                message = agent.receive(max(1, deadline - time.monotonic()), vm.process)
                event = message.get("event")
                if event == "log":
                    say("guest:", message.get("text"))
                elif event == "checkpoint":
                    name = message["name"]
                    screen = tuple((message.get("screen") or {}).get(key) or default
                                   for key, default in (("width", WIDTH), ("height", HEIGHT)))
                    png = qmp.screendump(runtime / f"{name}.png")
                    box = window_box(message.get("window"), screen)
                    mean, stddev, colours = image_stats(png, box)
                    ext, data = encode_shot(png, box)
                    shots.append((name, ext, data))
                    window = message.get("window") or {}
                    results[name] = {"stddev": stddev, "colours": colours, "mean": mean,
                                     "alive": window.get("alive", True), "window": window.get("frame")}
                    bars = ""
                    client = window_box(window, screen, "client")
                    if client and name in read_bars:
                        results[name]["bars"] = bar_colours(png, client)
                        bars = ", bars " + " ".join(results[name]["bars"])
                    say(f"shot {name}: window {window.get('frame')}, mean {mean:.0f}, stddev {stddev:.1f}, "
                        f"{colours} colours, alive {window.get('alive', True)}{bars}")
                    agent.send(op="ack", name=name)
                elif event == "error":
                    say("agent error:", message.get("error"))
                elif event == "done":
                    say("job", "finished" if message.get("ok") else f"failed: {message.get('error')}")
                    out = message.get("out")
                    listed = {entry["path"]: entry["size"] for entry in message.get("files") or []}
                    say("guest out folder:", ", ".join(f"{name} ({size})" for name, size in sorted(listed.items())))
                    wanted = {name for scene in scenes for name in scene.fetch}
                    wanted |= {check[1] for scene in scenes for check in scene.checks if check[0] == "log"}
                    for name in sorted(wanted):
                        if name in listed and listed[name] <= 4_000_000:
                            files[name] = agent.fetch(f"{out}\\{name}", process=vm.process).decode("utf-8", "replace")
                    dumps = [name for name in listed if name.endswith(".dmp")]
                    if dumps:
                        say("crash dumps in the guest:", " ".join(dumps))
                    break
        except Failure:
            vm.qemu_log()
            raise


def main(argv=None):
    parser = argparse.ArgumentParser(prog="windows-vm", description=__doc__.splitlines()[0])
    sub = parser.add_subparsers(dest="command", required=True)
    go = sub.add_parser("run", help="run scenes in the VM (in a check, in the windows-vm shell)")
    go.add_argument("scenes", nargs="*", help=f"default: {' '.join(DEFAULT_SCENES)}")
    go.add_argument("--features", default="mpv-vulkan-composited", help="ferrex-player features for its Windows build (default: mpv-vulkan-composited)")
    go.add_argument("--release", action="store_true", help="build the player in the release profile")
    go.add_argument("--exe", help="a ferrex-player.exe already built, instead of building one")
    go.add_argument("--keep-debug", action="store_true", help="stage the player with its debug information")
    go.add_argument("--timeout", type=int, default=1200, help="seconds the job may take (default 1200)")
    go.add_argument("--cold", action="store_true",
                    help="boot the installed image instead of restoring its saved state (slower; for a state that "
                         "no longer restores)")
    go.add_argument("--tail", type=int, default=40, help="lines of each fetched log to print (default 40)")
    sub.add_parser("scenes", help="list the scenes")
    out = sub.add_parser("unpack", help="write the SHOTs of a check's log on standard input to DIR")
    out.add_argument("directory")
    args = parser.parse_args(argv)
    try:
        if args.command == "scenes":
            for scene in SCENES.values():
                print(f"{scene.name:14} {scene.about}")
            return 0
        if args.command == "unpack":
            unpack(args.directory)
            return 0
        return run(args)
    except Failure as failure:
        say("failed:", failure)
        return 1


if __name__ == "__main__":
    sys.exit(main())
