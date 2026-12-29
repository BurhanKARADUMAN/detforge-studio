#!/usr/bin/env python3
"""Wall-time and peak-memory measurement of the six most used operations.

Usage (repo root, after `cargo build -p df-cli [--release]`):
  python tools/bench_ops.py [--profile debug|release] [--repeat 5] [--only a,b] [-o out.json]

Operations (all on the shipped example projects, pure stdlib, no new dependency):
  open    df-studio validate examples/lyso_sipm_tia.dfproj.json
  run     df-studio run examples/nai_tl_cs137.dfproj.json --spice behavioral --archive
          (cold stage cache every repeat: fresh scratch working directory)
  mca     df-studio semi-mca
  optics  POST /api/optics (default request) against `df-server` (same profile dir)
  fem     df-studio fem examples/fem_cdte_detector.dfproj.json --json
  report  df-studio report <run_id> (run archived by the `run` step)

Every repeat starts a fresh process in a fresh scratch directory (library copied in),
so numbers are cold-process, cold-cache. Per operation: median / worst wall time and
peak working set (Windows: PeakWorkingSetSize read from the exited process handle;
elsewhere ru_maxrss of children, otherwise "OLCULMEDI"). A SHA-256 of the deterministic
result text is recorded so a speed-up can be checked for bit-identical output.
Nothing here asserts a time threshold; it only measures.
"""

import argparse
import hashlib
import json
import os
import pathlib
import re
import shutil
import statistics
import subprocess
import sys
import tempfile
import time
import urllib.error
import urllib.request

ROOT = pathlib.Path(__file__).resolve().parent.parent
DEFAULT_OUT = ROOT / "cache" / "bench_ops.json"
OPS = ["open", "run", "mca", "optics", "fem", "report"]
EX = ROOT / "examples"

_id_re = re.compile(r"\d{8}-\d{6}-\d+")
_num_re = re.compile(r"-?\d+\.\d{10,}(?:[eE][-+]?\d+)?")
_ms_re = re.compile(r"\(\s*[\d.]+\s*ms\)")


def peak_rss_mb(proc):
    """Peak working set (MB) of an exited/terminated Popen child, or None."""
    if sys.platform == "win32":
        try:
            import ctypes
            from ctypes import wintypes

            class PMC(ctypes.Structure):
                _fields_ = [("cb", wintypes.DWORD), ("PageFaultCount", wintypes.DWORD),
                            ("PeakWorkingSetSize", ctypes.c_size_t),
                            ("WorkingSetSize", ctypes.c_size_t),
                            ("QuotaPeakPagedPoolUsage", ctypes.c_size_t),
                            ("QuotaPagedPoolUsage", ctypes.c_size_t),
                            ("QuotaPeakNonPagedPoolUsage", ctypes.c_size_t),
                            ("QuotaNonPagedPoolUsage", ctypes.c_size_t),
                            ("PagefileUsage", ctypes.c_size_t),
                            ("PeakPagefileUsage", ctypes.c_size_t)]

            pmc = PMC()
            pmc.cb = ctypes.sizeof(PMC)
            fn = ctypes.WinDLL("psapi").GetProcessMemoryInfo
            fn.argtypes = [wintypes.HANDLE, ctypes.POINTER(PMC), wintypes.DWORD]
            if fn(int(proc._handle), ctypes.byref(pmc), pmc.cb):
                return pmc.PeakWorkingSetSize / 1048576.0
        except Exception:
            return None
        return None
    try:
        import resource

        return resource.getrusage(resource.RUSAGE_CHILDREN).ru_maxrss / 1024.0
    except Exception:
        return None


def digest(text):
    return hashlib.sha256(text.encode("utf-8")).hexdigest()[:16]


def stable_lines(text, scratch, round_floats=False):
    """Drop timing fragments and scratch paths so the digest covers numbers only."""
    out = []
    for ln in text.splitlines():
        ln = _ms_re.sub("", ln).replace(str(scratch), "<scratch>")
        if "CACHE" in ln and "key=" in ln:
            ln = ln.split("key=")[0]
        if "Oluşturulma" in ln or "report.json" in ln:
            continue  # wall-clock stamp / digest of a file holding timings
        ln = _id_re.sub("<id>", ln)
        out.append(ln.rstrip())
    text = "\n".join(out)
    if round_floats:
        text = _num_re.sub(lambda m: "%.6g" % float(m.group(0)), text)
    return text


def run_cli(binary, args, cwd, scratch):
    t0 = time.perf_counter()
    p = subprocess.Popen([str(binary)] + args, cwd=cwd, stdout=subprocess.PIPE,
                         stderr=subprocess.STDOUT, text=True, encoding="utf-8", errors="replace")
    out, _ = p.communicate()
    wall = time.perf_counter() - t0
    return wall, peak_rss_mb(p), p.returncode, stable_lines(out, scratch), out


def new_scratch():
    d = pathlib.Path(tempfile.mkdtemp(prefix="dfbench_"))
    shutil.copytree(ROOT / "library", d / "library")
    shutil.copytree(ROOT / "examples", d / "examples")
    return d


def measure_serve(binary, scratch, body):
    port = 18000 + (os.getpid() % 2000)
    srv = binary.with_name(binary.name.replace("df-studio", "df-server"))
    p = subprocess.Popen([str(srv), "--port", str(port), "--root", str(scratch)], cwd=scratch,
                         stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    try:
        url = f"http://127.0.0.1:{port}"
        for _ in range(200):
            try:
                urllib.request.urlopen(url + "/api/health", timeout=1).read()
                break
            except urllib.error.HTTPError:
                break  # server answers (any status) -> listening
            except Exception:
                time.sleep(0.05)
        else:
            return None, None, 1, "", ""
        req = urllib.request.Request(url + "/api/optics", data=body.encode(),
                                     headers={"Content-Type": "application/json"}, method="POST")
        t0 = time.perf_counter()
        with urllib.request.urlopen(req, timeout=600) as r:
            text = r.read().decode("utf-8")
            rc = 0 if r.status == 200 else r.status
        wall = time.perf_counter() - t0
    finally:
        p.kill()
        p.wait()
    return wall, peak_rss_mb(p), rc, text, text


def one_repeat(op, binary, profile):
    scratch = new_scratch()
    try:
        proj = lambda n: str(EX / n)
        if op == "open":
            return run_cli(binary, ["validate", proj("lyso_sipm_tia.dfproj.json")], scratch, scratch)
        if op == "mca":
            return run_cli(binary, ["semi-mca"], scratch, scratch)
        if op == "fem":
            w, m, rc, st, out = run_cli(binary, ["fem", proj("fem_cdte_detector.dfproj.json"), "--json"], scratch, scratch)
            # FEM output differs in the last ulp between identical runs (see devlog PF.1):
            # digest at 6 significant digits
            # (observed spread ~1e-15 relative; a value sitting exactly on a rounding
            # boundary could still flip the digest, then rerun).
            return w, m, rc, stable_lines(out, scratch, round_floats=True), out
        if op == "run":
            return run_cli(binary, ["run", proj("nai_tl_cs137.dfproj.json"), "--spice",
                                    "behavioral", "--archive"], scratch, scratch)
        if op == "optics":
            return measure_serve(binary, scratch, "{}")
        if op == "report":
            w, m, rc, st, out = run_cli(binary, ["run", proj("nai_tl_cs137.dfproj.json"), "--spice",
                                                 "behavioral", "--archive"], scratch, scratch)
            runs = scratch / "runs"
            ids = [d.name for d in runs.iterdir() if d.is_dir()] if runs.exists() else []
            if rc != 0 or not ids:
                return None, None, rc or 1, "", out
            dest = scratch / "report_out"
            wall, mem, rc, st, out = run_cli(binary, ["report", ids[0], "-o", str(dest)], scratch, scratch)
            # run id is content/time dependent: mask it, digest the report body only
            md = next(iter(dest.glob("*-report.md")), None) if dest.exists() else None
            body = md.read_text(encoding="utf-8", errors="replace") if md else out
            return wall, mem, rc, stable_lines(body, scratch).replace(ids[0], "<run>"), out
        raise ValueError(op)
    finally:
        shutil.rmtree(scratch, ignore_errors=True)


def main(argv=None):
    ap = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    ap.add_argument("--profile", default="debug", choices=["debug", "release"])
    ap.add_argument("--repeat", type=int, default=5)
    ap.add_argument("--only", default=",".join(OPS))
    ap.add_argument("-o", "--output", default=str(DEFAULT_OUT))
    a = ap.parse_args(argv)
    exe = "df-studio.exe" if sys.platform == "win32" else "df-studio"
    binary = ROOT / "target" / a.profile / exe
    if not binary.exists():
        print(f"missing {binary}; build first: cargo build -p df-cli", file=sys.stderr)
        return 2
    rows, failed = {}, False
    for op in [o for o in a.only.split(",") if o in OPS]:
        walls, mems, digests, rc_all = [], [], set(), 0
        for _ in range(a.repeat):
            wall, mem, rc, stable, raw = one_repeat(op, binary, a.profile)
            if rc != 0 or wall is None:
                rc_all = rc or 1
                print(f"[{op}] FAILED rc={rc}\n{raw[-400:]}", file=sys.stderr)
                break
            walls.append(wall)
            if mem is not None:
                mems.append(mem)
            digests.add(digest(stable))
        if rc_all or not walls:
            rows[op] = {"status": "FAILED", "exit": rc_all}
            failed = True
            continue
        rows[op] = {
            "status": "ok", "n": len(walls),
            "median_s": round(statistics.median(walls), 4),
            "worst_s": round(max(walls), 4),
            "peak_rss_mb": round(max(mems), 1) if mems else "OLCULMEDI",
            "result_digest": sorted(digests)[0] if len(digests) == 1 else "UNSTABLE:" + ",".join(sorted(digests)),
        }
        print(f"{op:7s} median {rows[op]['median_s']:.3f}s  worst {rows[op]['worst_s']:.3f}s  "
              f"rss {rows[op]['peak_rss_mb']} MB  digest {rows[op]['result_digest']}")
    out = pathlib.Path(a.output)
    out.parent.mkdir(parents=True, exist_ok=True)
    out.write_text(json.dumps({"schema": "detforge.bench_ops/v1", "profile": a.profile,
                               "repeat": a.repeat, "ops": rows}, indent=2) + "\n", encoding="utf-8")
    print(f"wrote {out}")
    return 1 if failed else 0


if __name__ == "__main__":
    sys.exit(main())
