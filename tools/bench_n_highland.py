"""Benchmark n (validation/benchmarks/n_highland_mcs_g4): run the Geant4 MCS bench over the matrix.

Usage (repo root): py tools/bench_n_highland.py [--events N]
Runs runners/g4-runner/build/df-g4-bench-mcs inside WSL, one point at a time (low memory), and writes
validation/benchmarks/n_highland_mcs_g4/g4_runs.json. Points already present with the same events and
seed are reused. The judgement is in `cargo test -p df-coinc-engine highland_matches_geant4`.
"""

import argparse
import json
import os
import pathlib
import subprocess

ROOT = pathlib.Path(__file__).resolve().parents[1]
OUT = ROOT / "validation/benchmarks/n_highland_mcs_g4/g4_runs.json"
BIN = os.environ.get("DF_G4_BENCH_MCS", "runners/g4-runner/build/df-g4-bench-mcs")
# engine table (df_coinc_engine::TomographyMaterial): X0 [g/cm2], density [g/cm3]
MATERIALS = {
    "Pb": ("G4_Pb", 6.37, 11.35),
    "W": ("G4_W", 6.76, 19.30),
    "Fe": ("G4_Fe", 13.84, 7.874),
    "Al": ("G4_Al", 24.01, 2.699),
    "Concrete": ("G4_CONCRETE", 26.57, 2.30),
}
X_OVER_X0 = [0.01, 0.1, 1.0, 10.0]
P_MEV = [1000.0, 3000.0, 10000.0]
SEED = 4242


def main() -> None:
    ap = argparse.ArgumentParser()
    ap.add_argument("--events", type=int, default=20000)
    args = ap.parse_args()
    old = {}
    if OUT.exists():
        for r in json.loads(OUT.read_text(encoding="utf-8"))["runs"]:
            old[(r["engine_material"], r["x_over_x0"], r["p_mev"], r["events"], r["seed"])] = r
    runs = []
    for name, (g4name, x0, rho) in MATERIALS.items():
        for xr in X_OVER_X0:
            for p in P_MEV:
                key = (name, xr, p, args.events, SEED)
                if key in old:
                    runs.append(old[key])
                    continue
                t_cm = xr * x0 / rho
                tmp = f"/tmp/df_mcs_{name}_{xr}_{int(p)}.json"
                cmd = (
                    "source /usr/local/bin/geant4.sh >/dev/null 2>&1; "
                    f"{BIN} material={g4name} p_mev={p} thickness_cm={t_cm:.10g} "
                    f"events={args.events} seed={SEED} out={tmp} >/dev/null 2>&1 && cat {tmp} && rm -f {tmp}"
                )
                res = subprocess.run(["wsl.exe", "-e", "bash", "-lc", cmd], capture_output=True, text=True)
                if res.returncode != 0:
                    raise SystemExit(f"{name} {xr} {p}: exit {res.returncode}")
                r = json.loads(res.stdout)
                r.update({"engine_material": name, "x_over_x0": xr, "thickness_mm": t_cm * 10.0})
                runs.append(r)
                print(f"{name:9s} x/X0={xr:<5} p={p:7.0f}  theta0={r['theta0_rms98_rad']*1e3:.4f} mrad")
    doc = {
        "program": "runners/g4-runner/src/bench_mcs.cpp (df-g4-bench-mcs), Geant4 11.2.2",
        "events_per_point": args.events,
        "seed": SEED,
        "runs": runs,
    }
    OUT.write_text(json.dumps(doc, indent=1) + "\n", encoding="utf-8", newline="\n")
    print(f"{len(runs)} points -> {OUT}")


if __name__ == "__main__":
    main()
