"""Keeps every message that somebody sends, each on a line."""

from http.server import BaseHTTPRequestHandler, HTTPServer


class Mailbox(BaseHTTPRequestHandler):
    def do_POST(self):
        letter = self.rfile.read(int(self.headers["Content-Length"]))
        with open("/var/lib/mailbox/letters", "ab") as letters:
            letters.write(letter + b"\n")
        self.send_response(204)
        self.end_headers()


HTTPServer(("127.0.0.1", 9000), Mailbox).serve_forever()
