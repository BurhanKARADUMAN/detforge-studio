"""Benchmark h: run df-g4-bench-buildup over the material/energy/depth matrix.

Usage (repo root, Windows): py tools/bench_h_build_up.py [--quick] [--cached-only] [--r2]

--cached-only assembles the output JSON from finished raw runs only and starts no simulation.
--r2 re-run runs only: Pb 2 MeV slabs with physics option4/option3/livermore (h1 root-cause
check) and water 0.5/1/2 MeV with option4; writes target/bench_h/g4_runs_r2.json. The first-run
g4_runs.json is never touched.

Runs the Geant4 benchmark binary inside WSL (Ubuntu, Geant4 at /usr/local) and writes
validation/benchmarks/h_shielding_build_up/g4_runs.json (default mode). Raw per-run JSON goes to
target/bench_h/ (gitignored). Depths are in NIST mean free paths
(mu from validation/benchmarks/g_shielding_narrow_beam/nist_mu_rho.csv, density from Geant4).
Nothing here is fitted: Geant4 output is a reference only.
"""

import csv
import json
import pathlib
import subprocess
import sys

ROOT = pathlib.Path(__file__).resolve().parent.parent
NIST = ROOT / "validation/benchmarks/g_shielding_narrow_beam/nist_mu_rho.csv"
OUT = ROOT / "validation/benchmarks/h_shielding_build_up/g4_runs.json"
RAW_REL = "target/bench_h"
RAW = ROOT / RAW_REL
OUT_R2 = RAW / "g4_runs_r2.json"


def to_wsl(path: pathlib.Path) -> str:
    """C:\\x\\y -> /mnt/c/x/y (same mapping as df_core::wsl::win_path_to_wsl)."""
    p = str(path).removeprefix("\\\\?\\").replace("\\", "/")
    if len(p) > 1 and p[1] == ":":
        p = f"/mnt/{p[0].lower()}{p[2:]}"
    return p


# Derived from this script's location: the worktree that holds the script, never a sibling folder.
WSL_ROOT = to_wsl(ROOT)

# name in nist csv -> (Geant4 NIST material, Geant4 density g/cm3)
MATERIALS = {
    "Pb": ("G4_Pb", 11.35),
    "W": ("G4_W", 19.3),
    "Fe": ("G4_Fe", 7.874),
    "Al": ("G4_Al", 2.699),
    "Water": ("G4_WATER", 1.0),
}
ENERGIES_MEV = [0.5, 1.0, 2.0]
DEPTHS_MFP = [1, 2, 4, 7]
SLAB_EVENTS = 300_000
SPHERE_EVENTS = 2_000_000
SEED = 20261208

CACHED_ONLY = "--cached-only" in sys.argv


def nist_mu_rho(material: str, e_kev: float) -> float:
    with NIST.open(encoding="utf-8") as fh:
        rows = [r for r in csv.reader(line for line in fh if not line.startswith("#"))]
    for r in rows[1:]:
        if r[0] == material and abs(float(r[2]) - e_kev) < 1e-6:
            return float(r[3])
    raise KeyError(f"{material} {e_kev} keV not on the NIST grid")


def run(args: list[str], out_name: str, physics: str = "option4") -> dict | None:
    out_path = ROOT / out_name
    kv = dict(a.split("=", 1) for a in args)
    if out_path.exists():
        # Reuse a finished run with identical settings (the binary writes the file only at the end).
        prev = json.loads(out_path.read_text(encoding="utf-8"))
        if (prev.get("events") == int(kv["events"]) and prev.get("seed") == int(kv["seed"])
                and prev.get("physics", "option4").startswith(physics)):
            return prev
    if CACHED_ONLY:
        return None
    full = args + [f"physics={physics}", f"out={out_name}"]
    cmd = (
        "source /usr/local/bin/geant4.sh >/dev/null 2>&1; "
        f"cd '{WSL_ROOT}' && runners/g4-runner/build/df-g4-bench-buildup "
        + " ".join(full)
        + " >/dev/null"
    )
    subprocess.run(["wsl", "-d", "Ubuntu", "--", "bash", "-lc", cmd], check=True)
    return json.loads(out_path.read_text(encoding="utf-8"))


def run_case(mat: str, e: float, physics: str, slab_n: int, sphere_n: int, with_sphere: bool) -> dict | None:
    g4mat, rho = MATERIALS[mat]
    mu = nist_mu_rho(mat, e * 1000.0) * rho
    depths_cm = [d / mu for d in DEPTHS_MFP]
    tag = f"{mat}_{int(e * 1000)}keV" + ("" if physics == "option4" else f"_{physics}")
    slab = [
        run([
            "mode=slab", f"material={g4mat}", f"energy_mev={e}", f"thickness_cm={d_cm:.6f}",
            f"events={slab_n}", f"seed={SEED}",
        ], f"{RAW_REL}/slab_{tag}_{d_mfp}mfp.json", physics)
        for d_mfp, d_cm in zip(DEPTHS_MFP, depths_cm)
    ]
    sphere = None
    if with_sphere:
        radius = depths_cm[-1] + 5.0 / mu
        sphere = run([
            "mode=sphere", f"material={g4mat}", f"energy_mev={e}", f"radius_cm={radius:.6f}",
            "radii_cm=" + ",".join(f"{d:.6f}" for d in depths_cm),
            f"events={sphere_n}", f"seed={SEED}",
        ], f"{RAW_REL}/sphere_{tag}.json", physics)
    if any(x is None for x in slab) or (with_sphere and sphere is None):
        return None
    out = {
        "material": mat, "energy_mev": e, "physics": physics, "mu_nist_per_cm": mu,
        "depths_mfp": DEPTHS_MFP, "slab": slab,
    }
    if sphere is not None:
        out["sphere"] = sphere
    print(tag, "done", flush=True)
    return out


def main() -> None:
    quick = "--quick" in sys.argv
    r2 = "--r2" in sys.argv
    slab_n = 20_000 if quick else SLAB_EVENTS
    sphere_n = 20_000 if quick else SPHERE_EVENTS
    RAW.mkdir(parents=True, exist_ok=True)
    if r2:
        cases = [("Pb", 2.0, p, False) for p in ("option4", "option3", "livermore")]
        cases += [("Water", e, "option4", True) for e in ENERGIES_MEV]
        out_path, gen = OUT_R2, "tools/bench_h_build_up.py --r2"
    else:
        cases = [(m, e, "option4", True) for m in MATERIALS for e in ENERGIES_MEV]
        out_path, gen = OUT, "tools/bench_h_build_up.py"
    results, missing = [], []
    for mat, e, physics, with_sphere in cases:
        r = run_case(mat, e, physics, slab_n, sphere_n, with_sphere)
        if r is None:
            missing.append(f"{mat}_{e}_{physics}")
        else:
            results.append(r)
    out_path.write_text(json.dumps({
        "generator": gen,
        "binary": "runners/g4-runner/build/df-g4-bench-buildup (src/bench_buildup.cpp)",
        "geant4": "11.2.2",
        "quick": quick,
        "missing_cases": missing,
        "runs": results,
    }, indent=1) + "\n", encoding="utf-8", newline="\n")


if __name__ == "__main__":
    main()
