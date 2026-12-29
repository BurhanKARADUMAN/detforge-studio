"""KS.4 lock: the forecast files are the locked ones and their known limits stay recorded.

python validation/ks4/test_lock_ks4.py
"""
import hashlib
import json
import unittest
from pathlib import Path

HERE = Path(__file__).resolve().parent
MEASURED = HERE.parent / "MEASURED_R3.md"
LOCKED = {
    "predictions_ks4.json": "d15798c6e97942bbd58902dbbd37cf14222f6c6b9c7b85016f4114bdac30e4ad",
    "criteria_ks4.json": "ef01c0213879180481f01f6267320e7a51f210aa3d4ad2045b4541c38a104156",
    "optics_summary_ks4.json": "8d1940c140b7714ee8e9f59ba68656bcc679a543e208c5ed9fff580050fd7cb6",
}


def load(name):
    return json.loads((HERE / name).read_text(encoding="utf-8"))


class Lock(unittest.TestCase):
    def test_files_are_the_locked_ones(self):
        text = MEASURED.read_text(encoding="utf-8")
        for name, sha in LOCKED.items():
            data = (HERE / name).read_bytes().replace(b"\r\n", b"\n")
            self.assertEqual(hashlib.sha256(data).hexdigest(), sha, name)
            self.assertIn(f"validation/ks4/{name}): `{sha}`", text)

    def test_k3_width_condition_fails_for_s1_and_s2_only(self):
        self.assertIn("yuzde 20'sini asmaz", load("criteria_ks4.json")["criteria"]["K3"])
        wide = [
            p["id"]
            for p in load("predictions_ks4.json")["ctr_predictions"]
            if 0.5 * (p["p68"][1] - p["p68"][0]) > 0.20 * p["ctr_fwhm_ps_centre"]
        ]
        self.assertEqual(wide, ["S1", "S2"])

    def test_centre_optics_is_at_the_edge_of_the_roughness_grid(self):
        states = load("criteria_ks4.json")["optics"]["states"]
        self.assertEqual(states[0]["name"], "centre")
        self.assertEqual(states[0]["sigma"], max(s["sigma"] for s in states[1:]))
        lce = {
            k: sum(v["slice_lce"]) / len(v["slice_lce"])
            for k, v in load("optics_summary_ks4.json")["states"].items()
            if k.startswith("G2x2x3_")
        }
        order = sorted(lce, key=lce.get, reverse=True)
        self.assertEqual(order[:2], ["G2x2x3_r944_s20", "G2x2x3_centre"])


if __name__ == "__main__":
    unittest.main()
