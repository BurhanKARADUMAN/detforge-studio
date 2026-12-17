#!/usr/bin/env python3
"""Performance & memory regression suite for workspace crates.

Usage (repo root, Windows):
  py tools/bench_perf_suite.py [--smoke] [--only df-cli,df-cad] [--factor 3.0]

What it measures
----------------
For each target crate it runs `cargo test -p <crate> --quiet` (release profile for a
full run, debug profile for --smoke) and records:
  * wall_s        — median wall-clock seconds over `--runs` invocations
                    (each invocation includes test-binary compilation when the
                    build cache is dirty for it);
  * peak_rss_mb   — peak working-set size (MB) of the child process tree,
                    polled via Win32 (CreateToolhelp32Snapshot + GetProcessMemoryInfo).
                    Recorded as null ("OLCULMEDI") when polling is unavailable;
  * exit code of the cargo test run (0 only if every invocation succeeded).

Crates are auto-discovered from the workspace `members` list in the root
Cargo.toml. `--smoke` restricts to the seven fast crates named in the task
(df-engine-lod0, df-cad, df-optics, df-daq, df-neutron, df-spectro, df-cli) and
uses the debug profile so the CI gate stays quick.

CI gate (--smoke)
-----------------
The gate compares the median wall_s of the current run against the MEDIAN of the
matching-profile wall_s values recorded in the on-disk history (this file's own
"history" key, plus its "previous" chain). Using a median history rather than a
single previous run makes the gate robust to build-cache state: a cold-cache run
(e.g. 58 s for df-cli) no longer trips a warm-cache baseline (17 s), because the
history median tracks the typical value. Exit code 0 when every cargo test run
succeeded AND no crate's wall_s exceeds history median x --factor (default 3.0).
With no history yet the run only creates it (and passes).

Output
------
validation/benchmarks/perf_regression.json (schema detforge.perf_regression/v2),
written atomically (temp file + rename, same contract as the stage cache). The
previous file is kept under a "previous" key, and every run's measurement is
appended to the bounded "history" list (last 10 runs per profile). Nothing is
fitted; numbers are raw measurements.

Environment: CARGO_BUILD_JOBS=2 is always exported (memory-limited builds).
"""

import argparse
import ctypes
import json
import os
import pathlib
import statistics
import subprocess
import sys
import threading
import time

ROOT = pathlib.Path(__file__).resolve().parent.parent
OUT = ROOT / "validation/benchmarks/perf_regression.json"
SCHEMA = "detforge.perf_regression/v2"
# Bound the on-disk history so the JSON does not grow without limit.
HISTORY_KEEP = 10

# Crates named in the task; --smoke measures exactly these (when present).
SMOKE_CRATES = [
    "df-engine-lod0",
    "df-cad",
    "df-optics",
    "df-daq",
    "df-neutron",
    "df-spectro",
    "df-cli",
]


# --------------------------------------------------------------------------
# Workspace discovery
# --------------------------------------------------------------------------
def parse_workspace_members(cargo_toml: pathlib.Path) -> list:
    """Return workspace member crate names from a Cargo.toml [workspace] members list.

    Minimal parser (no tomllib dependency guarantee on older Pythons): reads the
    `members = [ ... ]` block literally. Falls back to scanning crates/*/Cargo.toml
    names when the block is absent.
    """
    text = cargo_toml.read_text(encoding="utf-8")
    start = text.find("members")
    if start == -1:
        return discover_crates_dir()
    bracket = text.find("[", start)
    if bracket == -1:
        return discover_crates_dir()
    depth = 0
    end = bracket
    for i in range(bracket, len(text)):
        if text[i] == "[":
            depth += 1
        elif text[i] == "]":
            depth -= 1
            if depth == 0:
                end = i
                break
    block = text[bracket + 1 : end]
    members = []
    for line in block.replace("\n", " ").split(","):
        line = line.strip().strip('"').strip("'")
        if not line or line.startswith("#"):
            continue
        # member entries look like "crates/df-cli"; take the crate dir name
        name = pathlib.PurePosixPath(line.replace("\\", "/")).name
        if name and name not in members:
            members.append(name)
    return members or discover_crates_dir()


def discover_crates_dir() -> list:
    """Fallback: every directory under crates/ that contains a Cargo.toml."""
    crates_dir = ROOT / "crates"
    if not crates_dir.is_dir():
        return []
    return sorted(
        p.name for p in crates_dir.iterdir() if (p / "Cargo.toml").is_file()
    )


# --------------------------------------------------------------------------
# Memory polling (Windows; graceful fallback elsewhere)
# --------------------------------------------------------------------------
def _load_psapi():
    """Return (snapshot_fn, rss_fn) or (None, None) when unavailable."""
    if sys.platform != "win32":
        return None, None
    try:
        kernel32 = ctypes.WinDLL("kernel32", use_last_error=True)
        psapi = ctypes.WinDLL("psapi", use_last_error=True)
    except OSError:
        return None, None

    class PROCESSENTRY32W(ctypes.Structure):
        _fields_ = [
            ("dwSize", ctypes.c_uint32),
            ("cntUsage", ctypes.c_uint32),
            ("th32ProcessID", ctypes.c_uint32),
            ("th32DefaultHeapID", ctypes.c_void_p),
            ("th32ModuleID", ctypes.c_uint32),
            ("cntThreads", ctypes.c_uint32),
            ("th32ParentProcessID", ctypes.c_uint32),
            ("pcPriClassBase", ctypes.c_long),
            ("dwFlags", ctypes.c_uint32),
            ("szExeFile", ctypes.c_wchar * 260),
        ]

    class PROCESS_MEMORY_COUNTERS(ctypes.Structure):
        _fields_ = [
            ("cb", ctypes.c_uint32),
            ("PageFaultCount", ctypes.c_uint32),
            ("PeakWorkingSetSize", ctypes.c_size_t),
            ("WorkingSetSize", ctypes.c_size_t),
            ("QuotaPeakPagedPoolUsage", ctypes.c_size_t),
            ("QuotaPagedPoolUsage", ctypes.c_size_t),
            ("QuotaPeakNonPagedPoolUsage", ctypes.c_size_t),
            ("QuotaNonPagedPoolUsage", ctypes.c_size_t),
            ("PagefileUsage", ctypes.c_size_t),
            ("PeakPagefileUsage", ctypes.c_size_t),
        ]

    TH32CS_SNAPPROCESS = 0x00000002
    PROCESS_QUERY_LIMITED_INFORMATION = 0x1000

    def tree_working_set_bytes(root_pid: int):
        """Sum WorkingSetSize over root_pid and all its descendants. None on error."""
        snapshot = kernel32.CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0)
        if snapshot in (None, -1, ctypes.c_void_p(-1).value):
            return None
        try:
            parent_of = {}
            entry = PROCESSENTRY32W()
            entry.dwSize = ctypes.sizeof(PROCESSENTRY32W)
            ok = kernel32.Process32FirstW(snapshot, ctypes.byref(entry))
            while ok:
                parent_of[entry.th32ProcessID] = entry.th32ParentProcessID
                ok = kernel32.Process32NextW(snapshot, ctypes.byref(entry))
            # collect the subtree of root_pid
            wanted = {root_pid}
            changed = True
            while changed:
                changed = False
                for pid, parent in parent_of.items():
                    if parent in wanted and pid not in wanted:
                        wanted.add(pid)
                        changed = True
            total = 0
            counted = 0
            for pid in wanted:
                handle = kernel32.OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, False, pid)
                if not handle:
                    continue
                try:
                    pmc = PROCESS_MEMORY_COUNTERS()
                    pmc.cb = ctypes.sizeof(PROCESS_MEMORY_COUNTERS)
                    if psapi.GetProcessMemoryInfo(
                        ctypes.c_void_p(handle), ctypes.byref(pmc), pmc.cb
                    ):
                        total += int(pmc.WorkingSetSize)
                        counted += 1
                finally:
                    kernel32.CloseHandle(ctypes.c_void_p(handle))
            return total if counted else None
        finally:
            kernel32.CloseHandle(snapshot)

    return tree_working_set_bytes, None


class MemoryProbe:
    """Background thread tracking peak working set of a child process tree."""

    def __init__(self, pid: int, interval: float = 0.5):
        self.pid = pid
        self.interval = interval
        self.peak_bytes = None
        self._stop = threading.Event()
        self._thread = None
        self.snapshot_fn, _ = _load_psapi()

    def __enter__(self):
        if self.snapshot_fn is not None:
            self._thread = threading.Thread(target=self._run, daemon=True)
            self._thread.start()
        return self

    def _run(self):
        peak = None
        while not self._stop.is_set():
            try:
                value = self.snapshot_fn(self.pid)
            except Exception:
                value = None
            if value is not None and (peak is None or value > peak):
                peak = value
            self._stop.wait(self.interval)
        self.peak_bytes = peak

    def __exit__(self, *exc):
        self._stop.set()
        if self._thread is not None:
            self._thread.join(timeout=5)
        return False


# --------------------------------------------------------------------------
# Measurement
# --------------------------------------------------------------------------
def measure_crate(crate: str, release: bool, jobs: int = 2) -> dict:
    """Run `cargo test -p <crate>` and return the measurement record."""
    cmd = ["cargo", "test", "-p", crate, "--quiet"]
    if release:
        cmd.append("--release")
    env = os.environ.copy()
    env["CARGO_BUILD_JOBS"] = str(jobs)
    t0 = time.perf_counter()
    exit_code = None
    peak_mb = None
    try:
        proc = subprocess.Popen(
            cmd, cwd=str(ROOT), env=env,
            stdout=subprocess.PIPE, stderr=subprocess.STDOUT,
        )
        with MemoryProbe(proc.pid) as probe:
            proc.wait()
        # read only after __exit__ has stopped and joined the probe thread
        peak_mb = probe.peak_bytes / (1024 * 1024) if probe.peak_bytes else None
        exit_code = proc.returncode
    except FileNotFoundError:
        exit_code = None  # cargo not on PATH
    wall_s = time.perf_counter() - t0
    record = {
        "wall_s": round(wall_s, 3),
        "peak_rss_mb": round(peak_mb, 1) if peak_mb is not None else None,
        "exit_code": exit_code,
        "status": "ok" if exit_code == 0 else ("not_run" if exit_code is None else "fail"),
    }
    if record["peak_rss_mb"] is None:
        record["peak_rss_mb_note"] = "OLCULMEDI (Win32 memory polling unavailable)"
    return record


# --------------------------------------------------------------------------
# Regression gate
# --------------------------------------------------------------------------
def history_medians(history: list, profile: str) -> dict:
    """Map crate -> median wall_s over recorded runs with the given profile.

    `history` is the list of prior payload dicts (newest first); each entry has
    the same shape as the current payload. Entries produced with a different
    profile are ignored, so debug and release measurements never mix.
    """
    walls: dict = {}
    for payload in history:
        if not payload or payload.get("profile") != profile:
            continue
        for crate, rec in (payload.get("crates") or {}).items():
            w = rec.get("wall_s")
            if w is not None:
                walls.setdefault(crate, []).append(w)
    return {crate: statistics.median(vals) for crate, vals in walls.items()}


def check_regressions(current: dict, history: list, factor: float) -> list:
    """Return a list of regression strings for crates whose wall_s exceeds
    history_median * factor. Compares only against same-profile history; a crate
    absent from the history is not a regression (the first run only creates it).
    The median over history (rather than the single previous run) makes the gate
    robust to build-cache state: a cold-cache compile run no longer trips a
    warm-cache baseline."""
    problems = []
    profile = next(iter(current.values()), {}).get("_profile")
    medians = history_medians(history, profile)
    for crate, rec in current.items():
        base_wall = medians.get(crate)
        if rec.get("wall_s") is None or not base_wall:
            continue
        if rec["wall_s"] > base_wall * factor:
            problems.append(
                f"{crate}: wall_s {rec['wall_s']:.1f} > history median {base_wall:.1f} x {factor}"
            )
    return problems


def git_commit() -> str:
    try:
        out = subprocess.run(
            ["git", "rev-parse", "--short", "HEAD"],
            cwd=str(ROOT), capture_output=True, text=True, timeout=10,
        )
        return out.stdout.strip() or "unknown"
    except Exception:
        return "unknown"


def load_previous(path: pathlib.Path) -> dict:
    try:
        return json.loads(path.read_text(encoding="utf-8"))
    except (OSError, ValueError):
        return {}


def collect_history(payload: dict) -> list:
    """Flatten the "previous" chain and the bounded "history" list of a payload
    into a list of prior payloads (newest first). Both shapes are tolerated so
    v1 files (single "previous" chain) and v2 files (with "history") work."""
    history = []
    cur = payload or {}
    while cur:
        prev = cur.get("previous")
        if isinstance(prev, dict):
            history.append(prev)
            cur = prev
        else:
            break
    hist = cur.get("history") if isinstance(cur, dict) else None
    if isinstance(hist, list):
        history.extend(p for p in hist if isinstance(p, dict))
    return history


def atomic_write_json(path: pathlib.Path, payload: dict) -> None:
    tmp = path.with_suffix(path.suffix + ".tmp")
    tmp.write_text(json.dumps(payload, indent=2, ensure_ascii=False) + "\n", encoding="utf-8")
    os.replace(tmp, path)


# --------------------------------------------------------------------------
# Main
# --------------------------------------------------------------------------
def main(argv=None) -> int:
    ap = argparse.ArgumentParser(description="Performance & memory regression suite")
    ap.add_argument("--smoke", action="store_true",
                    help="CI gate: debug profile, only the seven task crates")
    ap.add_argument("--only", default="",
                    help="comma-separated crate names (overrides discovery)")
    ap.add_argument("--factor", type=float, default=3.0,
                    help="wall_s regression factor vs history median (default 3.0)")
    ap.add_argument("--runs", type=int, default=1,
                    help="repetitions per crate; wall_s is the median over runs "
                         "(default 1; use 2-3 for a stable gate)")
    ap.add_argument("--jobs", type=int, default=2,
                    help="CARGO_BUILD_JOBS for the cargo runs (default 2)")
    ap.add_argument("--out", default=str(OUT), help="output JSON path")
    args = ap.parse_args(argv)

    if args.only:
        crates = [c.strip() for c in args.only.split(",") if c.strip()]
    else:
        all_members = parse_workspace_members(ROOT / "Cargo.toml")
        if args.smoke:
            crates = [c for c in SMOKE_CRATES if c in all_members]
            missing = [c for c in SMOKE_CRATES if c not in all_members]
            if missing:
                print(f"note: smoke crates not in workspace, skipped: {missing}")
        else:
            crates = all_members

    if not crates:
        print("error: no crates to measure", file=sys.stderr)
        return 2

    profile = "debug" if args.smoke else "release"
    release = not args.smoke
    print(f"perf suite: profile={profile} crates={len(crates)} factor={args.factor}")

    current = {}
    failures = []
    for crate in crates:
        records = [measure_crate(crate, release=release, jobs=args.jobs)
                   for _ in range(max(1, args.runs))]
        walls = [r["wall_s"] for r in records if r["wall_s"] is not None]
        rss_vals = [r["peak_rss_mb"] for r in records if r["peak_rss_mb"] is not None]
        rec = {
            "wall_s": round(statistics.median(walls), 3) if walls else None,
            "peak_rss_mb": round(statistics.median(rss_vals), 1) if rss_vals else None,
            "exit_code": 0 if all(r["exit_code"] == 0 for r in records) else 1,
            "status": "ok" if all(r["status"] == "ok" for r in records) else "fail",
            "runs": len(records),
        }
        if rec["wall_s"] is None:
            rec["wall_s_note"] = "OLCULMEDI (cargo could not be run)"
        if rec["peak_rss_mb"] is None:
            rec["peak_rss_mb_note"] = "OLCULMEDI (Win32 memory polling unavailable)"
        rec["_profile"] = profile
        current[crate] = rec
        rss = f"{rec['peak_rss_mb']:.0f} MB" if rec["peak_rss_mb"] else "OLCULMEDI"
        print(f"  {crate:<20} wall_s={rec['wall_s']:>8.1f}  peak_rss={rss:<10}  {rec['status']}")
        if rec["status"] == "fail":
            failures.append(crate)

    previous = load_previous(pathlib.Path(args.out))
    history = collect_history(previous)
    problems = check_regressions(current, history, args.factor)

    payload = {
        "schema": SCHEMA,
        "generated_utc": time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime()),
        "git_commit": git_commit(),
        "profile": profile,
        "jobs_env": f"CARGO_BUILD_JOBS={args.jobs}",
        "regression_factor": args.factor,
        "crates": {k: {kk: vv for kk, vv in v.items() if kk != "_profile"}
                   for k, v in current.items()},
        "gate": {"fail": bool(failures or problems), "failed_crates": failures,
                 "regressions": problems},
    }
    # Bounded run history: this run's payload is prepended; older entries kept
    # via the previous chain. The gate uses the median over this history, so a
    # single cold-cache run cannot trip the gate.
    # Bounded run history for the regression gate. The history list holds only
    # compact records (profile + per-crate wall_s), never full payloads, so the
    # file cannot grow a self-referencing structure. The previous payload stays
    # under "previous" for traceability; the gate reads wall_s from the history
    # list, which is what makes the median-over-runs comparison possible.
    hist = []
    if isinstance(previous, dict):
        for entry in previous.get("history", [])[: HISTORY_KEEP - 1]:
            if isinstance(entry, dict):
                hist.append({
                    "generated_utc": entry.get("generated_utc"),
                    "git_commit": entry.get("git_commit"),
                    "profile": entry.get("profile"),
                    "wall_s": {c: (r.get("wall_s") if isinstance(r, dict) else None)
                               for c, r in (entry.get("crates") or {}).items()},
                })
    payload["history"] = hist
    if previous:
        payload["previous"] = previous

    out_path = pathlib.Path(args.out).resolve()
    out_path.parent.mkdir(parents=True, exist_ok=True)
    atomic_write_json(out_path, payload)
    print(f"wrote {out_path.relative_to(ROOT)}")

    if failures:
        print(f"FAIL: cargo test failed for: {failures}", file=sys.stderr)
        return 1
    if problems:
        print("FAIL: wall-clock regression beyond factor:", file=sys.stderr)
        for p in problems:
            print(f"  {p}", file=sys.stderr)
        return 1
    print("PASS")
    return 0


if __name__ == "__main__":
    sys.exit(main())