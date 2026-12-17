"""Geant4 (LOD-1) reference for the LOD-0 source models: point, disk, beam; nuclide lines.

    py -I tools/validation/g4_source_reference.py     (repo root; needs the WSL Geant4 runner)

Writes validation/g4_lyso_sources_reference.csv. Percentages are per simulated primary (isotropic
sources emit only into the cone towards the crystal). Full energy: deposit within 3 keV below any
gamma line. Seed 5151, 60000 events per point. LOD-0 is never consulted here.
"""
import csv
import json
import os
import subprocess
import sys
import tempfile

EVENTS = 60000
SEED = 5151
LINES = {"cs137": [661.657], "na22": [511.0, 1274.537], "co60": [1173.228, 1332.492]}
BOX = {"kind": "box", "x_mm": "3.0", "y_mm": "3.0", "z_mm": "20.0"}
HEX = {"kind": "hex-prism", "across_flats_mm": "3.0", "length_mm": "20.0"}
POINTS = [
    # (id, crystal, source geometry, nuclide or energy)
    ("point_d10_cs137_box", BOX, {"kind": "point", "distance_mm": 10.0}, "cs137"),
    ("disk_r5_d20_na22_box", BOX, {"kind": "disk", "radius_mm": 5.0, "distance_mm": 20.0}, "na22"),
    ("beam_r1_co60_box", BOX, {"kind": "beam", "radius_mm": 1.0}, "co60"),
    ("point_d50_511_hex", HEX, {"kind": "point", "distance_mm": 50.0}, 511.0),
]


def main():
    base = json.load(open("examples/lyso_sipm_tia.dfproj.json", encoding="utf-8"))
    rows = []
    with tempfile.TemporaryDirectory(dir="cache") as tmp:
        for pid, crystal, geom, src in POINTS:
            p = json.loads(json.dumps(base))
            p["geometry"][0]["shape"] = crystal
            p["source"].update({"events": EVENTS, "seed": SEED, "geometry": geom})
            if isinstance(src, str):
                p["source"]["nuclide"] = src
                lines = LINES[src]
            else:
                p["parameters"]["E_gamma"]["expr"] = str(src)
                lines = [src]
            path = os.path.join(tmp, f"{pid}.json")
            json.dump(p, open(path, "w", encoding="utf-8"))
            out = subprocess.run(
                ["cargo", "run", "-q", "--release", "-p", "df-cli", "--", "run", path,
                 "--lod", "1", "--spice", "behavioral", "--archive"],
                capture_output=True, text=True, check=True).stdout
            run_dir = [l.split(": ", 1)[1].strip() for l in out.splitlines() if l.startswith("Run archive: ")][-1]
            rep = json.load(open(os.path.join(run_dir, "report.json"), encoding="utf-8"))
            if rep.get("resolved_lod") != "lod1":
                sys.exit(f"{pid}: LOD-1 did not run ({rep.get('resolved_lod')})")
            ev = [float(r["edep_kev"]) for r in csv.DictReader(open(os.path.join(run_dir, "events.csv")))]
            full = sum(1 for x in ev if any(e - 3.0 <= x <= e + 0.5 for e in lines))
            rows.append({"source_id": pid, "n_primaries": EVENTS,
                         "g4_interaction_pct": round(100 * len(ev) / EVENTS, 3),
                         "g4_full_pct": round(100 * full / EVENTS, 3)})
            print(rows[-1], flush=True)
    with open("validation/g4_lyso_sources_reference.csv", "w", newline="\n", encoding="utf-8") as f:
        w = csv.DictWriter(f, fieldnames=list(rows[0]))
        w.writeheader()
        w.writerows(rows)


if __name__ == "__main__":
    main()
