"""TM.16: Şekil 17 (Gundacker 2020) SPTR taraması, DetForge kodu kullanılmadan.

Şekil 17 ölçüm değil BENZETİMDİR ve gözle okunmuştur (±2 ps); uydurma yapılmaz, yalnız hangi terimin
eğrinin yüksekliğini, hangisinin eğimini verdiği ayrılır. Bir aday koşusu değildir.

  reçineli düzenek (n_c 1,42), 3 mm: LSO:Ce:0,4%Ca; 20 mm: LSO:Ce:0,2%Ca (Şekil 17 yalnız
  "LSO:Ce:Ca" der; kristal seçimi VARSAYIM). Optik: TM.12 yayımlanmış girdiler, bağımsız izleme.

  gauss_fisher     geçiş = 25,2 ps sigma Gauss, aynı ışık toplama; Fisher, derinlik biliniyor
  traced_fisher    izlenen geçiş dağılımı; Fisher, derinlik biliniyor
  weighted         ilk K zaman damgasının en iyi sabit ağırlıklı ortalaması (yazarların dijital
                   kestiricisi: "basically a weighted average of the photon time stamps")
  weighted_ch      aynı, 7 ani fotonla (PDE 0,42, yüzde 30 ek dalgalanma)
  analog_ch        öncü kenar, yazarların zinciri (0,4 ns; 1,5 GHz; 1,07/40), ani fotonlarla

  python validation/tm15/sekil17_tm16.py
"""
import json

import numpy as np

import bagimsiz_tm15 as b

SPTR = [0, 40, 70, 100, 140, 200]
EVENTS = 6000
K = 60
OUT = b.ROOT / "validation/tm15/sekil17_tm16.json"


def weighted(rng, p, slices):
    """İlk K sıralı zamanın en iyi doğrusal birleşimi; ağırlık ve yayılım ayrı yarılarda."""
    m = len(slices)
    depth = -np.log1p(rng.random(EVENTS) * np.expm1(-p["mu"] * p["length"])) / p["mu"]
    idx = np.minimum((depth / p["length"] * m).astype(int), m - 1)
    t = np.array([np.sort(b.sample_event(rng, p, slices, k))[:K] for k in idx])
    t += (depth / b.C_MM_PS)[:, None]
    half = EVENTS // 2
    c = np.cov(t[:half].T)
    w = np.linalg.solve(c + 1e-9 * np.trace(c) / K * np.eye(K), np.ones(K))
    return round(b.ctr(t[half:] @ (w / w.sum())), 2)


def scan(rng, base):
    base = {**base, "opt": {**base["opt"], "n_c": 1.42}, "sensor_rise": 400.0, "bw": 1500.0,
            "noise": 1.07 / 40}
    slices = b.optics(rng, base)
    pts = [(s[0], np.abs(rng.normal(125.0, 25.2, b.PHOTONS))) for s in slices]
    lce = float(np.mean([s[0] for s in slices]))
    row = {"mean_lce": round(lce, 4)}
    for name in ("gauss_fisher", "traced_fisher", "weighted", "weighted_ch", "analog_ch"):
        row[name] = []
    for s in SPTR:
        q = {**base, "sptr": max(s, 0.1) / b.FWHM}
        ch = {**q, "prompt": 7 * 0.42 * lce, "prompt_rel_sd": 0.30}
        row["gauss_fisher"].append(b.fisher(q, pts))
        row["traced_fisher"].append(b.fisher(q, slices))
        row["weighted"].append(weighted(rng, q, slices))
        row["weighted_ch"].append(weighted(rng, ch, slices))
        row["analog_ch"].append(b.timing(rng, ch, slices)["C_leading_edge_ps"])
        print(s, {k: v[-1] for k, v in row.items() if isinstance(v, list)}, flush=True)
    return row


def main():
    rng = np.random.default_rng(1716)
    b.EVENTS = EVENTS
    fig = b.load("validation/tm15/criteria_tm15.json")["figure17_diagnostic"]
    pts = b.points()
    out = {"task": "TM.16", "note": __doc__.strip().splitlines()[2], "sptr_fwhm_ps": SPTR,
           "events": EVENTS, "first_k": K, "read_from_figure": {
               k: fig[k] for k in ("digital_mlh_3mm_ps", "analog_hf_3mm_ps",
                                   "digital_mlh_20mm_ps", "analog_hf_20mm_ps")}}
    assert fig["sptr_fwhm_ps"] == SPTR
    for name, src in (("3mm", "P7"), ("20mm", "P11")):
        row = scan(rng, pts[src])
        for k, v in list(row.items()):
            if isinstance(v, list):  # 70 -> 200 ps eğimi [ps]
                row[k + "_slope_ps"] = round((v[5] ** 2 - v[2] ** 2) / 130.0, 1)
        out[name] = row
    for k, v in out["read_from_figure"].copy().items():
        out["read_from_figure"][k + "_slope"] = round((v[5] ** 2 - v[2] ** 2) / 130.0, 1)
    OUT.write_text(json.dumps(out, ensure_ascii=False, indent=2) + "\n", encoding="utf-8")
    print(json.dumps(out, ensure_ascii=False))


if __name__ == "__main__":
    main()
