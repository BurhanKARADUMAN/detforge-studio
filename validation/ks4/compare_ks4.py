"""KS.5: open the KS.4 seal and compare the locked forecast with the measured values.

Reads only the three hash-pinned files in this directory; none of them is ever modified.
Writes comparison_ks4.json. Usage: python validation/ks4/compare_ks4.py
"""
import hashlib
import json
from pathlib import Path
from statistics import median

HERE = Path(__file__).resolve().parent
SEAL = "KOR_SINAMA_2_MUHUR.json"
PINNED = {
    SEAL: "a6a2a47980ba8aa7cf8fd233c196896eef2c05c0a45b178baa752cb7177904e0",
    "predictions_ks4.json": "d15798c6e97942bbd58902dbbd37cf14222f6c6b9c7b85016f4114bdac30e4ad",
    "criteria_ks4.json": "ef01c0213879180481f01f6267320e7a51f210aa3d4ad2045b4541c38a104156",
}
# Limits of criteria_ks4.json (there they are text; the file itself is pinned above).
K1_MEDIAN, K1_MAX, K3_MIN_COVERED, K3_HALF_WIDTH = 0.15, 0.25, 2, 0.20


def sha256(p):
    return hashlib.sha256(Path(p).read_bytes()).hexdigest()


def load_pinned(name):
    if sha256(HERE / name) != PINNED[name]:
        raise ValueError(f"{name}: SHA-256 does not match the lock")
    return json.loads((HERE / name).read_text(encoding="utf-8"))


def status(ok):
    return "PASS" if ok else "FAIL"


def order(points, key):
    return [p["id"] for p in sorted(points, key=lambda p: p[key])]


def judge(points):
    """K1-K3 from points with id, pred_centre_ps, measured_ps, p68, p95."""
    dev = [abs(p["pred_centre_ps"] - p["measured_ps"]) / p["measured_ps"] for p in points]
    half = {p["id"]: 0.5 * (p["p68"][1] - p["p68"][0]) / p["pred_centre_ps"] for p in points}
    covered = sum(p["p95"][0] <= p["measured_ps"] <= p["p95"][1] for p in points)
    pred, meas = order(points, "pred_centre_ps"), order(points, "measured_ps")
    med, worst = median(dev), max(dev)
    k1 = med <= K1_MEDIAN and worst <= K1_MAX
    k2 = pred == meas
    k3 = covered >= K3_MIN_COVERED and all(h <= K3_HALF_WIDTH for h in half.values())
    return {
        "K1": {"status": status(k1), "median_abs_rel_dev": med, "limit_median": K1_MEDIAN,
               "max_abs_rel_dev": worst, "limit_max": K1_MAX},
        "K2": {"status": status(k2), "predicted_order_fast_to_slow": pred,
               "measured_order_fast_to_slow": meas},
        "K3": {"status": status(k3), "n_covered_p95": covered, "min_covered_p95": K3_MIN_COVERED,
               "p68_half_width_over_centre": half, "limit_half_width": K3_HALF_WIDTH},
        "overall": status(k1 and k2 and k3),
    }


def compare():
    seal, pred = load_pinned(SEAL), load_pinned("predictions_ks4.json")
    crit = load_pinned("criteria_ks4.json")
    if not pred["sealed_answer_sha256"] == crit["sealed_answer_sha256"] == PINNED[SEAL]:
        raise ValueError("the forecast or the criteria were locked against another seal")
    points = []
    for p in pred["ctr_predictions"]:
        c, (m, err) = p["ctr_fwhm_ps_centre"], seal["ctr_ps"][p["id"]]
        points.append({
            "id": p["id"], "device": p["device"], "geom": p["geom"],
            "pred_centre_ps": c, "measured_ps": m, "measured_err_ps": err,
            "rel_dev": (c - m) / m,
            "p68": p["p68"], "in_p68": p["p68"][0] <= m <= p["p68"][1],
            "p95": p["p95"], "in_p95": p["p95"][0] <= m <= p["p95"][1],
        })
    if [p["id"] for p in points] != ["S1", "S2", "S3"]:
        raise ValueError("the criteria are defined on exactly S1, S2, S3")
    not_predicted = [
        {"id": s["id"], "setup": s["setup"], "status": s["status"], "reason": s["reason"],
         "measured_ps": seal["ctr_ps"][s["id"]][0], "measured_err_ps": seal["ctr_ps"][s["id"]][1]}
        for s in pred["secondary_not_a_criterion"]
    ]
    result = {
        "task": "KS.5", "step": "2 (seal opened)", "sha256": PINNED, "source": seal["kaynak"],
        "note": "Predictions, intervals, model and criteria unchanged. "
                "Deviations use the forecast centre.",
        "criteria": crit["criteria"], "points": points,
        "not_predicted_not_compared": not_predicted,
    }
    result.update(judge(points))
    return result


if __name__ == "__main__":
    r = compare()
    (HERE / "comparison_ks4.json").write_text(
        json.dumps(r, indent=2, sort_keys=True, ensure_ascii=False) + "\n",
        encoding="utf-8", newline="\n")
    for p in r["points"]:
        print(p["id"], f"{p['pred_centre_ps']:.2f} / {p['measured_ps']} ps, {p['rel_dev']:+.2%}",
              "in68" if p["in_p68"] else "out68", "in95" if p["in_p95"] else "out95")
    for k in ("K1", "K2", "K3", "overall"):
        print(k, r[k])
