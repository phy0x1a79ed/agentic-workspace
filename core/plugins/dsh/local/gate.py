#!/usr/bin/env python3
"""On-demand gate for a local model server (Strata on capella).

Listens on one address, requires a bearer key, runs the start command on the
first chat request, refuses with a reason when the GPU is busy, and runs the
stop command after an idle period so the card is free again. Configuration comes
from QWEN_* environment variables (see qwen.env.example).
"""
import hmac
import http.client
import json
import os
import shlex
import signal
import subprocess
import sys
import threading
import time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

HOP = {"connection", "transfer-encoding", "keep-alive", "content-length"}


class Backend:
    def __init__(self, env):
        self.cmd = shlex.split(env["QWEN_START_CMD"])
        self.host = env.get("QWEN_BACKEND_HOST", "127.0.0.1")
        self.port = int(env.get("QWEN_BACKEND_PORT", "12162"))
        self.key = open(os.path.expanduser(env["QWEN_KEY_FILE"])).read().strip()
        self.busy_cmd = env.get("QWEN_BUSY_CMD")
        self.stop_cmd = env.get("QWEN_STOP_CMD")
        self.idle = float(env.get("QWEN_IDLE_SECONDS", "600"))
        self.start_timeout = float(env.get("QWEN_START_TIMEOUT", "300"))
        self.log_path = os.path.expanduser(env.get("QWEN_BACKEND_LOG", "~/.local/state/qwen-gate/backend.log"))
        self.model = env.get("QWEN_MODEL_ID", "qwen4-35b-uncensored")
        self.lock = threading.Lock()
        self.proc = None
        self.up = False
        self.starting = False
        self.inflight = 0
        self.last = time.monotonic()
        self.last_start_seconds = None
        self.busy_seen = None  # the reaper refreshes it, so /status answers at once

    def alive(self):
        return self.up

    def busy_reason(self):
        """None when the card is free, else the reason the server must not start. Runs the probe."""
        if not self.busy_cmd:
            return None
        try:
            r = subprocess.run(self.busy_cmd, shell=True, capture_output=True, text=True, timeout=30)
            reason = None if r.returncode == 0 else (r.stdout.strip().splitlines() or ["the GPU is in use"])[0]
        except subprocess.TimeoutExpired:
            reason = "the GPU busy check timed out"
        self.busy_seen = reason
        return reason

    def state(self):
        if self.alive():
            return {"state": "ready", "reason": None}
        if self.starting:
            return {"state": "starting", "reason": None}
        reason = self.busy_seen
        return {"state": "busy" if reason else "stopped", "reason": reason}

    def ensure(self):
        """Return None when the backend is up, else (http status, reason)."""
        with self.lock:
            if self.alive():
                return None
            reason = self.busy_reason()
            if reason:
                return 503, f"GPU busy: {reason}"
            t0 = time.monotonic()
            self.starting = True
            # Strata prints the first characters of the key, so the log is private.
            os.makedirs(os.path.dirname(self.log_path), exist_ok=True)
            log = os.fdopen(os.open(self.log_path, os.O_WRONLY | os.O_APPEND | os.O_CREAT, 0o600), "ab")
            # The backend may be a Windows process; WSLENV carries the key across.
            env = dict(os.environ, LLAMA_API_KEY=self.key)
            env["WSLENV"] = ":".join(filter(None, [env.get("WSLENV"), "LLAMA_API_KEY"]))
            self.proc = subprocess.Popen(
                [a.replace("{port}", str(self.port)) for a in self.cmd],
                stdout=log, stderr=log, start_new_session=True, env=env)
            log.close()
            while time.monotonic() - t0 < self.start_timeout:
                if self.proc.poll() not in (None, 0):
                    self.starting = False
                    return 502, f"the start command exited with {self.proc.returncode}; see {self.log_path}"
                try:
                    c = http.client.HTTPConnection(self.host, self.port, timeout=2)
                    c.request("GET", "/health")
                    if c.getresponse().status == 200:
                        self.last_start_seconds = round(time.monotonic() - t0, 1)
                        self.up, self.starting = True, False
                        self.last = time.monotonic()
                        return None
                except OSError:
                    pass
                time.sleep(0.5)
            self.starting = False
            self.stop()
            return 504, "backend did not become healthy in time"

    def stop(self):
        """Run the stop command, then end the start command's process group if it still runs."""
        if self.stop_cmd:
            subprocess.run(self.stop_cmd, shell=True, timeout=120)
        if self.proc is not None and self.proc.poll() is None:
            try:
                os.killpg(self.proc.pid, signal.SIGTERM)
                self.proc.wait(20)
            except (ProcessLookupError, subprocess.TimeoutExpired):
                try:
                    os.killpg(self.proc.pid, signal.SIGKILL)
                except ProcessLookupError:
                    pass
        self.proc, self.up = None, False

    def reap_loop(self):
        while True:
            with self.lock:
                if self.alive():
                    if self.inflight == 0 and time.monotonic() - self.last > self.idle:
                        self.stop()
                elif not self.starting:
                    self.busy_reason()
            time.sleep(min(5.0, self.idle / 4))


def make_handler(backend, key):
    class H(BaseHTTPRequestHandler):
        def log_message(self, *a):
            pass

        def reply(self, code, obj):
            body = json.dumps(obj).encode()
            self.send_response(code)
            self.send_header("Content-Type", "application/json")
            self.send_header("Content-Length", str(len(body)))
            self.end_headers()
            self.wfile.write(body)

        def authed(self):
            got = self.headers.get("Authorization", "")
            if hmac.compare_digest(got.encode(), f"Bearer {key}".encode()):
                return True
            self.reply(401, {"error": {"message": "missing or wrong key", "type": "unauthorized"}})
            return False

        def do_GET(self):
            if not self.authed():
                return
            if self.path == "/status":
                s = backend.state()
                s["active"] = backend.inflight > 0
                s["idle_seconds"] = backend.idle
                s["last_start_seconds"] = backend.last_start_seconds
                return self.reply(200, s)
            if self.path == "/v1/models":
                return self.reply(200, {"object": "list", "data": [{"id": backend.model, "object": "model"}]})
            self.reply(404, {"error": {"message": "not served", "type": "not_found"}})

        def do_POST(self):
            if not self.authed():
                return
            if not self.path.startswith("/v1/"):
                return self.reply(404, {"error": {"message": "not served", "type": "not_found"}})
            n = int(self.headers.get("Content-Length") or 0)
            self.forward(self.rfile.read(n))

        def forward(self, body):
            with backend.lock:
                backend.inflight += 1
            try:
                err = backend.ensure()
                if err:
                    return self.reply(err[0], {"error": {"message": err[1], "type": "gpu_busy" if err[0] == 503 else "backend"}})
                c = http.client.HTTPConnection(backend.host, backend.port, timeout=3600)
                hdrs = {k: v for k, v in self.headers.items() if k.lower() not in HOP | {"host", "authorization"}}
                hdrs["Authorization"] = f"Bearer {backend.key}"
                c.request(self.command, self.path, body or None, hdrs)
                r = c.getresponse()
                self.send_response(r.status)
                for k, v in r.getheaders():
                    if k.lower() not in HOP:
                        self.send_header(k, v)
                self.end_headers()
                while chunk := r.read1(65536):
                    self.wfile.write(chunk)
                    self.wfile.flush()
                    backend.last = time.monotonic()
            except ConnectionRefusedError:
                backend.up = False
                self.reply(502, {"error": {"message": "the engine went away; the next request starts it", "type": "backend"}})
            except (BrokenPipeError, ConnectionResetError):
                pass
            finally:
                with backend.lock:
                    backend.inflight -= 1
                    backend.last = time.monotonic()
    return H


def serve(env):
    bind = env["QWEN_BIND"]
    if bind in ("0.0.0.0", "::", ""):
        sys.exit("QWEN_BIND must be one mesh address, never a wildcard")
    backend = Backend(env)
    key = backend.key
    threading.Thread(target=backend.reap_loop, daemon=True).start()
    srv = ThreadingHTTPServer((bind, int(env.get("QWEN_PORT", "12161"))), make_handler(backend, key))
    signal.signal(signal.SIGTERM, lambda *_: threading.Thread(target=srv.shutdown).start())
    try:
        srv.serve_forever()
    finally:
        backend.stop()
    return srv


if __name__ == "__main__":
    if sys.argv[1:] == ["stop"]:
        Backend(os.environ).stop()  # ExecStopPost: clear a backend the gate could not
    else:
        serve(os.environ)
