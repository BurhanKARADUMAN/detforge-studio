"""KS.6 lock: the forecast files are the locked ones and their known limits stay recorded.

python validation/ks6/test_lock_ks6.py
"""
import hashlib
import json
import unittest
from pathlib import Path

HERE = Path(__file__).resolve().parent
MEASURED = HERE.parent / "MEASURED_R3.md"
LOCKED = {
    "criteria_ks6.json": "78a72ee02df60b6f00f6f558273eb763e1b5b144291e3c4a82ced0d6f7ed6547",
    "predictions_ks6.json": "fba8b276d050df870dda220f4668ca478a9514dacb503efbc80b2fcb80e73dcd",
    "optics_summary_ks6.json": "dc7534ddc677d1a690bccc440e19b74c5763aeea390003361363ee285d7c5ed9",
}


def load(name):
    return json.loads((HERE / name).read_text(encoding="utf-8"))


class Lock(unittest.TestCase):
    def test_files_are_the_locked_ones(self):
        text = MEASURED.read_text(encoding="utf-8")
        for name, sha in LOCKED.items():
            data = (HERE / name).read_bytes().replace(b"\r\n", b"\n")
            self.assertEqual(hashlib.sha256(data).hexdigest(), sha, name)
            self.assertIn(f"validation/ks6/{name}): `{sha}`", text)

    def test_k4_width_condition_fails_for_every_3_mm_point_only(self):
        wide = [
            p["id"]
            for p in load("predictions_ks6.json")["ctr_predictions"]
            if 0.5 * (p["p68"][1] - p["p68"][0]) > 0.20 * p["ctr_fwhm_ps_centre"]
        ]
        self.assertEqual(wide, ["A3", "B3", "C3", "D3", "E3"])

    def test_k4_width_fails_from_the_shared_layers_alone(self):
        wide = [
            p["id"]
            for p in load("predictions_ks6.json")["ctr_predictions"]
            if p["common_only"]["p68_half_width_over_centre"] > 0.20
        ]
        self.assertEqual(wide, ["B3", "C3", "D3"])

    def test_centre_is_inside_p68_but_below_the_median_of_draws(self):
        for p in load("predictions_ks6.json")["ctr_predictions"]:
            self.assertLess(p["p68"][0], p["ctr_fwhm_ps_centre"], p["id"])
            self.assertLess(p["ctr_fwhm_ps_centre"], p["median_of_draws"], p["id"])

    def test_lower_thresholds_were_measured_and_leave_the_forecast_alone(self):
        limits = load("post_lock_limits_ks6.json")
        thr, false = limits["thresholds_spe"], limits["false_trigger_fraction"]
        top = limits["false_trigger_rule"]["max_fraction"]
        locked = load("predictions_ks6.json")["ctr_predictions"]
        self.assertLess(thr[0], 0.5)
        self.assertEqual([p["id"] for p in limits["points"]], [p["id"] for p in locked])
        moved = {}
        for p, q in zip(limits["points"], locked):
            ctr = p["ctr_by_threshold_ps"]
            # same model, seed and events: the locked centre is one entry of the longer scan
            self.assertEqual(ctr[thr.index(q["best_threshold_spe_centre"])], q["ctr_fwhm_ps_centre"])
            new = thr.index(p["best_threshold_spe"])
            self.assertLessEqual(false[new], top)
            self.assertGreater(new, 0, "best threshold is again the lowest scanned one")
            self.assertGreater(min(ctr[: thr.index(0.15) + 1]), ctr[thr.index(0.5)], p["id"])
            self.assertLess(abs(ctr[new] - q["ctr_fwhm_ps_centre"]), 0.4, p["id"])
            if p["best_threshold_spe"] != q["best_threshold_spe_centre"]:
                moved[p["id"]] = p["best_threshold_spe"]
        self.assertEqual(moved, {"C20": 0.4, "D20": 0.4})

    def test_one_sided_inputs_explain_most_of_the_median_shift(self):
        for p in load("post_lock_limits_ks6.json")["points"]:
            shift = p["centre_shift_with_input_at_its_draw_median"]["all_five"]
            rest = p["median_of_draws_over_centre_minus_1"] - shift
            self.assertGreater(shift, 0.0, p["id"])
            self.assertLess(abs(rest), 0.03, p["id"])

    def test_secondary_points_are_marked_incomplete(self):
        for p in load("predictions_ks6.json")["secondary_not_a_criterion"]:
            self.assertEqual((p["status"], p["intervals"]), ("GİRDİ EKSİK", "ÖLÇÜLMEDİ"))


if __name__ == "__main__":
    unittest.main()
