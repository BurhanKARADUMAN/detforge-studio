"""KS.7: the seal, the forecast and the criteria are the locked ones; the comparison is current.

python validation/ks6/test_compare_ks6.py
"""
import json
import sys
import unittest
from pathlib import Path

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
import compare_ks6 as c  # noqa: E402

LOCKED = {
    "KOR_SINAMA_3_MUHUR.json": "1b68166c574d24c19db39aca3667e858f6e25c936f3230616a0eaa0851480588",
    "predictions_ks6.json": "fba8b276d050df870dda220f4668ca478a9514dacb503efbc80b2fcb80e73dcd",
    "criteria_ks6.json": "78a72ee02df60b6f00f6f558273eb763e1b5b144291e3c4a82ced0d6f7ed6547",
}


class Seal(unittest.TestCase):
    def test_locked_files_match_the_hashes_given_in_the_task(self):
        self.assertEqual(c.PINNED, LOCKED)
        for name, sha in LOCKED.items():
            self.assertEqual(c.sha256(HERE / name), sha, name)

    def test_comparison_file_is_current(self):
        got = json.loads((HERE / "comparison_ks6.json").read_text(encoding="utf-8"))
        self.assertEqual(got, json.loads(json.dumps(c.compare())))

    def test_result_against_the_independent_precalculation(self):
        r = c.compare()
        self.assertEqual([round(100 * p["rel_dev"], 1) for p in r["points"]],
                         [-13.7, -14.5, -12.3, -1.6, -15.9, 5.8, 3.8, 5.5, 8.5, 1.3])
        # The precalculation said 7.1; the unrounded median is 7.152 (mean of 5.770 and 8.535).
        self.assertEqual(round(100 * r["K1"]["median_abs_rel_dev"], 3), 7.152)
        self.assertEqual(round(100 * r["K1"]["max_abs_rel_dev"], 1), 15.9)
        self.assertEqual(round(r["K2"]["spearman"], 2), 0.95)
        inside = r["K2"]["within_cluster"]
        self.assertEqual([round(inside[k]["spearman"], 2) for k in ("3mm", "20mm")], [0.56, 1.0])
        ratios = r["K3"]["ratio_20mm_over_3mm"]
        self.assertEqual([round(100 * ratios[d]["rel_dev"], 1) for d in c.DEVICES],
                         [22.5, 21.4, 20.3, 10.3, 20.4])
        self.assertEqual(r["K4"]["n_covered_p95"], 10)
        self.assertEqual(r["K4"]["too_wide"], ["A3", "B3", "C3", "D3", "E3"])
        self.assertEqual([r[k]["status"] for k in ("K1", "K2", "K3", "K4")],
                         ["PASS", "PASS", "FAIL", "FAIL"])
        self.assertEqual(r["overall"], "FAIL")


def points(pred=None, half=None):
    base = dict(zip(c.IDS, [50, 52, 54, 56, 58, 100, 104, 108, 112, 116]))
    out = []
    for i, v in base.items():
        p, h = (pred or {}).get(i, v), (half or {}).get(i, 0.1)
        out.append({"id": i, "pred_centre_ps": p, "measured_ps": v,
                    "p68": [p * (1 - h), p * (1 + h)], "p95": [p * 0.7, p * 1.3]})
    return out


class Judge(unittest.TestCase):
    def failing(self, pts):
        r = c.judge(pts)
        bad = [k for k in ("K1", "K2", "K3", "K4") if r[k]["status"] == "FAIL"]
        self.assertEqual(r["overall"], "FAIL" if bad else "PASS")
        return bad

    def test_each_criterion_can_pass_and_fail_alone(self):
        self.assertEqual(self.failing(points()), [])
        self.assertEqual(self.failing(points(pred={"A3": 37, "A20": 74})), ["K1"])
        reversed_clusters = dict(zip(c.IDS, [57, 56, 54, 53, 52, 115, 112, 108, 105, 102]))
        self.assertEqual(self.failing(points(pred=reversed_clusters)), ["K2"])
        self.assertEqual(self.failing(points(pred={"E20": 134})), ["K3"])
        self.assertEqual(self.failing(points(half={"C20": 0.21})), ["K4"])

    def test_ties_share_their_mean_rank(self):
        self.assertEqual(c.ranks([66, 63, 64, 64, 69]), [4, 1, 2.5, 2.5, 5])


if __name__ == "__main__":
    unittest.main()
