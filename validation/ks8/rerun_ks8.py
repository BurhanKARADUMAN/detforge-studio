"""KS.8: re-run of the three blind tests (KS.1, KS.4, KS.6). REPEATABILITY check, not a new validation.

For each test the sources of the lock commit are exported (`git archive`) into `target/ks8/`, built
there and run from scratch: optics first, then the forecast centres. Nothing cached in `target/ks1`,
`target/ks4` or `target/ks6` is used. The harness changes in ARMS only shorten the uncertainty
draws; each must match the source exactly once and is recorded in the output. Where the model
sources changed after the lock, a second arm runs the lock-time harness on the HEAD sources.

The locked files are only read. The compare scripts run on copies in `target/ks8/compare/`, and
their output is compared with the recorded comparison files.

  python validation/ks8/rerun_ks8.py run      (long; a finished arm is kept in target/ks8/)
  python validation/ks8/rerun_ks8.py report   (writes validation/ks8/rerun_ks8.json)
"""
import hashlib
import importlib.util
import io
import json
import os
import shutil
import subprocess
import sys
import tarfile
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
WORK = ROOT / "target" / "ks8"
OUT = Path(__file__).resolve().parent / "rerun_ks8.json"
SRC = ["crates/df-core/src", "crates/df-engine-lod0/src", "crates/df-optics/src"]
INPUTS = ["Cargo.lock", "validation/tm4/criteria_tm4.json", "validation/tm8/criteria_tm8.json",
          "validation/tm8/xcom_lyso.json"]
DRAW_SAMPLE = 16
SETS = ("all", "common", "specific")
LOCK = {
    "ks1": "31c11395e30ff678006a2cfb1328084ebe7345ce",
    "ks4": "0e7035dc44a57e5cc7508e862b80ec32c5a4be9a",
    "ks6": "6c587d9bb1f3b76e510ff9f529f4f442f8440929",
}
SEALS = {"ks1": "KOR_SINAMA_MUHUR.json", "ks4": "KOR_SINAMA_2_MUHUR.json",
         "ks6": "KOR_SINAMA_3_MUHUR.json"}
# SHA-256 values written in MEASURED_R3.md at the lock.
PREDICTIONS_SHA = {
    "ks1": "b96642371a40b1b38a9a86ece493b33f5502a996b3bb29beb2ec4fc37e9b15fc",
    "ks4": "d15798c6e97942bbd58902dbbd37cf14222f6c6b9c7b85016f4114bdac30e4ad",
    "ks6": "fba8b276d050df870dda220f4668ca478a9514dacb503efbc80b2fcb80e73dcd",
}
# (text in the harness, replacement): only the number of draws changes, never a centre.
PATCH = {
    "ks1": ('let n_draws = k1["uncertainty"]["n_draws"].as_u64().unwrap() as usize;',
            'let n_draws = (k1["uncertainty"]["n_draws"].as_u64().unwrap() as usize).min(1);'),
    "ks4": ("const BUDGET_S: u64 = 300;", "const BUDGET_S: u64 = 0;"),
    "ks6": ('c["uncertainty"][k].as_u64().expect("draws") as usize',
            f'(c["uncertainty"][k].as_u64().expect("draws") as usize).min({DRAW_SAMPLE})'),
}


def git(*args):
    return subprocess.run(["git", *args], cwd=ROOT, check=True, capture_output=True).stdout


def object_id(commit, path):
    return git("rev-parse", f"{commit}:{path}").decode().strip()


def read(path):
    return json.loads(Path(path).read_text(encoding="utf-8"))


def sha256(path):
    return hashlib.sha256(Path(path).read_bytes()).hexdigest()


def harness(test):
    return [f"crates/df-optics/examples/{test}_lce.rs",
            f"crates/df-engine-lod0/examples/{test}_ctr.rs"]


def export(test, commit, folder):
    """Sources of `commit` with the lock-time harness of `test` and its draw count cut."""
    tar = git("-c", "core.autocrlf=false", "archive", commit)
    with tarfile.open(fileobj=io.BytesIO(tar)) as t:
        t.extractall(folder, filter="data")
    for path in harness(test):
        (folder / path).write_bytes(git("show", f"{LOCK[test]}:{path}"))
    ctr = folder / harness(test)[1]
    old, new = PATCH[test]
    text = ctr.read_bytes().decode("utf-8")
    if text.count(old) != 1:
        raise ValueError(f"{test}: harness text not found exactly once")
    ctr.write_bytes(text.replace(old, new).encode("utf-8"))


def cargo(folder, crate, example, *args):
    env = {k: v for k, v in os.environ.items() if k != "CARGO_TARGET_DIR"}
    cmd = ["cargo", "run", "--release", "--offline", "--locked", "-p", crate, "--example", example]
    r = subprocess.run([*cmd, "--", *args], cwd=folder, env=env, capture_output=True,
                       encoding="utf-8", errors="replace")
    print(r.stdout, flush=True)
    if r.returncode:
        raise RuntimeError(f"{example} {args}: {r.stderr[-3000:]}")
    return r.stdout


def until_complete(*args):
    while "complete" not in cargo(*args).splitlines():
        pass


def run_arm(test, commit, folder):
    export(test, commit, folder)
    # the archive holds the recorded summary: without this, a harness that writes none (ks4_lce stops
    # with exit code 0 when its time is over) would have the recorded file compared with itself
    name = f"validation/{test}/optics_summary_{test}.json"
    (folder / name).unlink(missing_ok=True)
    res, t = {"commit": commit, "centres": {}}, folder / "target" / test
    ids = [p["id"] for p in read(ROOT / f"validation/{test}/predictions_{test}.json")[
        "ctr_predictions"]]
    if test == "ks6":
        until_complete(folder, "df-optics", "ks6_lce")
        until_complete(folder, "df-engine-lod0", "ks6_ctr", "run")
        ids += ["F3", "F20"]
        parts = {i: read(t / f"part_{i}.json") for i in ids}
        res["centres"] = {i: p["centre"][:2] for i, p in parts.items()}
        res["draws"] = {i: {s: p[s] for s in SETS} for i, p in parts.items() if "all" in p}
    elif test == "ks4":
        cargo(folder, "df-optics", "ks4_lce")
        for i in ids:
            cargo(folder, "df-engine-lod0", "ks4_ctr", "point", i)
            res["centres"][i] = read(t / f"part_{i}.json")["centre"]
    else:
        cargo(folder, "df-optics", "ks1_lce")
        cargo(folder, "df-engine-lod0", "ks1_ctr")
        for i in ids:
            p = read(t / f"point_{i}.json")
            res["centres"][i] = [p["ctr_fwhm_ps_centre"], p["best_threshold_spe_centre"]]
        sets = read(t / "optics_ks1.json")["sets"]
        keys = {"L1": "G3_n1.582", "L2": "G3_n1.42", "L3": "G3_n1.0"}
        res["transfer"] = {i: sets[k]["states"][0]["uniform_lce"] for i, k in keys.items()}
    # the light tables of the arm against the recorded summary
    res["optics_summary_identical"] = read(folder / name) == read(ROOT / name)
    return res


def sources_changed(test, commit):
    return any(object_id(LOCK[test], p) != object_id(commit, p) for p in SRC)


def run():
    WORK.mkdir(parents=True, exist_ok=True)
    head = git("rev-parse", "HEAD").decode().strip()
    for test in LOCK:
        arms = {"lock": LOCK[test]}
        if sources_changed(test, head):
            arms["head"] = head
        for arm, commit in arms.items():
            raw = WORK / f"raw_{test}_{arm}.json"
            if raw.exists():
                print(f"{test} {arm}: kept")
                continue
            folder = WORK / f"src_{test}_{arm}"
            if folder.exists():
                raise SystemExit(f"{folder.name} is left from a stopped run, move it away")
            print(f"== {test} {arm} {commit}", flush=True)
            res = run_arm(test, commit, folder)
            res["rustc"] = subprocess.run(["rustc", "--version"], check=True, capture_output=True,
                                          text=True).stdout.strip()
            raw.write_text(json.dumps(res, indent=1), encoding="utf-8")


def compare_on_copy(test, name, centres=None, transfer=None):
    """Runs the compare script of `test` on a copy; returns the comparison it wrote.

    With `centres`, the copy of the forecast gets the re-run centres (KS.1 only, whose script has no
    separate judge function). The locked file itself is never written.
    """
    base = WORK / "compare" / name
    folder = base / test
    folder.mkdir(parents=True, exist_ok=True)
    shutil.copy(ROOT / "validation/MEASURED_R3.md", base)
    files = [f"predictions_{test}.json", f"criteria_{test}.json", SEALS[test], f"compare_{test}.py"]
    for f in files:
        shutil.copyfile(ROOT / "validation" / test / f, folder / f)
    if centres:
        path = folder / f"predictions_{test}.json"
        d = read(path)
        for p in d["ctr_predictions"]:
            p["ctr_fwhm_ps_centre"] = centres[p["id"]][0]
        for p in d["transfer_predictions"]:
            p["lte_centre"] = transfer[p["id"]]
        path.write_text(json.dumps(d), encoding="utf-8")
    out = folder / f"comparison_{test}.json"
    out.unlink(missing_ok=True)
    subprocess.run([sys.executable, str(folder / f"compare_{test}.py")], check=True,
                   capture_output=True)
    return read(out)


def verdict(c):
    return {k: c[k] if k == "overall" else c[k]["status"]
            for k in ("K1", "K2", "K3", "K4", "overall") if k in c}


def verdict_with(test, raw, recorded):
    """The locked criteria and intervals applied to the re-run centres."""
    if test == "ks1":
        return verdict(compare_on_copy(test, "rerun_centres", raw["centres"], raw["transfer"]))
    path = ROOT / f"validation/{test}/compare_{test}.py"
    spec = importlib.util.spec_from_file_location(f"compare_{test}", path)
    mod = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(mod)
    return verdict(mod.judge([p | {"pred_centre_ps": raw["centres"][p["id"]][0]}
                              for p in recorded["points"]]))


def row(i, unit, old, new, measured):
    return {"id": i, "unit": unit, "recorded_centre": old, "rerun_centre": new, "diff": new - old,
            "identical": new == old, "measured": measured,
            "recorded_rel_dev": (old - measured) / measured,
            "rerun_rel_dev": (new - measured) / measured}


def arm_report(test, raw, pred, recorded):
    measured = {p["id"]: p["measured_ps"]
                for p in recorded["points"] + recorded.get("secondary_not_a_criterion", [])}

    def ctr(points):
        out = []
        for p in points:
            new, thr = raw["centres"][p["id"]]
            r = row(p["id"], "ps", p["ctr_fwhm_ps_centre"], new, measured[p["id"]])
            r["recorded_threshold_spe"] = p["best_threshold_spe_centre"]
            r["rerun_threshold_spe"] = thr
            out.append(r)
        return out

    out = {"commit_run": raw["commit"], "rustc": raw["rustc"],
           "optics_summary_identical": raw["optics_summary_identical"],
           "points": ctr(pred["ctr_predictions"])}
    rows = list(out["points"])
    if test == "ks6":
        out["secondary_not_a_criterion"] = ctr(pred["secondary_not_a_criterion"])
        rows += out["secondary_not_a_criterion"]
    if test == "ks1":
        lte = {t["id"]: t["measured"] for t in recorded["transfer"]}
        out["transfer"] = [row(t["id"], "1", t["lte_centre"], raw["transfer"][t["id"]],
                               lte[t["id"]]) for t in pred["transfer_predictions"]]
        out["transfer_note"] = ("TM.12: 'measured' values of L1-L3 are not known to be measurements "
                                "(L2 is a Geant4 result, the origin of L1 and L3 is unclear).")
        rows += out["transfer"]
    out["n_identical"] = sum(r["identical"] for r in rows)
    out["n_centres"] = len(rows)
    out["max_abs_diff_ps"] = max(abs(r["diff"]) for r in rows if r["unit"] == "ps")
    out["result_with_rerun_centres"] = verdict_with(test, raw, recorded)
    return out


def draw_report(raw):
    """First draws of every ensemble against the draws kept in target/ks6 by the locked run."""
    n = same = 0
    worst = 0.0
    for i, sets in raw["draws"].items():
        path = ROOT / f"target/ks6/part_{i}.json"
        if not path.exists():
            return {"status": "ÖLÇÜLMEDİ", "reason": "the draws of the locked run are not on disk"}
        kept = read(path)
        for s in SETS:
            for new, old in zip(sets[s], kept[s][:len(sets[s])], strict=True):
                n, same, worst = n + 1, same + (new == old), max(worst, abs(new - old))
    return {"draws_per_point_and_ensemble": DRAW_SAMPLE, "ensembles": SETS,
            "n_points": len(raw["draws"]), "n_draws": n, "n_identical": same,
            "max_abs_diff_ps": worst,
            "note": "Compared with the draws the locked run left in target/ks6, which are not in "
                    "the repository. The locked file holds only quantiles; the intervals were not "
                    "computed again."}


def locked_files():
    # the comparison files are checked by content instead: their line ends differ between checkouts
    return {f"validation/{t}/{f}": sha256(ROOT / "validation" / t / f)
            for t in LOCK for f in (f"predictions_{t}.json", f"criteria_{t}.json", SEALS[t])}


def report():
    before = locked_files()
    tests = {}
    for test, lock in LOCK.items():
        name = f"validation/{test}/predictions_{test}.json"
        if before[name] != PREDICTIONS_SHA[test]:
            raise ValueError(f"{name}: SHA-256 does not match the lock")
        pred = read(ROOT / name)
        recorded = read(ROOT / f"validation/{test}/comparison_{test}.json")
        raw = read(WORK / f"raw_{test}_lock.json")
        head_raw = WORK / f"raw_{test}_head.json"
        # the commit the HEAD arm ran, so that later commits do not change this record
        head = (read(head_raw)["commit"] if head_raw.exists()
                else git("rev-parse", "HEAD").decode().strip())
        paths = SRC + harness(test) + INPUTS + [f"validation/{test}/criteria_{test}.json"]
        ids = {p: [object_id(c, p) for c in (lock, head)] for p in paths}
        tests[test] = {
            "lock_commit": lock,
            "model_commit_in_locked_file": pred["model"].get("commit")
            or pred["model"].get("frozen_commit"),
            "head_commit": head,
            "model_sources_changed_after_lock": sources_changed(test, head),
            "changed_after_lock": [p for p, (a, b) in ids.items() if a != b],
            "git_objects_at_lock": {p: a for p, (a, _) in ids.items()},
            "harness_change": dict(zip(("from", "to"), PATCH[test])),
            "seed": pred["seed"],
            "recorded_result": verdict(recorded),
            "compare_script_rerun": {
                "identical_to_recorded_file": compare_on_copy(test, "recorded") == recorded,
                "result": verdict(compare_on_copy(test, "recorded"))},
            "lock_sources": arm_report(test, raw, pred, recorded),
        }
        if test == "ks6":
            tests[test]["lock_sources"]["draw_sample"] = draw_report(raw)
        if head_raw.exists():
            tests[test]["head_sources"] = arm_report(test, read(head_raw), pred, recorded)
    if locked_files() != before:
        raise RuntimeError("a locked file changed")
    out = {"task": "KS.8",
           "status": "TEKRARLANABİLİRLİK denetimi; yeni doğrulama değildir, hiçbir sonucu değiştirmez",
           "note": "Deviations are (centre - measured) / measured. Intervals are the locked ones. "
                   "Same machine as the locked runs; other machines and compilers: ÖLÇÜLMEDİ.",
           "sha256_locked_files": before, "tests": tests}
    OUT.write_text(json.dumps(out, indent=2, ensure_ascii=False) + "\n", encoding="utf-8",
                   newline="\n")
    for t, v in tests.items():
        for arm in ("lock_sources", "head_sources"):
            if arm in v:
                a = v[arm]
                print(t, arm, a["commit_run"][:7], f"{a['n_identical']}/{a['n_centres']} identical,",
                      f"max |diff| {a['max_abs_diff_ps']:.4g} ps", a["result_with_rerun_centres"])
        print(t, "compare script:", v["compare_script_rerun"], "changed:", v["changed_after_lock"])
    print("draws", tests["ks6"]["lock_sources"]["draw_sample"])


if __name__ == "__main__":
    steps = {"run": run, "report": report}
    if len(sys.argv) != 2 or sys.argv[1] not in steps:
        sys.exit("usage: rerun_ks8.py run|report")
    steps[sys.argv[1]]()
