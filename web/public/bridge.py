"""Local relay between the Quantifynance tab and an agent with a shell. Stdlib only.

    python3 bridge.py --token <t> --origin <page origin> [--port 8777]

The tab (from <origin>) long-polls /tab/next for calls, posts results to
/tab/reply/<id> and announces its tools at /tab/tools; /tab/bye (the user
pressed Stop agent) ends the bridge. The agent lists tools with GET /tools and
calls one with POST /call {"tool", "args", "why"}. Everything is on 127.0.0.1;
every request needs the token, and browser requests must come from <origin>,
so other websites cannot reach the tab's tools. Each request is logged to
stderr (method, path, origin, status)."""

import argparse
import itertools
import json
import queue
import sys
import threading
import time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from urllib.parse import parse_qs, urlsplit

POLL_S = 20
CALL_S = 120
NO_TAB = "no tab connected: press Connect Agent in the Agent panel of the page"

calls: "queue.Queue[dict]" = queue.Queue()
waiting: dict = {}
state = {"tools": None, "last_poll": 0.0}
ids = itertools.count(1)


def tab_alive():
    # A tab that stops polling (closed, reloaded) must not leave calls hanging for CALL_S;
    # while a call is pending the tab is busy running it, not gone.
    recent = time.monotonic() - state["last_poll"] < POLL_S + 10
    return state["tools"] is not None and (recent or bool(waiting))


class H(BaseHTTPRequestHandler):
    token = origin = ""
    server_version = "quantifynance-bridge"

    def log_message(self, *a):
        pass

    def log_request(self, code="-", size="-"):
        o = self.headers.get("Origin") or "-"
        path = urlsplit(self.path).path
        print(f"{time.strftime('%H:%M:%S')} {self.command} {path} origin={o} {code}", file=sys.stderr, flush=True)

    def _cors(self):
        o = self.headers.get("Origin")
        if o == self.origin:
            self.send_header("Access-Control-Allow-Origin", o)
            self.send_header("Access-Control-Allow-Headers", "content-type, authorization")
            self.send_header("Access-Control-Allow-Private-Network", "true")
            self.send_header("Vary", "Origin")

    def _send(self, code, body):
        b = json.dumps(body).encode()
        self.send_response(code)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(b)))
        self._cors()
        self.end_headers()
        self.wfile.write(b)

    def _allowed(self):
        o = self.headers.get("Origin")
        if o is not None and o != self.origin:
            return False
        tok = parse_qs(urlsplit(self.path).query).get("token", [""])[0]
        auth = self.headers.get("Authorization", "")
        return tok == self.token or auth == f"Bearer {self.token}"

    def _body(self):
        n = int(self.headers.get("Content-Length") or 0)
        return json.loads(self.rfile.read(n) or b"null")

    def do_OPTIONS(self):
        self.send_response(204 if self.headers.get("Origin") == self.origin else 403)
        self._cors()
        self.send_header("Access-Control-Allow-Methods", "GET, POST")
        self.end_headers()

    def do_GET(self):
        if not self._allowed():
            return self._send(403, {"error": "wrong token or origin"})
        path = urlsplit(self.path).path
        if path == "/tab/next":
            state["last_poll"] = time.monotonic()
            try:
                return self._send(200, calls.get(timeout=POLL_S))
            except queue.Empty:
                return self._send(200, {"idle": True})
            finally:
                state["last_poll"] = time.monotonic()
        if path == "/tools":
            if not tab_alive():
                return self._send(503, {"error": NO_TAB})
            return self._send(200, state["tools"])
        if path == "/ping":
            return self._send(200, {"ok": True, "tab": tab_alive()})
        self._send(404, {"error": "unknown path"})

    def do_POST(self):
        if not self._allowed():
            return self._send(403, {"error": "wrong token or origin"})
        path = urlsplit(self.path).path
        if path == "/tab/tools":
            state["tools"] = self._body()
            state["last_poll"] = time.monotonic()
            return self._send(200, {"ok": True})
        if path == "/tab/bye":
            self._send(200, {"ok": True})
            print("the user stopped the agent link; bridge exits", file=sys.stderr, flush=True)
            threading.Thread(target=self.server.shutdown, daemon=True).start()
            return
        if path.startswith("/tab/reply/"):
            w = waiting.get(int(path.rsplit("/", 1)[1]))
            if w:
                w[1] = self._body()
                w[0].set()
            return self._send(200, {"ok": True})
        if path == "/call":
            if not tab_alive():
                return self._send(503, {"error": NO_TAB})
            req = self._body() or {}
            i = next(ids)
            w = [threading.Event(), None]
            waiting[i] = w
            calls.put({"id": i, "tool": req.get("tool"), "args": req.get("args") or {}, "why": req.get("why")})
            try:
                if not w[0].wait(CALL_S):
                    return self._send(504, {"error": f"the tab did not answer within {CALL_S} s"})
                return self._send(200, w[1])
            finally:
                waiting.pop(i, None)
        self._send(404, {"error": "unknown path"})


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--token", required=True)
    ap.add_argument("--origin", required=True)
    ap.add_argument("--port", type=int, default=8777)
    a = ap.parse_args()
    handler = type("Handler", (H,), {"token": a.token, "origin": a.origin.rstrip("/")})
    srv = ThreadingHTTPServer(("127.0.0.1", a.port), handler)
    srv.daemon_threads = True
    print(f"bridge on http://127.0.0.1:{a.port} for {a.origin}", flush=True)
    srv.serve_forever()


if __name__ == "__main__":
    main()
