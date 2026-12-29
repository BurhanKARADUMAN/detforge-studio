"""TM.14: ayrı yazılmış denetim. Birkaç ani foton, en iyi eşikte bile CTR'yi artırabilir mi?

DetForge kodunu kullanmaz: k'inci fotoelektronun varış anının yayılımı (elektronik ve darbe
biçimi yok), en iyi k ile. Optik geçiş dağılımı ks6_lce tablosundan, girdiler criteria_ks6.json'dan
(A aygıtı). Seçim ve ölçüm ayrı olay kümelerinde.

  python validation/tm14/cherenkov_check_tm14.py      (önce: ks6_lce örneği)
"""
import json
from pathlib import Path

import numpy as np

ROOT = Path(__file__).resolve().parents[2]
EVENTS = 40_000
KMAX = 40
PROMPT = 10.6 * 0.41  # arXiv:2510.05461
FWHM = 2.354820045
Q25_HALF_NORMAL = 0.31863936396437514
Q50_HALF_NORMAL = 0.6744897501960817


def extract_first_k(times, kmax):
    """Bir olayın varış anlarından ilk `kmax` tanesini sıralı döndürür; eksikler `np.inf` olur."""
    if kmax < 1:
        raise ValueError("kmax must be >= 1")
    row = np.full(kmax, np.inf, dtype=float)
    arr = np.asarray(times, dtype=float)
    n = arr.size
    if n == 0:
        return row
    if n > kmax:
        arr = np.partition(arr, kmax - 1)[:kmax]
        row[:] = np.sort(arr)
    else:
        row[:n] = np.sort(arr)
    return row


def coincidence_abs_diffs(times, rng, partners=8):
    """Sonlu tek-dedektör damgalarından iki özdeş dedektörün |t_a - t_b| farklarını üretir."""
    arr = np.asarray(times, dtype=float)
    valid = arr[np.isfinite(arr)]
    n = valid.size
    if n < 10:
        return np.empty(0, dtype=float)
    idx_i = np.repeat(np.arange(n), partners)
    step = rng.integers(1, n, size=idx_i.size)
    idx_j = (idx_i + step) % n
    return np.abs(valid[idx_i] - valid[idx_j])


def coincidence_fwhm(times, seed=0x9A55, partners=8):
    """İki özdeş dedektörün zaman farkı dağılımının doğrudan (Gauss varsayımsız) FWHM'i [ps]."""
    diffs = coincidence_abs_diffs(times, np.random.default_rng(seed), partners=partners)
    if diffs.size < 80:
        return None
    q25, q50 = np.percentile(diffs, [25.0, 50.0])
    scales = []
    if np.isfinite(q25) and q25 > 0.0:
        scales.append(q25 / Q25_HALF_NORMAL)
    if np.isfinite(q50) and q50 > 0.0:
        scales.append(q50 / Q50_HALF_NORMAL)
    scale = min(scales) if scales else float(diffs.std())
    if not np.isfinite(scale) or scale <= 0.0:
        return None
    w = scale / 10.0
    r_max = min(max(8.0 * scale, float(np.percentile(diffs, 95.0))), 4096.0 * w)
    n_bins = max(20, int(np.ceil(r_max / w)))
    h, _ = np.histogram(diffs, bins=n_bins, range=(0.0, n_bins * w))
    h = h.astype(float)
    if h.sum() <= 0.0:
        return None
    # Simetrik r = 0 sınır yansıtmalı [0.25, 0.5, 0.25] hafif yumuşatma (genişleme ~%0,25)
    hs = np.empty_like(h)
    hs[0] = 0.75 * h[0] + 0.25 * h[1]
    hs[1:-1] = 0.25 * h[:-2] + 0.5 * h[1:-1] + 0.25 * h[2:]
    hs[-1] = 0.25 * h[-2] + 0.75 * h[-1]
    peak_idx = int(np.argmax(hs))
    half = 0.5 * hs[peak_idx]
    if not np.isfinite(half) or half <= 0.0:
        return None
    below = np.flatnonzero(hs[peak_idx + 1 :] < half)
    if below.size == 0:
        return None
    j = peak_idx + 1 + int(below[0])
    y0, y1 = hs[j - 1], hs[j]
    frac = (y0 - half) / (y0 - y1) if y0 > y1 else 0.0
    r_half = ((j - 0.5) + frac) * w
    fwhm = 2.0 * r_half
    return float(fwhm) if np.isfinite(fwhm) and fwhm > 0.0 else None


def ctr_sd_metric(times):
    """Gauss varsayımlı CTR = FWHM * sqrt(2) * std [ps]; sonlu olmayanları dışlar."""
    arr = np.asarray(times, dtype=float)
    valid = arr[np.isfinite(arr)]
    if valid.size < 10:
        return None
    sd = float(valid.std())
    if not np.isfinite(sd) or sd <= 0.0:
        return None
    return float(FWHM * np.sqrt(2.0) * sd)


def select_and_evaluate(samples, metric_fn, min_eff=0.5):
    """İlk yarıda sonlu ve verimi > min_eff olan en iyi k'yı seçer, ikinci yarıda ölçer."""
    arr = np.asarray(samples, dtype=float)
    if arr.ndim != 2 or arr.shape[0] < 20 or arr.shape[1] < 1:
        raise ValueError("samples must be a 2D array with at least 20 events and 1 column")
    half = arr.shape[0] // 2
    sel, ev = arr[:half], arr[half:]
    best_k = None
    best_val = np.inf
    for k in range(arr.shape[1]):
        col = sel[:, k]
        valid = col[np.isfinite(col)]
        if valid.size <= min_eff * sel.shape[0] or valid.size < 10:
            continue
        val = metric_fn(valid)
        if val is not None and np.isfinite(val) and val < best_val:
            best_val = val
            best_k = k
    if best_k is None:
        raise ValueError("no selectable k with finite metric and sufficient efficiency")
    ev_col = ev[:, best_k]
    ev_val = metric_fn(ev_col[np.isfinite(ev_col)])
    if ev_val is None or not np.isfinite(ev_val):
        raise ValueError(f"evaluation metric unavailable at k={best_k + 1}")
    return float(ev_val), int(best_k + 1)


def first_photons(rng, geom, crystal, device, prompt, events=EVENTS, kmax=KMAX):
    """İlk `kmax` varış anı [ps], olay x k; yalnız ilk 1,5 ns üretilir."""
    table = json.loads((ROOT / f"target/ks6/optics_{geom}_full.json").read_text(encoding="utf-8"))
    slices = table["slices"]
    s = slices[len(slices) // 2]  # tek derinlik: orta dilim
    h = np.array(s["transit_hist"], float)
    centre, p, width = h[:, 0] * 1e3, h[:, 1] / h[:, 1].sum(), (h[1, 0] - h[0, 0]) * 1e3
    light = 0.511 * crystal["ly_ph_per_mev"] * device["pde"] * s["lce"]
    tau = np.array(crystal["tau_d_ns"], float) * 1e3
    frac = np.array(crystal["frac"], float)
    sigma = device["sptr_fwhm_ps"] / FWHM
    window = 1500.0
    out = np.full((events, kmax), np.inf)
    part = frac * (1.0 - np.exp(-window / tau))  # bozunma payı, pencere içinde
    for i in range(events):
        n = rng.poisson(light * part)
        t = [-ta * np.log(1.0 - rng.random(m) * (1.0 - np.exp(-window / ta))) for ta, m in zip(tau, n)]
        t = np.concatenate(t)
        t += rng.exponential(crystal["tau_r_ps"], t.size)
        t = np.concatenate([t, np.zeros(rng.poisson(prompt * s["lce"]))])
        t += rng.choice(centre, t.size, p=p) + (rng.random(t.size) - 0.5) * width
        t += rng.normal(0.0, sigma, t.size)
        out[i] = extract_first_k(t, kmax)
    return out


def main():
    crit = json.loads((ROOT / "validation/ks6/criteria_ks6.json").read_text(encoding="utf-8"))
    device = crit["devices"]["A"]
    result = {}
    for geom, crystal in crit["crystals"].items():
        if geom not in ("G2x2x3", "G3x3x20"):
            continue
        for name, prompt in (("cherenkov_yok", 0.0), ("cherenkov_var", PROMPT)):
            t = first_photons(np.random.default_rng(14), geom, crystal, device, prompt)
            ctr_fwhm, k_fwhm = select_and_evaluate(t, coincidence_fwhm)
            ctr_sd, k_sd = select_and_evaluate(t, ctr_sd_metric)
            result[f"{geom}_{name}"] = {
                "ctr_ps": round(ctr_fwhm, 2),
                "k": k_fwhm,
                "ctr_sd_ps": round(ctr_sd, 2),
                "k_sd": k_sd,
            }
    note = (
        "k'inci foton kestiricisi, tek derinlik, elektronik yok; ctr_ps doğrudan çakışma "
        "zaman farkı FWHM'idir (Gauss varsayımı yok), ctr_sd_ps karşılaştırma için 2,355*kök2*std"
    )
    path = ROOT / "validation/tm14/cherenkov_check_tm14.json"
    path.write_text(
        json.dumps({"note": note, "events": EVENTS, "seed": 14, "result": result}, ensure_ascii=False, indent=2)
        + "\n",
        encoding="utf-8",
    )
    print(json.dumps(result, indent=1))


if __name__ == "__main__":
    main()
