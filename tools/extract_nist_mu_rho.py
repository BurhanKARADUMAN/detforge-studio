"""Extract mu/rho from NIST SRD 126 HTML pages into a reference CSV.

Usage: py tools/extract_nist_mu_rho.py calibration/cache/nist_xraymasscoef \
           validation/benchmarks/g_shielding_narrow_beam/nist_mu_rho.csv

Pages: https://physics.nist.gov/PhysRefData/XrayMassCoef/ElemTab/z{Z}.html and
ComTab/{water,concrete}.html. Rows with an edge label (K, L1, ...) are the value just
above the edge; the row before is just below. Only 0.06-3 MeV rows are kept.
"""

import hashlib
import pathlib
import re
import sys

PAGES = {
    "Pb": "z82.html",
    "W": "z74.html",
    "Cu": "z29.html",
    "Fe": "z26.html",
    "Al": "z13.html",
    "Water": "water.html",
    "Concrete": "concrete.html",
}
ROW = re.compile(r"^\s*(?:([A-Z][0-9]?)\s+)?(\d\.\d+E[+-]\d+)\s+(\d\.\d+E[+-]\d+)\s+(\d\.\d+E[+-]\d+)\s*$")


def main() -> None:
    src = pathlib.Path(sys.argv[1])
    out = pathlib.Path(sys.argv[2])
    lines = [
        "# NIST SRD 126 (Hubbell & Seltzer) mu/rho, total with coherent scattering",
        "# https://physics.nist.gov/PhysRefData/XrayMassCoef/ (public domain)",
    ]
    rows = []
    for mat, page in PAGES.items():
        raw = (src / page).read_bytes()
        lines.append(f"# {mat}: {page} sha256={hashlib.sha256(raw).hexdigest()}")
        # Some pages (water) use an HTML <TABLE> instead of <PRE>: one <TR> per row.
        text = raw.decode("latin-1")
        text = re.sub(r"(?i)<TR[^>]*>", "\n", text)
        text = re.sub(r"(?i)</TD>", "  ", text)
        text = re.sub(r"<[^>]*>", "", text)
        n_before = len(rows)
        for line in text.splitlines():
            m = ROW.match(line)
            if not m:
                continue
            e_mev = float(m.group(2))
            if 0.06 - 1e-9 <= e_mev <= 3.0 + 1e-9:
                rows.append(f"{mat},{m.group(1) or ''},{e_mev * 1000.0:.4f},{m.group(3)}")
        if len(rows) == n_before:
            sys.exit(f"no 0.06-3 MeV rows parsed for {mat} ({page})")
    lines.append("material,edge,energy_kev,mu_rho_cm2_g")
    lines.extend(rows)
    out.write_text("\n".join(lines) + "\n", encoding="utf-8", newline="\n")
    print(f"{len(rows)} rows -> {out}")


if __name__ == "__main__":
    main()
