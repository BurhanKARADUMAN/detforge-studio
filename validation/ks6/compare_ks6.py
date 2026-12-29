"""KS.7: open the KS.6 seal and compare the locked forecast with the measured values.

Reads only the three hash-pinned files in this directory; none of them is ever modified.
The post-lock diagnostics (post_lock_limits_ks6.json) are not read.
Writes comparison_ks6.json. Usage: python validation/ks6/compare_ks6.py
"""
import hashlib
import json
from pathlib import Path
from statistics import correlation, median

HERE = Path(__file__).resolve().parent
SEAL = "KOR_SINAMA_3_MUHUR.json"
PINNED = {
    SEAL: "1b68166c574d24c19db39aca3667e858f6e25c936f3230616a0eaa0851480588",
    "predictions_ks6.json": "fba8b276d050df870dda220f4668ca478a9514dacb503efbc80b2fcb80e73dcd",
    "criteria_ks6.json": "78a72ee02df60b6f00f6f558273eb763e1b5b144291e3c4a82ced0d6f7ed6547",
}
DEVICES = "ABCDE"
IDS = [d + "3" for d in DEVICES] + [d + "20" for d in DEVICES]
# Limits of criteria_ks6.json (there they are text; the file itself is pinned above).
K1_MEDIAN, K1_MAX, K2_RHO, K3_RATIO = 0.15, 0.25, 0.80, 0.15
K4_MIN_COVERED, K4_HALF_WIDTH = 8, 0.20


def sha256(p):
    return hashlib.sha256(Path(p).read_bytes()).hexdigest()


def load_pinned(name):
    if sha256(HERE / name) != PINNED[name]:
        raise ValueError(f"{name}: SHA-256 does not match the lock")
    return json.loads((HERE / name).read_text(encoding="utf-8"))


def status(ok):
    return "PASS" if ok else "FAIL"


def ranks(values):
    """Ranks from 1; ties share their mean rank."""
    return [sum(w < v for w in values) + (sum(w == v for w in values) + 1) / 2 for v in values]


def spearman(points):
    return correlation(ranks([p["pred_centre_ps"] for p in points]),
                       ranks([p["measured_ps"] for p in points]))


def order(points, key):
    return [p["id"] for p in sorted(points, key=lambda p: p[key])]


def cluster(points):
    """Order inside one crystal length. Reported only, enters no criterion."""
    return {"spearman": spearman(points),
            "predicted_order_fast_to_slow": order(points, "pred_centre_ps"),
            "measured_order_fast_to_slow": order(points, "measured_ps"),
            "measured_ps": {p["id"]: p["measured_ps"] for p in points}}


def judge(points):
    """K1-K4 from points with id, pred_centre_ps, measured_ps, p68, p95."""
    by = {p["id"]: p for p in points}
    if [p["id"] for p in points] != IDS:
        raise ValueError("the criteria are defined on exactly A3..E3, A20..E20")
    dev = [abs(p["pred_centre_ps"] - p["measured_ps"]) / p["measured_ps"] for p in points]
    med, worst, rho = median(dev), max(dev), spearman(points)
    ratios = {}
    for d in DEVICES:
        pred, meas = (by[d + "20"][k] / by[d + "3"][k] for k in ("pred_centre_ps", "measured_ps"))
        ratios[d] = {"predicted": pred, "measured": meas, "rel_dev": pred / meas - 1}
    half = {p["id"]: 0.5 * (p["p68"][1] - p["p68"][0]) / p["pred_centre_ps"] for p in points}
    covered = sum(p["p95"][0] <= p["measured_ps"] <= p["p95"][1] for p in points)
    k1 = med <= K1_MEDIAN and worst <= K1_MAX
    k2 = rho >= K2_RHO
    k3 = all(abs(r["rel_dev"]) <= K3_RATIO for r in ratios.values())
    k4 = covered >= K4_MIN_COVERED and all(h <= K4_HALF_WIDTH for h in half.values())
    return {
        "K1": {"status": status(k1), "median_abs_rel_dev": med, "limit_median": K1_MEDIAN,
               "max_abs_rel_dev": worst, "limit_max": K1_MAX},
        "K2": {"status": status(k2), "spearman": rho, "limit": K2_RHO,
               "note": "Weak test: 3 mm and 20 mm are two separate clusters. "
                       "Ties share their mean rank. within_cluster enters no criterion.",
               "within_cluster": {"3mm": cluster(points[:5]), "20mm": cluster(points[5:])}},
        "K3": {"status": status(k3), "ratio_20mm_over_3mm": ratios, "limit_abs_rel_dev": K3_RATIO,
               "failing": [d for d in DEVICES if abs(ratios[d]["rel_dev"]) > K3_RATIO]},
        "K4": {"status": status(k4), "n_covered_p95": covered, "min_covered_p95": K4_MIN_COVERED,
               "p68_half_width_over_centre": half, "limit_half_width": K4_HALF_WIDTH,
               "too_wide": [i for i in IDS if half[i] > K4_HALF_WIDTH]},
        "overall": status(k1 and k2 and k3 and k4),
    }


def compare():
    seal, pred = load_pinned(SEAL), load_pinned("predictions_ks6.json")
    crit = load_pinned("criteria_ks6.json")
    if not pred["sealed_answer_sha256"] == crit["sealed_answer_sha256"] == PINNED[SEAL]:
        raise ValueError("the forecast or the criteria were locked against another seal")
    points = []
    for p in pred["ctr_predictions"]:
        c, m = p["ctr_fwhm_ps_centre"], seal["ctr_ps"][p["id"]]
        points.append({
            "id": p["id"], "device": p["device"], "sipm": p["sipm"], "geom": p["geom"],
            "pred_centre_ps": c, "measured_ps": m, "rel_dev": (c - m) / m,
            "p68": p["p68"], "in_p68": p["p68"][0] <= m <= p["p68"][1],
            "p95": p["p95"], "in_p95": p["p95"][0] <= m <= p["p95"][1],
        })
    secondary = []
    for s in pred["secondary_not_a_criterion"]:
        c, m = s["ctr_fwhm_ps_centre"], seal["ikincil"][s["id"]]
        secondary.append({"id": s["id"], "sipm": s["sipm"], "status": s["status"],
                          "pred_centre_ps": c, "measured_ps": m, "rel_dev": (c - m) / m})
    result = {
        "task": "KS.7", "step": "2 (seal opened)", "sha256": PINNED, "source": seal["kaynak"],
        "measured_stat_err_ps": seal["istatistik_hata_ps"],
        "note": "Predictions, intervals, model and criteria unchanged. Deviations use the forecast "
                "centre. Post-lock diagnostics are not used.",
        "blind_note": crit["blind_note"],
        "criteria": crit["criteria"], "points": points, "secondary_not_a_criterion": secondary,
    }
    result.update(judge(points))
    return result


if __name__ == "__main__":
    r = compare()
    (HERE / "comparison_ks6.json").write_text(
        json.dumps(r, indent=2, sort_keys=True, ensure_ascii=False) + "\n",
        encoding="utf-8", newline="\n")
    for p in r["points"] + r["secondary_not_a_criterion"]:
        print(p["id"], f"{p['pred_centre_ps']:.2f} / {p['measured_ps']} ps, {p['rel_dev']:+.2%}",
              {k: p[k] for k in ("in_p68", "in_p95") if k in p})
    for k in ("K1", "K2", "K3", "K4", "overall"):
        print(k, json.dumps(r[k]))
