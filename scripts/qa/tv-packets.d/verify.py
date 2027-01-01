"""Exercise the actual input API and compare canonical traces across ABIs."""
from functools import partial
from http.server import SimpleHTTPRequestHandler, ThreadingHTTPServer
import difflib
import os
from pathlib import Path
import subprocess
import sys
from threading import Thread


class Local(SimpleHTTPRequestHandler):
    def log_message(self, *_args):
        pass


def check(ok, issue):
    if not ok:
        raise ValueError(issue)


def transcript(runner, path, jump, label):
    result = subprocess.run([*runner, str(path), *(["--jump"] if jump else [])],
                            text=True, stdout=subprocess.PIPE, timeout=30)
    if result.returncode:
        print(result.stdout[:16000], file=sys.stderr)
        raise RuntimeError(f"recorder failed on {label} ({result.returncode})")
    lines = result.stdout.splitlines()
    check("end" in lines, "missing end-file event")
    normalized = []
    raw = []
    for stream in ("Video", "Audio"):
        config = [x for x in lines if x.startswith("config " + stream + " ")]
        check(len(config) == 1, f"missing or repeated {stream} configuration {config}")
        fields = config[0].split()
        codec = fields[2]
        if stream == "Video":
            check(fields[3:5] == ["160", "96"], config[0])
        else:
            check(fields[5:7] == ["48000", "2"], config[0])
        rows = [x.split()[2:] for x in lines if x.startswith("data " + stream + " ")]
        check(rows and all(int(row[4]) > 0 for row in rows), f"no data on {stream}")
        check(f"event {stream} Eof" in lines, f"missing {stream} drain")
        check(f"event {stream} Error" not in lines, f"error on {stream}")
        if jump:
            check(f"event {stream} Reset" in lines, f"seek failed on {stream}")
            marker = lines.index(f"event {stream} Reset")
            rows = [x.split()[2:] for x in lines[marker:] if x.startswith("data " + stream + " ")]
            check(rows and 1750000 <= int(rows[0][0]) <= 2250000, f"wrong seek {rows[:1]}")
            check(lines[marker:].count(f"event {stream} Eof") == 1, f"missing or duplicate drain {stream}")
            if stream == "Video":
                check(rows[0][3] == "1" and len(rows) == 24, "lost pictures after the jump")
            else:
                check(len(rows) >= 46, "lost audio after the jump")
            check(max(int(row[0]) for row in rows) > 2900000, "stopped before the tail")
            normalized.append(f"{stream} {codec} reset near 2s")
        else:
            times = [int(row[0]) for row in rows]
            check(min(times) >= -100000, f"missing timestamp {rows[:2]}")
            if stream == "Video":
                check(rows[0][3] == "1", "the first picture must be random access")
                check(len(times) == 72, f"wrong frame count {len(times)}")
                check(all(abs((t-min(times))-i*1e6/24) <= 1200
                          for i,t in enumerate(sorted(times))), f"video time {times[:5]}..{times[-5:]}")
            else:
                check(all(t2 > t1 for t1,t2 in zip(times, times[1:])), "repeated audio time")
                check(2900000 < times[-1] - times[0] < 3100000, f"sound span {times[:1]}..{times[-1:]}")
            normalized.append(f"{stream} {codec} {len(rows)} {min(times)}..{max(times)} eof")
            raw.extend([config[0], *(" ".join(r) for r in rows)])
    if jump:
        check(all(x in lines for x in ("held", "resumed", "seek")), "missing playback control")
        normalized.append("pause held resume seek eof")
    return normalized, raw


def main(work, host, host_lib, arm, arm_lib):
    work = Path(work)
    handler = partial(Local, directory=str(work / "vod"))
    with ThreadingHTTPServer(("127.0.0.1", 0), handler) as server:
        thread = Thread(target=server.serve_forever, daemon=True)
        thread.start()
        modes = [
            ["env", "LD_LIBRARY_PATH=" + host_lib + ":" + os.environ.get("LD_LIBRARY_PATH", ""), host],
            ["webos-run", "-E", "LD_LIBRARY_PATH=" + arm_lib, arm],
        ]
        try:
            cases = [(name, work/name, False) for name in ("avc.mp4", "hevc.mkv", "av1.mp4", "vp9.mkv")]
            cases.extend([("Ferrex HLS", f"http://127.0.0.1:{server.server_port}/main.m3u8", False),
                          ("jump", work / "avc.mp4", True)])
            actual = []
            for label, path, jump in cases:
                traces = [transcript(mode, path, jump, label) for mode in modes]
                check(traces[0][0] == traces[1][0], f"control or timing mismatch {label} {traces[0][0]} {traces[1][0]}")
                if traces[0][1] != traces[1][1]:
                    delta = difflib.unified_diff(traces[0][1], traces[1][1], lineterm="")
                    raise ValueError(label + "\n" + "\n".join(list(delta)[:20]))
                actual.extend([label, *traces[0][0]])
                print(label, *traces[0][0], sep="\n", flush=True)
            expected = Path(__file__).with_name("transcript").read_text().splitlines()
            if actual != expected:
                raise ValueError("\n".join(difflib.unified_diff(expected, actual, lineterm="")))
        finally:
            server.shutdown()
            thread.join()


if __name__ == "__main__":
    main(*sys.argv[1:])
