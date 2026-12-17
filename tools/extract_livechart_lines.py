"""Extract ENSDF gamma and X-ray lines from IAEA LiveChart CSVs into the benchmark j reference.

Usage (repo root): py tools/extract_livechart_lines.py calibration/cache/livechart \
                       validation/benchmarks/j_line_library_ensdf/lines_ensdf.csv

Input files <nuc>_g.csv and <nuc>_x.csv come from
https://nds.iaea.org/relnsd/v1/data?fields=decay_rads&nuclides=<nuc>&rad_types=g|x
Rules:
- only the ground-state parent (p_energy == 0); isomers such as 133mBa are dropped;
- X-ray rows are taken from the x file and also appear in the g file, so g rows whose
  (energy, intensity) is in the x file are dropped;
- exact duplicate rows (LiveChart lists some K-beta lines twice, as KB and KpB1) are kept once;
- intensities are converted from % to photons per decay.
"""

import csv
import hashlib
import pathlib
import sys

NUCLIDES = {
    "137cs": "Cs-137",
    "60co": "Co-60",
    "22na": "Na-22",
    "241am": "Am-241",
    "133ba": "Ba-133",
    "57co": "Co-57",
    "40k": "K-40",
}


def read(path: pathlib.Path) -> list[dict]:
    with path.open(encoding="utf-8", newline="") as fh:
        return list(csv.DictReader(fh))


def ground(row: dict) -> bool:
    return float(row.get("p_energy") or 0.0) == 0.0


def main() -> None:
    src = pathlib.Path(sys.argv[1])
    out = pathlib.Path(sys.argv[2])
    header = [
        "# ENSDF decay radiation via IAEA LiveChart API (https://nds.iaea.org/relnsd/v1/), ground-state parents only",
        "# intensity in photons per decay; kind g = gamma or annihilation, x = X-ray (shell from LiveChart)",
    ]
    rows = []
    for key, name in NUCLIDES.items():
        g_path, x_path = src / f"{key}_g.csv", src / f"{key}_x.csv"
        g_rows, x_rows = read(g_path), read(x_path)
        meta = next((r for r in g_rows if ground(r)), {})
        header.append(
            f"# {name}: {g_path.name} sha256={hashlib.sha256(g_path.read_bytes()).hexdigest()} "
            f"{x_path.name} sha256={hashlib.sha256(x_path.read_bytes()).hexdigest()} "
            f"ENSDF cut-off {meta.get('ensdf_publication_cut-off', '?')}, "
            f"{' '.join(meta.get('ensdf_authors', '?').split())}, extracted {meta.get('Extraction_date', '?')}"
        )
        seen = set()
        x_keys = set()
        for r in x_rows:
            if not ground(r) or not r["intensity"]:
                continue
            k = (r["energy"], r["intensity"])
            x_keys.add(k)
            if k in seen:
                continue
            seen.add(k)
            rows.append([name, "x", r["energy"], r["unc_en"], float(r["intensity"]) / 100.0,
                         float(r["unc_i"] or 0.0) / 100.0, r["shell"]])
        for r in g_rows:
            if not ground(r) or not r["intensity"]:
                continue
            k = (r["energy"], r["intensity"])
            if k in x_keys or k in seen:
                continue
            seen.add(k)
            rows.append([name, "g", r["energy"], r["unc_en"], float(r["intensity"]) / 100.0,
                         float(r["unc_i"] or 0.0) / 100.0, ""])
    lines = header + ["nuclide,kind,energy_kev,unc_energy_kev,intensity,unc_intensity,shell"]
    lines += [",".join(str(v) for v in r) for r in rows]
    out.write_text("\n".join(lines) + "\n", encoding="utf-8", newline="\n")
    print(f"{len(rows)} rows -> {out}")


if __name__ == "__main__":
    main()
