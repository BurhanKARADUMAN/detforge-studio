""" unit tests for tools/bench_perf_suite.py (pure logic, no cargo runs).

Run from the repo root:
  py -m unittest discover -s tests -v
"""

import json
import pathlib
import sys
import unittest

ROOT = pathlib.Path(__file__).resolve().parent.parent
sys.path.insert(0, str(ROOT / "tools"))

import bench_perf_suite as bps  # noqa: E402


class TestWorkspaceDiscovery(unittest.TestCase):
    def test_parse_root_cargo_toml_members(self):
        members = bps.parse_workspace_members(ROOT / "Cargo.toml")
        for expected in ("df-cli", "df-neutron", "df-spectro", "df-engine-lod0",
                         "df-cad", "df-optics", "df-daq"):
            self.assertIn(expected, members)
        self.assertNotIn("df-server-tests", members)

    def test_discover_crates_dir_fallback(self):
        members = bps.discover_crates_dir()
        self.assertIn("df-cli", members)
        self.assertTrue(all(isinstance(m, str) and m for m in members))


class TestRegressionGate(unittest.TestCase):
    @staticmethod
    def _baseline():
        return {
            "profile": "debug",
            "crates": {
                "df-cli": {"wall_s": 10.0},
                "df-cad": {"wall_s": 5.0},
            },
        }

    def test_no_regression_passes(self):
        current = {
            "df-cli": {"wall_s": 12.0, "_profile": "debug"},
            "df-cad": {"wall_s": 4.0, "_profile": "debug"},
        }
        self.assertEqual(bps.check_regressions(current, [self._baseline()], 3.0), [])

    def test_slow_crate_flagged(self):
        current = {"df-cli": {"wall_s": 40.0, "_profile": "debug"}}
        problems = bps.check_regressions(current, [self._baseline()], 3.0)
        self.assertEqual(len(problems), 1)
        self.assertIn("df-cli", problems[0])

    def test_unknown_crate_not_a_regression(self):
        current = {"df-new-crate": {"wall_s": 999.0, "_profile": "debug"}}
        self.assertEqual(bps.check_regressions(current, [self._baseline()], 3.0), [])

    def test_different_profile_not_compared(self):
        current = {"df-cli": {"wall_s": 999.0, "_profile": "release"}}
        self.assertEqual(bps.check_regressions(current, [self._baseline()], 3.0), [])

    def test_empty_baseline_passes(self):
        current = {"df-cli": {"wall_s": 999.0, "_profile": "debug"}}
        self.assertEqual(bps.check_regressions(current, [], 3.0), [])

    def test_history_median_used_not_single_previous(self):
        """The gate compares against the median of the history, so a cold-cache
        spike in one history entry does not make the gate fire on a later run."""
        base = self._baseline()  # df-cli 10.0
        spiked = {"profile": "debug", "crates": {"df-cli": {"wall_s": 58.0}}}
        history = [base, spiked, base, base]
        # median of [10, 58, 10, 10] = 10 -> 12 passes; 40 > 30 flagged
        self.assertEqual(bps.check_regressions({"df-cli": {"wall_s": 12.0, "_profile": "debug"}},
                                               history, 3.0), [])
        problems = bps.check_regressions({"df-cli": {"wall_s": 40.0, "_profile": "debug"}},
                                         history, 3.0)
        self.assertEqual(len(problems), 1)

    def test_collect_history_flattens_chain_and_list(self):
        """collect_history must flatten both the legacy "previous" chain (v1
        files) and the bounded "history" list (v2 files), newest first."""
        old = {"profile": "debug", "crates": {"df-cli": {"wall_s": 5.0}}}
        mid = {"profile": "debug", "crates": {"df-cli": {"wall_s": 6.0}}, "previous": old}
        new = {"profile": "debug", "crates": {"df-cli": {"wall_s": 7.0}},
               "previous": mid, "history": [old]}
        history = bps.collect_history(new)
        self.assertIn(mid, history)
        self.assertIn(old, history)  # via previous chain AND history list
        # empty/None payloads yield an empty history
        self.assertEqual(bps.collect_history({}), [])
        self.assertEqual(bps.collect_history(None), [])

    def test_median_history_absorbs_cold_cache_spike(self):
        """ gate failure root cause: the first run of a crate can be slow
        (cold build cache: df-cli 58 s vs 17 s warm). Comparing a single run
        against a single previous baseline is fragile; the gate must use the
        median over the run history. With a median-dominated history a 40 s
        (cold-ish) run passes, while a sustained 3x slowdown is still flagged."""
        warm = {"profile": "debug", "crates": {"df-cli": {"wall_s": 17.4}}}
        cold = {"profile": "debug", "crates": {"df-cli": {"wall_s": 58.0}}}
        history = [warm, cold, warm, warm, cold, warm]
        # median of [17.4, 17.4, 17.4, 17.4, 58, 58] = 17.4
        self.assertEqual(bps.check_regressions({"df-cli": {"wall_s": 40.0, "_profile": "debug"}},
                                               history, 3.0), [])
        # a sustained slowdown beyond 3x the median is still caught
        problems = bps.check_regressions({"df-cli": {"wall_s": 58.0, "_profile": "debug"}},
                                         history, 3.0)
        self.assertEqual(len(problems), 1)


class TestRoundTrip(unittest.TestCase):
    def test_atomic_write_and_load(self):
        import tempfile
        with tempfile.TemporaryDirectory() as td:
            path = pathlib.Path(td) / "perf_regression.json"
            payload = {"schema": bps.SCHEMA, "crates": {"df-cli": {"wall_s": 1.5}}}
            bps.atomic_write_json(path, payload)
            self.assertEqual(bps.load_previous(path), payload)
            self.assertFalse(pathlib.Path(str(path) + ".tmp").exists())

    def test_load_previous_missing_file(self):
        self.assertEqual(bps.load_previous(pathlib.Path("nonexistent.json")), {})


class TestSmokeCrates(unittest.TestCase):
    def test_smoke_crates_are_workspace_members(self):
        members = set(bps.parse_workspace_members(ROOT / "Cargo.toml"))
        for crate in bps.SMOKE_CRATES:
            self.assertIn(crate, members)


if __name__ == "__main__":
    unittest.main()