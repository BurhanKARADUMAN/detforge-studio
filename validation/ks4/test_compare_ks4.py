"""KS.5: the seal, the forecast and the criteria are the locked ones; the comparison is current.

python validation/ks4/test_compare_ks4.py
"""
import json
import sys
import unittest
from pathlib import Path

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
import compare_ks4 as c  # noqa: E402

LOCKED = {
    "KOR_SINAMA_2_MUHUR.json": "a6a2a47980ba8aa7cf8fd233c196896eef2c05c0a45b178baa752cb7177904e0",
    "predictions_ks4.json": "d15798c6e97942bbd58902dbbd37cf14222f6c6b9c7b85016f4114bdac30e4ad",
    "criteria_ks4.json": "ef01c0213879180481f01f6267320e7a51f210aa3d4ad2045b4541c38a104156",
}


def point(i, pred, meas, half=0.1):
    return {"id": i, "pred_centre_ps": pred, "measured_ps": meas,
            "p68": [pred * (1 - half), pred * (1 + half)], "p95": [pred * 0.5, pred * 1.5]}


class Seal(unittest.TestCase):
    def test_locked_files_match_the_hashes_given_in_the_task(self):
        self.assertEqual(c.PINNED, LOCKED)
        for name, sha in LOCKED.items():
            self.assertEqual(c.sha256(HERE / name), sha, name)

    def test_comparison_file_is_current(self):
        got = json.loads((HERE / "comparison_ks4.json").read_text(encoding="utf-8"))
        self.assertEqual(got, json.loads(json.dumps(c.compare())))

    def test_result_equals_the_independent_precalculation(self):
        r = c.compare()
        self.assertEqual([round(100 * p["rel_dev"], 1) for p in r["points"]], [-30.1, -20.0, -3.8])
        self.assertEqual(round(100 * r["K1"]["median_abs_rel_dev"], 1), 20.0)
        self.assertEqual(round(100 * r["K1"]["max_abs_rel_dev"], 1), 30.1)
        self.assertEqual(r["K2"]["predicted_order_fast_to_slow"], ["S1", "S2", "S3"])
        self.assertEqual(r["K2"]["measured_order_fast_to_slow"], ["S2", "S1", "S3"])
        self.assertEqual(r["K3"]["n_covered_p95"], 3)
        half = r["K3"]["p68_half_width_over_centre"]
        self.assertEqual([round(half[i], 3) for i in ("S1", "S2", "S3")], [0.221, 0.214, 0.177])
        self.assertEqual([r[k]["status"] for k in ("K1", "K2", "K3")], ["FAIL"] * 3)
        self.assertEqual(r["overall"], "FAIL")

    def test_bgo_points_carry_no_forecast(self):
        rows = c.compare()["not_predicted_not_compared"]
        self.assertEqual([r["id"] for r in rows], ["B1", "B2", "B3"])
        for r in rows:
            self.assertEqual(r["status"], "ÖNGÖRÜLMEDİ")
            self.assertEqual(
                set(r), {"id", "setup", "status", "reason", "measured_ps", "measured_err_ps"})


class Judge(unittest.TestCase):
    def verdicts(self, points):
        r = c.judge(points)
        return [r[k]["status"] for k in ("K1", "K2", "K3")] + [r["overall"]]

    def test_each_criterion_can_pass_and_fail_alone(self):
        good = [point("S1", 100, 100), point("S2", 110, 110), point("S3", 200, 200)]
        self.assertEqual(self.verdicts(good), ["PASS"] * 4)
        one_far = good[:2] + [point("S3", 140, 200)]
        self.assertEqual(self.verdicts(one_far), ["FAIL", "PASS", "PASS", "FAIL"])
        swapped = [point("S1", 100, 111), good[1], good[2]]
        self.assertEqual(self.verdicts(swapped), ["PASS", "FAIL", "PASS", "FAIL"])
        wide = good[:2] + [point("S3", 200, 200, half=0.21)]
        self.assertEqual(self.verdicts(wide), ["PASS", "PASS", "FAIL", "FAIL"])


if __name__ == "__main__":
    unittest.main()
