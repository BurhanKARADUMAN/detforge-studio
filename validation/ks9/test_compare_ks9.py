"""KS.10: verify locked hashes, comparison_ks9.json reproducibility, and K1-K4 judge logic.

Usage: python validation/ks9/test_compare_ks9.py
"""
import copy
import json
import shutil
import sys
import tempfile
import unittest
from pathlib import Path
from statistics import correlation, median

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
import compare_ks9 as c  # noqa: E402

LOCKED = {
    "KOR_SINAMA_4_MUHUR.json": "712142cf53132f1f05bf13da02160454376c6ef30944f164bf54a0d24c912798",
    "predictions_ks9.json": "28923a6a6506f5932d4fd45eab3cc2f3f3fcea51d948f1fdfcf803f7b292e8c5",
    "criteria_ks9.json": "7cc034009dc2731267dfe100386417e59c9ea08f1f065ffe96f27c9e6fea2398",
}

BASE_MEAS = {
    "M1": 80.0,
    "M2": 85.0,
    "M3": 90.0,
    "M4": 100.0,
    "M6": 150.0,
    "M7": 160.0,
    "M8": 170.0,
    "M9": 140.0,
}


def make_points(pred=None, meas=None, half=None, p95_override=None):
    out = []
    for pid in c.PRIMARY_IDS:
        m = (meas or {}).get(pid, BASE_MEAS[pid])
        p = (pred or {}).get(pid, m)
        h = (half or {}).get(pid, 0.10)
        p95 = (p95_override or {}).get(pid, [p * 0.60, p * 1.40])
        out.append({
            "id": pid,
            "pred_centre_ps": p,
            "measured_ps": m,
            "p68": [p * (1.0 - h), p * (1.0 + h)],
            "p95": p95,
        })
    return out


class SealAndLock(unittest.TestCase):
    def test_locked_files_and_sha256_files_match_pins(self):
        self.assertEqual(c.PINNED, LOCKED)
        for name, expected_sha in LOCKED.items():
            self.assertEqual(c.sha256(HERE / name), expected_sha, name)
        self.assertEqual(
            c.read_sha256_lock(HERE / c.PREDICTIONS_SHA_FILE, expected_filename=c.PREDICTIONS_FILE),
            LOCKED["predictions_ks9.json"],
        )
        self.assertEqual(
            c.read_sha256_lock(HERE / c.CRITERIA_SHA_FILE, expected_filename=c.CRITERIA_FILE),
            LOCKED["criteria_ks9.json"],
        )

    def test_locked_forecast_stays_blind_and_unchanged(self):
        pred = json.loads((HERE / c.PREDICTIONS_FILE).read_text(encoding="utf-8"))
        crit = json.loads((HERE / c.CRITERIA_FILE).read_text(encoding="utf-8"))
        self.assertTrue(pred["blind"])
        self.assertTrue(crit["blind"])
        self.assertEqual(pred["status"], "MÜHÜR AÇILMADI")
        self.assertEqual(pred["sealed_answer_sha256"], LOCKED["KOR_SINAMA_4_MUHUR.json"])
        self.assertEqual(crit["sealed_answer_sha256"], LOCKED["KOR_SINAMA_4_MUHUR.json"])

    def test_comparison_file_is_current_and_consistent(self):
        expected = c.compare()
        got = json.loads((HERE / c.COMPARISON_FILE).read_text(encoding="utf-8"))
        self.assertEqual(got, json.loads(json.dumps(expected)))
        self.assertEqual(got["task"], "KS.10")
        self.assertEqual(got["sha256"], LOCKED)
        self.assertEqual([p["id"] for p in got["points"]], c.PRIMARY_IDS)
        self.assertEqual([s["id"] for s in got["secondary_not_a_criterion"]], ["M5"])
        self.assertFalse(got["secondary_not_a_criterion"][0]["in_criteria"])
        self.assertEqual(got["secondary_not_a_criterion"][0]["status"], "GİRDİ EKSİK")
        self.assertNotIn("M5", got["K4"]["p68_half_width_over_centre"])
        self.assertNotIn("M5", [p["id"] for p in got["points"]])

    def test_independent_recomputation_from_recorded_points(self):
        got = json.loads((HERE / c.COMPARISON_FILE).read_text(encoding="utf-8"))
        pred = json.loads((HERE / c.PREDICTIONS_FILE).read_text(encoding="utf-8"))
        pts = got["points"]
        by = {p["id"]: p for p in pts}

        # K1
        devs = [abs(p["pred_centre_ps"] - p["measured_ps"]) / p["measured_ps"] for p in pts]
        self.assertAlmostEqual(got["K1"]["median_abs_rel_dev"], median(devs), places=12)
        self.assertAlmostEqual(got["K1"]["max_abs_rel_dev"], max(devs), places=12)
        k1_ok = median(devs) <= 0.15 and max(devs) <= 0.25
        self.assertEqual(got["K1"]["status"], "PASS" if k1_ok else "FAIL")

        # K2 (overall + within-cluster informational)
        xs = [p["pred_centre_ps"] for p in pts]
        ys = [p["measured_ps"] for p in pts]
        if len(set(xs)) > 1 and len(set(ys)) > 1:
            rho = correlation(c.ranks(xs), c.ranks(ys))
            self.assertAlmostEqual(got["K2"]["spearman"], rho, places=12)
            k2_ok = rho >= 0.80
        else:
            self.assertIsNone(got["K2"]["spearman"])
            k2_ok = False
        self.assertEqual(got["K2"]["status"], "PASS" if k2_ok else "FAIL")

        for grp, ids in (("3mm", c.CLUSTER_3MM_IDS), ("20mm", c.CLUSTER_20MM_IDS)):
            gxs = [by[i]["pred_centre_ps"] for i in ids]
            gys = [by[i]["measured_ps"] for i in ids]
            if len(set(gxs)) > 1 and len(set(gys)) > 1:
                self.assertAlmostEqual(
                    got["K2"]["within_cluster"][grp]["spearman"],
                    correlation(c.ranks(gxs), c.ranks(gys)),
                    places=12,
                )
            else:
                self.assertIsNone(got["K2"]["within_cluster"][grp]["spearman"])

        # K3
        k3_ok = True
        for rid, num, den in c.SCALING_RATIOS:
            pr = by[num]["pred_centre_ps"] / by[den]["pred_centre_ps"]
            mr = by[num]["measured_ps"] / by[den]["measured_ps"]
            rd = (pr - mr) / mr
            row = got["K3"]["scaling_ratios"][rid]
            self.assertAlmostEqual(row["predicted"], pr, places=12)
            self.assertAlmostEqual(row["predicted"], pred["ratio_predictions"][rid]["ratio_centre"], places=12)
            self.assertAlmostEqual(row["measured"], mr, places=12)
            self.assertAlmostEqual(row["rel_dev"], rd, places=12)
            if abs(rd) > 0.15:
                k3_ok = False
        self.assertEqual(got["K3"]["status"], "PASS" if k3_ok else "FAIL")

        # K4
        cov = sum(p["p95"][0] <= p["measured_ps"] <= p["p95"][1] for p in pts)
        half = {p["id"]: 0.5 * (p["p68"][1] - p["p68"][0]) / p["pred_centre_ps"] for p in pts}
        self.assertEqual(got["K4"]["n_covered_p95"], cov)
        for pid in c.PRIMARY_IDS:
            self.assertAlmostEqual(got["K4"]["p68_half_width_over_centre"][pid], half[pid], places=12)
        k4_ok = cov >= 6 and all(v <= 0.20 for v in half.values())
        self.assertEqual(got["K4"]["status"], "PASS" if k4_ok else "FAIL")

        # Overall
        self.assertEqual(
            got["overall"],
            "PASS" if (k1_ok and k2_ok and k3_ok and k4_ok) else "FAIL",
        )

    def test_tampered_locked_files_are_rejected(self):
        with tempfile.TemporaryDirectory() as tmp:
            td = Path(tmp)
            for fname in (
                c.SEAL,
                c.PREDICTIONS_FILE,
                c.PREDICTIONS_SHA_FILE,
                c.CRITERIA_FILE,
                c.CRITERIA_SHA_FILE,
            ):
                shutil.copyfile(HERE / fname, td / fname)

            # Untouched copy passes
            self.assertEqual(c.compare(base_dir=td)["task"], "KS.10")

            # Tamper with seal
            orig_seal = (td / c.SEAL).read_bytes()
            (td / c.SEAL).write_bytes(orig_seal + b" ")
            with self.assertRaises(ValueError):
                c.compare(base_dir=td)
            (td / c.SEAL).write_bytes(orig_seal)

            # Tamper with predictions_ks9.json
            orig_pred = (td / c.PREDICTIONS_FILE).read_bytes()
            (td / c.PREDICTIONS_FILE).write_bytes(orig_pred + b"\n")
            with self.assertRaises(ValueError):
                c.compare(base_dir=td)
            (td / c.PREDICTIONS_FILE).write_bytes(orig_pred)

            # Tamper with predictions_ks9.sha256
            orig_sha = (td / c.PREDICTIONS_SHA_FILE).read_bytes()
            (td / c.PREDICTIONS_SHA_FILE).write_text("0" * 64 + "  predictions_ks9.json\n", encoding="utf-8")
            with self.assertRaises(ValueError):
                c.compare(base_dir=td)
            (td / c.PREDICTIONS_SHA_FILE).write_bytes(orig_sha)

            # Tamper with criteria_ks9.json
            orig_crit = (td / c.CRITERIA_FILE).read_bytes()
            (td / c.CRITERIA_FILE).write_bytes(orig_crit + b"\n")
            with self.assertRaises(ValueError):
                c.compare(base_dir=td)
            (td / c.CRITERIA_FILE).write_bytes(orig_crit)


class JudgeLogic(unittest.TestCase):
    def failing(self, pts):
        r = c.judge(pts)
        bad = [k for k in ("K1", "K2", "K3", "K4") if r[k]["status"] == "FAIL"]
        self.assertEqual(r["overall"], "FAIL" if bad else "PASS")
        return bad, r

    def test_all_pass(self):
        bad, r = self.failing(make_points())
        self.assertEqual(bad, [])
        self.assertEqual(r["overall"], "PASS")
        self.assertEqual(r["K4"]["n_covered_p95"], 8)

    def test_k1_fails_alone_on_max_and_median(self):
        # Single point > 25% (M1 is not in any K3 ratio and keeps rank 1)
        bad, r = self.failing(make_points(pred={"M1": 59.0}))
        self.assertEqual(bad, ["K1"])
        self.assertEqual(r["K1"]["worst_point_id"], "M1")
        self.assertEqual(r["K1"]["failing_points_25pct"], ["M1"])

        # Uniform -18% bias: median 0.18 > 0.15, max 0.18 <= 0.25, ranks and ratios preserved
        scaled = {pid: 0.82 * val for pid, val in BASE_MEAS.items()}
        bad, r = self.failing(make_points(pred=scaled))
        self.assertEqual(bad, ["K1"])
        self.assertAlmostEqual(r["K1"]["median_abs_rel_dev"], 0.18, places=12)
        self.assertEqual(r["K1"]["failing_points_25pct"], [])

    def test_k2_fails_alone_and_within_cluster_does_not_gate_k2(self):
        meas = {
            "M1": 96.0, "M2": 98.0, "M3": 100.0, "M4": 102.0,
            "M6": 120.0, "M7": 122.0, "M8": 124.0, "M9": 126.0,
        }
        pred = {
            "M1": 102.0, "M2": 100.0, "M3": 98.0, "M4": 96.0,
            "M6": 126.0, "M7": 124.0, "M8": 122.0, "M9": 120.0,
        }
        bad, r = self.failing(make_points(pred=pred, meas=meas))
        self.assertEqual(bad, ["K2"])
        self.assertAlmostEqual(r["K2"]["spearman"], 11.0 / 21.0, places=12)
        self.assertAlmostEqual(r["K2"]["within_cluster"]["3mm"]["spearman"], -1.0, places=12)
        self.assertAlmostEqual(r["K2"]["within_cluster"]["20mm"]["spearman"], -1.0, places=12)

        # Within-cluster 3 mm Spearman = 0.20 (< 0.80), yet overall Spearman = 19/21 (>= 0.80) -> K2 PASS
        bad2, r2 = self.failing(make_points(pred={"M1": 90.0, "M3": 80.0}))
        self.assertEqual(bad2, [])
        self.assertAlmostEqual(r2["K2"]["spearman"], 19.0 / 21.0, places=12)
        self.assertAlmostEqual(r2["K2"]["within_cluster"]["3mm"]["spearman"], 0.20, places=12)

    def test_k3_fails_alone_for_each_scaling_ratio(self):
        # M6/M4: +16%
        bad, r = self.failing(make_points(pred={"M6": 174.0}))
        self.assertEqual(bad, ["K3"])
        self.assertEqual(r["K3"]["failing"], ["M6/M4"])

        # M7/M4: +16.25%
        bad, r = self.failing(make_points(pred={"M7": 186.0}))
        self.assertEqual(bad, ["K3"])
        self.assertEqual(r["K3"]["failing"], ["M7/M4"])

        # M4/M3: +18.42%
        bad, r = self.failing(make_points(pred={"M3": 76.0}))
        self.assertEqual(bad, ["K3"])
        self.assertEqual(r["K3"]["failing"], ["M4/M3"])

    def test_k4_fails_alone_on_width_and_p95_coverage(self):
        # p68 half-width > 0.20
        bad, r = self.failing(make_points(half={"M8": 0.21}))
        self.assertEqual(bad, ["K4"])
        self.assertEqual(r["K4"]["too_wide"], ["M8"])

        # p95 covers only 5/8 (< 6) -> K4 FAIL
        narrow_miss = {pid: [BASE_MEAS[pid] * 1.01, BASE_MEAS[pid] * 1.05] for pid in ("M1", "M2", "M9")}
        bad, r = self.failing(make_points(p95_override=narrow_miss))
        self.assertEqual(bad, ["K4"])
        self.assertEqual(r["K4"]["n_covered_p95"], 5)
        self.assertEqual(r["K4"]["uncovered_p95"], ["M1", "M2", "M9"])

        # Boundary: 6/8 covered -> K4 PASS
        two_miss = {pid: [BASE_MEAS[pid] * 1.01, BASE_MEAS[pid] * 1.05] for pid in ("M1", "M2")}
        bad, r = self.failing(make_points(p95_override=two_miss))
        self.assertEqual(bad, [])
        self.assertEqual(r["K4"]["n_covered_p95"], 6)

    def test_judge_rejects_secondary_m5_or_wrong_ids(self):
        pts = make_points()
        pts_with_m5 = copy.deepcopy(pts) + [{
            "id": "M5",
            "pred_centre_ps": 99.0,
            "measured_ps": 99.0,
            "p68": [90.0, 108.0],
            "p95": [80.0, 120.0],
        }]
        with self.assertRaises(ValueError):
            c.judge(pts_with_m5)
        with self.assertRaises(ValueError):
            c.judge(pts[:-1])

    def test_ranks_ties_and_constant_cluster_spearman(self):
        self.assertEqual(c.ranks([66, 63, 64, 64, 69]), [4.0, 1.0, 2.5, 2.5, 5.0])
        self.assertIsNone(c.spearman_values([1.0, 2.0, 3.0, 4.0], [5.0, 5.0, 5.0, 5.0]))
        pts = make_points(meas={"M1": 90.0, "M2": 90.0, "M3": 90.0, "M4": 90.0})
        r = c.judge(pts)
        self.assertIsNone(r["K2"]["within_cluster"]["3mm"]["spearman"])


class SealParser(unittest.TestCase):
    def test_supports_all_historical_and_structured_seal_schemas(self):
        # Seal 1 style: ctr_fwhm_ps with [val, err]
        s1 = {
            "kaynak": "paper A",
            "ctr_fwhm_ps": {pid: [val, 2.5] for pid, val in BASE_MEAS.items()},
            "ikincil": {"M5": [105.0, 3.0]},
        }
        m1, g1, src1 = c.extract_seal_measurements(s1)
        self.assertIsNone(g1)
        self.assertEqual(src1, "paper A")
        self.assertEqual(m1["M1"], (80.0, 2.5))
        self.assertEqual(m1["M5"], (105.0, 3.0))

        # Seal 2 style: ctr_ps with [val, err] including M5 inside ctr_ps
        s2_map = {pid: [val, 1.5] for pid, val in BASE_MEAS.items()}
        s2_map["M5"] = [101.0, 2.0]
        s2 = {"kaynak": "paper B", "ctr_ps": s2_map}
        m2, g2, src2 = c.extract_seal_measurements(s2)
        self.assertIsNone(g2)
        self.assertEqual(src2, "paper B")
        self.assertEqual(m2["M5"], (101.0, 2.0))

        # Seal 3 style: scalar ctr_ps + global istatistik_hata_ps + ikincil
        s3 = {
            "kaynak": "paper C",
            "istatistik_hata_ps": 3,
            "ctr_ps": dict(BASE_MEAS),
            "ikincil": {"M5": 102},
        }
        m3, g3, src3 = c.extract_seal_measurements(s3)
        self.assertEqual(g3, 3.0)
        self.assertEqual(src3, "paper C")
        self.assertEqual(m3["M4"], (100.0, 3.0))
        self.assertEqual(m3["M5"], (102.0, 3.0))

        # Dict-per-point and list-of-dicts styles
        s4 = {
            "source": "paper D",
            "points": [
                {"id": pid, "ctr_ps": val, "err_ps": 2.0} for pid, val in BASE_MEAS.items()
            ],
            "secondary": [{"id": "M5", "ctr_fwhm_ps": 110.0, "hata_ps": 4.0}],
        }
        m4, g4, src4 = c.extract_seal_measurements(s4)
        self.assertIsNone(g4)
        self.assertEqual(src4, "paper D")
        self.assertEqual(m4["M9"], (140.0, 2.0))
        self.assertEqual(m4["M5"], (110.0, 4.0))

        # Parallel error dict + notes dict must not interfere
        s5 = {
            "kaynak": "paper E",
            "ctr_ps": dict(BASE_MEAS),
            "hata_ps": {pid: 1.0 for pid in BASE_MEAS},
            "notlar": {"M1": "Fast-LGSO note"},
        }
        m5, g5, _ = c.extract_seal_measurements(s5)
        self.assertIsNone(g5)
        self.assertEqual(m5["M1"], (80.0, 1.0))
        self.assertNotIn("M5", m5)

    def test_rejects_missing_primary_or_invalid_values(self):
        missing = dict(BASE_MEAS)
        del missing["M9"]
        with self.assertRaises(ValueError):
            c.extract_seal_measurements({"ctr_ps": missing})
        bad_bool = dict(BASE_MEAS)
        bad_bool["M1"] = True
        with self.assertRaises(ValueError):
            c.extract_seal_measurements({"ctr_ps": bad_bool})
        bad_neg = dict(BASE_MEAS)
        bad_neg["M2"] = -10.0
        with self.assertRaises(ValueError):
            c.extract_seal_measurements({"ctr_ps": bad_neg})


if __name__ == "__main__":
    unittest.main()
