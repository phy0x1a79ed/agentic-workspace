"""A stand-in for alcor's vault API, signin frame and modals (CONTRACT.md § port-ops)."""

from __future__ import annotations

import json
import math
import sys
import time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from urllib.parse import parse_qs, urlparse

ORIGIN = "http://127.0.0.1:37750"
CALLS: list[dict] = []
#: While set, the signin frame waits for a press on #go, as a person with a passkey would.
HOLD = False
COOKIE = "awm_device=ok"
GiB = 1 << 30
#: The machines the metrics route reports: disks and GPUs differ, so the node cards line up blanks.
MACHINES = {
    "mizar": {"disks": [("/", 1800 * GiB, 612 * GiB)], "gpus": []},
    "altair": {"disks": [("/", 1000 * GiB, 420 * GiB), ("/data", 3600 * GiB, 3300 * GiB)],
               "gpus": [("RTX 3060 Ti", 8 * GiB)], "ssh": {"fir": {"host": "fir", "user": "tony", "port": 22, "status": "connected"},
                                                          "nibi": {"host": "nibi", "user": "tony", "port": 22, "status": "connecting"}}},
}


def sample(node: str, t: float) -> dict:
    m = MACHINES[node]
    w = lambda k, lo, hi: lo + (hi - lo) * (0.5 + 0.5 * math.sin(t / 7 + k))
    return {"ts": round(t, 1), "cpu": round(w(1, 5, 80), 1), "cpu_temp": round(w(2, 40, 70), 1),
            "mem": {"used": w(3, 10, 40) * GiB, "total": 64 * GiB},
            "disks": [{"mount": mt, "total": tot, "used": used, "read": w(4 + i, 0, 5e7), "write": w(5 + i, 0, 2e7)}
                      for i, (mt, tot, used) in enumerate(m["disks"])],
            "net": {"iface": "eth0", "ip": "100.64.0.2", "down": w(6, 0, 3e6), "up": w(7, 0, 1e6)},
            "gpus": [{"name": n, "util": w(8 + i, 0, 100), "mem_used": w(9, 0.1, 0.9) * vram, "mem_total": vram, "temp": w(10, 35, 75)}
                     for i, (n, vram) in enumerate(m["gpus"])]}


class H(BaseHTTPRequestHandler):
    def log_message(self, *a):
        pass

    def _cors(self):
        self.send_header("Access-Control-Allow-Origin", ORIGIN)
        self.send_header("Access-Control-Allow-Credentials", "true")
        self.send_header("Access-Control-Allow-Headers", "Content-Type")
        self.send_header("Access-Control-Allow-Methods", "GET, POST, OPTIONS")
        self.send_header("Content-Security-Policy", f"frame-ancestors {ORIGIN}")

    def _send(self, code, body, ctype="application/json", extra=()):
        data = body.encode() if isinstance(body, str) else body
        self.send_response(code)
        self._cors()
        self.send_header("Content-Type", ctype)
        self.send_header("Content-Length", str(len(data)))
        for k, v in extra:
            self.send_header(k, v)
        self.end_headers()
        self.wfile.write(data)

    def do_OPTIONS(self):
        self._send(204, "")

    def do_PUT(self):
        global HOLD
        if urlparse(self.path).path == "/_hold":
            HOLD = True
            return self._send(204, "")
        self._send(404, "{}")

    def do_DELETE(self):
        global HOLD
        path = urlparse(self.path).path
        if path == "/_calls":
            CALLS.clear()
            return self._send(204, "")
        if path == "/_hold":
            HOLD = False
            return self._send(204, "")
        self._send(404, "{}")

    def do_GET(self):
        u = urlparse(self.path)
        if u.path == "/_calls":
            return self._send(200, json.dumps(CALLS))
        if u.path.startswith("/api/"):
            if COOKIE not in (self.headers.get("Cookie") or ""):
                return self._send(401, json.dumps({"error": "sign in"}))
            CALLS.append({"path": self.path, "origin": self.headers.get("Origin")})
            if u.path == "/api/session":
                return self._send(200, json.dumps({"ok": True}))
            if u.path == "/api/metrics":
                q = parse_qs(u.query)
                if "node" not in q:
                    now = time.time()
                    return self._send(200, json.dumps({"nodes": {n: {"samples": [sample(n, now - 120 + i) for i in range(121)], "ssh": m.get("ssh")}
                                                                 for n, m in MACHINES.items()}}))
                node = q["node"][0]
                if node not in MACHINES:
                    return self._send(502, json.dumps({"error": f"{node} did not answer"}))
                after = float(q.get("after", ["0"])[0])
                now = time.time()
                if after:
                    time.sleep(max(0.0, after + 2 - now))
                    now = time.time()
                start = max(after + 1, now - 120) if after else now - 120
                ts = [start + i for i in range(int(now - start) + 1)]
                return self._send(200, json.dumps({"node": node, "samples": [sample(node, t) for t in ts],
                                                   "ssh": MACHINES[node].get("ssh")}))
        if u.path == "/signin":
            page = (f"<script>function go() {{ document.cookie='{COOKIE}; path=/; SameSite=Lax';"
                    f"parent.postMessage({{type:'awm-signed-in'}}, '{ORIGIN}'); }}</script>"
                    f"<button id=go onclick=go()>Sign in</button>" + ("" if HOLD else "<script>go()</script>"))
            return self._send(200, page, "text/html")
        if u.path.startswith("/modal/approve/"):
            rid = u.path.rsplit("/", 1)[1]
            CALLS.append({"path": u.path, "modal": True})
            page = (f"<button id=go onclick=\"parent.postMessage({{type:'awm-approval',request_id:'{rid}',ok:true}},"
                    f"'{ORIGIN}')\">Approve {rid}</button>")
            return self._send(200, page, "text/html")
        if u.path == "/modal/twofa":
            CALLS.append({"path": self.path, "modal": True})
            page = ("<button id=go onclick=\"parent.postMessage({type:'awm-approval',ok:true},"
                    f"'{ORIGIN}')\">Arm</button>")
            return self._send(200, page, "text/html")
        self._send(404, "{}")

    def do_POST(self):
        n = int(self.headers.get("Content-Length") or 0)
        body = json.loads(self.rfile.read(n) or b"{}")
        if COOKIE not in (self.headers.get("Cookie") or ""):
            return self._send(401, json.dumps({"error": "sign in"}))
        CALLS.append({"path": self.path, "body": body, "origin": self.headers.get("Origin")})
        path = urlparse(self.path).path
        if path == "/api/agent":
            return self._send(200, json.dumps({"task_id": "stub-task-1", "order_id": "o1"}))
        if path == "/api/seat/remote_control":
            return self._send(200, json.dumps({"ok": True, "seat": body["seat"],
                                               "remote_control": body["on"], "live": "none"}))
        if path == "/api/seat/refresh":
            return self._send(200, json.dumps({"ok": True, "seat": body["seat"], "model": body["model"],
                                               "effort": body["effort"], "live": "pending"}))
        self._send(200, json.dumps({"ok": True}))


if __name__ == "__main__":
    port = int(sys.argv[1]) if len(sys.argv) > 1 else 37751
    ThreadingHTTPServer(("127.0.0.1", port), H).serve_forever()
