"""Geant4 (LOD-1) reference for the LOD-0 mesh crystals: hexagonal prism and a tapered frustum.

    py -I tools/validation/g4_shape_reference.py     (repo root; needs the WSL Geant4 runner)

Writes examples/cad/frustum_lyso_3to2x15.stl (if missing) and validation/g4_lyso_shapes_reference.csv.
Same conventions as g4_lyso_3x3_reference.csv: pencil beam on the axis x = y = 0 along +z, gamma,
full-energy = deposit >= E - 3 keV. Seed 4242, 60000 events per point. LOD-0 is never consulted here.
"""
import csv
import json
import os
import struct
import subprocess
import sys
import tempfile

EVENTS = 60000
SEED = 4242
FRUSTUM = "examples/cad/frustum_lyso_3to2x15.stl"
POINTS = [
    # (id, shape, energy keV)
    ("hex_af3_l10", {"kind": "hex-prism", "across_flats_mm": "3.0", "length_mm": "10.0"}, 511),
    ("hex_af3_l20", {"kind": "hex-prism", "across_flats_mm": "3.0", "length_mm": "20.0"}, 511),
    ("hex_af3_l10", {"kind": "hex-prism", "across_flats_mm": "3.0", "length_mm": "10.0"}, 662),
    ("hex_af3_l20", {"kind": "hex-prism", "across_flats_mm": "3.0", "length_mm": "20.0"}, 662),
    ("frustum_3to2_l15", {"kind": "external-cad", "format": "stl", "path": FRUSTUM, "unit": "mm"}, 511),
    ("frustum_3to2_l15", {"kind": "external-cad", "format": "stl", "path": FRUSTUM, "unit": "mm"}, 662),
]


def write_frustum(path):
    """Square frustum: 3x3 mm at z = -7.5 (beam side), 2x2 mm at z = +7.5 (readout side)."""
    lo, hi, h = 1.5, 1.0, 7.5
    b = [(-lo, -lo, -h), (lo, -lo, -h), (lo, lo, -h), (-lo, lo, -h)]
    t = [(-hi, -hi, h), (hi, -hi, h), (hi, hi, h), (-hi, hi, h)]
    quads = [(b[0], b[3], b[2], b[1]), (t[0], t[1], t[2], t[3])]
    quads += [(b[i], b[(i + 1) % 4], t[(i + 1) % 4], t[i]) for i in range(4)]
    tris = [tri for q in quads for tri in ((q[0], q[1], q[2]), (q[0], q[2], q[3]))]
    with open(path, "wb") as f:
        f.write(b"DetForge frustum LYSO 3x3 -> 2x2 x 15 mm".ljust(80, b" "))
        f.write(struct.pack("<I", len(tris)))
        for tri in tris:
            f.write(struct.pack("<3f", 0, 0, 0))
            for v in tri:
                f.write(struct.pack("<3f", *v))
            f.write(b"\0\0")


def main():
    if not os.path.exists(FRUSTUM):
        write_frustum(FRUSTUM)
    base = json.load(open("examples/lyso_sipm_tia.dfproj.json", encoding="utf-8"))
    rows = []
    with tempfile.TemporaryDirectory(dir="cache") as tmp:
        for pid, shape, e in POINTS:
            p = json.loads(json.dumps(base))
            p["geometry"][0]["shape"] = shape
            p["parameters"]["E_gamma"]["expr"] = str(e)
            p["source"]["events"] = EVENTS
            p["source"]["seed"] = SEED
            path = os.path.join(tmp, f"{pid}_{e}.json")
            json.dump(p, open(path, "w", encoding="utf-8"))
            out = subprocess.run(
                ["cargo", "run", "-q", "--release", "-p", "df-cli", "--", "run", path,
                 "--lod", "1", "--spice", "behavioral", "--archive"],
                capture_output=True, text=True, check=True).stdout
            run_dir = [l.split(": ", 1)[1].strip() for l in out.splitlines() if l.startswith("Run archive: ")][-1]
            rep = json.load(open(os.path.join(run_dir, "report.json"), encoding="utf-8"))
            if rep.get("resolved_lod") != "lod1":
                sys.exit(f"{pid} {e}: LOD-1 did not run ({rep.get('resolved_lod')})")
            ev = [float(r["edep_kev"]) for r in csv.DictReader(open(os.path.join(run_dir, "events.csv")))]
            full = sum(1 for x in ev if x >= e - 3.0)
            rows.append({"shape_id": pid, "E_keV": e, "n_primaries": EVENTS,
                         "g4_interaction_pct": round(100 * len(ev) / EVENTS, 3),
                         "g4_full_pct": round(100 * full / EVENTS, 3)})
            print(rows[-1], flush=True)
    with open("validation/g4_lyso_shapes_reference.csv", "w", newline="\n", encoding="utf-8") as f:
        w = csv.DictWriter(f, fieldnames=list(rows[0]))
        w.writeheader()
        w.writerows(rows)


if __name__ == "__main__":
    main()
