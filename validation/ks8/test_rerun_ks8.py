"""KS.8: the re-run record matches the locked files and changes no recorded result."""
import hashlib
import importlib.util
import json
import tempfile
import unittest
from pathlib import Path
from unittest import mock

VAL = Path(__file__).resolve().parents[1]
spec = importlib.util.spec_from_file_location("rerun_ks8", VAL / "ks8" / "rerun_ks8.py")
rerun = importlib.util.module_from_spec(spec)
spec.loader.exec_module(rerun)


def read(path):
    return json.loads((VAL / path).read_text(encoding="utf-8"))


class Record(unittest.TestCase):
    def setUp(self):
        self.r = read("ks8/rerun_ks8.json")

    def test_locked_files_are_the_ones_of_the_rerun(self):
        self.assertEqual(len(self.r["sha256_locked_files"]), 9)
        for name, sha in self.r["sha256_locked_files"].items():
            data = (VAL.parent / name).read_bytes()
            self.assertEqual(hashlib.sha256(data).hexdigest(), sha, name)

    def test_recorded_centres_measurements_and_results_are_the_locked_ones(self):
        for t, n in (("ks1", 11), ("ks4", 3), ("ks6", 10)):
            v = self.r["tests"][t]
            comp = read(f"{t}/comparison_{t}.json")
            self.assertEqual(v["recorded_result"]["overall"], comp["overall"])
            self.assertEqual(comp["overall"], "FAIL")
            want = {p["id"]: (p["pred_centre_ps"], p["measured_ps"]) for p in comp["points"]}
            self.assertEqual(len(want), n)
            for arm in ("lock_sources", "head_sources"):
                if arm in v:
                    got = {p["id"]: (p["recorded_centre"], p["measured"]) for p in v[arm]["points"]}
                    self.assertEqual(got, want)

    def test_differences_and_counts_follow_from_the_centres(self):
        for v in self.r["tests"].values():
            for a in (v[k] for k in ("lock_sources", "head_sources") if k in v):
                rows = a["points"] + a.get("transfer", []) + a.get("secondary_not_a_criterion", [])
                for p in rows:
                    old, new, m = p["recorded_centre"], p["rerun_centre"], p["measured"]
                    self.assertEqual((p["diff"], p["identical"]), (new - old, new == old))
                    self.assertAlmostEqual(p["rerun_rel_dev"], new / m - 1, places=12)
                self.assertEqual(a["n_centres"], len(rows))
                self.assertEqual(a["n_identical"], sum(p["identical"] for p in rows))


class OpticsSummary(unittest.TestCase):
    """run_arm with the export and the cargo runs replaced; `summary` is what ks*_lce writes."""

    def arm(self, test, summary):
        name = f"validation/{test}/optics_summary_{test}.json"

        def export(_test, _commit, folder):
            # as `git archive` does: the recorded summary is in the exported tree
            (folder / name).parent.mkdir(parents=True)
            (folder / name).write_bytes((VAL.parent / name).read_bytes())
            out = folder / "target" / test
            out.mkdir(parents=True)
            ids = [p["id"] for p in read(f"{test}/predictions_{test}.json")["ctr_predictions"]]
            part = json.dumps({"centre": [1.0, 2.0], "ctr_fwhm_ps_centre": 1.0,
                               "best_threshold_spe_centre": 2.0})
            for i in [*ids, "F3", "F20"]:
                (out / f"part_{i}.json").write_text(part, encoding="utf-8")
                (out / f"point_{i}.json").write_text(part, encoding="utf-8")
            sets = {k: {"states": [{"uniform_lce": 0.5}]}
                    for k in ("G3_n1.582", "G3_n1.42", "G3_n1.0")}
            (out / "optics_ks1.json").write_text(json.dumps({"sets": sets}), encoding="utf-8")

        def cargo(folder, _crate, example, *_args):
            if example == f"{test}_lce" and summary is not None:
                (folder / name).write_text(json.dumps(summary), encoding="utf-8")
            return "complete\n"

        with tempfile.TemporaryDirectory() as tmp, mock.patch.object(rerun, "export", export), \
                mock.patch.object(rerun, "cargo", cargo):
            return rerun.run_arm(test, "commit", Path(tmp))["optics_summary_identical"]

    def test_archived_summary_is_not_taken_for_a_result_of_the_run(self):
        for test in rerun.LOCK:
            with self.subTest(test):
                with self.assertRaises(FileNotFoundError) as e:
                    self.arm(test, None)
                self.assertIn(f"optics_summary_{test}.json", str(e.exception.filename))

    def test_summary_written_by_the_run_is_the_one_compared(self):
        for test in rerun.LOCK:
            recorded = read(f"{test}/optics_summary_{test}.json")
            with self.subTest(test):
                self.assertIs(self.arm(test, recorded), True)
                self.assertIs(self.arm(test, recorded | {"task": "other"}), False)


if __name__ == "__main__":
    unittest.main()
