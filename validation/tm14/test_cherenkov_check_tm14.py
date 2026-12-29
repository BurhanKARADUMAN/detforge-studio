"""Unit tests for validation/tm14/cherenkov_check_tm14.py (DZ.GD.TM.14)."""
import sys
import unittest
from pathlib import Path

import numpy as np

sys.path.insert(0, str(Path(__file__).resolve().parent))
import cherenkov_check_tm14 as cc  # noqa: E402


class TestCherenkovCheckTM14(unittest.TestCase):
    def test_extract_first_k_handles_fewer_equal_and_more_photons(self):
        kmax = 40
        # Empty arrival list -> all inf
        row0 = cc.extract_first_k(np.array([]), kmax)
        self.assertEqual(row0.shape, (kmax,))
        self.assertTrue(np.all(np.isinf(row0)))

        # Fewer than kmax photons -> sorted prefix + inf suffix (must not raise ValueError)
        few = np.array([50.0, 10.0, 30.0, 20.0, 40.0])
        row_few = cc.extract_first_k(few, kmax)
        np.testing.assert_allclose(row_few[:5], [10.0, 20.0, 30.0, 40.0, 50.0])
        self.assertTrue(np.all(np.isinf(row_few[5:])))

        # Exactly kmax photons (previously raised ValueError because kth=KMAX was out of bounds)
        exact = np.arange(kmax, 0, -1, dtype=float)
        row_exact = cc.extract_first_k(exact, kmax)
        np.testing.assert_allclose(row_exact, np.arange(1, kmax + 1, dtype=float))

        # More than kmax photons -> exact smallest kmax sorted
        rng = np.random.default_rng(123)
        many = rng.uniform(0.0, 1500.0, size=120)
        row_many = cc.extract_first_k(many, kmax)
        np.testing.assert_allclose(row_many, np.sort(many)[:kmax])

    def test_select_and_evaluate_ignores_inf_and_low_efficiency_columns(self):
        rng = np.random.default_rng(7)
        events = 4000
        # Column 0: 60% inf in both halves (low efficiency, must be skipped)
        col0 = rng.normal(100.0, 5.0, size=events)
        col0[np.arange(events) % 5 < 3] = np.inf
        # Column 1: 95% finite with 5% inf in both halves, sigma = 25 ps -> selected cleanly, no NaN
        col1 = rng.normal(100.0, 25.0, size=events)
        col1[::20] = np.inf
        # Column 2: 100% finite, larger sigma = 45 ps
        col2 = rng.normal(100.0, 45.0, size=events)
        samples = np.column_stack([col0, col1, col2])

        ctr_fwhm, k_fwhm = cc.select_and_evaluate(samples, cc.coincidence_fwhm)
        ctr_sd, k_sd = cc.select_and_evaluate(samples, cc.ctr_sd_metric)
        self.assertEqual(k_fwhm, 2)
        self.assertEqual(k_sd, 2)
        self.assertTrue(np.isfinite(ctr_fwhm) and ctr_fwhm > 0.0)
        self.assertTrue(np.isfinite(ctr_sd) and ctr_sd > 0.0)

    def test_coincidence_fwhm_matches_gaussian_ctr(self):
        rng = np.random.default_rng(14)
        sigma = 30.0
        stamps = rng.normal(200.0, sigma, size=20_000)
        expected = cc.FWHM * np.sqrt(2.0) * sigma
        got = cc.coincidence_fwhm(stamps)
        self.assertIsNotNone(got)
        self.assertLess(abs(got / expected - 1.0), 0.03)

    def test_bimodal_cherenkov_mixture_narrows_fwhm_while_std_grows(self):
        rng = np.random.default_rng(2026)
        n = 20_000
        # No Cherenkov: single Gaussian scintillation mode, sigma = 30 ps (~100 ps CTR)
        no_ch = rng.normal(200.0, 30.0, size=n)
        # With Cherenkov: 50% prompt mode (40 ps, sigma 20 ps) + 50% scintillation mode (200 ps, 30 ps)
        mask = rng.random(n) < 0.5
        with_ch = np.where(mask, rng.normal(40.0, 20.0, size=n), rng.normal(200.0, 30.0, size=n))

        fwhm_no = cc.coincidence_fwhm(no_ch)
        fwhm_yes = cc.coincidence_fwhm(with_ch)
        sd_no = cc.ctr_sd_metric(no_ch)
        sd_yes = cc.ctr_sd_metric(with_ch)

        self.assertIsNotNone(fwhm_no)
        self.assertIsNotNone(fwhm_yes)
        self.assertIsNotNone(sd_no)
        self.assertIsNotNone(sd_yes)
        # Gaussian-assuming std metric inflates dramatically due to inter-mode separation
        self.assertGreater(sd_yes, 2.0 * sd_no)
        # Direct coincidence FWHM actually narrows because the central peak sharpens
        self.assertLess(fwhm_yes, 0.90 * fwhm_no)


if __name__ == "__main__":
    unittest.main()
