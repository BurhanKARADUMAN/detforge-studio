"""KS.3: open the KS.1 seal and compare locked predictions with measured values.

Reads only: KOR_SINAMA_MUHUR.json, predictions_ks1.json (this directory).
Predictions, intervals, model and criteria are never modified. Writes comparison_ks1.json.
TM.12 note: the keys `measured` / `L1_measured` of the light transfer are misnomers. L2 = 0.66 is
a Geant4 result of the authors, the origin of L1 = 0.73 is unclear; K3 is therefore not a check
against a measurement. The keys and the recorded output stay as they were.
Usage: python validation/ks1/compare_ks1.py
"""
import hashlib
import json
import re
from pathlib import Path

HERE = Path(__file__).resolve().parent
SEAL_SHA = "c9fd3dbb3aeeabda21041febd8683bfce999462e67c94fce5659f752b2983fd7"
P1_P8 = ["P1", "P2", "P3", "P4", "P5", "P6", "P7", "P8"]


def sha256(p):
    return hashlib.sha256(Path(p).read_bytes()).hexdigest()


def measured_md_pred_sha():
    txt = (HERE.parent / "MEASURED_R3.md").read_text(encoding="utf-8")
    m = re.search(r"SHA-256 \(predictions_ks1\.json\): `([0-9a-f]{64})`", txt)
    return m.group(1) if m else None


def ranks(v):
    order = sorted(range(len(v)), key=lambda i: v[i])
    r = [0.0] * len(v)
    i = 0
    while i < len(order):
        j = i
        while j + 1 < len(order) and v[order[j + 1]] == v[order[i]]:
            j += 1
        for k in range(i, j + 1):
            r[order[k]] = (i + j) / 2 + 1
        i = j + 1
    return r


def spearman(a, b):
    ra, rb = ranks(a), ranks(b)
    n = len(a)
    ma, mb = sum(ra) / n, sum(rb) / n
    cov = sum((x - ma) * (y - mb) for x, y in zip(ra, rb))
    va = sum((x - ma) ** 2 for x in ra)
    vb = sum((y - mb) ** 2 for y in rb)
    return cov / (va * vb) ** 0.5


def median(v):
    s = sorted(v)
    n = len(s)
    return s[n // 2] if n % 2 else (s[n // 2 - 1] + s[n // 2]) / 2


def compare():
    assert sha256(HERE / "KOR_SINAMA_MUHUR.json") == SEAL_SHA, "seal hash mismatch"
    seal = json.loads((HERE / "KOR_SINAMA_MUHUR.json").read_text(encoding="utf-8"))
    pred = json.loads((HERE / "predictions_ks1.json").read_text(encoding="utf-8"))
    assert pred["sealed_answer_sha256"] == SEAL_SHA
    meas = {k: v[0] for k, v in seal["ctr_fwhm_ps"].items()}
    meas_err = {k: v[1] for k, v in seal["ctr_fwhm_ps"].items()}
    pts = []
    for p in pred["ctr_predictions"]:
        i = p["id"]
        c, m = p["ctr_fwhm_ps_centre"], meas[i]
        lo, hi = p["p68"]
        pts.append({
            "id": i, "pred_centre_ps": c, "measured_ps": m, "measured_err_ps": meas_err[i],
            "rel_dev": (c - m) / m, "abs_rel_dev": abs(c - m) / m,
            "p68": [lo, hi], "in_p68": lo <= m <= hi,
            "p95": p["p95"], "in_p95": p["p95"][0] <= m <= p["p95"][1],
        })
    assert len(pts) == 11
    absdev = [x["abs_rel_dev"] for x in pts]
    med = median(absdev)
    n25 = sum(a <= 0.25 for a in absdev)
    k1 = med <= 0.15 and n25 >= 9
    p18 = [x for x in pts if x["id"] in P1_P8]
    rho = spearman([x["pred_centre_ps"] for x in p18], [x["measured_ps"] for x in p18])
    k2 = rho >= 0.7
    l1 = next(t for t in pred["transfer_predictions"] if t["id"] == "L1")
    l1_dev = abs(l1["lte_centre"] - seal["lte"]["L1"]) / seal["lte"]["L1"]
    k3 = l1_dev <= 0.15
    ncov = sum(x["in_p68"] for x in pts)
    k4 = 5 <= ncov <= 10
    transfer = []
    for t in pred["transfer_predictions"]:
        m = seal["lte"][t["id"]]
        transfer.append({"id": t["id"], "pred_centre": t["lte_centre"], "measured": m,
                         "rel_dev": (t["lte_centre"] - m) / m,
                         "p68": t["p68"], "in_p68": t["p68"][0] <= m <= t["p68"][1]})

    def ps(b):
        return "PASS" if b else "FAIL"

    return {
        "task": "KS.3", "step": "2 (seal opened)", "seal_sha256": SEAL_SHA,
        "predictions_sha256": sha256(HERE / "predictions_ks1.json"),
        "source": seal["kaynak"],
        "note": "Predictions, intervals, model and criteria unchanged. Comparison uses the forecast centre.",
        "points": pts, "transfer": transfer,
        "K1": {"status": ps(k1), "median_abs_rel_dev": med, "limit_median": 0.15,
               "n_within_25pct": n25, "min_n_within_25pct": 9},
        "K2": {"status": ps(k2), "spearman_P1_P8": rho, "limit": 0.7},
        "K3": {"status": ps(k3), "L1_pred": l1["lte_centre"], "L1_measured": seal["lte"]["L1"],
               "abs_rel_dev": l1_dev, "limit": 0.15},
        "K4": {"status": ps(k4), "n_covered_p68": ncov, "allowed_range": [5, 10]},
        "overall": ps(k1 and k2 and k3 and k4),
    }


if __name__ == "__main__":
    r = compare()
    (HERE / "comparison_ks1.json").write_text(
        json.dumps(r, indent=2, sort_keys=True) + "\n", encoding="utf-8")
    print(r["overall"], {k: r[k]["status"] for k in ("K1", "K2", "K3", "K4")})
