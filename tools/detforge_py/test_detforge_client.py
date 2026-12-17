"""Unit tests for detforge_client.py against an in-process mock df-server.

No third-party dependencies; run with:
    python -m unittest discover -s tools/detforge_py -p "test_*.py"
"""

from __future__ import annotations

import json
import threading
import unittest
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

import detforge_client as dc


class _MockHandler(BaseHTTPRequestHandler):
    """Minimal stand-in for the df-server API used by the tests."""

    # Shared mutable state across requests, keyed on the server instance.
    server_version = "MockDfServer/1.0"

    def log_message(self, *args):  # silence request logging
        pass

    # -- helpers -------------------------------------------------------
    def _read_body(self):
        length = int(self.headers.get("Content-Length") or 0)
        raw = self.rfile.read(length) if length else b""
        return raw

    def _send(self, code: int, payload: bytes, ctype: str = "application/json"):
        self.send_response(code)
        self.send_header("Content-Type", ctype)
        self.send_header("Content-Length", str(len(payload)))
        self.end_headers()
        self.wfile.write(payload)

    def _send_json(self, code: int, obj):
        self._send(code, json.dumps(obj).encode("utf-8"))

    # -- routes ----------------------------------------------------------
    def do_GET(self):
        path = self.path.split("?", 1)[0]
        if path == "/api/health":
            self._send_json(200, {"ok": True, "root": "/mock"})
        elif path == "/api/jobs":
            self._send_json(200, {"jobs": [{"job_id": 1, "status": "done"}]})
        elif path.startswith("/api/job/"):
            rest = path[len("/api/job/"):]
            job_id, _, action = rest.partition("/")
            if not job_id.isdigit():
                self._send_json(400, {"error": "bad job id"})
                return
            polls = self.server.job_polls  # type: ignore[attr-defined]
            polls[int(job_id)] = polls.get(int(job_id), 0) + 1
            state = self.server.job_states.get(int(job_id), "unknown")  # type: ignore[attr-defined]
            if polls[int(job_id)] >= 3 and state == "running":
                state = "done"
            self._send_json(200, {"job_id": int(job_id), "status": state})
        elif path.startswith("/api/run/") and path.endswith("/file/report.md"):
            self._send(200, "# report\nok\n".encode("utf-8"), "text/markdown")
        elif path.startswith("/api/run/") and path.endswith("/file/bin.dat"):
            self._send(200, b"\x00\x01\x02\xfe", "application/octet-stream")
        elif path == "/api/run/nope/file/x":
            self._send_json(404, {"errors": [{"kind": "not-found", "message": "no such run"}]})
        elif path == "/api/state":
            self._send_json(200, {"project": {"name": "demo"}})
        else:
            self._send_json(404, {"errors": [{"kind": "not-found", "message": "not found"}]})

    def do_POST(self):
        path = self.path.split("?", 1)[0]
        raw = self._read_body()
        if path == "/api/run":
            self.server.last_body = raw  # type: ignore[attr-defined]
            self.server.last_query = self.path.split("?", 1)[1] if "?" in self.path else ""  # type: ignore[attr-defined]
            self._send_json(202, {"job_id": 42, "deduplicated": False, "memory": {"verdict": "ok"}})
        elif path == "/api/echo":
            # generic echo used to check body + query plumbing
            self.server.last_body = raw  # type: ignore[attr-defined]
            self.server.last_query = self.path.split("?", 1)[1] if "?" in self.path else ""  # type: ignore[attr-defined]
            self._send_json(200, {"ok": True})
        elif path == "/api/job/42/cancel":
            self._send_json(200, {"job_id": 42, "state": "cancelled"})
        elif path == "/api/validate":
            self._send_json(422, {"errors": [{"kind": "validation", "message": "bad field"}]})
        else:
            self._send_json(404, {"errors": [{"kind": "not-found", "message": "not found"}]})


class _MockServer(ThreadingHTTPServer):
    daemon_threads = True

    def __init__(self):
        super().__init__(("127.0.0.1", 0), _MockHandler)
        self.job_states = {}
        self.job_polls = {}
        self.last_body = b""
        self.last_query = ""


class ClientTest(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.server = _MockServer()
        cls.thread = threading.Thread(target=cls.server.serve_forever, daemon=True)
        cls.thread.start()
        port = cls.server.server_address[1]
        cls.client = dc.DetForgeClient(base_url=f"http://127.0.0.1:{port}", timeout=5)

    @classmethod
    def tearDownClass(cls):
        cls.server.shutdown()
        cls.server.server_close()
        cls.thread.join(timeout=5)

    def setUp(self):
        self.server.job_states.clear()
        self.server.job_polls.clear()
        self.server.last_body = b""
        self.server.last_query = ""

    # -- basic plumbing ------------------------------------------------
    def test_health(self):
        self.assertEqual(self.client.health(), {"ok": True, "root": "/mock"})

    def test_unknown_path_raises_with_status_and_body(self):
        with self.assertRaises(dc.DetForgeError) as ctx:
            self.client.call("GET", "/api/nope")
        self.assertEqual(ctx.exception.status, 404)
        self.assertEqual(ctx.exception.body["errors"][0]["kind"], "not-found")

    def test_error_422_body_is_exposed(self):
        with self.assertRaises(dc.DetForgeError) as ctx:
            self.client.validate({"name": "x"})
        self.assertEqual(ctx.exception.status, 422)
        self.assertEqual(ctx.exception.body["errors"][0]["message"], "bad field")

    def test_post_body_and_query_reach_server(self):
        self.client.call("POST", "/api/echo", body={"a": 1}, query={"lod": 0, "spice": "ngspice"})
        self.assertEqual(json.loads(self.server.last_body.decode("utf-8")), {"a": 1})
        self.assertIn("lod=0", self.server.last_query)
        self.assertIn("spice=ngspice", self.server.last_query)

    def test_none_query_values_are_dropped(self):
        self.client.call("POST", "/api/echo", body={}, query={"lod": None})
        self.assertEqual(self.server.last_query, "")

    def test_bool_query_values_use_lowercase_json_literals(self):
        self.client.call("POST", "/api/echo", body={}, query={"dry_run": True, "verbose": False})
        self.assertIn("dry_run=true", self.server.last_query)
        self.assertIn("verbose=false", self.server.last_query)

    # -- run project / job queue -----------------------------------------
    def test_run_project_returns_job_id(self):
        res = self.client.run_project({"name": "demo"}, lod=0, spice="behavioral")
        self.assertEqual(res["job_id"], 42)
        self.assertFalse(res["deduplicated"])

    def test_wait_for_job_polls_until_done(self):
        self.server.job_states[42] = "running"
        snap = self.client.wait_for_job(42, timeout=10, interval=0.01)
        self.assertEqual(snap["status"], "done")
        self.assertGreaterEqual(self.server.job_polls[42], 3)

    def test_wait_for_job_times_out(self):
        self.server.job_states[7] = "queued"
        with self.assertRaises(dc.DetForgeTimeout):
            self.client.wait_for_job(7, timeout=0.05, interval=0.01)

    def test_cancel_job(self):
        self.assertEqual(self.client.cancel_job(42), {"job_id": 42, "state": "cancelled"})

    def test_jobs_list(self):
        self.assertEqual(self.client.jobs(), {"jobs": [{"job_id": 1, "status": "done"}]})

    # -- runs archive ----------------------------------------------------
    def test_read_run_file_binary(self):
        self.assertEqual(self.client.read_run_file("s1", "bin.dat"), b"\x00\x01\x02\xfe")

    def test_read_run_file_text(self):
        self.assertEqual(self.client.read_run_file("s1", "report.md"), b"# report\nok\n")
        self.assertEqual(self.client.report_markdown("s1"), "# report\nok\n")

    def test_missing_run_raises(self):
        with self.assertRaises(dc.DetForgeError) as ctx:
            self.client.run("nope")
        self.assertEqual(ctx.exception.status, 404)


if __name__ == "__main__":
    unittest.main()
