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
import statistics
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
                                      # | ("differs"/"same", NAME, OTHER, "controls") | ("dpi", NAME, DPI)
    fetch: tuple = ()                 # files under the job's out folder whose tails the log shows
    helpers: bool = False             # dot-source COMPOSITED_HELPERS (window states, scale, harness mailbox)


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


# --- Composited player scenes ------------------------------------------------------------------

# Helpers the composited scenes dot-source after the agent's own: window states through Win32, the
# pointer, the display's scale, and the smoke harness's control mailbox (smoke_harness.rs), through
# which a scene holds one playback session while it changes the window and reads back the result.
COMPOSITED_HELPERS = r"""
Add-Type -TypeDefinition @'
using System;
using System.Runtime.InteropServices;

public static class FerrexScene {
    [StructLayout(LayoutKind.Sequential)]
    struct CURSORINFO {
        public int cbSize;
        public uint flags;
        public IntPtr hCursor;
        public int x, y;
    }
    const uint CURSOR_SHOWING = 1;
    const uint CURSOR_SUPPRESSED = 2;
    [DllImport("user32.dll", SetLastError = true)]
    static extern bool GetCursorInfo(ref CURSORINFO info);

    public static bool CursorShowing() {
        CURSORINFO info = new CURSORINFO();
        info.cbSize = Marshal.SizeOf(typeof(CURSORINFO));
        if (!GetCursorInfo(ref info)) throw new System.ComponentModel.Win32Exception(Marshal.GetLastWin32Error());
        if ((info.flags & CURSOR_SUPPRESSED) != 0) throw new InvalidOperationException("Windows is suppressing the pointer");
        return (info.flags & CURSOR_SHOWING) != 0;
    }

    [DllImport("user32.dll")] public static extern bool ShowWindow(IntPtr window, int command);
    [DllImport("user32.dll")] public static extern bool SetWindowPos(IntPtr window, IntPtr after, int x, int y, int width, int height, uint flags);
    [DllImport("user32.dll")] public static extern void mouse_event(uint flags, int dx, int dy, uint data, UIntPtr extra);
    [DllImport("user32.dll")] public static extern uint GetDpiForSystem();
    [DllImport("user32.dll")] public static extern int GetDisplayConfigBufferSizes(uint flags, out uint paths, out uint modes);
    [DllImport("user32.dll")] public static extern int QueryDisplayConfig(uint flags, ref uint pathCount, int[] paths, ref uint modeCount, int[] modes, IntPtr topology);
    [DllImport("user32.dll")] public static extern int DisplayConfigGetDeviceInfo(int[] packet);
    [DllImport("user32.dll")] public static extern int DisplayConfigSetDeviceInfo(int[] packet);

    static readonly int[] Scales = { 100, 125, 150, 175, 200, 225, 250, 300, 350, 400, 450, 500 };

    // The first active display's scale, through the display configuration's DPI-scale packets
    // (types -3 and -4, as Settings uses them): relative steps from the recommended scale.
    static int[] Source() {
        uint pathCount, modeCount;
        GetDisplayConfigBufferSizes(2, out pathCount, out modeCount);
        int[] paths = new int[pathCount * 18], modes = new int[modeCount * 16];
        int result = QueryDisplayConfig(2, ref pathCount, paths, ref modeCount, modes, IntPtr.Zero);
        if (result != 0 || pathCount == 0) throw new Exception("QueryDisplayConfig returned " + result);
        return new int[] { paths[0], paths[1], paths[2] };
    }

    public static int GetScale() {
        int[] source = Source();
        int[] packet = { -3, 32, source[0], source[1], source[2], 0, 0, 0 };
        int result = DisplayConfigGetDeviceInfo(packet);
        if (result != 0) throw new Exception("reading the display's scale returned " + result);
        int recommended = Math.Abs(packet[5]);
        return Scales[Math.Max(0, Math.Min(Scales.Length - 1, recommended + packet[6]))];
    }

    public static void SetScale(int percent) {
        int index = Array.IndexOf(Scales, percent);
        if (index < 0) throw new Exception("no display scale " + percent + "%");
        int[] source = Source();
        int[] read = { -3, 32, source[0], source[1], source[2], 0, 0, 0 };
        int result = DisplayConfigGetDeviceInfo(read);
        if (result != 0) throw new Exception("reading the display's scale returned " + result);
        int[] packet = { -4, 24, source[0], source[1], source[2], index - Math.Abs(read[5]) };
        result = DisplayConfigSetDeviceInfo(packet);
        if (result != 0) throw new Exception("setting the display's scale returned " + result);
    }
}
'@

function Set-Scale([int]$percent) {
    [FerrexScene]::SetScale($percent)
    $deadline = (Get-Date).AddSeconds(10)
    while ([FerrexScene]::GetScale() -ne $percent -and (Get-Date) -lt $deadline) { Start-Sleep -Milliseconds 250 }
    Start-Sleep -Seconds 2
    Log "display scale $([FerrexScene]::GetScale())%"
}

# SW_ commands for Set-WindowState.
$WindowStates = @{ maximize = 3; minimize = 6; restore = 9 }

# These take the window's handle as the scene took it while the window showed: once it is
# minimised, Process.MainWindowHandle can name another of the program's top-level windows.
function Set-WindowState([IntPtr]$window, [string]$state) {
    [FerrexScene]::ShowWindow($window, $WindowStates[$state]) | Out-Null
    if ($state -ne 'minimize') { [FerrexWin32]::SetForegroundWindow($window) | Out-Null }
}

function Resize-Window([IntPtr]$window, [int]$width, [int]$height) {
    # SWP_NOMOVE | SWP_NOZORDER
    [FerrexScene]::SetWindowPos($window, [IntPtr]::Zero, 0, 0, $width, $height, 0x0006) | Out-Null
}

# A guest screenshot can omit the system pointer even when Windows is drawing it.
function Assert-PlaybackCursor([string]$dir, [bool]$expected, [string]$phase) {
    $state = Wait-PlayerState $dir { param($s) $s.controls_visible -eq $expected } "controls $phase" 5 1
    $showing = [FerrexScene]::CursorShowing()
    Log "cursor $phase controls=$($state.controls_visible) CURSOR_SHOWING=$showing"
    if ($showing -ne $expected) { throw "cursor $phase expected CURSOR_SHOWING=$expected" }
}

# A restored desktop can start with CURSOR_SUPPRESSED. SetCursorPos changes the
# coordinates but leaves that bit set. Send mouse input in absolute screen units.
function Move-PlaybackPointer([int]$x, [int]$y) {
    $screen = Get-Screen
    $dx = [int]($x * 65535 / ($screen.width - 1))
    $dy = [int]($y * 65535 / ($screen.height - 1))
    [FerrexScene]::mouse_event(0x8001, $dx, $dy, 0, [UIntPtr]::Zero)  # ABSOLUTE | MOVE
}

# Move the pointer over the window's video, so the player shows its controls over it.
function Show-Controls($process, [int]$offset = 0) {
    $info = Get-WindowInfo $process
    $client = $info.client
    $x = [int](($client[0] + $client[2]) / 2); $y = [int](($client[1] + $client[3]) / 2)
    Move-PlaybackPointer ($x + $offset) ($y + 20)
}

# Rest the pointer over the window for `seconds` as a real mouse rests: its sensor still reports a
# pixel of jitter back and forth, which reaches the player as moves.
function Hold-Pointer([int]$seconds) {
    $deadline = (Get-Date).AddSeconds($seconds)
    $step = 1
    $hidden = $false
    while ((Get-Date) -lt $deadline) {
        [FerrexScene]::mouse_event(0x0001, $step, 0, 0, [UIntPtr]::Zero)   # MOUSEEVENTF_MOVE
        $step = -$step
        Start-Sleep -Milliseconds 100
        if (-not [FerrexScene]::CursorShowing()) { $hidden = $true }
        elseif ($hidden) { throw 'the pointer reappeared without deliberate motion' }
    }
    if (-not $hidden) { throw 'the pointer stayed visible over idle video' }
}

# Park the pointer off the window and wait for the controls to hide.
function Hide-Controls {
    Move-PlaybackPointer 1910 1070
    Start-Sleep -Seconds 5
}

$script:ControlSequence = 0

function Read-PlayerState([string]$dir) {
    $path = Join-Path $dir 'state.json'
    if (-not (Test-Path -LiteralPath $path)) { return $null }
    # Share delete access: the player replaces state.json by renaming over it, which Windows refuses
    # while a reader holds the file without that share.
    try {
        $stream = [System.IO.File]::Open($path, 'Open', 'Read', 'ReadWrite, Delete')
        try { (New-Object System.IO.StreamReader($stream)).ReadToEnd() | ConvertFrom-Json } finally { $stream.Dispose() }
    } catch { $null }
}

# Wait until the player's receipt satisfies `test`, its surface has presented `frames` more frames
# since it was called, and return that receipt. A new swapchain generation counts its frames afresh.
function Wait-PlayerState([string]$dir, [scriptblock]$test, [string]$what, [int]$seconds = 30, [int]$frames = 10) {
    $first = Read-PlayerState $dir
    $generation = if ($first -and $first.surface) { $first.surface.generation } else { $null }
    $start = if ($first -and $first.surface) { [long]$first.surface.presented_frames } else { 0 }
    $deadline = (Get-Date).AddSeconds($seconds)
    while ((Get-Date) -lt $deadline) {
        $state = Read-PlayerState $dir
        $base = if ($state -and $state.surface -and $state.surface.generation -eq $generation) { $start } else { 0 }
        if ($state -and $state.surface -and (& $test $state) -and
            ([long]$state.surface.presented_frames - $base) -ge $frames) {
            Log ("player: $what; extent " + ($state.surface.extent -join 'x') + ", frames " +
                 $state.surface.presented_frames + ", position " + [math]::Round($state.position_seconds, 2))
            return $state
        }
        Start-Sleep -Milliseconds 200
    }
    $state = Read-PlayerState $dir
    throw "the player did not reach: $what (last receipt: $($state | ConvertTo-Json -Compress -Depth 4))"
}

function Send-PlayerCommand([string]$dir, [string]$action) {
    $script:ControlSequence += 1
    $body = @{ sequence = $script:ControlSequence; action = $action } | ConvertTo-Json -Compress
    $temporary = Join-Path $dir 'command.json.tmp'
    Set-Content -LiteralPath $temporary -Value $body -Encoding ASCII
    Move-Item -LiteralPath $temporary -Destination (Join-Path $dir 'command.json') -Force
    Log "player command $action"
}
"""


def composited_env(name, media, extra=""):
    return (f"@{{ FERREX_MPV_VULKAN_SMOKE_MEDIA = \"$Job\\media\\{media}\"; "
            f"FERREX_MPV_VULKAN_SMOKE_HDR_CONTROL_DIR = $control; FERREX_MPV_VULKAN_SMOKE_TIMEOUT_SECS = '600'; "
            f"FERREX_MPV_VULKAN_SMOKE_SEEK_SECONDS = '4'; RUST_LOG = 'info'{extra} }}")


def composited_scene(name, scale=100, about=""):
    """The composited player on lavapipe: one playback session held through the harness's mailbox
    while the scene changes the window, each state shot with the controls over the video."""
    log = f"{name}.stderr.log"
    shots = {part: f"{name}-{part}" for part in
             ("play", "controls", "idle", "moved", "resized", "maximized", "fullscreen", "restored", "seeked", "tracks")}
    scale_on = f"Set-Scale {scale}\n" if scale != 100 else ""
    scale_off = "Set-Scale 100\n" if scale != 100 else ""
    script = f"""
{scale_on}$control = Join-Path $Out '{name}-control'
New-Item -ItemType Directory -Force -Path $control | Out-Null
try {{
$process = Start-Program '{name}' "$Job\\player\\ferrex-player.exe" @() {composited_env(name, "tracks-720p.mkv")}
Wait-MainWindow $process 90 | Out-Null
$state = Wait-PlayerState $control {{ param($s) $s.playing -and $s.target -match 'GpuComposited' }} 'composited playback' 120 30
# The main window, taken once playback shows in it: earlier, the program's first top-level window
# can be another one, and once it is minimised Process.MainWindowHandle can name another again.
$process.Refresh()
$window = $process.MainWindowHandle
Hide-Controls
Checkpoint '{shots['play']}' $process | Out-Null
Show-Controls $process
Assert-PlaybackCursor $control $true 'with controls'
Checkpoint '{shots['controls']}' $process | Out-Null
# The pointer rests over the video: the controls go after their timeout, as a viewer leaves them,
# even while the mouse keeps reporting a pixel of jitter.
Hold-Pointer 6
Assert-PlaybackCursor $control $false 'idle'
Checkpoint '{shots['idle']}' $process | Out-Null
Assert-PlaybackCursor $control $false 'still idle'
Show-Controls $process 80
Assert-PlaybackCursor $control $true 'after move'
Checkpoint '{shots['moved']}' $process | Out-Null
# Leave and return at exactly the same client pixel. No intervening jitter
# should be needed to restore the pointer position in the player.
Start-Sleep -Seconds 5
Assert-PlaybackCursor $control $false 'before leaving'
Hide-Controls
if (-not [FerrexScene]::CursorShowing()) {{ throw 'the cursor stayed hidden outside the window' }}
Show-Controls $process 80
Assert-PlaybackCursor $control $true 'on re-entry'
Start-Sleep -Seconds 5
Assert-PlaybackCursor $control $false 'idle after re-entry'
Hide-Controls

$before = (Wait-PlayerState $control {{ param($s) $true }} 'steady' 10 2).surface.extent
Resize-Window $window 1100 700
Wait-PlayerState $control {{ param($s) ($s.surface.extent -join 'x') -ne ($before -join 'x') }} 'resized' | Out-Null
Checkpoint '{shots['resized']}' $process | Out-Null

Set-WindowState $window maximize
Wait-PlayerState $control {{ param($s) [int]$s.surface.extent[0] -ge 1800 }} 'maximized' | Out-Null
Checkpoint '{shots['maximized']}' $process | Out-Null
Set-WindowState $window restore
Wait-PlayerState $control {{ param($s) [int]$s.surface.extent[0] -lt 1800 }} 'restored from maximized' | Out-Null

Send-PlayerCommand $control toggle_fullscreen
Wait-PlayerState $control {{ param($s) $s.fullscreen -and [int]$s.surface.extent[0] -ge 1900 }} 'fullscreen' | Out-Null
Show-Controls $process
Assert-PlaybackCursor $control $true 'fullscreen with controls'
Hold-Pointer 6
Assert-PlaybackCursor $control $false 'fullscreen idle'
Checkpoint '{shots['fullscreen']}' $process | Out-Null
Show-Controls $process 80
Assert-PlaybackCursor $control $true 'fullscreen after move'
Send-PlayerCommand $control toggle_fullscreen
Wait-PlayerState $control {{ param($s) -not $s.fullscreen -and [int]$s.surface.extent[0] -lt 1900 }} 'windowed' | Out-Null

Set-WindowState $window minimize
Start-Sleep -Seconds 2
Set-WindowState $window restore
Wait-PlayerState $control {{ param($s) $s.playing }} 'restored from minimized' 30 30 | Out-Null
Checkpoint '{shots['restored']}' $process | Out-Null

$position = (Read-PlayerState $control).position_seconds
Send-PlayerCommand $control seek_forward
Wait-PlayerState $control {{ param($s) $s.position_seconds -ge $position + 3 }} 'seeked forward' | Out-Null
$position = (Read-PlayerState $control).position_seconds
Send-PlayerCommand $control seek_backward
Wait-PlayerState $control {{ param($s) $s.position_seconds -le $position - 2 }} 'seeked back' | Out-Null
Checkpoint '{shots['seeked']}' $process | Out-Null

$tracks = Read-PlayerState $control
Send-PlayerCommand $control cycle_audio
Wait-PlayerState $control {{ param($s) $s.selected_audio -ne $tracks.selected_audio }} 'audio track changed' | Out-Null
Send-PlayerCommand $control cycle_subtitle
Wait-PlayerState $control {{ param($s) $s.selected_subtitle -ne $tracks.selected_subtitle }} 'subtitle track changed' 30 30 | Out-Null
Checkpoint '{shots['tracks']}' $process | Out-Null

Send-PlayerCommand $control finish
if (-not $process.WaitForExit(30000)) {{ throw 'the player did not exit after finish' }}
Log "player exited with $($process.ExitCode)"
if ($process.ExitCode -ne 0) {{ throw "the player exited with $($process.ExitCode)" }}
}} finally {{
{scale_off}}}
"""
    checks = [("log", log, r"FERREX_VULKAN event=windows_device name=\"llvmpipe"),
              ("log", log, r"Ferrex adopted Vulkan GPU host device"),
              ("log", log, r"FERREX_SMOKE event=playback_ready .*GpuComposited"),
              ("log", log, r"FERREX_COLOR event=windows_display .*hdr_mode=false"),
              ("log", log, r"FERREX_(HDR_)?SMOKE event=complete status=passed")]
    for shot in shots.values():
        checks += [("shot", shot), ("bars", shot, TESTSRC2_BARS)]
    checks.append(("differs", shots["controls"], shots["play"], "controls"))
    checks.append(("same", shots["idle"], shots["play"], "controls"))
    checks.append(("differs", shots["moved"], shots["idle"], "controls"))
    if scale != 100:
        checks.append(("dpi", shots["play"], scale * 96 // 100))
    return Scene(name=name, about=about, needs=("player", "media"), vulkan=True, helpers=True,
                 script=script, checks=tuple(checks), fetch=(log, f"{name}.stdout.log"))


def installer_scene(name):
    """The release installer: a silent per-user install, the clip played from the installed copy on
    the composited path, then a silent uninstall that leaves nothing of the player behind."""
    log = f"{name}.stderr.log"
    script = f"""
$installed = Join-Path $env:LOCALAPPDATA 'Programs\\Ferrex Player'
$setup = Start-Process -FilePath "$Job\\release\\ferrex-player-windows-x86_64-setup.exe" -ArgumentList '/S' -PassThru -Wait
if ($setup.ExitCode -ne 0) {{ throw "the installer exited with $($setup.ExitCode)" }}
foreach ($file in @('ferrex-player.exe', 'libmpv-2.dll', 'uninstall.exe')) {{
    if (-not (Test-Path -LiteralPath (Join-Path $installed $file))) {{ throw "the install has no $file" }}
}}
$shortcut = Join-Path ([Environment]::GetFolderPath('Programs')) 'Ferrex Player.lnk'
if (-not (Test-Path -LiteralPath $shortcut)) {{ throw 'the install made no Start-menu entry' }}
$entry = Get-ItemProperty -Path 'HKCU:\\Software\\Microsoft\\Windows\\CurrentVersion\\Uninstall\\FerrexPlayer'
Log "installed $($entry.DisplayName) $($entry.DisplayVersion) in $installed"

$control = Join-Path $Out '{name}-control'
New-Item -ItemType Directory -Force -Path $control | Out-Null
$process = Start-Program '{name}' (Join-Path $installed 'ferrex-player.exe') @() {composited_env(name, "tracks-720p.mkv")}
Wait-MainWindow $process 90 | Out-Null
Wait-PlayerState $control {{ param($s) $s.playing -and $s.target -match 'GpuComposited' }} 'composited playback' 120 30 | Out-Null
Hide-Controls
Checkpoint '{name}' $process | Out-Null
Send-PlayerCommand $control finish
if (-not $process.WaitForExit(30000)) {{ throw 'the player did not exit after finish' }}

$remove = Start-Process -FilePath (Join-Path $installed 'uninstall.exe') -ArgumentList '/S' -PassThru -Wait
# The uninstaller copies itself away and returns at once; wait for the folder to go.
$deadline = (Get-Date).AddSeconds(30)
while ((Test-Path -LiteralPath $installed) -and (Get-Date) -lt $deadline) {{ Start-Sleep -Milliseconds 500 }}
if (Test-Path -LiteralPath $installed) {{ throw "the uninstall left $installed" }}
if (Test-Path -LiteralPath $shortcut) {{ throw 'the uninstall left the Start-menu entry' }}
Log 'uninstalled'
"""
    return Scene(
        name=name, about="the release installer: silent install, playback from the installed copy, silent uninstall",
        needs=("release", "media"), vulkan=True, helpers=True, script=script,
        checks=(("shot", name), ("bars", name, TESTSRC2_BARS),
                ("log", log, r"FERREX_SMOKE event=playback_ready .*GpuComposited"),
                ("log", log, r"FERREX_(HDR_)?SMOKE event=complete status=passed")),
        fetch=(log,),
    )


def no_vulkan_scene(name):
    """The composited build with no Vulkan driver, as on a PC whose GPU has none: the player says why
    in its log and opens its UI on Direct3D 12."""
    log = f"{name}.stderr.log"
    return Scene(
        name=name,
        about="the composited player with no Vulkan driver: it logs why and opens its UI on Direct3D 12",
        needs=("player",),
        script=f"""
$process = Start-Program '{name}' "$Job\\player\\ferrex-player.exe" @() @{{ RUST_LOG = 'info' }}
Wait-MainWindow $process 90 | Out-Null
Start-Sleep -Seconds 10
Checkpoint '{name}' $process | Out-Null
Stop-Program $process | Out-Null
""",
        checks=(("shot", name), ("log", log, r"Embedded Vulkan renderer unavailable.*Direct3D 12")),
        fetch=(log, f"{name}.stdout.log"),
    )


def hdr_clip_scene(name):
    """An HDR10 clip on the VM's SDR display: the player keeps the SDR surface and tone maps."""
    log = f"{name}.stderr.log"
    script = f"""
$control = Join-Path $Out '{name}-control'
New-Item -ItemType Directory -Force -Path $control | Out-Null
$process = Start-Program '{name}' "$Job\\player\\ferrex-player.exe" @() {composited_env(name, "hdr10-720p.mkv")}
Wait-MainWindow $process 90 | Out-Null
Wait-PlayerState $control {{ param($s) $s.playing }} 'HDR10 playback' 120 30 | Out-Null
Start-Sleep -Seconds 2
Hide-Controls
Checkpoint '{name}' $process | Out-Null
$state = Read-PlayerState $control
if ($state.surface.hdr) {{ throw 'the surface went HDR on an SDR display' }}
Send-PlayerCommand $control finish
if (-not $process.WaitForExit(30000)) {{ throw 'the player did not exit after finish' }}
"""
    return Scene(
        name=name, about="an HDR10 (PQ, BT.2020) clip on the VM's SDR display: SDR surface, tone mapped",
        needs=("player", "media"), vulkan=True, helpers=True, script=script,
        checks=(("shot", name),
                ("log", log, r"FERREX_COLOR event=windows_display .*hdr_mode=false .*hdr_video=true"),
                ("log", log, r"FERREX_SMOKE event=playback_ready .*GpuComposited"),
                ("log", log, r"FERREX_(HDR_)?SMOKE event=complete status=passed")),
        fetch=(log, f"{name}.stdout.log"),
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
    composited_scene("composited", about="the composited player on lavapipe: the test clip in the Ferrex window "
                     "with its controls over it, through resize, maximise, fullscreen, minimise and restore, "
                     "seeks and track changes"),
    composited_scene("composited-150", scale=150, about="the composited scene at 150% display scale"),
    hdr_clip_scene("composited-hdr10"),
    no_vulkan_scene("composited-no-vulkan"),
    installer_scene("installer"),
)}
DEFAULT_SCENES = ("probes", "mpv-d3d11", "mpv-vulkan", "player-dx12", "player-vulkan", "composited",
                  "composited-150", "composited-hdr10", "composited-no-vulkan")


def job_script(scenes):
    """job.ps1: each scene in turn; a scene that throws is reported and the next one still runs."""
    parts = ["# Generated by scripts/qa/windows_vm.py: the scenes of one run.",
             "$failures = @()",
             f"try {{ Set-Resolution {WIDTH} {HEIGHT} }} catch {{ Log ('resolution: ' + $_.Exception.Message) }}",
             "Log ('screen ' + (Get-Screen).width + 'x' + (Get-Screen).height)"]
    if any(scene.helpers for scene in scenes):
        parts.append(COMPOSITED_HELPERS)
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


# The player draws its controls in bands along the top and bottom of the video. A ("differs", A, B,
# ...) check compares those bands of the window between two shots: one with the controls shown, one
# without. The diagonal stripe in testsrc2 can move through either band.
BAND_COLUMNS = 64
BAND_DIFFERENCE = 6.0


def lower_band(png, box):
    """The top eighth and bottom fifth of the box, each as 64 by 12 grey levels."""
    from PIL import Image
    left, top, right, bottom = box
    image = Image.open(io.BytesIO(png)).convert("L")
    bands = []
    for upper, lower in ((top, top + (bottom - top) // 8), (bottom - (bottom - top) // 5, bottom)):
        strip = image.crop((left, upper, right, lower)).resize((BAND_COLUMNS, 12))
        bands.extend(strip.tobytes())
    return bands


def band_difference(band, other):
    """Measure shading across whole rows, ignoring local changes from the moving video."""
    changes = [abs(a - b) for a, b in zip(band, other)]
    return statistics.mean(statistics.median(changes[i:i + BAND_COLUMNS])
                           for i in range(0, len(changes), BAND_COLUMNS))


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

# Two subtitle cues for tracks-720p.mkv's subtitle track, written beside the media.
SUBTITLES = "".join(f"{n}\n00:00:{2 * n - 2:02d},000 --> 00:00:{2 * n - 1:02d},500\nFerrex subtitle {n}\n\n"
                    for n in range(1, 31))

MEDIA = {
    "h264-720p.mp4": ["-f", "lavfi", "-i", "testsrc2=size=1280x720:rate=30:duration=20",
                      "-f", "lavfi", "-i", "sine=frequency=440:duration=20",
                      "-c:v", "libx264", "-preset", "veryfast", "-pix_fmt", "yuv420p", "-c:a", "aac", "-shortest"],
    # Long enough for a composited scene's window changes; two audio tracks and a subtitle track.
    "tracks-720p.mkv": ["-f", "lavfi", "-i", "testsrc2=size=1280x720:rate=30:duration=300",
                        "-f", "lavfi", "-i", "sine=frequency=440:duration=300",
                        "-f", "lavfi", "-i", "sine=frequency=660:duration=300",
                        "-i", "subtitles.srt",
                        "-map", "0:v", "-map", "1:a", "-map", "2:a", "-map", "3:s",
                        "-c:v", "libx264", "-preset", "veryfast", "-pix_fmt", "yuv420p", "-c:a", "aac", "-c:s", "srt",
                        "-metadata:s:a:0", "language=eng", "-metadata:s:a:1", "language=fra",
                        "-metadata:s:s:0", "language=eng", "-t", "300"],
    # The test pattern tagged as HDR10 (PQ, BT.2020), for the SDR display's tone-mapping path.
    "hdr10-720p.mkv": ["-f", "lavfi", "-i", "testsrc2=size=1280x720:rate=30:duration=30",
                       "-c:v", "libx265", "-preset", "veryfast", "-pix_fmt", "yuv420p10le",
                       "-x265-params", "colorprim=bt2020:transfer=smpte2084:colormatrix=bt2020nc:"
                       "master-display=G(13250,34500)B(7500,3000)R(34000,16000)WP(15635,16450)L(10000000,1):"
                       "max-cll=1000,400:log-level=error",
                       "-color_primaries", "bt2020", "-color_trc", "smpte2084", "-colorspace", "bt2020nc"],
}


def make_media(directory):
    """Generated test media, cached by the command that makes it."""
    directory.mkdir(parents=True, exist_ok=True)
    (directory / "subtitles.srt").write_text(SUBTITLES, encoding="utf-8")
    for name, arguments in MEDIA.items():
        digest = hashlib.sha256(json.dumps(arguments).encode()).hexdigest()[:12]
        cached = directory / f"{digest}-{name}"
        if not cached.exists():
            subprocess.run(["ffmpeg", "-hide_banner", "-loglevel", "error", "-y", *arguments, str(cached)],
                           check=True, cwd=directory)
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
    if "release" in needs:
        if not args.release_dir:
            raise Failure("the installer scene needs --release-dir, the folder `nix build .#ferrex-player-windows` made")
        (job / "release").mkdir()
        shutil.copyfile(Path(args.release_dir) / "ferrex-player-windows-x86_64-setup.exe",
                        job / "release" / "ferrex-player-windows-x86_64-setup.exe")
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
        elif check[0] == "differs":
            band, other = ((shots.get(name) or {}).get("band") for name in check[1:3])
            if band is None or other is None:
                failures.append(f"{check[1]}: no window band to compare with {check[2]}")
            elif band_difference(band, other) < BAND_DIFFERENCE:
                failures.append(f"{check[1]}'s control bands match {check[2]}'s "
                                f"(difference {band_difference(band, other):.1f}): no {check[3]} drawn over the video")
        elif check[0] == "same":
            band, other = ((shots.get(name) or {}).get("band") for name in check[1:3])
            if band is None or other is None:
                failures.append(f"{check[1]}: no window band to compare with {check[2]}")
            elif band_difference(band, other) >= BAND_DIFFERENCE:
                failures.append(f"{check[1]}'s control bands differ from {check[2]}'s "
                                f"(difference {band_difference(band, other):.1f}): the {check[3]} stayed over the video")
        elif check[0] == "dpi":
            dpi = (shots.get(check[1]) or {}).get("dpi")
            if dpi != check[2]:
                failures.append(f"{check[1]}'s window is at {dpi} DPI, where it should be at {check[2]}")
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
        # Legion keeps lines of at most 300 characters: wrap longer ones rather than cut them.
        print("\n".join(line[start:start + 290] for line in tail for start in range(0, max(1, len(line)), 290)),
              flush=True)
    failed = {}
    for scene in scenes:
        problems = judge(scene, results, files)
        if problems:
            failed[scene.name] = problems
        say(f"scene {scene.name}:", "FAILED: " + "; ".join(problems) if problems else "passed")
    if args.shots:
        wanted = set(args.shots.split(","))
        shots = [shot for shot in shots if shot[0] in wanted or shot[0].endswith("-failed")]
    print_shots(shots)
    say(f"{len(scenes) - len(failed)} of {len(scenes)} scenes passed in {time.monotonic() - started:.0f} s")
    return 1 if failed else 0


def _drive(args, scenes, argv, runtime, work, disc, shots, results, files, started):
    """Restores the VM, runs the job and collects what the scenes judge."""
    read_bars = {check[1] for scene in scenes for check in scene.checks if check[0] == "bars"}
    read_bands = {name for scene in scenes for check in scene.checks if check[0] in ("differs", "same")
                  for name in check[1:3]}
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
                                     "alive": window.get("alive", True), "window": window.get("frame"),
                                     "dpi": window.get("dpi")}
                    bars = ""
                    client = window_box(window, screen, "client")
                    if client and name in read_bands:
                        results[name]["band"] = lower_band(png, client)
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
    go.add_argument("--features", default="mpv-vulkan-composited",
                    help="ferrex-player features for its Windows build (default: mpv-vulkan-composited)")
    go.add_argument("--release", action="store_true", help="build the player in the release profile")
    go.add_argument("--exe", help="a ferrex-player.exe already built, instead of building one")
    go.add_argument("--release-dir", help="the Windows release (nix build .#ferrex-player-windows), for the "
                    "installer scene")
    go.add_argument("--keep-debug", action="store_true", help="stage the player with its debug information")
    go.add_argument("--timeout", type=int, default=1200, help="seconds the job may take (default 1200)")
    go.add_argument("--cold", action="store_true",
                    help="boot the installed image instead of restoring its saved state (slower; for a state that "
                         "no longer restores)")
    go.add_argument("--shots", help="only these screenshots in the log, comma-separated (failures always)")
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
