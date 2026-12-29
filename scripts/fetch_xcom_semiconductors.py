#!/usr/bin/env python3
"""Fetch official NIST XCOM photon cross-section tables for semiconductor detectors.

Queries the NIST XCOM web database (Berger et al., NIST Standard Reference
Database 8; public domain U.S. government data) for Si, Ge (HPGe), GaAs, CdTe,
and CZT (Cd0.9Zn0.1Te) over 1 keV .. 10 MeV, preserving exact absorption edges
(duplicate energies for below/above edge), and writes:
  - library/semiconductors/<id>/tables/xcom_raw.txt
  - library/semiconductors/<id>/tables/mu_total_per_cm.csv
  - library/semiconductors/<id>/tables/mu_pe_per_cm.csv
  - library/semiconductors/<id>/tables/mu_compton_per_cm.csv
  - library/semiconductors/<id>/tables/mu_rayleigh_per_cm.csv
  - library/semiconductors/PROVENANCE.json (URLs, dates, sizes, SHA-256)
"""

import datetime
import hashlib
import json
import os
import re
import sys
import urllib.parse
import urllib.request

XCOM_URL = "https://physics.nist.gov/cgi-bin/Xcom/xcom3_2"
XCOM_ELEM_URL = "https://physics.nist.gov/cgi-bin/Xcom/xcom3_1"

# Independent 6-point verification energies (keV) fetched in a SEPARATE NIST query
# (NOT inserted into the standard XCOM grid tables, so interpolation accuracy is tested honestly)
REF_ENERGIES_MEV = [0.0595, 0.122, 0.356, 0.511, 0.6617, 1.332]

# Material definitions with authoritative density sources (PDG 2024 / NIST)
MATERIALS = [
    {
        "id": "si",
        "name": "Silicon",
        "kind": "element",
        "Z": 14,
        "density_g_cm3": 2.3290,
        "density_source": "PDG 2024 Atomic & Nuclear Properties (Si, Z=14): 2.329 g/cm^3",
    },
    {
        "id": "hpge",
        "name": "Germanium",
        "kind": "element",
        "Z": 32,
        "density_g_cm3": 5.3230,
        "density_source": "PDG 2024 Atomic & Nuclear Properties (Ge, Z=32): 5.323 g/cm^3",
    },
    {
        "id": "gaas",
        "name": "GalliumArsenide",
        "kind": "compound",
        "formula": "GaAs",
        "density_g_cm3": 5.3176,
        "density_source": "CRC / NIST GaAs (zinc-blende, 300 K): 5.3176 g/cm^3",
    },
    {
        "id": "cdte",
        "name": "CadmiumTelluride",
        "kind": "compound",
        "formula": "CdTe",
        "density_g_cm3": 5.850,
        "density_source": "NIST X-Ray Mass Attenuation Coefficients (Cadmium Telluride, pml.nist.gov) & PDG 2024: 5.85 g/cm^3",
    },
    {
        "id": "czt",
        "name": "CadmiumZincTelluride",
        "kind": "mixture",
        # Exact PDG 2024 mass fractions for Cd0.9Zn0.1Te:
        # https://pdg.lbl.gov/2024/AtomicNuclearProperties/HTML/cadmium_zinc_telluride.html
        "mixture": "Zn 0.033879\nCd 0.421528\nTe 0.544593",
        "density_g_cm3": 5.760,
        "density_source": "PDG 2024 Atomic & Nuclear Properties (cadmium_zinc_telluride, Cd0.9Zn0.1Te): 5.760 g/cm^3",
    },
]


def query_xcom(mat: dict, extra_energies_mev: list[float] | None = None) -> tuple[str, str]:
    if mat["kind"] == "element":
        url = XCOM_ELEM_URL
        fields = {"ZNum": str(mat["Z"]), "ZSym": ""}
    elif mat["kind"] == "compound":
        url = XCOM_URL
        fields = {"Formula": mat["formula"]}
    else:
        url = "https://physics.nist.gov/cgi-bin/Xcom/xcom3_3"
        fields = {"Formulae": mat["mixture"]}

    fields.update(
        {
            "Name": mat["name"],
            "Graph0": "on",
            "WindowXmin": "0.001",
            "WindowXmax": "100000",
            "ResizeFlag": "on",
            "OutOpt": "PIC",
        }
    )
    if extra_energies_mev:
        fields["NumAdd"] = "1"
        fields["Energies"] = "\n".join(f"{e:.6g}" for e in extra_energies_mev)
    else:
        fields["Output"] = "on"

    data = urllib.parse.urlencode(fields).encode("utf-8")
    req = urllib.request.Request(
        url,
        data=data,
        headers={
            "User-Agent": "DetForgeStudio-XCOM-Fetch/1.0 (+https://github.com/BurhanKARADUMAN/detforge-studio)"
        },
    )
    with urllib.request.urlopen(req, timeout=45) as resp:
        html = resp.read().decode("utf-8", errors="replace")
    return url, html


def parse_xcom_html(html: str, min_rows: int = 20, max_mev: float = 20.0) -> list[tuple[float, float, float, float, float]]:
    """Return list of (E_keV, coherent_cm2g, incoherent_cm2g, pe_cm2g, total_with_coh_cm2g)."""
    rows = []
    num_re = re.compile(r"([+-]?\d+\.\d+E[+-]\d+)", re.IGNORECASE)
    for line in html.splitlines():
        clean = re.sub(r"<[^>]+>", " ", line).strip()
        nums = num_re.findall(clean)
        if len(nums) >= 8:
            vals = [float(x) for x in nums[:8]]
            e_mev = vals[0]
            if 0.0009 <= e_mev <= max_mev:
                rows.append((e_mev * 1000.0, vals[1], vals[2], vals[3], vals[6]))
    if len(rows) < min_rows:
        raise RuntimeError(f"Failed parsing XCOM table: only {len(rows)} rows found.\nSnippet:\n{html[:800]}")
    return rows


def main() -> int:
    repo = os.path.abspath(os.path.join(os.path.dirname(__file__), ".."))
    base_dir = os.path.join(repo, "library", "semiconductors")
    os.makedirs(base_dir, exist_ok=True)
    today = datetime.date.today().isoformat()
    provenance = {
        "source": "NIST XCOM: Photon Cross Sections Database (NIST Standard Reference Database 8)",
        "license": "Public Domain (U.S. Government work, NIST SRD 8)",
        "accessed_date": today,
        "materials": [],
    }

    for mat in MATERIALS:
        mid = mat["id"]
        rho = mat["density_g_cm3"]
        print(f"[FETCH] {mid} ({mat['name']}, rho={rho} g/cm^3)...")
        url, html = query_xcom(mat, extra_energies_mev=None)
        rows = parse_xcom_html(html, min_rows=20, max_mev=20.0)

        _, ref_html = query_xcom(mat, extra_energies_mev=REF_ENERGIES_MEV)
        ref_rows = parse_xcom_html(ref_html, min_rows=len(REF_ENERGIES_MEV), max_mev=20.0)

        tdir = os.path.join(base_dir, mid, "tables")
        os.makedirs(tdir, exist_ok=True)

        # Save clean parsed standard grid of exact NIST mass attenuation coefficients
        raw_lines = [
            f"# Source: {url} (NIST XCOM SRD 8, Public Domain, accessed {today})",
            f"# Material: {mat['name']} ({mid}), density = {rho:.4f} g/cm^3 ({mat['density_source']})",
            "energy_kev,mu_rayleigh_cm2_g,mu_compton_cm2_g,mu_pe_cm2_g,mu_total_with_coh_cm2_g",
        ]
        for e_kev, coh, incoh, pe, tot in rows:
            raw_lines.append(f"{e_kev:.6g},{coh:.6e},{incoh:.6e},{pe:.6e},{tot:.6e}")
        raw_text = "\n".join(raw_lines) + "\n"
        raw_path = os.path.join(tdir, "xcom_mass_attenuation.csv")
        with open(raw_path, "w", encoding="utf-8", newline="\n") as f:
            f.write(raw_text)

        # Save independent 6-energy reference table (exact XCOM evaluations)
        ref_lines = [
            f"# Independent NIST XCOM exact evaluations (accessed {today}, NOT part of standard grid)",
            f"# Material: {mat['name']} ({mid}), density = {rho:.4f} g/cm^3",
            "energy_kev,mu_rayleigh_cm2_g,mu_compton_cm2_g,mu_pe_cm2_g,mu_total_with_coh_cm2_g",
        ]
        for e_kev, coh, incoh, pe, tot in ref_rows:
            ref_lines.append(f"{e_kev:.6g},{coh:.6e},{incoh:.6e},{pe:.6e},{tot:.6e}")
        ref_text = "\n".join(ref_lines) + "\n"
        ref_path = os.path.join(tdir, "xcom_reference_6pt.csv")
        with open(ref_path, "w", encoding="utf-8", newline="\n") as f:
            f.write(ref_text)

        # Linear attenuation curves [1/cm] matching library/scintillators/*/tables/ schema
        def write_curve(fname: str, col_idx: int) -> dict:
            lines = ["energy_kev,mu_per_cm"]
            for row in rows:
                lines.append(f"{row[0]:.6g},{row[col_idx] * rho:.6e}")
            txt = "\n".join(lines) + "\n"
            p = os.path.join(tdir, fname)
            with open(p, "w", encoding="utf-8", newline="\n") as f:
                f.write(txt)
            return {
                "file": os.path.relpath(p, repo).replace("\\", "/"),
                "bytes": len(txt.encode("utf-8")),
                "sha256": hashlib.sha256(txt.encode("utf-8")).hexdigest(),
            }

        files = [
            {
                "file": os.path.relpath(raw_path, repo).replace("\\", "/"),
                "bytes": len(raw_text.encode("utf-8")),
                "sha256": hashlib.sha256(raw_text.encode("utf-8")).hexdigest(),
            },
            {
                "file": os.path.relpath(ref_path, repo).replace("\\", "/"),
                "bytes": len(ref_text.encode("utf-8")),
                "sha256": hashlib.sha256(ref_text.encode("utf-8")).hexdigest(),
            },
            write_curve("mu_rayleigh_per_cm.csv", 1),
            write_curve("mu_compton_per_cm.csv", 2),
            write_curve("mu_pe_per_cm.csv", 3),
            write_curve("mu_total_per_cm.csv", 4),
        ]

        spot = min(ref_rows, key=lambda r: abs(r[0] - 661.7))
        print(
            f"  [OK] {mid}: {len(rows)} std grid rows | exact @ {spot[0]:.1f} keV: "
            f"mu/rho={spot[4]:.5f} cm^2/g, mu_tot={spot[4]*rho:.4f} /cm "
            f"(pe={spot[3]*rho:.4f}, compt={spot[2]*rho:.4f})"
        )

        provenance["materials"].append(
            {
                "id": mid,
                "name": mat["name"],
                "url": url,
                "density_g_cm3": rho,
                "density_source": mat["density_source"],
                "standard_grid_rows": len(rows),
                "raw_response_sha256": hashlib.sha256(html.encode("utf-8")).hexdigest(),
                "raw_response_bytes": len(html.encode("utf-8")),
                "ref_response_sha256": hashlib.sha256(ref_html.encode("utf-8")).hexdigest(),
                "ref_response_bytes": len(ref_html.encode("utf-8")),
                "files": files,
            }
        )

    prov_path = os.path.join(base_dir, "PROVENANCE.json")
    with open(prov_path, "w", encoding="utf-8", newline="\n") as f:
        json.dump(provenance, f, indent=2)
        f.write("\n")
    print(f"[DONE] Wrote {prov_path}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
