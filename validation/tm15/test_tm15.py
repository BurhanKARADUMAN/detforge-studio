"""TM.15: the numbers and claims in ARASTIRMA.md follow from the recorded inputs and results."""
import importlib.util
import json
import math
import re
import unittest
from pathlib import Path
from unittest import mock

import numpy as np

HERE = Path(__file__).resolve().parent
spec = importlib.util.spec_from_file_location("bagimsiz_tm15", HERE / "bagimsiz_tm15.py")
calc = importlib.util.module_from_spec(spec)
spec.loader.exec_module(calc)

TEXT = (HERE / "ARASTIRMA.md").read_text(encoding="utf-8")
RESULT = json.loads((HERE / "bagimsiz_tm15.json").read_text(encoding="utf-8"))
CRITERIA = json.loads((HERE / "criteria_tm15.json").read_text(encoding="utf-8"))


def tr(x, digits):
    return f"{x:.{digits}f}".replace(".", ",")


def line(start):
    rows = [r for r in TEXT.splitlines() if r.startswith(start)]
    assert len(rows) == 1, (start, len(rows))
    return rows[0].replace("{,}", ",")


def eq2(lte, sptr):
    """Gundacker 2020 equation (2) with the constants stated in section 1.2."""
    sigma = math.hypot(sptr / calc.FWHM, 25.2)
    return 3.33 * math.sqrt(27.8e3 * (1.57 * 10 + 1.13 * sigma) / (0.59 * lte * 16352))


def slope(ctr):
    return (ctr(200) ** 2 - ctr(70) ** 2) / 130


class Slope(unittest.TestCase):
    def setUp(self):
        f = CRITERIA["figure17_diagnostic"]
        self.mlh = dict(zip(f["sptr_fwhm_ps"], f["digital_mlh_3mm_ps"]))
        self.bare = slope(lambda s: eq2(0.726, s))
        self.resin = slope(lambda s: eq2(0.66, s))
        self.figure = slope(self.mlh.get)

    def test_resin_closes_a_quarter_of_the_gap(self):
        share = 100 * (self.resin - self.bare) / (self.figure - self.bare)
        self.assertAlmostEqual(share, 26, delta=1)
        self.assertIn("yaklaşık %26'sını", line("| Denklem 2 (reçineli LTE = 0,66)"))
        self.assertNotIn("eğimin yarısını", TEXT)

    def test_light_alone_is_not_claimed_to_explain_the_slope(self):
        self.assertLess(self.resin, self.figure - 3.1)
        row = line("| **DetForge, LTE = 0,66'ya ölçeklenirse**")
        self.assertIn(tr(22.6 * 0.789 / 0.66, 1), row)
        self.assertIn("VARSAYIM, koşu değil", row)
        self.assertIn("ÖLÇÜLMEDİ", row)
        summary, comment = line("3. **Şekil 17 (SPTR"), line("1. **Eğim (etkin foton")
        self.assertIn("tek başına açıkladığı gösterilmemiştir", summary)
        self.assertIn("**VARSAYIM**", summary)
        self.assertIn("tek başına yettiği **gösterilmedi**", comment)

    def test_reading_error_of_the_figure_slope(self):
        err = 2 * math.hypot(2 * self.mlh[200], 2 * self.mlh[70]) / 130
        self.assertIn(rf"\pm {tr(err, 1)}", line("Şekil 17 satırları").replace("{,}", ","))


class DepthShare(unittest.TestCase):
    def test_depth_share_and_total_are_kept_apart(self):
        p = RESULT["points"]["P11"]
        share = math.sqrt(p["C_leading_edge_ps"] ** 2 - p["C_depth_known_ps"] ** 2)
        row = line("| DOI zaman kayması")
        self.assertIn(tr(share, 1), row)
        self.assertIn(f"doğrusal fark **{tr(share - 49.3, 1)} ps**", row)
        self.assertIn(f"**{math.sqrt(share**2 - 49.3**2):.0f} ps**", row)
        self.assertIn(f"102,8 − 90,9 = {tr(p['C_leading_edge_ps'] - 90.9, 1)} ps", row)
        self.assertNotIn("+12 ps", TEXT)


class ExcessNoise(unittest.TestCase):
    def test_formula_matches_simulated_borel_clusters(self):
        p_ct = 0.338
        lam = -math.log(1 - p_ct)
        rng = np.random.default_rng(1)
        size = np.ones(400_000)
        front = np.ones(400_000, int)
        while front.any():
            front = rng.poisson(lam * front)
            size += front
        self.assertAlmostEqual((size > 1).mean(), p_ct, delta=0.005)
        enf = (size**2).mean() / size.mean() ** 2
        want = 1 / (1 + math.log(1 - p_ct))
        self.assertAlmostEqual(enf, want, delta=0.03)
        row = line("  3. Bizim `AvalancheNoise")
        self.assertIn(r"1/(1+\ln(1-P_{\text{CT}}))", row)
        self.assertIn(f"= {tr(want, 2)}$", row)
        self.assertIn(f"{tr(1 / (1 - p_ct), 2)} çıkar", row)
        self.assertNotIn(r"F_{\text{ENF}} = 1/(1-P_{\text{CT}})", TEXT)


class Scope(unittest.TestCase):
    def test_agreement_is_limited_to_the_tested_points(self):
        ratios = [p["C_over_detforge"] for p in RESULT["points"].values()]
        self.assertEqual(sorted(RESULT["points"]), ["P10", "P11", "P7", "S2", "S3"])
        self.assertLessEqual(max(abs(r - 1) for r in ratios), 0.0201)
        for start in ("1. **Sınanan beş noktada", "**Ayırt edici sonuç:**"):
            row = line(start)
            self.assertIn("P7, P10, P11, S2, S3", row)
            self.assertIn("yaklaşık %2 düzeyinde uyumlu", row)
            self.assertIn("published", row)
        for claim in ("Kod hatası yok", "Hata kod zincirinde değil", "hata **yoktur**", "**hatasız**"):
            self.assertNotIn(claim, TEXT)


class AuthorInputs(unittest.TestCase):
    def inputs(self, name):
        """Parameters that author_inputs hands to the timing calculation."""
        seen = []

        def timing(_rng, p, _slices):
            seen.append(p)
            return {k: 0.0 for k in ("A_order_statistic_ps", "C_leading_edge_ps", "C_threshold_spe")}

        with mock.patch.object(calc, "timing", timing), mock.patch.object(calc, "fisher", lambda *_: 0.0):
            calc.author_inputs(None, calc.AUTHOR_SETUPS[name])
        return seen

    def test_the_gain_without_resin_is_used_for_p8_only(self):
        for name, lte, lte_pde in (("P8_bare", 0.73, 0.43), ("P7_resin", 0.66, 0.66 * 0.59)):
            with self.subTest(name):
                runs = self.inputs(name)
                for p in runs:
                    self.assertAlmostEqual(p["light"], 0.511 * 32000 * lte_pde, places=6)
                prompt = [p["prompt"] for p in runs if "prompt" in p]
                self.assertEqual(len(prompt), 2)
                for x in prompt:
                    self.assertAlmostEqual(x, 7 * 0.42 * lte)
                self.assertEqual(RESULT["author_inputs"][name]["lte"], lte)
        self.assertNotIn("P7_author_inputs", RESULT)

    def test_table_shows_the_recorded_results(self):
        a, b = (RESULT["author_inputs"][k] for k in ("P8_bare", "P7_resin"))
        table = TEXT[TEXT.index("| Durum | Büyüklük"):TEXT.index("P7 sütununun sınırları")]
        rows = [[re.match(r"[\d,]+", c.strip()).group() for c in r.split("|")[3:5]]
                for r in table.splitlines()[2:] if r]
        keys = [("standard", "B_fisher_bound_ps"), ("standard", "C_leading_edge_ps"),
                ("standard_cherenkov", "C_leading_edge_ps"),
                ("sptr_zero_pts_kept", "B_fisher_bound_ps"), ("sptr_zero_pts_kept", "C_leading_edge_ps"),
                ("sptr_zero_pts_kept_cherenkov", "C_leading_edge_ps"),
                ("both_zero", "A_order_statistic_ps"), ("both_zero", "C_leading_edge_ps")]
        self.assertEqual(rows, [[tr(x[k][f], 2) for x in (a, b)] for k, f in keys])

    def test_source_label_agrees_with_the_criteria_file(self):
        self.assertTrue(CRITERIA["sources"]["gundacker2020_primary"].startswith("birincil (tam metin"))
        code = (HERE / "bagimsiz_tm15.py").read_text(encoding="utf-8")
        self.assertIn("BİRİNCİL, Gundacker 2020", calc.author_inputs.__doc__)
        for label in ("İKİNCİ EL", "arama özeti"):
            self.assertNotIn(label, code)


if __name__ == "__main__":
    unittest.main()
