"""Exercise the packaged Darwin compositor in a temporary profile via Launch Services."""

import argparse
import json
import math
import re
import shutil
import statistics
import subprocess
import sys
import tempfile
import time
from pathlib import Path


def receipt(directory, name):
    path = directory / name
    return json.loads(path.read_text()) if path.is_file() else {}


def report_resize(log):
    # Compare first video presentations at successive sizes. These are host
    # timings up to present(), not measurements of display scanout.
    burst = log.partition("FERREX_SMOKE event=resize ")[2].partition(
        "FERREX_SMOKE event=resize_verified "
    )[0]
    rows = re.findall(
        r"event=resize_present extent=(\d+x\d+) at_us=(\d+) configure_us=(\d+) video_us=(\d+) ui_us=(\d+)",
        burst,
    )
    if len({row[0] for row in rows}) < 2:
        raise SystemExit("No intermediate size presented during the resize burst")
    modes = sorted(set(re.findall(r"event=resize_present .*?composition=(\w+)", burst)))
    times = [list(map(int, row[1:])) for row in rows]
    ends = [t[0] for t in times]
    costs = sorted(sum(t[1:]) for t in times)
    stages = [round(statistics.median(s) / 1000, 2) for s in list(zip(*times))[1:]]
    gaps = [b - a for a, b in zip(ends, ends[1:])]
    print(f"resize_burst=30@60Hz presents={len(rows)} composition={modes} end_ms={ends[-1]/1000:.1f} "
          f"max_gap_ms={max(gaps)/1000:.1f} median_ms={statistics.median(costs)/1000:.2f} "
          f"p95_ms={costs[math.ceil(0.95*len(costs))-1]/1000:.2f} "
          f"median_ms(configure/acquire+video/ui+present)={stages}")


def playback(app, args, home, stream):
    control = home / "control"
    control.mkdir(parents=True)
    (home / "tmp").mkdir()
    settings = home / "vk_layer_settings.txt"
    shutil.copyfile(args.settings, settings)
    unavailable = stream == "unavailable"
    fixture = "sdr-h264" if unavailable else stream
    media = args.fixtures / f"ferrex-sustained-{fixture}.mkv"
    env = {
        "HOME": home,
        "CFFIXED_USER_HOME": home,
        "XDG_CONFIG_HOME": home / "config",
        "XDG_DATA_HOME": home / "data",
        "XDG_CACHE_HOME": home / "cache",
        "XDG_STATE_HOME": home / "state",
        "TMPDIR": home / "tmp",
        "GST_REGISTRY": home / "registry.bin",
        "FERREX_SERVER_URL": "http://127.0.0.1:9",
        "RUST_LOG": "info,ferrex_player_app=debug",
        "VK_LAYER_PATH": args.layers,
        "VK_INSTANCE_LAYERS": "VK_LAYER_KHRONOS_validation",
        "VK_LOADER_DEBUG": "layer",
        "VK_LAYER_SETTINGS_PATH": settings,
        "FERREX_MPV_VULKAN_SMOKE_MEDIA": media,
        "FERREX_MPV_VULKAN_SMOKE_STRICT_RESIZE": "1",
        "FERREX_MPV_VULKAN_SMOKE_REOPEN_COUNT": "3",
        "FERREX_MPV_VULKAN_SMOKE_TIMEOUT_SECS": "100",
        "FERREX_FORCE_SDR": "0" if args.auto else "1",
    }
    if args.resize_burst and stream == "sdr-h264":
        env["FERREX_MPV_VULKAN_SMOKE_RESIZE_BURST"] = "1"
    if unavailable:
        # Suppress every ICD for just this launch to exercise the UI-only device.
        env["VK_LOADER_DRIVERS_DISABLE"] = "*"
        env["FERREX_MPV_VULKAN_SMOKE_EXPECT_UNAVAILABLE"] = "1"
        env["FERREX_MPV_VULKAN_SMOKE_TIMEOUT_SECS"] = "15"
    vectors = stream in {"pq", "hlg"}
    if vectors:
        env["FERREX_MPV_VULKAN_SMOKE_HDR_CONTROL_DIR"] = control
    output = home / "stdout"
    errors = home / "stderr"
    cmd = ["/usr/bin/open", "-n", "-W", "--stdout", output, "--stderr", errors]
    for name, value in env.items():
        cmd.extend(["--env", f"{name}={value}"])
    print(f"Checking {stream} with {'display feedback' if args.auto else 'SDR output'}", flush=True)
    process = subprocess.Popen([*cmd, app])
    limit = time.monotonic() + 130
    verified_pixels = False
    playing_at = None
    extended = False
    while process.poll() is None and time.monotonic() < limit:
        if vectors and not verified_pixels:
            state = receipt(control, "state.json")
            surface = state.get("surface") or {}
            pixels = receipt(control, "pixel-state.json")
            if state.get("playing") and playing_at is None:
                playing_at = time.monotonic()
            # Wait for the display to settle after an EDR swapchain activates.
            settled = not args.auto or (playing_at is not None and time.monotonic() - playing_at > 5)
            if (settled and state.get("playing") and pixels and state["pid"] == pixels["pid"]
                    and surface.get("presented_frames", 0) >= 3
                    and surface.get("distinct_images", 0) >= 2
                    and surface["color_generation"] == pixels["color_generation"]):
                levels = [round(point["rgb"][1], 3) for point in pixels["samples"]
                          if point["rgb"][1] is not None]
                print(f"surface={surface} format={pixels['format']} green_steps={levels}")
                extended = surface["hdr"]
                verified_pixels = (
                    pixels["non_finite_channels"] == 0
                    and max(pixels["max_rgb"]) - min(pixels["min_rgb"]) > 0.1
                    and (args.auto or not extended)
                    and state["native_hdr"] == extended
                    and surface["reference_white_nits"] == 80
                    and (surface["peak_nits"] > 80) == extended
                    and (pixels["above_one_channels"] > 0) == extended
                    and (pixels["encoding"] == "linear-scrgb") == extended
                    and (pixels["format"] == "Rgba16Float") == extended
                )
                # A failed receipt should close just as promptly as a good one.
                tmp = control / "finish.tmp"
                tmp.write_text('{"sequence":1,"action":"finish"}')
                tmp.replace(control / "command.json")
                break
        time.sleep(0.25)
    process.wait(timeout=max(1, limit - time.monotonic()))
    log = "\n".join(p.read_text(errors="replace") for p in (output, errors) if p.exists())
    attached = re.search(r"(?i)(?:Insert|Loading).*?(?:VkLayer_khronos_validation|VK_LAYER_KHRONOS_validation)", log)
    failures = re.findall(r"(?im)^.*(?:Validation Error|VUID-|SYNC-HAZARD-|panicked at|event=failed|status=failed|milestone=mpv_shutdown_failed).*$", log)
    windows = re.findall(r"event=macos_presentation visible_windows=(\d+)", log)
    decoders = re.findall(r"event=decoder hwdec=(\S+)", log)
    uploads = log.count("Ferrex Vulkan image worker submission")
    if vectors and args.auto:
        samples = re.findall(r"FERREX_EDR event=screen hdr_video=true current=([0-9.]+) potential=([0-9.]+) extended=(true|false) peak_nits=([0-9.]+)", log)
        print(f"EDR samples (current, potential, extended, peak)={samples[-4:]}")
        if not samples:
            raise SystemExit("No live HDR display feedback")
        current, potential, _, peak = samples[-1]
        if (min(float(current), float(potential)) >= 1.013) != extended:
            raise SystemExit("Output does not match the current display headroom")
        if extended and abs(float(peak) - 80 * min(float(current), float(potential))) > 1:
            raise SystemExit("EDR peak does not track current headroom")
    print(f"visible_windows={windows} decoders={sorted(set(decoders))} image_uploads={uploads}")
    if vectors:
        # Keep both packages' reports within the remote capture limit even
        # when the panel changes gain on every sample while warming up.
        outputs = re.findall(r"FERREX_COLOR event=applied .*?hdr=(true|false) .*?format=(\w+)", log)
        print(f"color_changes={len(outputs)} last_output={outputs[-1:]}")

    for line in re.findall(r"(?m)FERREX_(?:SMOKE|HDR_SMOKE) event=(?:resize_verified|fullscreen_reconfiguration_verified|seek_verified|complete) .*$", log)[:7]:
        print(line[:330])
    phases = re.findall(r"event=phase phase=(\w*fullscreen\w*)", log)
    if stream == "sdr-h264":
        print(f"fullscreen={phases}")
    print(f"validation_layer={bool(attached)} errors={len(failures)}")
    complete = ("FERREX_HDR_SMOKE event=complete status=passed" if vectors else
                "FERREX_SMOKE event=complete status=passed reopen_count=3")
    if unavailable:
        complete = "FERREX_SMOKE event=complete status=passed unavailable=true"
        print("embedded_error_visible=" + str("event=embedded_error_visible" in log))
    if (process.returncode or (not unavailable and not attached) or failures or complete not in log
            or (unavailable and ("event=embedded_error_visible" not in log or decoders))
            or (stream == "sdr-h264" and ("await_fullscreen_restore" not in phases
                                          or "event=fullscreen_reconfiguration_verified" not in log))
            or (not unavailable and "videotoolbox-copy" not in decoders)
            or len(windows) < (5 if stream == "sdr-h264" else 1) or set(windows) != {"1"}
            or "milestone=runtime_released" not in log
            or (vectors and not verified_pixels)):
        messages = re.findall(r"(?im)^.*(?:error|fail|warn|panic|could not|FERREX_SMOKE|declin|unsupported|Vulkan|MoltenVK).*$", log)
        # The validation layer puts the failing API call and object on
        # subsequent lines. Preserve one example of each diagnostic in the
        # bounded SSH receipt without repeating it for every decoded frame.
        lines = log.splitlines()
        seen = set()
        for i, line in enumerate(lines):
            tag = re.search(r"Validation Error: \[ ([^]]+) \]", line)
            if tag and tag[1] not in seen and len(seen) < 4:
                seen.add(tag[1])
                print("\n".join(lines[max(0, i - 2):i])[-320:], file=sys.stderr)
                print("\n".join(lines[i:i + 6])[:640], file=sys.stderr)
        for line in (failures[:2] + messages[-12:]):
            print(line[:225], file=sys.stderr)
        raise SystemExit(f"{stream} verification failed")
    if stream == "sdr-h264" and args.resize_burst:
        report_resize(log)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    for key in ("app", "fixtures", "layers", "settings"):
        parser.add_argument(f"--{key}", type=Path, required=True)
    parser.add_argument("--auto", action="store_true")
    parser.add_argument("--resize-burst", action="store_true",
                        help="Time 30 paced AppKit resize requests in the H.264 run")
    parser.add_argument("--vector", choices=["sdr-h264", "pq", "hlg", "unavailable"])
    args = parser.parse_args()
    with tempfile.TemporaryDirectory(prefix="ferrex-smoke-") as tmp:
        root = Path(tmp)
        if args.app.suffix == ".zip":
            subprocess.run(["/usr/bin/ditto", "-x", "-k", args.app, root], check=True)
            args.app = root / "Ferrex Player.app"
        for stream in ([args.vector] if args.vector else ["sdr-h264", "pq", "hlg", "unavailable"]):
            playback(args.app, args, root / stream, stream)


if __name__ == "__main__":
    main()
