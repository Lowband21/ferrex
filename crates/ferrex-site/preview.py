"""Serve the static export on loopback. WebKit seeks video with byte ranges."""

import re
from functools import partial
from http.server import SimpleHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
from urllib.parse import urlsplit

ROOT = Path(__file__).resolve().parent / "dist"


class Website(SimpleHTTPRequestHandler):
    def end_headers(self):
        # Apply the global Pages headers, including the site's content policy.
        for name, value in self.server.site_headers:
            self.send_header(name, value)
        super().end_headers()

    def send_error(self, code, message=None, explain=None):
        if code != 404:
            return super().send_error(code, message, explain)
        page = (ROOT / "404.html").read_bytes()
        self.send_response(404)
        self.send_header("Content-Type", "text/html; charset=utf-8")
        self.send_header("Content-Length", str(len(page)))
        self.end_headers()
        if self.command != "HEAD":
            self.wfile.write(page)

    def do_GET(self):
        path = urlsplit(self.path).path
        if path.endswith((".mp4", ".webm")):
            match = re.fullmatch(r"bytes=([0-9]{0,16})-([0-9]{0,16})", self.headers.get("Range", ""))
            if match and any(match.groups()) and "If-Range" not in self.headers:
                file = Path(self.translate_path(self.path))
                if file.is_file():
                    self.serve_clip(file, *match.groups())
                    return
        super().do_GET()

    def serve_clip(self, file, first, last):
        size = file.stat().st_size
        start = int(first) if first else max(0, size - int(last))
        end = min(int(last), size - 1) if first and last else size - 1
        if start > end:
            self.send_response(416)
            self.send_header("Content-Range", f"bytes */{size}")
            self.end_headers()
            return
        self.send_response(206)
        self.send_header("Content-Type", self.guess_type(str(file)))
        self.send_header("Accept-Ranges", "bytes")
        self.send_header("Content-Range", f"bytes {start}-{end}/{size}")
        self.send_header("Content-Length", str(end - start + 1))
        self.end_headers()
        with file.open("rb") as stream:
            stream.seek(start)
            remaining = end - start + 1
            while remaining:
                data = stream.read(min(remaining, 64 * 1024))
                if not data:
                    return
                try:
                    self.wfile.write(data)
                except (BrokenPipeError, ConnectionResetError):
                    # A seek cancels the previous request.
                    return
                remaining -= len(data)


def preview(port, handler=Website):
    if not (ROOT / "index.html").is_file():
        raise SystemExit("Build ferrex-site first")
    common = (ROOT / "_headers").read_text().split("\n\n", 1)[0]
    server = ThreadingHTTPServer(("127.0.0.1", port), partial(handler, directory=str(ROOT)))
    server.site_headers = [line.strip().split(": ", 1) for line in common.splitlines()[1:]]
    return server


if __name__ == "__main__":
    with preview(8080) as server:
        print("Serving http://127.0.0.1:8080/")
        try:
            server.serve_forever()
        except KeyboardInterrupt:
            pass
