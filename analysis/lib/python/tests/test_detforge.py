"""Tests for the detforge Python module. Run from analysis/lib/python:

    python -m unittest discover -s tests

pandas/matplotlib/pyarrow parts are skipped when those packages are missing.
"""

import hashlib
import importlib.util
import json
import os
import tempfile
import unittest
from pathlib import Path

import detforge as df

HAS_PANDAS = importlib.util.find_spec("pandas") is not None
HAS_MPL = importlib.util.find_spec("matplotlib") is not None
HAS_ARROW = importlib.util.find_spec("pyarrow") is not None


def make_run(base: Path, run_id: str = "20261206-000000-000") -> Path:
    d = base / run_id
    d.mkdir(parents=True)
    files = {
        "spectrum.csv": "bin_center_mv,counts,fit_counts\n1,0,0\n2,5,4.5\n3,1,\n",
        "events.csv": "event_id,edep_kev,interaction,peak_mv\n0,511,photoelectric,700.5\n1,170.25,compton,230\n",
        "report.json": json.dumps({"analysis": {"mca": {"fit": {"mean_mv": 2.0, "fwhm_mv": 0.5}}}}),
    }
    entries = []
    for name, text in files.items():
        data = text.encode()
        (d / name).write_bytes(data)
        e = {
            "name": name,
            "format": name.rsplit(".", 1)[1],
            "description": "",
            "bytes": len(data),
            "sha256": hashlib.sha256(data).hexdigest(),
        }
        if name == "events.csv":
            e["columns"] = [
                {"name": "event_id", "unit": "", "description": ""},
                {"name": "edep_kev", "unit": "keV", "description": ""},
                {"name": "interaction", "unit": "", "description": ""},
                {"name": "peak_mv", "unit": "mV", "description": ""},
            ]
        entries.append(e)
    manifest = {
        "schema": "detforge.run/v1",
        "run_id": run_id,
        "kind": "study",
        "created_unix": 0,
        "df_version": "0.1.0",
        "project_name": "p",
        "label": "",
        "options": {"lod": None, "spice": None},
        "summary": {"events": 2},
        "files": entries,
        "truncated": [],
        "skipped": [],
    }
    (d / "manifest.json").write_text(json.dumps(manifest), encoding="utf-8")
    return d


class DetforgeTest(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.base = Path(self.tmp.name)
        self.run_dir = make_run(self.base / "runs")
        self.out = self.base / "out"
        self.old_env = dict(os.environ)
        os.environ["DETFORGE_RUN_DIR"] = str(self.run_dir)
        os.environ["DETFORGE_OUT_DIR"] = str(self.out)
        os.environ["DETFORGE_PROGRESS"] = str(self.base / "progress.txt")

    def tearDown(self):
        os.environ.clear()
        os.environ.update(self.old_env)
        self.tmp.cleanup()

    def test_load_variants_and_metadata(self):
        run = df.load_run()
        self.assertEqual(run.kind, "study")
        self.assertEqual(run.summary["events"], 2)
        self.assertEqual(df.load_run(str(self.run_dir)).run_id, run.run_id)
        self.assertEqual(df.load_run(run.run_id, runs_dir=self.base / "runs").run_id, run.run_id)
        self.assertEqual(run.units("events.csv")["edep_kev"], "keV")
        self.assertEqual(run.photopeak()["fwhm_mv"], 0.5)
        self.assertFalse(run.truncated)
        with self.assertRaises(KeyError):
            run.file("../manifest.json")
        del os.environ["DETFORGE_RUN_DIR"]
        with self.assertRaises(RuntimeError):
            df.load_run()

    def test_verify_detects_tampering(self):
        run = df.load_run()
        self.assertEqual(run.verify(), [])
        (self.run_dir / "events.csv").write_text("event_id\n9\n", encoding="utf-8")
        self.assertEqual(run.verify(), ["events.csv"])

    def test_rows_without_pandas(self):
        rows = df.load_run().rows("events.csv")
        self.assertEqual(rows[1]["interaction"], "compton")
        self.assertEqual(float(rows[0]["peak_mv"]), 700.5)

    @unittest.skipUnless(HAS_PANDAS, "pandas missing")
    def test_tables_are_exact_and_empty_is_nan(self):
        run = df.load_run()
        ev = run.events()
        self.assertEqual(ev["edep_kev"].tolist(), [511.0, 170.25])
        spec = run.spectrum()
        self.assertTrue(spec["fit_counts"].isna().iloc[2])

    def test_outputs_tables_report_progress(self):
        df.save_table({"a": [1, 2], "b": [3, 4]}, "my table", title="T")
        df.save_table([{"x": 1}], "second")
        df.save_table({"a": [5], "b": [6]}, "my table", title="T2")
        idx = json.loads((self.out / "tables.json").read_text())
        self.assertEqual([t["file"] for t in idx], ["second.csv", "my_table.csv"])
        self.assertEqual((self.out / "my_table.csv").read_text().splitlines(), ["a,b", "5,6"])
        df.report("# Result")
        df.report("FWHM = 1")
        self.assertEqual((self.out / "report.md").read_text(), "# Result\n\nFWHM = 1\n\n")
        df.progress(3, 10)
        self.assertEqual((self.base / "progress.txt").read_text(), "3 10\n")
        with self.assertRaises(ValueError):
            df.save_table({"a": [1]}, "../")

    @unittest.skipUnless(HAS_MPL, "matplotlib missing")
    def test_save_figure(self):
        import matplotlib

        matplotlib.use("Agg")
        import matplotlib.pyplot as plt

        fig, ax = plt.subplots()
        ax.plot([1, 2], [3, 4])
        paths = df.save_figure(fig, "plot")
        self.assertEqual(sorted(p.name for p in paths), ["plot.png", "plot.svg"])
        self.assertTrue(all(p.stat().st_size > 0 for p in paths))

    @unittest.skipUnless(HAS_ARROW and HAS_PANDAS, "pyarrow missing")
    def test_parquet(self):
        import pandas as pd

        p = df.load_run().to_parquet("events.csv")
        self.assertEqual(p.name, "events.parquet")
        self.assertEqual(pd.read_parquet(p)["peak_mv"].tolist(), [700.5, 230.0])


if __name__ == "__main__":
    unittest.main()
