#!/usr/bin/env python3
"""The Windows test VM itself, shared by the image's stages (nix/windows/image/default.nix) and by
each run (scripts/qa/windows_vm.py): its QEMU command line, QEMU's machine protocol, the in-guest
agent on COM1, and the DLL closure of Windows programs.

    python3 -I vm.py install|snapshot ...   the image's two stages, in Nix builds with KVM
    python3 -I vm.py bundle FILE... --out DIR --search DIR    a program and the DLLs it loads

A saved state restores only into the same machine, so everything the state depends on is here,
and changing this file builds a new image. Only the Python standard library is used.
"""
from __future__ import annotations

import argparse
import base64
import contextlib
import json
import os
import re
import shutil
import socket
import subprocess
import sys
import tempfile
import time
from pathlib import Path

# The VM, identical whenever a saved state is taken or restored (QEMU refuses any difference).
MACHINE = "pc-q35-11.0"
MEMORY_MIB = 4096
CPUS = 4
WIDTH, HEIGHT = 1920, 1080
HYPERV = ("hv-relaxed,hv-vapic,hv-spinlocks=0x1fff,hv-vpindex,hv-runtime,hv-synic,hv-stimer,"
          "hv-time,hv-frequencies,hv-tlbflush,hv-ipi")
# Windows' own libraries, never part of a bundle.
SYSTEM_DLL = re.compile(
    r"^(api-ms-win-.*|ext-ms-.*|kernel32|kernelbase|user32|gdi32|gdiplus|advapi32|shell32|shcore|shlwapi|ole32|"
    r"oleaut32|ws2_32|wsock32|winmm|ntdll|msvcrt|ucrtbase|comdlg32|comctl32|crypt32|bcrypt|bcryptprimitives|ncrypt|secur32|"
    r"setupapi|cfgmgr32|imm32|version|uxtheme|dwmapi|dxgi|d3d11|d3d12|d3d9|dxva2|dcomp|d3dcompiler_47|"
    r"opengl32|glu32|mf|mfplat|mfreadwrite|mfuuid|propsys|powrprof|psapi|iphlpapi|dnsapi|userenv|"
    r"winhttp|wininet|netapi32|mpr|avrt|mmdevapi|hid|xinput.*|dbghelp|dwrite|d2d1|windowscodecs|"
    r"msimg32|rpcrt4|sspicli|credui|wtsapi32|winspool\.drv|usp10|normaliz|bluetoothapis|"
    r"synchronization|runtimeobject|combase|coremessaging|vulkan-1|ntoskrnl|hhctrl|oleacc|"
    r"wevtapi|wintrust|mscms|mswsock|dsound|ksuser|resutils|clusapi|tdh|pdh)(\.dll)?$",
    re.IGNORECASE)


def say(*parts):
    print("windows-vm:", *parts, flush=True)


class Failure(Exception):
    """A run that cannot go on; its message is the one sentence the log needs."""


# --- Portable executables -----------------------------------------------------------------

def imports_of(path, objdump="llvm-objdump"):
    """The DLL names `path` imports, read with llvm-objdump."""
    out = subprocess.run([objdump, "-p", str(path)], capture_output=True, text=True, check=True).stdout
    return [line.split("DLL Name:", 1)[1].strip() for line in out.splitlines() if "DLL Name:" in line]


def pe_closure(roots, search, imports=imports_of):
    """The non-system DLLs `roots` need, found in the `search` directories: {lower name: path},
    and the names found nowhere (Windows' own, unless SYSTEM_DLL misses one)."""
    index = {}
    for directory in search:
        for entry in sorted(Path(directory).glob("*")):
            if entry.suffix.lower() == ".dll":
                index.setdefault(entry.name.lower(), entry)
    found, missing, queue = {}, set(), [Path(root) for root in roots]
    while queue:
        for name in imports(queue.pop()):
            key = name.lower()
            if key in found or SYSTEM_DLL.match(key):
                continue
            if key in index:
                found[key] = index[key]
                queue.append(index[key])
            else:
                missing.add(name)
    return found, sorted(missing)


def stage(directory, root_files, search, objdump, *, strict=False):
    """Copies `root_files` and the DLLs they need into `directory`."""
    directory.mkdir(parents=True, exist_ok=True)
    for path in root_files:
        shutil.copy2(path, directory / Path(path).name)
    found, missing = pe_closure([directory / Path(path).name for path in root_files], search,
                                lambda path: imports_of(path, objdump))
    if strict and missing:
        raise Failure("unresolved Windows imports: " + ", ".join(missing))
    for key, path in sorted(found.items()):
        shutil.copy2(path, directory / path.name)
    if missing:
        say(f"{directory.name}: imports found in no bundle directory (taken as Windows' own):", " ".join(missing))
    return sorted(path.name for path in found.values())


def bundle(args):
    """Copies FILES, and the DLLs they need from the --search directories, into --out."""
    names = stage(Path(args.out), args.files, args.search, args.objdump, strict=args.strict)
    say(f"{args.out}: {', '.join(Path(name).name for name in args.files)} with {len(names)} DLLs")


# --- QEMU -----------------------------------------------------------------------------------

def qemu_argv(qemu, *, code, variables, disk, runtime, cpus=CPUS, memory=MEMORY_MIB, cd1=None, cd2=None,
              incoming=None):
    """The VM. Everything a saved state depends on is fixed here, so a state taken by `snapshot`
    restores in `run`; only the files behind the devices, the CPU count and memory of the
    install stage, and `incoming` vary."""
    def cdrom(name, image):
        return f"if=none,id={name},media=cdrom,readonly=on" + (f",format=raw,file={image}" if image else "")
    argv = [
        qemu, "-nodefaults", "-no-user-config", "-name", "ferrex-windows",
        "-machine", f"{MACHINE},accel=kvm,hpet=off", "-cpu", f"host,{HYPERV}",
        "-smp", str(cpus), "-m", str(memory), "-rtc", "base=utc",
        "-drive", f"if=pflash,format=raw,unit=0,readonly=on,file={code}",
        "-drive", f"if=pflash,format=raw,unit=1,file={variables}",
        "-drive", f"if=none,id=sysdisk,format=qcow2,file={disk},cache=unsafe,discard=unmap",
        "-device", "ide-hd,drive=sysdisk,bus=ide.0,bootindex=1",
        "-drive", cdrom("cd1", cd1), "-device", "ide-cd,drive=cd1,bus=ide.1,id=cd1dev,bootindex=2",
        "-drive", cdrom("cd2", cd2), "-device", "ide-cd,drive=cd2,bus=ide.2,id=cd2dev",
        "-device", f"virtio-vga,xres={WIDTH},yres={HEIGHT}", "-display", "none",
        "-device", "qemu-xhci,id=xhci", "-device", "usb-tablet,bus=xhci.0",
        "-chardev", f"socket,id=com1,path={runtime}/com1.sock,server=on,wait=off", "-serial", "chardev:com1",
        "-audiodev", "none,id=snd", "-device", "ich9-intel-hda", "-device", "hda-output,audiodev=snd",
        "-qmp", f"unix:{runtime}/qmp.sock,server=on,wait=off",
    ]
    if incoming:
        argv += ["-incoming", f"file:{incoming}"]
    return argv


def connect(path, timeout, process=None):
    deadline = time.monotonic() + timeout
    while True:
        try:
            link = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
            link.connect(str(path))
            return link
        except OSError:
            link.close()
            if process is not None and process.poll() is not None:
                raise Failure(f"QEMU exited with {process.returncode} before {Path(path).name} opened")
            if time.monotonic() > deadline:
                raise Failure(f"{path} did not open within {timeout} s")
            time.sleep(0.1)


class Qmp:
    """QEMU's machine protocol: screenshots, input, discs, saved state."""

    def __init__(self, path, process=None, timeout=60):
        self.link = connect(path, timeout, process)
        self.file = self.link.makefile("rwb")
        self.events = []
        self.read()  # the greeting
        self.command("qmp_capabilities")

    def read(self):
        line = self.file.readline()
        if not line:
            raise Failure("QEMU closed its machine protocol socket")
        return json.loads(line)

    def command(self, name, **arguments):
        self.file.write(json.dumps({"execute": name, **({"arguments": arguments} if arguments else {})}).encode() + b"\n")
        self.file.flush()
        while True:
            reply = self.read()
            if "event" in reply:
                self.events.append(reply)
            elif "error" in reply:
                raise Failure(f"QEMU refused {name}: {reply['error'].get('desc', reply['error'])}")
            else:
                return reply.get("return")

    def screendump(self, path):
        self.command("screendump", filename=str(path), format="png")
        return Path(path).read_bytes()

    def insert_disc(self, device, image):
        self.command("blockdev-change-medium", id=device, filename=str(image), format="raw",
                     **{"read-only-mode": "read-only"})

    def pointer(self, x, y, screen=(WIDTH, HEIGHT)):
        scale = lambda value, size: max(0, min(32767, round(value * 32767 / max(1, size - 1))))
        self.command("input-send-event", events=[
            {"type": "abs", "data": {"axis": "x", "value": scale(x, screen[0])}},
            {"type": "abs", "data": {"axis": "y", "value": scale(y, screen[1])}}])

    def click(self, x, y, screen=(WIDTH, HEIGHT), button="left", double=False):
        self.pointer(x, y, screen)
        for _ in range(2 if double else 1):
            for down in (True, False):
                self.command("input-send-event", events=[{"type": "btn", "data": {"down": down, "button": button}}])
                time.sleep(0.05)

    def keys(self, *names):
        """One chord, such as keys("alt", "ret"); each name a QEMU qcode."""
        self.command("send-key", keys=[{"type": "qcode", "data": name} for name in names])


class Agent:
    """The in-guest agent on COM1: one JSON object per line in each direction."""

    def __init__(self, path, process=None, timeout=60):
        self.link = connect(path, timeout, process)
        self.buffer = b""

    def send(self, **message):
        self.link.sendall(json.dumps(message).encode() + b"\n")

    def receive(self, timeout, process=None):
        deadline = time.monotonic() + timeout
        while True:
            if b"\n" in self.buffer:
                line, self.buffer = self.buffer.split(b"\n", 1)
                text = line.decode("utf-8", "replace").strip().lstrip("\ufeff")
                if not text:
                    continue
                if not text.startswith("{"):
                    say("guest:", text[:240])
                    continue
                try:
                    return json.loads(text)
                except json.JSONDecodeError:
                    say("guest sent a broken line:", text[:240])
                    continue
            left = deadline - time.monotonic()
            if left <= 0:
                raise Failure(f"the guest agent said nothing for {timeout} s")
            if process is not None and process.poll() is not None:
                raise Failure(f"QEMU exited with {process.returncode}")
            self.link.settimeout(min(left, 1.0))
            try:
                chunk = self.link.recv(65536)
            except socket.timeout:
                continue
            if not chunk:
                raise Failure("COM1 closed")
            self.buffer += chunk

    def expect(self, event, timeout, process=None, on_log=None):
        while True:
            message = self.receive(timeout, process)
            if message.get("event") == event:
                return message
            if message.get("event") == "log" and on_log:
                on_log(message)
            elif message.get("event") == "error":
                say("agent error:", message.get("error"))

    def fetch(self, path, timeout=120, process=None):
        self.send(op="get", path=path)
        parts = []
        while True:
            message = self.receive(timeout, process)
            if message.get("event") == "error":
                raise Failure(f"the agent could not send {path}: {message.get('error')}")
            if message.get("event") == "file" and message.get("path") == path:
                parts.append(base64.b64decode(message.get("data") or ""))
                if message.get("last"):
                    return b"".join(parts)


class Vm(contextlib.AbstractContextManager):
    """One QEMU process with its runtime folder; stopped however the run ends."""

    def __init__(self, argv, runtime, log_path):
        self.argv, self.runtime, self.log_path = argv, Path(runtime), Path(log_path)
        self.process = None

    def __enter__(self):
        self.log = open(self.log_path, "wb")
        self.process = subprocess.Popen(self.argv, stdin=subprocess.DEVNULL, stdout=self.log, stderr=subprocess.STDOUT)
        return self

    def __exit__(self, *exc):
        if self.process and self.process.poll() is None:
            self.process.kill()
            self.process.wait(timeout=30)
        self.log.close()
        return False

    def qmp(self, timeout=60):
        return Qmp(self.runtime / "qmp.sock", self.process, timeout)

    def agent(self, timeout=60):
        return Agent(self.runtime / "com1.sock", self.process, timeout)

    def qemu_log(self, lines=40):
        if self.log_path.exists():
            text = self.log_path.read_text(errors="replace").splitlines()[-lines:]
            if text:
                say("QEMU said:")
                print("\n".join(text), flush=True)


def short_runtime():
    """Socket paths must stay under 108 bytes, whatever the slot's paths are."""
    return Path(tempfile.mkdtemp(prefix="fwvm-", dir="/tmp" if Path("/tmp").is_dir() else None))


# --- Image stages (run by the Nix builds in nix/windows/image) -----------------------------

def install(args):
    """Installs Windows from its ISO with the provisioning disc, which provisions it at the first
    sign-in and powers it off; leaves base.qcow2 and vars.fd in --out."""
    out, runtime = Path(args.out), short_runtime()
    out.mkdir(parents=True, exist_ok=True)
    work = Path(args.work)
    variables = work / "vars.fd"
    shutil.copyfile(args.vars_template, variables)
    variables.chmod(0o644)
    disk = work / "install.qcow2"
    subprocess.run([args.qemu_img, "create", "-q", "-f", "qcow2", str(disk), "64G"], check=True)
    cpus = max(2, min(8, int(os.environ.get("NIX_BUILD_CORES") or 4) or 4))
    argv = qemu_argv(args.qemu, code=args.code, variables=variables, disk=disk, runtime=runtime,
                     cpus=cpus, memory=6144, cd1=args.windows_iso, cd2=args.provision_iso)
    done = False
    with Vm(argv, runtime, work / "qemu.log") as vm:
        qmp = vm.qmp()
        # The Windows disc's boot loader waits for a key; answer it while the disc boots.
        started = time.monotonic()
        while time.monotonic() - started < 25:
            qmp.keys("ret")
            time.sleep(0.5)
        agent = vm.agent()
        deadline = time.monotonic() + args.timeout
        # Until the first sign-in there is no provisioning agent to report
        # progress. A slow install can outlast Nix's silent build limit.
        report_at = started + 120
        pending = b""
        while vm.process.poll() is None:
            now = time.monotonic()
            if now > deadline:
                vm.qemu_log()
                raise Failure(f"Windows did not install and power off within {args.timeout} s")
            if now >= report_at:
                say(f"Windows setup after {now - started:.0f} s: {disk.stat().st_size >> 20} MiB disk image")
                report_at = now + 120
            try:
                agent.link.settimeout(5)
                chunk = agent.link.recv(65536)
            except socket.timeout:
                continue
            except OSError:
                time.sleep(1)
                continue
            if not chunk:
                time.sleep(1)
                continue
            *lines, pending = (pending + chunk).split(b"\n")
            for line in lines:
                text = line.decode("utf-8", "replace").strip()
                if text:
                    say("guest:", text)
                    done = done or text == "FERREX-PROVISION done"
        if vm.process.returncode != 0:
            vm.qemu_log()
            raise Failure(f"QEMU exited with {vm.process.returncode} while installing")
    if not done:
        raise Failure("provisioning did not report done (FERREX-PROVISION lines above)")
    subprocess.run([args.qemu_img, "convert", "-q", "-c", "-O", "qcow2", "-o", "compression_type=zstd",
                    str(disk), str(out / "base.qcow2")], check=True)
    shutil.copyfile(variables, out / "vars.fd")
    say("installed:", ", ".join(sorted(entry.name for entry in out.iterdir())))


def snapshot(args):
    """Boots the installed image as every run will, waits until the agent is ready on a quiet
    desktop, and saves the running VM: ready.qcow2 (its disk writes), vars.fd and state."""
    out, runtime = Path(args.out), short_runtime()
    out.mkdir(parents=True, exist_ok=True)
    disk = out / "ready.qcow2"
    subprocess.run([args.qemu_img, "create", "-q", "-f", "qcow2", "-F", "qcow2", "-b", str(Path(args.base) / "base.qcow2"),
                    str(disk)], check=True)
    variables = out / "vars.fd"
    shutil.copyfile(Path(args.base) / "vars.fd", variables)
    variables.chmod(0o644)
    argv = qemu_argv(args.qemu, code=args.code, variables=variables, disk=disk, runtime=runtime)
    with Vm(argv, runtime, Path(args.work) / "qemu.log") as vm:
        qmp = vm.qmp()
        agent = vm.agent()
        ready = agent.expect("ready", args.timeout, vm.process)
        say("agent ready:", json.dumps(ready))
        qmp.command("stop")
        qmp.command("migrate", uri=f"file:{out / 'state'}")
        deadline = time.monotonic() + 600
        while True:
            status = qmp.command("query-migrate").get("status")
            if status == "completed":
                break
            if status in ("failed", "cancelled") or time.monotonic() > deadline:
                raise Failure(f"saving the VM's state ended {status}")
            time.sleep(0.5)
        qmp.command("quit")
        vm.process.wait(timeout=60)
    manifest = {"machine": MACHINE, "memory_mib": MEMORY_MIB, "cpus": CPUS, "screen": [WIDTH, HEIGHT],
                "qemu": subprocess.run([args.qemu, "--version"], capture_output=True, text=True).stdout.splitlines()[0],
                "agent": ready}
    (out / "manifest.json").write_text(json.dumps(manifest, indent=1) + "\n")
    say("saved:", ", ".join(sorted(entry.name for entry in out.iterdir())))


def main(argv=None):
    parser = argparse.ArgumentParser(prog="vm.py", description=__doc__.splitlines()[0])
    sub = parser.add_subparsers(dest="command", required=True)
    pack = sub.add_parser("bundle", help="copy Windows programs and the DLLs they need into a folder")
    pack.add_argument("files", nargs="+")
    pack.add_argument("--out", required=True)
    pack.add_argument("--search", action="append", required=True, help="a folder of DLLs (repeatable)")
    pack.add_argument("--objdump", default="llvm-objdump")
    pack.add_argument("--strict", action="store_true", help="fail on any unresolved non-system DLL")
    for name, about in (("install", "image stage 1: install and provision Windows"),
                        ("snapshot", "image stage 2: boot, wait for the agent, save the running VM")):
        stage_parser = sub.add_parser(name, help=about)
        stage_parser.add_argument("--qemu", required=True)
        stage_parser.add_argument("--qemu-img", required=True)
        stage_parser.add_argument("--code", required=True, help="OVMF code")
        stage_parser.add_argument("--out", required=True)
        stage_parser.add_argument("--work", required=True)
        stage_parser.add_argument("--timeout", type=int, default=3000)
        if name == "install":
            stage_parser.add_argument("--vars-template", required=True)
            stage_parser.add_argument("--windows-iso", required=True)
            stage_parser.add_argument("--provision-iso", required=True)
        else:
            stage_parser.add_argument("--base", required=True, help="the install stage's output")
    args = parser.parse_args(argv)
    try:
        {"bundle": bundle, "install": install, "snapshot": snapshot}[args.command](args)
        return 0
    except Failure as failure:
        say("failed:", failure)
        return 1


if __name__ == "__main__":
    sys.exit(main())
