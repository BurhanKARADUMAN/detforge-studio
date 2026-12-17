"""derive radiation-damage summaries from verified open datasets.

Sources (both license-verified, downloaded via fetch_allowed.py / ):
  #16 uhh_sipm_dcr_mip        ZFDM record 18553 (Garutti group, neutron-irradiated Hamamatsu M20)
  #24 epic_sipm_irradiation_dcr  Zenodo 14520936 (irradiated + 120C-annealed SiPM IV curves)

Every source file is SHA-256 checked against calibration/datasets/*/dataset.json
before extraction; a mismatch aborts the run. Outputs land in
calibration/derived/e7_radiation/ together with provenance.json.
"""
import hashlib
import json
import os
import re
import sys
import zipfile

sys.stdout.reconfigure(encoding="utf-8", errors="replace")

ROOT = os.path.abspath(os.path.join(os.path.dirname(__file__), "..", ".."))
CACHE16 = os.path.join(ROOT, "calibration", "cache", "uhh_sipm_dcr_mip")
CACHE24 = os.path.join(ROOT, "calibration", "cache", "epic_sipm_irradiation_dcr")
OUT = os.path.join(ROOT, "calibration", "derived", "e7_radiation")

# SHA-256 of the 12 small files downloaded on 2026-12-13 (MD5s matched the ZFDM
# record page; SHA-256 computed locally and recorded in dataset.json).
EXPECTED16 = {
    "Fig2a.csv": "b24ce2bbd4e82ec4d8abdb2aadda137135bf1090367a88c9c3af3a7f24325ae8",
    "Fig2b.csv": "d5541aa28d5fa819336c3cfd9d760148a23b29500a0bd3734dc225ea7084e9d1",
    "Fig3a.csv": "dc0974734f89029ddf0564fa76148a4c4549ee7e548b4fa28498d684f0976b79",
    "Fig3b.csv": "e08dceb67a415b2b76ad8110baf99f5e08cc53ef64e4bc0ed0cfdca6b286e174",
    "Fig4a.csv": "4cf81f26b815eae4bfdf7978319edd80adfea4ac4db38a1b5031fe2f439da38e",
    "Fig4b.csv": "7c47bcc01f7f213d437202e8e893c390fb093f91d2c83a81697df312974ee911",
    "Fig5a.csv": "cc85f49bc3fca3652f325847a19643be40f1adc79f7b6efb1eb8e01f7e81c421",
    "Fig5b.csv": "6917cd799db6b1bf51abf8675e057a32f4ae1b67d91f698b45bf2a2e5b0b7341",
    "9766_1_m20_LEDoff_2025-04-15_1.iv": "13d6712954344a8ee3043967576ac4660783df3d31cbeb9a0a314f03d17dd287",
    "9766_2_m20_LEDoff_2025-04-15_1.iv": "6353802b8ba10dcf4d91098b57bae563a88c31fb02366e6b40a1251747378778",
    "9766_5_m20_LEDoff_2025-04-29_1.iv": "c62e2a16fbaa76335666290f282eeab998c373c3cfe4b31fddf45ff6ffda90d9",
    "README.pdf": "a655bd24e305afc71cf6e59fd7c68d1c3f4e120e17268c8b05bce252e29b7401",
}

# README.pdf (ZFDM 18553) maps device unit -> neutron fluence (cm^-2).
FLUENCE = {"9766_1": 2e12, "9766_2": 1e13, "9766_5": 5e13}


def sha256_file(path):
    h = hashlib.sha256()
    with open(path, "rb") as fh:
        for chunk in iter(lambda: fh.read(1 << 20), b""):
            h.update(chunk)
    return h.hexdigest()


def verify_sources():
    """Check every cached source against its recorded SHA-256; return provenance list."""
    prov = []
    for name, want in sorted(EXPECTED16.items()):
        path = os.path.join(CACHE16, name)
        got = sha256_file(path)
        if got != want:
            raise SystemExit(f"SHA-256 mismatch for {name}: {got} != {want}")
        prov.append({
            "dataset": "uhh_sipm_dcr_mip",
            "file": name,
            "size_bytes": os.path.getsize(path),
            "sha256": got,
        })
    zip_path = os.path.join(CACHE24, "Data.zip")
    got = sha256_file(zip_path)
    want = "d14919ae74ec7c2ce5524dd01ab66d54d7ee28e860ecc9e3c6e4f1e48f94160f"
    if got != want:
        raise SystemExit(f"SHA-256 mismatch for epic Data.zip: {got} != {want}")
    prov.append({
        "dataset": "epic_sipm_irradiation_dcr",
        "file": "Data.zip",
        "size_bytes": os.path.getsize(zip_path),
        "sha256": got,
    })
    return prov


NUMERIC = re.compile(r"^-?\d")


def parse_iv(path):
    """Parse a Keithley .iv export: header key/value pairs, then BEGIN..END rows
    'bias [V],T[C],Current[Amp],Guard Current[Amp]' (tab separated)."""
    rows = []
    meta = {}
    lines = open(path, encoding="utf-8", errors="replace").read().splitlines()
    in_data = False
    for line in lines:
        s = line.strip()
        if s == "BEGIN":
            in_data = True
            continue
        if s == "END":
            break
        if in_data:
            parts = s.split("\t")
            if len(parts) >= 3 and NUMERIC.match(parts[0]):
                rows.append(tuple(float(p) for p in parts[:3]))
        elif s.startswith(":") and meta.get("_last") is None:
            meta["_last"] = s
        elif meta.get("_last") is not None:
            meta[meta["_last"][1:].strip()] = s
            meta["_last"] = None
    return meta, rows


def write_csv(path, header, rows):
    with open(path, "w", encoding="utf-8", newline="\n") as fh:
        fh.write(",".join(header) + "\n")
        for r in rows:
            fh.write(",".join(str(x) for x in r) + "\n")


def main():
    os.makedirs(OUT, exist_ok=True)
    prov = verify_sources()

    # --- #16 combined I-V curves with fluence labels -----------------------
    iv_rows = []
    for name in sorted(EXPECTED16):
        if not name.endswith(".iv"):
            continue
        unit = name.split("_")[0] + "_" + name.split("_")[1]
        flu = FLUENCE.get(unit, "")
        meta, rows = parse_iv(os.path.join(CACHE16, name))
        temp = meta.get("temperature [C]", "")
        for bias_v, t_c, current_a, *_ in rows:
            iv_rows.append((name, flu, temp if temp else t_c, bias_v, current_a))
    write_csv(os.path.join(OUT, "uhh18553_iv_curves.csv"),
              ["source_file", "fluence_eq_cm2", "temperature_c", "bias_v", "current_a"],
              iv_rows)

    # --- #16 figure CSVs passed through unchanged ---------------------------
    for fig in ("Fig2a", "Fig2b", "Fig3a", "Fig3b", "Fig4a", "Fig4b", "Fig5a", "Fig5b"):
        src = os.path.join(CACHE16, fig + ".csv")
        dst = os.path.join(OUT, "uhh18553_" + fig + ".csv")
        with open(src, "rb") as a, open(dst, "wb") as b:
            b.write(a.read())

    # --- #24 epic: per-file IV summary (group/device/annealing from path) ---
    epic_rows = []
    z = zipfile.ZipFile(os.path.join(CACHE24, "Data.zip"))
    anneal_re = re.compile(r"(\d+)C(\d+)hr")
    for name in sorted(z.namelist()):
        if not name.endswith(".txt") or name.endswith("/"):
            continue
        raw = z.read(name).decode("utf-8", errors="replace").strip()
        vals = [float(x) for x in raw.split(",") if x.strip()]
        if not vals:
            continue
        pts = len(vals) // 2
        first_v, first_i = vals[0], vals[1]
        last_v, last_i = vals[2 * (pts - 1)], vals[2 * (pts - 1) + 1]
        if "Nonirradiated" in name:
            group = "nonirradiated"
        elif "Post_Annealing" in name:
            group = "post_annealing"
        else:
            group = "irradiated"
        m = anneal_re.search(os.path.basename(name))
        anneal_c = int(m.group(1)) if m else ""
        anneal_h = int(m.group(2)) if m else ""
        device = os.path.basename(name).split("_UTC_")[0].split(".txt")[0]
        epic_rows.append((group, device, anneal_c, anneal_h, pts,
                          first_v, first_i, last_v, last_i))
    write_csv(os.path.join(OUT, "epic24_iv_summary.csv"),
              ["group", "device", "anneal_temp_c", "anneal_hours", "n_points",
               "v_first", "i_first_a", "v_last", "i_last_a"],
              epic_rows)

    # --- provenance ------------------------------------------------------
    provenance = {
        "generated": "2026-12-13",
        "task": "radiation damage open-data verification",
        "sources": prov,
        "notes": [
            "uhh18553_iv_curves.csv: Keithley .iv exports of unit 9766 (Hamamatsu M20), "
            "neutron fluences from README.pdf: 9766_1=2e12, 9766_2=1e13, 9766_5=5e13 cm^-2; "
            "T=-19.995 C (ColdChuck1), bias 0-46 V, 192 points.",
            "uhh18553_Fig*.csv: byte-identical copies of the ZFDM 18553 figure CSVs "
            "(LaTeX-math headers kept as-is).",
            "epic24_iv_summary.csv: one row per IV txt in epic Data.zip; fluence per device "
            "is NOT recorded in the archive -> left empty (UNRECORDED, not fabricated).",
        ],
    }
    with open(os.path.join(OUT, "provenance.json"), "w", encoding="utf-8") as fh:
        json.dump(provenance, fh, indent=1)

    print("derived files:")
    for f in sorted(os.listdir(OUT)):
        p = os.path.join(OUT, f)
        print(f"  {f}  {os.path.getsize(p)} B")
    print("epic rows:", len(epic_rows), " iv rows:", len(iv_rows))


if __name__ == "__main__":
    main()