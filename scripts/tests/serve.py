#!/usr/bin/env python3
"""Test pages over http: scripts/tests/pages on 127.0.0.1:8765 (WSL), plus /redirect?to=<address>,
which answers 302 to that address (a server that adds tracking parameters while redirecting)."""
import functools
import http.server
import os
import urllib.parse


class Handler(http.server.SimpleHTTPRequestHandler):
    def do_GET(self):
        parts = urllib.parse.urlsplit(self.path)
        if parts.path == "/redirect":
            to = urllib.parse.parse_qs(parts.query).get("to", ["/"])[0]
            self.send_response(302)
            self.send_header("Location", to)
            self.end_headers()
            return
        super().do_GET()

    def guess_type(self, path):
        # FedCM reads /.well-known/web-identity (no extension) as JSON.
        if str(path).endswith("web-identity"):
            return "application/json"
        return super().guess_type(path)

    def log_message(self, *args):
        pass


if __name__ == "__main__":
    pages = os.path.join(os.path.dirname(os.path.abspath(__file__)), "pages")
    handler = functools.partial(Handler, directory=pages)
    http.server.ThreadingHTTPServer(("127.0.0.1", 8765), handler).serve_forever()
