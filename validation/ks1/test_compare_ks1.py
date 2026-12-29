import json
import sys
import unittest
from pathlib import Path

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
import compare_ks1 as c  # noqa: E402


class Seal(unittest.TestCase):
    def test_seal_copy_matches_pinned_hash(self):
        self.assertEqual(c.sha256(HERE / "KOR_SINAMA_MUHUR.json"), c.SEAL_SHA)

    def test_predictions_hash_matches_measured_r3(self):
        self.assertEqual(c.sha256(HERE / "predictions_ks1.json"), c.measured_md_pred_sha())

    def test_spearman_known(self):
        self.assertAlmostEqual(c.spearman([1, 2, 3, 4], [1, 2, 3, 4]), 1.0)
        self.assertAlmostEqual(c.spearman([1, 2, 3], [3, 2, 1]), -1.0)

    def test_comparison_file_is_current(self):
        got = json.loads((HERE / "comparison_ks1.json").read_text(encoding="utf-8"))
        self.assertEqual(got, json.loads(json.dumps(c.compare())))


if __name__ == "__main__":
    unittest.main()
