"""TM.14, adım 3'ün tanı çizelgesi: kısa ve uzun kristalde ışık toplama ve optik geçiş dağılımı.

Koşudan sonra eklendi; hiçbir ölçüte girmez. Işın izleme tablolarını (target/) okur, olay
derinliğiyle ağırlıklar. Aynı seçim olayları için ortak kayma (derinlik) ve foton başına yayılım
ayrı yazılır.

  python validation/tm14/length_check_tm14.py      (önce: tm12_lce ve ks6_lce örnekleri)
"""
import json
from pathlib import Path

import numpy as np

ROOT = Path(__file__).resolve().parents[2]
TABLES = {  # ad: (dosya, boy [mm])
    "2x2x3_meltmount_tam_ortme": ("ks6/optics_G2x2x3_full.json", 3.0),
    "3x3x20_meltmount_tam_ortme": ("ks6/optics_G3x3x20_full.json", 20.0),
    "2x2x3_pencere_200um": ("ks6/optics_G2x2x3_a3_t0.20_n1.52.json", 3.0),
    "3x3x20_pencere_200um": ("ks6/optics_G3x3x20_a3_t0.20_n1.52.json", 20.0),
    "2x2x3_gres_n1.41": ("tm12/GREASE3_published_full.json", 3.0),
    "2x2x20_gres_n1.41": ("tm12/GREASE20_published_full.json", 20.0),
}


def first_fraction(t, c, frac):
    """Dağılımın `frac` payına ulaştığı an [ps]."""
    return float(np.interp(frac, np.cumsum(c) / c.sum(), t)) * 1e3


def row(path, length, mu):
    slices = json.loads((ROOT / "target" / path).read_text(encoding="utf-8"))["slices"]
    edge = np.exp(-mu * length * np.arange(len(slices) + 1) / len(slices))
    w = (edge[:-1] - edge[1:]) / (1 - edge[-1])  # dilim 0: gamanın girdiği yüz
    lce = np.array([s["lce"] for s in slices])
    h = [np.array(s["transit_hist"]).T for s in slices]
    q = {p: np.array([first_fraction(t, c, p) for t, c in h]) for p in (0.01, 0.1, 0.5, 0.9)}
    mean = lambda x: float(w @ x)
    flight = (np.arange(len(slices)) + 0.5) * length / len(slices) / 0.299792458
    start = q[0.01] + flight  # ilk fotonların anı, gama uçuşu dahil: derinliğe bağlı ortak kayma
    return {
        "mean_lce": round(mean(lce), 4),
        "lce_min_max": [round(float(lce.min()), 4), round(float(lce.max()), 4)],
        "transit_10_50_90_ps": [round(mean(q[p]), 1) for p in (0.1, 0.5, 0.9)],
        "first_photon_depth_sd_ps": round(float(np.sqrt(w @ (start - w @ start) ** 2)), 1),
    }


def main():
    mu = json.loads((ROOT / "validation/tm8/xcom_lyso.json").read_text(encoding="utf-8"))
    mu = mu["mu_per_cm"]["total_with_coherent"] / 10
    rows = {k: row(p, l, mu) for k, (p, l) in TABLES.items()}
    out = {"note": "tanı, ölçüte girmez; geçiş yüzdelikleri derinlik ağırlıklı ortalama", "rows": rows}
    text = json.dumps(out, indent=2, ensure_ascii=False)
    (ROOT / "validation/tm14/length_check_tm14.json").write_text(text + "\n", encoding="utf-8")
    print(text)


if __name__ == "__main__":
    main()
