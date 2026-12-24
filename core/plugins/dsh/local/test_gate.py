"""Pins the gate's promises: a key is required, a busy card refuses the start, the backend starts
on the first chat request, and the idle stop kills it. Runs against a fake backend, no GPU."""
import http.client
import json
import os
import socket
import subprocess
import sys
import tempfile
import time
import unittest

HERE = os.path.dirname(os.path.abspath(__file__))
FAKE = '''
import sys
from http.server import BaseHTTPRequestHandler, HTTPServer
class H(BaseHTTPRequestHandler):
    def do_GET(self):
        self.send_response(200); self.end_headers(); self.wfile.write(b"{}")
    def do_POST(self):
        self.rfile.read(int(self.headers["Content-Length"]))
        ok = self.headers.get("Authorization") == "Bearer secret"
        self.send_response(200 if ok else 401); self.end_headers(); self.wfile.write(b"echo" if ok else b"no")
    def log_message(self, *a): pass
HTTPServer(("127.0.0.1", int(sys.argv[1])), H).serve_forever()
'''


def free_port():
    with socket.socket() as s:
        s.bind(("127.0.0.1", 0))
        return s.getsockname()[1]


class GateTest(unittest.TestCase):
    def setUp(self):
        self.dir = tempfile.mkdtemp()
        self.busy_flag = f"{self.dir}/busy"
        self.backend_port, self.port = free_port(), free_port()
        open(f"{self.dir}/key", "w").write("secret\n")
        open(f"{self.dir}/fake.py", "w").write(FAKE)
        env = dict(os.environ, QWEN_BIND="127.0.0.1", QWEN_PORT=str(self.port), QWEN_KEY_FILE=f"{self.dir}/key",
                   QWEN_BACKEND_PORT=str(self.backend_port), QWEN_IDLE_SECONDS="2", QWEN_START_TIMEOUT="20",
                   QWEN_BACKEND_LOG=f"{self.dir}/backend.log",
                   QWEN_START_CMD=f"{sys.executable} {self.dir}/fake.py {{port}}",
                   QWEN_BUSY_CMD=f"[ -f {self.busy_flag} ] && {{ echo 'Blender holds 9000 MiB'; exit 1; }}; exit 0")
        self.gate = subprocess.Popen([sys.executable, f"{HERE}/gate.py"], env=env)
        for _ in range(50):
            try:
                socket.create_connection(("127.0.0.1", self.port), 0.2).close()
                break
            except OSError:
                time.sleep(0.1)

    def tearDown(self):
        self.gate.terminate()
        self.gate.wait(10)

    def call(self, method, path, key="secret"):
        c = http.client.HTTPConnection("127.0.0.1", self.port, timeout=30)
        c.request(method, path, b"{}" if method == "POST" else None, {"Authorization": f"Bearer {key}"})
        r = c.getresponse()
        return r.status, r.read().decode()

    def backend_up(self):
        try:
            socket.create_connection(("127.0.0.1", self.backend_port), 0.2).close()
            return True
        except OSError:
            return False

    def test_key_required(self):
        self.assertEqual(self.call("GET", "/status", key="wrong")[0], 401)
        self.assertEqual(self.call("POST", "/v1/chat/completions", key="wrong")[0], 401)
        self.assertFalse(self.backend_up())

    def test_busy_card_refuses_and_says_why(self):
        open(self.busy_flag, "w").close()
        status, body = self.call("POST", "/v1/chat/completions")
        self.assertEqual(status, 503)
        self.assertIn("Blender holds 9000 MiB", body)
        self.assertFalse(self.backend_up())
        state = json.loads(self.call("GET", "/status")[1])
        self.assertEqual((state["state"], state["reason"]), ("busy", "Blender holds 9000 MiB"))

    def test_starts_on_demand_forwards_the_key_and_stops_when_idle(self):
        self.assertEqual(json.loads(self.call("GET", "/status")[1])["state"], "stopped")
        self.assertEqual(self.call("POST", "/v1/chat/completions"), (200, "echo"))
        self.assertTrue(self.backend_up())
        state = json.loads(self.call("GET", "/status")[1])
        self.assertEqual((state["state"], state["active"]), ("ready", False))
        for _ in range(100):
            if not self.backend_up():
                break
            time.sleep(0.2)
        self.assertFalse(self.backend_up())

    def test_a_detached_engine_is_started_and_stopped_by_commands(self):
        self.gate.terminate()
        self.gate.wait(10)
        pidfile = f"{self.dir}/engine.pid"
        env = dict(os.environ, QWEN_BIND="127.0.0.1", QWEN_PORT=str(self.port), QWEN_KEY_FILE=f"{self.dir}/key",
                   QWEN_BACKEND_PORT=str(self.backend_port), QWEN_IDLE_SECONDS="2", QWEN_BACKEND_LOG=f"{self.dir}/b.log",
                   QWEN_START_CMD=f"sh -c '{sys.executable} {self.dir}/fake.py {self.backend_port} & echo $! > {pidfile}'",
                   QWEN_STOP_CMD=f"kill $(cat {pidfile})")
        self.gate = subprocess.Popen([sys.executable, f"{HERE}/gate.py"], env=env)
        time.sleep(1)
        self.assertEqual(self.call("POST", "/v1/chat/completions"), (200, "echo"))
        for _ in range(100):
            if not self.backend_up():
                break
            time.sleep(0.2)
        self.assertFalse(self.backend_up())

    def test_only_chat_paths_are_forwarded(self):
        self.assertEqual(self.call("POST", "/props")[0], 404)
        self.assertEqual(self.call("GET", "/slots")[0], 404)
        self.assertFalse(self.backend_up())


if __name__ == "__main__":
    unittest.main()
