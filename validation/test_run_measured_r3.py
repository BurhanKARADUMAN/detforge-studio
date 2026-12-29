"""Synthetic-input tests for validation/run_measured_r3.py (FX.2). No real measurement run, no network.

Run:  python validation/test_run_measured_r3.py
"""
from __future__ import annotations

import hashlib
import json
import sys
import tempfile
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import run_measured_r3 as r3  # noqa: E402


def _res() -> dict:
    return {"id": "CV1-A", "dataset": "doi", "criteria": ["A1"], "data_sha256_ok": True}


class RunModel(unittest.TestCase):
    def setUp(self):
        self._tmp = tempfile.TemporaryDirectory()
        self.dir = Path(self._tmp.name)
        self.old_timeout = r3.MODEL_TIMEOUT_S

    def tearDown(self):
        r3.MODEL_TIMEOUT_S = self.old_timeout
        self._tmp.cleanup()

    def run_code(self, code: str) -> dict:
        entry = self.dir / "model_entry.json"
        entry.write_text(json.dumps({"command": [sys.executable, "-c", code]}), encoding="utf-8")
        return r3.run_model(entry, _res())

    def test_good_run_accepted(self):
        r = self.run_code("print('{\"status\": \"PASS\", \"x\": 1}')")
        self.assertEqual((r["status"], r["x"]), ("PASS", 1))

    def test_nonzero_exit_rejected_even_with_pass_json(self):
        r = self.run_code("import sys; print('{\"status\": \"PASS\"}'); sys.exit(3)")
        self.assertEqual(r["status"], "ERROR")
        self.assertIn("rc=3", r["reasons"][0])

    def test_protected_fields_not_overwritten(self):
        r = self.run_code(
            "print('{\"status\":\"PASS\",\"id\":\"X\",\"criteria\":[\"loose\"],"
            "\"data_sha256_ok\":false,\"dataset\":\"evil\"}')")
        self.assertEqual((r["id"], r["criteria"], r["data_sha256_ok"], r["dataset"]),
                         ("CV1-A", ["A1"], True, "doi"))
        self.assertEqual(r["ignored_model_fields"], ["criteria", "data_sha256_ok", "dataset", "id"])

    def test_bad_json_is_error(self):
        self.assertEqual(self.run_code("print('not json')")["status"], "ERROR")

    def test_non_object_json_is_error(self):
        self.assertEqual(self.run_code("print('[1]')")["status"], "ERROR")

    def test_invalid_status_is_error(self):
        self.assertEqual(self.run_code("print('{\"status\":\"MAYBE\"}')")["status"], "ERROR")
        self.assertEqual(self.run_code("print('{}')")["status"], "ERROR")

    def test_nan_and_infinity_json_rejected(self):
        for c in ("NaN", "Infinity", "-Infinity"):
            r = self.run_code("print('{\"status\": \"PASS\", \"x\": %s}')" % c)
            self.assertEqual(r["status"], "ERROR", c)
            self.assertIn("non-finite", r["reasons"][0])

    def test_overflowing_number_rejected(self):
        for c in ("1e999", "-1e999", "[1e999]"):
            r = self.run_code("print('{\"status\": \"PASS\", \"x\": %s}')" % c)
            self.assertEqual(r["status"], "ERROR", c)
            self.assertIn("non-finite", r["reasons"][0])
        r = self.run_code("print('{\"status\": \"PASS\", \"x\": 1.5e300}')")
        self.assertEqual(r["status"], "PASS")

    def test_encoding_warning_only_when_bytes_bad(self):
        r = self.run_code("print('{\"status\": \"PASS\"}')")
        self.assertNotIn("output_encoding_warning", r)
        r = self.run_code(
            "import sys; sys.stdout.buffer.write("
            "b'{\"status\": \"PASS\", \"n\": \"\\xff\"}')")
        self.assertEqual(r["status"], "PASS")
        self.assertIn("output_encoding_warning", r)
        r = self.run_code("sys = __import__('sys'); sys.stdout.buffer.write("
                          "'{\"status\": \"PASS\", \"n\": \"\\u00e7\"}'.encode('utf-8'))")
        self.assertNotIn("output_encoding_warning", r)

    def test_non_utf8_output_does_not_crash(self):
        r = self.run_code(
            "import sys; sys.stdout.buffer.write("
            "b'{\"status\": \"PASS\", \"n\": \"\\xff\\xfe\"}')")
        self.assertEqual(r["status"], "PASS")
        self.assertIn("�", r["n"])

    def test_timeout_is_error(self):
        r3.MODEL_TIMEOUT_S = 1
        r = self.run_code("import time; time.sleep(30)")
        self.assertEqual(r["status"], "ERROR")
        self.assertIn("timed out", r["reasons"][0])

    def test_missing_executable_is_error(self):
        entry = self.dir / "model_entry.json"
        entry.write_text(json.dumps({"command": ["/nonexistent/prog-xyz"]}), encoding="utf-8")
        self.assertEqual(r3.run_model(entry, _res())["status"], "ERROR")

    def test_malformed_entry_is_error(self):
        entry = self.dir / "model_entry.json"
        for txt in ("{bad", "{}", '{"command": "x"}', '{"command": []}'):
            entry.write_text(txt, encoding="utf-8")
            self.assertEqual(r3.run_model(entry, _res())["status"], "ERROR", txt)


class Cv1aPins(unittest.TestCase):
    def setUp(self):
        self._tmp = tempfile.TemporaryDirectory()
        d = Path(self._tmp.name)
        self.saved = (r3.DATA, r3.R3, r3.fh.FILES, dict(r3.fh.SHA256_PINS))
        r3.DATA, r3.R3 = d / "data", d / "r3"
        r3.DATA.mkdir()
        r3.R3.mkdir()
        r3.fh.FILES = [("a.csv", "", None)]
        (r3.DATA / "a.csv").write_bytes(b"hello")

    def tearDown(self):
        r3.DATA, r3.R3, r3.fh.FILES = self.saved[:3]
        r3.fh.SHA256_PINS.clear()
        r3.fh.SHA256_PINS.update(self.saved[3])
        self._tmp.cleanup()

    def test_missing_pin_is_error(self):
        r3.fh.SHA256_PINS.clear()
        r = r3.cv1a()
        self.assertEqual(r["status"], "ERROR")
        self.assertFalse(r["data_sha256_ok"])

    def test_none_pin_is_error(self):
        r3.fh.SHA256_PINS.clear()
        r3.fh.SHA256_PINS["a.csv"] = None
        self.assertEqual(r3.cv1a()["status"], "ERROR")

    def test_mismatch_is_error(self):
        r3.fh.SHA256_PINS["a.csv"] = "0" * 64
        r = r3.cv1a()
        self.assertEqual(r["status"], "ERROR")
        self.assertFalse(r["data_sha256_ok"])

    def test_good_pin_proceeds_to_preconditions(self):
        r3.fh.SHA256_PINS["a.csv"] = hashlib.sha256(b"hello").hexdigest()
        r = r3.cv1a()
        self.assertTrue(r["data_sha256_ok"])
        self.assertEqual(r["status"], "NOT_EVALUATED")


if __name__ == "__main__":
    unittest.main()
