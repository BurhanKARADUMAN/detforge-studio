"""TM.15: bağımsız ikinci hesap (P7, P10, P11, S2, S3). Aday koşusu DEĞİLDİR, model değişmez.

DetForge kodunu çalıştırmaz ve onun ışın izleme tablolarını girdi almaz: optik izleme, foton
istatistiği ve kestiriciler burada ayrıca yazıldı. Ortak olan yalnız girdilerdir (kilit dosyaları).
DetForge'un kayıtlı sonuçları yalnız en sonda, karşılaştırma için okunur.

  A  sıra istatistiği: k'inci fotoelektronun anı, en iyi k (seçim ve ölçüm ayrı olaylarda)
  B  Fisher bilgisi: derinlik ve ışık sayısı biliniyorken Cramer-Rao alt sınırı
  C  öncü kenar: tek hücre darbesi + birinci derece süzgeç + gürültü, en iyi eşik

  python validation/tm15/bagimsiz_tm15.py
"""
import json
from pathlib import Path

import numpy as np

ROOT = Path(__file__).resolve().parents[2]
OUT = ROOT / "validation/tm15/bagimsiz_tm15.json"
FWHM = 2.354820045
C_MM_PS = 0.299792458
SEED = 15
N_CRYSTAL = 1.82
PHOTONS = 40_000  # derinlik dilimi başına
EVENTS = 12_000
KMAX = 150
WINDOW_PS = 3000.0
STEP_PS = 10.0


def load(p):
    return json.loads((ROOT / p).read_text(encoding="utf-8"))


# ---------------------------------------------------------------- optik

def fresnel(n1, n2, cos1):
    """Kutuplanmamış ışık için yansıma olasılığı ve kırılan ışının kosinüsü (tam yansımada 0)."""
    s2 = (n1 / n2) ** 2 * (1.0 - cos1**2)
    cos2 = np.sqrt(np.clip(1.0 - s2, 0.0, 1.0))
    rs = (n1 * cos1 - n2 * cos2) / (n1 * cos1 + n2 * cos2)
    rp = (n1 * cos2 - n2 * cos1) / (n1 * cos2 + n2 * cos1)
    return np.where(s2 >= 1.0, 1.0, 0.5 * (rs**2 + rp**2)), cos2


def isotropic(rng, n):
    z = 2.0 * rng.random(n) - 1.0
    a = 2.0 * np.pi * rng.random(n)
    r = np.sqrt(1.0 - z**2)
    return np.stack([r * np.cos(a), r * np.sin(a), z], axis=1)


def around(axis, cos, rng):
    """`axis` çevresinde verilen kutup kosinüslü, rastgele azimutlu birim vektör."""
    helper = np.where(np.abs(axis[:, :1]) < 0.9, [[1.0, 0.0, 0.0]], [[0.0, 1.0, 0.0]])
    u = np.cross(axis, helper)
    u /= np.linalg.norm(u, axis=1, keepdims=True)
    v = np.cross(axis, u)
    a = 2.0 * np.pi * rng.random(len(cos))
    s = np.sqrt(np.clip(1.0 - cos**2, 0.0, 1.0))
    return axis * cos[:, None] + s[:, None] * (u * np.cos(a)[:, None] + v * np.sin(a)[:, None])


def trace(rng, half, z0, n, opt):
    """(algılanan pay, varış süreleri [ps]); kaynak z0 düzleminde kesite tekdüze."""
    half = np.asarray(half, float)
    pos = np.empty((n, 3))
    pos[:, :2] = (2.0 * rng.random((n, 2)) - 1.0) * half[:2]
    pos[:, 2] = z0
    d = isotropic(rng, n)
    path = np.zeros(n)
    times = []
    for _ in range(200_000):
        if not len(pos):
            break
        with np.errstate(divide="ignore", invalid="ignore"):
            t = np.where(d > 0, (half - pos) / d, (-half - pos) / d)
        t = np.where(d == 0, np.inf, np.maximum(t, 0.0))
        axis = t.argmin(axis=1)
        wall = t[np.arange(len(t)), axis]
        free_a = rng.exponential(opt["l_abs"], len(t)) if opt["l_abs"] else np.full(len(t), np.inf)
        free_s = rng.exponential(opt["l_sc"], len(t)) if opt["l_sc"] else np.full(len(t), np.inf)
        step = np.minimum(np.minimum(wall, free_a), free_s)
        pos = pos + d * step[:, None]
        path = path + step
        alive = ~((free_a < wall) & (free_a <= free_s))
        scat = alive & (free_s < wall)
        if scat.any():  # Rayleigh: 1 + cos^2
            m = int(scat.sum())
            c = np.empty(0)
            while len(c) < m:
                x = 2.0 * rng.random(3 * m) - 1.0
                c = np.concatenate([c, x[2.0 * rng.random(3 * m) < 1.0 + x**2]])
            d[scat] = around(d[scat], c[:m], rng)
        hit = np.flatnonzero(alive & ~scat)
        sign = np.sign(d[hit, axis[hit]])
        pos[hit, axis[hit]] = sign * half[axis[hit]]
        sens = (axis[hit] == 2) & (sign > 0)

        i = hit[sens]
        r, c2 = fresnel(N_CRYSTAL, opt["n_c"], d[i, 2])
        back = rng.random(len(i)) < r
        d[i[back], 2] *= -1.0
        out = i[~back]
        alive[out] = False
        ps = path[out] * N_CRYSTAL / C_MM_PS
        if opt.get("window"):
            w = opt["window"]
            lateral = d[out, :2] * N_CRYSTAL / w["n"]
            cz = np.sqrt(np.clip(1.0 - (lateral**2).sum(axis=1), 1e-12, 1.0))
            xy = pos[out, :2] + lateral * (w["t"] / cz)[:, None]
            ok = (np.abs(xy) <= np.asarray(w["half"])).all(axis=1)
            ps = (ps + w["t"] / cz * w["n"] / C_MM_PS)[ok]
        times.append(ps)

        i = hit[~sens]
        if opt["wrap"] is None:  # çıplak kristal: hava, dışarı çıkan kaybolur
            normal = np.zeros((len(i), 3))
            normal[np.arange(len(i)), axis[i]] = sign[~sens]
            r, _ = fresnel(N_CRYSTAL, 1.0, (d[i] * normal).sum(axis=1))
            refl = rng.random(len(i)) < r
            alive[i[~refl]] = False
            d[i[refl], axis[i[refl]]] *= -1.0
        else:
            w = opt["wrap"]
            normal = np.zeros((len(i), 3))
            normal[np.arange(len(i)), axis[i]] = sign[~sens]
            tilt = np.abs(rng.normal(0.0, w["sigma"], len(i)))
            facet = around(normal, np.cos(tilt), rng)
            cos1 = (d[i] * facet).sum(axis=1)
            bad = cos1 <= 0.0
            facet[bad], cos1[bad] = normal[bad], (d[i] * normal).sum(axis=1)[bad]
            r, _ = fresnel(N_CRYSTAL, w["n"], cos1)
            refl = rng.random(len(i)) < r
            new = d[i] - 2.0 * cos1[:, None] * facet
            keep_in = (new * normal).sum(axis=1) < 0.0
            new[~keep_in] = (d[i] - 2.0 * (d[i] * normal).sum(axis=1)[:, None] * normal)[~keep_in]
            todo = np.flatnonzero(~refl)
            while len(todo):  # dağıtıcı katman: R ile geri, sonra Fresnel ile kristale
                lost = rng.random(len(todo)) >= w["r"]
                alive[i[todo[lost]]] = False
                todo = todo[~lost]
                cw = np.sqrt(rng.random(len(todo)))
                r, cc = fresnel(w["n"], N_CRYSTAL, cw)
                go = rng.random(len(todo)) >= r
                new[todo[go]] = around(-normal[todo[go]], cc[go], rng)
                todo = todo[~go]
            d[i] = new
        pos, d, path = pos[alive], d[alive], path[alive]
    t = np.concatenate(times)
    return len(t) / n, t


def limit_checks(rng):
    """Elle bilinen sınır durumlar. Sensör sınırında n_c = n_kristal: Fresnel kaybı sıfır."""
    out = {}
    bare = {"n_c": N_CRYSTAL, "l_abs": None, "l_sc": None, "wrap": None}
    for name, half in (("2x2x3", (1, 1, 1.5)), ("2x2x20", (1, 1, 10))):
        out[name] = {}
        # tuzaklanan ışık dışarı çıkamaz; soğurmasız kutuda izleme sonlanmalı: n_c = n_kristal
        lce, t = trace(rng, half, 0.0, 200_000, bare)
        want = first_pass(half)
        out[name]["bare_lce"] = [round(lce, 4), round(want["lce"], 4)]
        direct = 0.5 * 2 * half[2] * N_CRYSTAL / C_MM_PS
        out[name]["bare_first_ps"] = [round(float(t.min()), 2), round(direct, 2)]
    return out


def first_pass(half, n=4_000_000):
    """Kapalı biçim: çıplak kutuda bir yön |u_i| ile izlenir. Yan yüze kaç kez değdiği düz
    açılımla (ayna görüntüsü) sayılır; her değmede Fresnel olasılığı çarpılır. Rastgele değil,
    yalnız konum ve yön üzerinden ortalama alınır."""
    rng = np.random.default_rng(99)
    u = np.abs(isotropic(rng, n))
    up = rng.random(n) < 0.5
    x = (2.0 * rng.random((n, 2)) - 1.0) * np.asarray(half[:2])
    lz = np.where(up, half[2], 3.0 * half[2])  # aşağı giden foton önce karşı yüzden döner
    w = np.where(up, 1.0, fresnel(N_CRYSTAL, 1.0, u[:, 2])[0])
    for k in (0, 1):
        reach = x[:, k] + u[:, k] / u[:, 2] * lz
        hits = np.floor((reach + half[k]) / (2.0 * half[k]))
        w = w * fresnel(N_CRYSTAL, 1.0, u[:, k])[0] ** hits
    return {"lce": float(w.mean())}


# ---------------------------------------------------------------- zamanlama

def emission_pdf(t, p):
    """Işıldama: iki bozunma, tek yükselme (kapalı biçim), ps."""
    r = p["rise"]
    return sum(a * (np.exp(-t / d) - np.exp(-t / r)) / (d - r) for d, a in zip(p["tau"], p["frac"]))


def sample_event(rng, p, slices, k, cut=WINDOW_PS):
    """Bir olayın fotoelektron anları [ps]; ışıldama anı `cut` üstündekiler üretilmez."""
    lce, times = slices[k]
    part = np.array([a * -np.expm1(-cut / d) for d, a in zip(p["tau"], p["frac"])])
    n = rng.poisson(p["light"] * lce * part)
    t = [-d * np.log1p(rng.random(m) * np.expm1(-cut / d)) for d, m in zip(p["tau"], n)]
    t = np.concatenate(t)
    t += rng.exponential(p["rise"], t.size)
    if p.get("prompt"):  # ani (Cherenkov) fotoelektronlar; yalnız author_inputs kullanır
        mean = p["prompt"] * max(0.0, 1.0 + p["prompt_rel_sd"] * rng.normal())
        t = np.concatenate([t, np.zeros(rng.poisson(mean))])
    t += rng.choice(times, t.size)
    return t + rng.normal(0.0, p["sptr"], t.size)


def pulse_response(rise, fall, bw_mhz, step, n):
    """Tek hücre darbesi, tepe 1; birinci derece süzgeç kapalı biçimde."""
    t = np.arange(n) * step
    f = 1e6 / (2.0 * np.pi * bw_mhz)

    def filtered(tau):
        return tau / (tau - f) * (np.exp(-t / tau) - np.exp(-t / f))

    y = filtered(fall) - filtered(rise)
    fine = np.arange(0.0, 5000.0, 1.0)

    def ff(tau):
        return tau / (tau - f) * (np.exp(-fine / tau) - np.exp(-fine / f))

    return y / (ff(fall) - ff(rise)).max(), f


THRESHOLDS = np.array([0.15, 0.2, 0.3, 0.4, 0.5, 1, 1.5, 2, 3, 4, 6, 8, 12, 16, 24])


def ctr(x):
    return FWHM * np.sqrt(2.0) * float(np.std(x))


def depth_part(x, idx):
    """Dilim ortalamaları çıkarılmış yayılım: derinlik kusursuz bilinseydi."""
    y = x.copy()
    for k in np.unique(idx):
        y[idx == k] -= y[idx == k].mean()
    return ctr(y)


def timing(rng, p, slices):
    half, m = EVENTS // 2, len(slices)
    length = p["length"]
    depth = -np.log1p(rng.random(EVENTS) * np.expm1(-p["mu"] * length)) / p["mu"]
    idx = np.minimum((depth / length * m).astype(int), m - 1)
    flight = depth / C_MM_PS
    order = np.empty((EVENTS, KMAX))
    lead = np.full((EVENTS, len(THRESHOLDS)), np.nan)
    pad = 600.0
    nbin = int((WINDOW_PS + pad) / STEP_PS)
    resp, f = pulse_response(p["sensor_rise"], 2000.0, p["bw"], STEP_PS, nbin)
    spec = np.fft.rfft(resp, 2 * nbin)
    lag = np.subtract.outer(np.arange(nbin), np.arange(nbin))
    rho = np.exp(-STEP_PS / f)
    shape = np.where(lag >= 0, rho ** np.maximum(lag, 0.0), 0.0) * np.sqrt(1.0 - rho**2)
    shape[:, 0] /= np.sqrt(1.0 - rho**2)  # süzülmüş gürültü baştan durağan
    for e in range(EVENTS):
        t = np.sort(sample_event(rng, p, slices, idx[e]))
        order[e] = t[:KMAX] + flight[e]
        # doğrusal paylaştırma: 10 ps ızgarada yuvarlama hatası bırakmaz
        x = (t + pad) / STEP_PS
        x = x[(x >= 0) & (x < nbin - 1)]
        i = x.astype(int)
        q = np.bincount(i, 1 - (x - i), nbin) + np.bincount(i + 1, x - i, nbin)
        v = np.fft.irfft(np.fft.rfft(q, 2 * nbin) * spec, 2 * nbin)[:nbin]
        v = v + shape @ rng.normal(0.0, p["noise"], nbin)
        top = np.maximum.accumulate(v)
        j = np.searchsorted(top, THRESHOLDS)
        ok = (j > 0) & (j < nbin)
        jj = np.where(ok, j, 1)
        cross = (jj - 1 + (THRESHOLDS - v[jj - 1]) / (v[jj] - v[jj - 1])) * STEP_PS - pad
        lead[e] = np.where(ok, cross, np.nan) + flight[e]
    k = int(np.argmin(order[:half].std(axis=0)))
    good = np.isfinite(lead).all(axis=0)
    s = np.where(good, np.where(good, lead, 0.0)[:half].std(axis=0), np.inf)
    b = int(np.argmin(s))
    return {
        "A_order_statistic_ps": round(ctr(order[half:, k]), 2), "A_best_k": k + 1,
        "C_leading_edge_ps": round(ctr(lead[half:, b]), 2), "C_threshold_spe": float(THRESHOLDS[b]),
        "C_threshold_at_scan_edge": b in (0, len(THRESHOLDS) - 1),
        "C_depth_known_ps": round(depth_part(lead[half:, b], idx[half:]), 2),
    }


def fisher(p, slices):
    """Derinlik ve ışık sayısı biliniyor: I = N * toplam(f'^2 / f); derinlikle ağırlıklı."""
    step = 1.0
    n = 1 << 19  # 524 ns: sönümün kuyruğu FFT'de başa sarmasın
    t = np.arange(n) * step
    base = np.fft.rfft(emission_pdf(t, p))
    w = np.fft.rfftfreq(n, step) * 2.0 * np.pi
    gauss = np.exp(-0.5 * (w * p["sptr"]) ** 2 - 1j * w * 500.0)
    m = len(slices)
    edge = np.exp(-p["mu"] * p["length"] * np.arange(m + 1) / m)
    weight = (edge[:-1] - edge[1:]) / (1.0 - edge[-1])
    var = 0.0
    for (lce, times), wt in zip(slices, weight):
        h = np.bincount(np.minimum(times / step, n - 1).astype(int), minlength=n) / len(times)
        F = base * np.fft.rfft(h) * gauss
        pdf = np.fft.irfft(F, n)
        der = np.fft.irfft(1j * w * F, n)
        ok = pdf > pdf.max() * 1e-7
        info = float((der[ok] ** 2 / pdf[ok]).sum() * step)
        var += wt / (p["light"] * lce * info)
    return round(FWHM * np.sqrt(2.0 * var), 2)


# ---------------------------------------------------------------- noktalar

def points():
    k1, k4 = load("validation/ks1/criteria_ks1.json"), load("validation/ks4/criteria_ks4.json")
    pub = load("validation/tm12/inputs_tm12.json")
    po = pub["published_optics"]
    mu = load("validation/tm8/xcom_lyso.json")["mu_per_cm"]["total_with_coherent"] / 10.0
    wrap = {"r": po["wrap_reflectivity"], "n": po["wrap_index"],
            "sigma": np.radians(po["sigma_alpha_deg"])}
    out = {}

    def add(name, cr, pde, sptr, geom, n_c, mu_mm, window):
        half = geom["half_sizes_mm"]
        out[name] = {
            "half": half, "bins": geom["depth_bins"], "length": 2.0 * half[2], "mu": mu_mm,
            "light": 0.511 * cr["ly_ph_per_mev"] * pde, "rise": cr["tau_r_ps"],
            "tau": [1e3 * x for x in cr["tau_d_ns"]], "frac": cr["frac"], "sptr": sptr / FWHM,
            "sensor_rise": 200.0, "bw": 3000.0, "noise": 4.0 / 130.0,
            "opt": {"n_c": n_c, "l_abs": po["l_abs_mm"], "l_sc": po["scatter_length_mm"],
                    "wrap": wrap, "window": window},
        }

    for q in k1["points"]:
        if q["id"] in ("P7", "P10", "P11"):
            add(q["id"], k1["crystals"][q["crystal"]], q["pde"], q["sptr_fwhm_ps"],
                k1["geometry"][q["geom"]], 1.582, mu, None)
    for q in k4["points"]:
        if q["id"] in ("S2", "S3"):
            dev = k4["setup"]["devices"][q["device"]]
            cr = k4["crystal_lgso"]
            win = {"t": pub["window_ks4"]["thickness_mm"], "n": pub["window_ks4"]["refractive_index"],
                   "half": [0.5 * a for a in dev["active_mm"]]}
            add(q["id"], cr, k4["setup"]["pde_420nm_at_12V_overvoltage"], dev["sptr_fwhm_ps"],
                k4["geometry"][q["geom"]], k4["optics"]["n_coupling"], cr["mu_per_cm"] / 10.0, win)
    return out


def optics(rng, p):
    """Dilim 0: gamanın girdiği (sensörden uzak) yüz."""
    h, m = p["half"], p["bins"]
    z = [2.0 * h[2] * (k + 0.5) / m - h[2] for k in range(m)]
    return [trace(rng, h, zz, PHOTONS, p["opt"]) for zz in z]


# Gundacker 2020 (DOI 10.1088/1361-6560/ab63b4, tam metin okundu). Yüzde 73 ve LTE x PDE = 0,43
# yalnız REÇİNESİZ SiPM + Meltmount içindir (Böl. 5.6, s. 16: "including the gain from the direct
# coupling to the FBK SiPM without resin"), yani P8'in düzeneğidir; reçineli P7'ye uygulanamaz.
# Reçineli düzenek: Tablo 3, n_c = 1,42 için 0,66 (3x3x3 mm, "guidance or approximative"); 1,1
# kazancı yok (0,73 / 1,1 = 0,664). Bunun P7'ye ait olduğu ÇIKARIMDIR, makale açıkça yazmaz.
AUTHOR_SETUPS = {
    "P8_bare": {"lte": 0.73, "lte_x_pde": 0.43},
    "P7_resin": {"lte": 0.66, "lte_x_pde": 0.66 * 0.59},
}


def author_inputs(rng, setup):
    """2x2x3 mm LSO:Ce:0,4%Ca, yazarların girdileri (BİRİNCİL, Gundacker 2020): SPTR + geçiş
    yayılımı birleşik 39 ps sigma (Böl. 5.6), 0,4 ns ve 1,5 GHz (Böl. 3.5), 1,07/40 spe (Böl. 3.3).
    39 ps iki düzenekte de aynı alınır (VARSAYIM: makale pencereye göre ayırmaz). Işın izleme yok."""
    base = points()["P7"]  # P7 ve P8: aynı kristal, geometri ve PDE; SPTR aşağıda değiştirilir
    base.update(light=base["light"] / 0.59 * setup["lte_x_pde"], sensor_rise=400.0, bw=1500.0,
                noise=1.07 / 40)
    instant = [(1.0, np.zeros(1))] * base["bins"]
    pts = np.sqrt(39.0**2 - (70.0 / FWHM) ** 2)  # 70 ps FWHM içsel SPTR çıkarılınca kalan
    n_eff_tau = 1.0 / sum(a / d for a, d in zip(base["frac"], base["tau"]))
    out = {"lte": setup["lte"], "lte_x_pde": round(setup["lte_x_pde"], 4),
           "pts_sigma_ps": round(float(pts), 1)}
    # 7 ani foton x PDE 0,42 x LTE (1,1 kazancı 0,73'ün içinde); ek dalgalanma yüzde 30 (Böl. 3.5, 4.2)
    ch = {"prompt": 7 * 0.42 * setup["lte"], "prompt_rel_sd": 0.30}
    for name, sigma, extra in (
        ("standard", 39.0, {}), ("standard_cherenkov", 39.0, ch),
        ("sptr_zero_pts_kept", pts, {}), ("sptr_zero_pts_kept_cherenkov", pts, ch),
        ("both_zero", 0.01, {}),
    ):
        q = {**base, "sptr": float(sigma), **extra}
        row = timing(rng, q, instant)
        out[name] = {k: row[k] for k in ("A_order_statistic_ps", "C_leading_edge_ps", "C_threshold_spe")}
        if not extra and sigma > 1.0:  # ani fotonlu ve yayılımsız durumda ızgara Fisher'ı geçersiz
            out[name]["B_fisher_bound_ps"] = fisher(q, instant)
    out["effective_decay_ns"] = round(n_eff_tau / 1e3, 2)
    return out


def main():
    rng = np.random.default_rng(SEED)
    checks = limit_checks(rng)
    print(json.dumps(checks), flush=True)
    result = {}
    slice_check = {}
    for name, p in points().items():
        slices = optics(rng, p)
        slice_check[name] = [[s[0], *np.percentile(s[1], [10, 50, 90])] for s in slices]
        row = {"mean_lce": round(float(np.mean([s[0] for s in slices])), 4)}
        row.update(timing(rng, p, slices))
        row["B_fisher_bound_ps"] = fisher(p, slices)
        zero = [(s[0], np.zeros(1)) for s in slices]
        row["B_no_transit_ps"] = fisher(p, zero)
        result[name] = row
        print(name, row, flush=True)

    authors = {k: author_inputs(rng, v) for k, v in AUTHOR_SETUPS.items()}
    print("yazar", authors, flush=True)

    # yalnız karşılaştırma: buradan sonrası hesaba girmez
    runs = load("validation/tm12/runs_tm12.json")
    seal = {**load("validation/ks1/KOR_SINAMA_MUHUR.json")["ctr_fwhm_ps"],
            **load("validation/ks4/KOR_SINAMA_2_MUHUR.json")["ctr_ps"]}
    tables = load("validation/tm12/optics_summary_tm12.json")["tables"]
    table = {"P7": "KS1G3_published_full", "P10": "KS1G3_published_full",
             "P11": "KS1G20_published_full", "S2": "KS4G3_published_4mm", "S3": "KS4G20_published_4mm"}
    for name, row in result.items():
        r = runs["ks1"][name]["published"] if name[0] == "P" else runs["ks4"][name]["published_window"]
        row["detforge_ps"] = round(r["ctr_ps"], 2)
        row["detforge_mean_lce"] = round(tables[table[name]]["mean_lce"], 4)
        row["measured_ps"] = seal[name][0]
        row["C_over_detforge"] = round(row["C_leading_edge_ps"] / r["ctr_ps"], 3)
        row["C_over_measured"] = round(row["C_leading_edge_ps"] / seal[name][0], 3)
        path = ROOT / f"target/tm12/{table[name]}.json"
        if path.exists():  # ışın izleme tabloları depoda yok; varsa dilim dilim karşılaştır
            ref = []
            for sl in json.loads(path.read_text(encoding="utf-8"))["slices"]:
                h = np.array(sl["transit_hist"], float)
                c = np.cumsum(h[:, 1]) / h[:, 1].sum()
                ref.append([sl["lce"], *(1e3 * np.interp([0.1, 0.5, 0.9], c, h[:, 0] + 0.0005))])  # kutu üst kenarı
            a, b = np.array(slice_check[name]), np.array(ref)
            row["slices_lce_max_abs_rel_dev"] = round(float(np.abs(a[:, 0] / b[:, 0] - 1).max()), 4)
            row["slices_transit_max_abs_dev_ps"] = {
                k: round(float(np.abs(a[:, i] - b[:, i]).max()), 2) for i, k in ((1, "t10"), (2, "t50"), (3, "t90"))}
        row["lce_over_detforge"] = round(row["mean_lce"] / row["detforge_mean_lce"], 4)
    doc = {
        "task": "TM.15",
        "note": "POST-HOC tanı; aday koşusu değil. Girdiler TM.12 'published' ile aynı, hesap ayrı yazıldı.",
        "seed": SEED, "photons_per_slice": PHOTONS, "events": EVENTS,
        "statistics_note": "CTR istatistiği yaklaşık yüzde 0,9 (6000 ölçüm olayı)",
        "limit_checks": {"what": "[izleme, elle hesap]; çıplak kristal, n_c = 1,82, soğurma yok",
                         "rows": checks},
        "points": result,
        "author_inputs": authors,
    }
    OUT.write_text(json.dumps(doc, ensure_ascii=False, indent=2) + "\n", encoding="utf-8")


if __name__ == "__main__":
    main()
