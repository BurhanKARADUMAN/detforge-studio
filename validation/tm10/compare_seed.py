"""TM.10 POST-HOC: effect of the corrected seed derivation. Does not touch locked KS.1 files."""
import json
import statistics as st

a = json.load(open("validation/ks1/predictions_ks1.json"))
b = json.load(open("validation/tm10/predictions_ks1_corrected_seed.json"))
c = json.load(open("validation/ks1/comparison_ks1.json"))
meas = {p["id"]: p["measured_ps"] for p in c["points"]}
A = {p["id"]: p for p in a["ctr_predictions"]}
B = {p["id"]: p for p in b["ctr_predictions"]}
rows, devs, cov = [], [], 0
for i in A:
    o, n = A[i], B[i]
    m = meas[i]
    dev = abs(n["ctr_fwhm_ps_centre"] - m) / m
    inn = n["p68"][0] <= m <= n["p68"][1]
    devs.append(dev)
    cov += inn
    rows.append(dict(
        id=i, measured_ps=m,
        centre_locked=o["ctr_fwhm_ps_centre"], centre_corrected=n["ctr_fwhm_ps_centre"],
        centre_change_pct=100 * (n["ctr_fwhm_ps_centre"] / o["ctr_fwhm_ps_centre"] - 1),
        p68_locked=o["p68"], p68_corrected=n["p68"],
        p68_lo_change_ps=n["p68"][0] - o["p68"][0], p68_hi_change_ps=n["p68"][1] - o["p68"][1],
        best_thr_locked=o["best_threshold_spe_centre"], best_thr_corrected=n["best_threshold_spe_centre"],
        abs_rel_dev_corrected=dev, in_p68_corrected=inn))
out = dict(
    status="POST-HOC (TM.10); K1-K4 of the locked comparison unchanged (FAIL)",
    rows=rows, median_abs_rel_dev_corrected=st.median(devs),
    n_within_25pct_corrected=sum(d <= 0.25 for d in devs), n_covered_p68_corrected=cov,
    max_abs_centre_change_pct=max(abs(r["centre_change_pct"]) for r in rows),
    max_abs_p68_edge_change_ps=max(max(abs(r["p68_lo_change_ps"]), abs(r["p68_hi_change_ps"])) for r in rows))
json.dump(out, open("validation/tm10/seed_effect.json", "w"), indent=1)
for r in rows:
    print(r["id"], r["measured_ps"], round(r["centre_locked"], 1), round(r["centre_corrected"], 1),
          f'{r["centre_change_pct"]:+.1f}%', [round(x, 1) for x in r["p68_locked"]],
          [round(x, 1) for x in r["p68_corrected"]], r["in_p68_corrected"],
          r["best_thr_locked"], r["best_thr_corrected"])
print({k: v for k, v in out.items() if k != "rows"})
