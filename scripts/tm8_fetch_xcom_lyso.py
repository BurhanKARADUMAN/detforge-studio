#!/usr/bin/env python3
"""TM.8: fetch NIST XCOM photon cross sections for LYSO:Ce at 511 keV (and a coarse grid).

Only physics.nist.gov is contacted (public-domain NIST SRD 8). The repo's LYSO tables
(library/scintillators/lyso_ce/tables/mu_*.csv) are Geant4 values, not XCOM; this script gets
the real XCOM numbers for the gamma interaction depth model. Output (small, derived, with
provenance): validation/tm8/xcom_lyso.json. Re-run with:  python scripts/tm8_fetch_xcom_lyso.py
"""
import datetime
import hashlib
import importlib.util
import json
import os
import sys

HERE = os.path.dirname(os.path.abspath(__file__))
REPO = os.path.abspath(os.path.join(HERE, ".."))

spec = importlib.util.spec_from_file_location("fx", os.path.join(HERE, "fetch_xcom_semiconductors.py"))
fx = importlib.util.module_from_spec(spec)
spec.loader.exec_module(fx)

# Lu1.8Y0.2SiO5 mass fractions (same as library/scintillators/lyso_ce/component.json)
MAT = {
    "name": "LYSO",
    "kind": "mixture",
    "mixture": "Lu 0.7145\nY 0.0403\nSi 0.0637\nO 0.1815",
    "density_g_cm3": 7.1,
}


def main() -> int:
    url, html = fx.query_xcom(MAT, extra_energies_mev=[0.511])
    rows = fx.parse_xcom_html(html, min_rows=1, max_mev=20.0)
    row = min(rows, key=lambda r: abs(r[0] - 511.0))
    if abs(row[0] - 511.0) > 0.01:
        print("XCOM 511 keV satiri bulunamadi", file=sys.stderr)
        return 2
    e_kev, coh, incoh, pe, tot = row
    rho = MAT["density_g_cm3"]
    out = {
        "source": "NIST XCOM (Berger et al., NIST SRD 8), " + url,
        "license": "Public Domain (U.S. Government work)",
        "accessed_date": datetime.date.today().isoformat(),
        "material": "LYSO Lu1.8Y0.2SiO5 as mass-fraction mixture " + MAT["mixture"].replace("\n", "; "),
        "density_g_cm3": rho,
        "density_source": "library/scintillators/lyso_ce/component.json (7.1)",
        "energy_kev": e_kev,
        "mu_over_rho_cm2_g": {"coherent": coh, "incoherent": incoh, "photoelectric": pe, "total_with_coherent": tot},
        "mu_per_cm": {"coherent": coh * rho, "incoherent": incoh * rho, "photoelectric": pe * rho,
                      "total_with_coherent": tot * rho},
        "html_sha256": hashlib.sha256(html.encode("utf-8")).hexdigest(),
    }
    d = os.path.join(REPO, "validation", "tm8")
    os.makedirs(d, exist_ok=True)
    with open(os.path.join(d, "xcom_lyso.json"), "w", encoding="utf-8", newline="\n") as f:
        json.dump(out, f, indent=2)
    print(json.dumps(out["mu_per_cm"]))
    return 0


if __name__ == "__main__":
    sys.exit(main())
