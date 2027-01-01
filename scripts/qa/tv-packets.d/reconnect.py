"""Break a generated film download and check libmpv resumes at the first missing byte."""
from http.server import BaseHTTPRequestHandler, HTTPServer
import os
from pathlib import Path
import re
import subprocess
import sys
import threading


def exercise(path, command):
    data = path.read_bytes()
    missing = len(data) * 2 // 3
    events = []

    class Fixture(BaseHTTPRequestHandler):
        def log_message(self, *_):
            pass

        def do_GET(self):
            if self.path != "/" + path.name:
                return self.send_error(404)
            byte_range = self.headers.get("Range")
            match = re.fullmatch(r"bytes=(\d+)-", byte_range or "bytes=0-")
            if not match or int(match[1]) >= len(data):
                return self.send_error(416)
            start = int(match[1])
            self.close_connection = True
            if events == ["cut"] and start == missing:
                events.append("offline")
                return self.send_error(503)
            self.send_response(206 if byte_range else 200)
            self.send_header("Content-Type", "video/x-matroska")
            self.send_header("Accept-Ranges", "bytes")
            self.send_header("Content-Length", str(len(data) - start))
            self.send_header("Connection", "close")
            if byte_range:
                self.send_header("Content-Range", f"bytes {start}-{len(data)-1}/{len(data)}")
            self.end_headers()
            if not events and not start:
                events.append("cut")
                self.wfile.write(data[:missing])
                return
            self.wfile.write(data[start:])
            if events == ["cut", "offline"] and start == missing:
                events.append("resumed")

    with HTTPServer(("127.0.0.1", 0), Fixture) as server:
        thread = threading.Thread(target=server.serve_forever, daemon=True)
        thread.start()
        try:
            env = dict(os.environ, FERREX_TV_QA_RECONNECT=str(server.server_port))
            result = subprocess.run(command, env=env)
            if result.returncode:
                return result.returncode
        finally:
            server.shutdown()
            thread.join()
    if events != ["cut", "offline", "resumed"]:
        raise RuntimeError(f"expected a reconnect and exact range recovery, saw {events}")
    print(f"RECONNECTED interrupted_at={missing} resumed_at={missing} bytes={len(data)}")
    return 0


if __name__ == "__main__":
    sys.exit(exercise(Path(sys.argv[1]), sys.argv[2:]))
