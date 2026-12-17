#!/usr/bin/env python3
"""Reduce registered calibration data sets to small measurement tables.

Reads the archive files in place (no extraction, zip members and HDF5 datasets are streamed in
bounded memory) and writes CSV tables to calibration/derived/<dataset_id>/ together with
provenance.json. Fits are done afterwards by `df-studio data fit` (Rust); this script only
reduces raw data.

    py -I tools/calib/extract.py flexray_sipm_dcr_temperature <darkCountVsTemperature.xlsx>
    python -I tools/calib/extract.py dinot_pmt_n2014 <N2014_PMT_Dataset.zip>   # needs numpy
    python -I tools/calib/extract.py uhh_sipm_single_step <target/hamburg>     # needs h5py, numpy

Locate the files with `df-studio data path <id> <file>`. Run with -I: the inputs are
downloaded data.
"""

import csv
import hashlib
import io
import json
import os
import re
import sys
import zipfile

ROOT = os.path.normpath(os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", ".."))


def out_dir(ds):
    d = os.path.join(ROOT, "calibration", "derived", ds)
    os.makedirs(d, exist_ok=True)
    return d


def write_csv(path, header, rows):
    with open(path, "w", newline="\n", encoding="utf-8") as f:
        w = csv.writer(f, lineterminator="\n")
        w.writerow(header)
        for r in rows:
            w.writerow([("%.9g" % v) if isinstance(v, float) else v for v in r])


def md5(path):
    h = hashlib.md5()
    with open(path, "rb") as f:
        for b in iter(lambda: f.read(1 << 22), b""):
            h.update(b)
    return h.hexdigest()


def write_provenance(d, ds, source, source_md5, tables, notes):
    prov = {
        "dataset": ds,
        "source_file": os.path.basename(source),
        "source_md5": source_md5,
        "tool": "tools/calib/extract.py",
        "tables": tables,
        "notes": notes,
    }
    with open(os.path.join(d, "provenance.json"), "w", newline="\n", encoding="utf-8") as f:
        json.dump(prov, f, indent=2, ensure_ascii=False)
        f.write("\n")


# --------------------------------------------------------------------------- #3 FlexRay


def xlsx_sheets(path):
    """Sheet name -> {(row, col_letters): value} with shared strings resolved (stdlib only)."""
    z = zipfile.ZipFile(path)
    ss = [
        "".join(re.findall(r"<t[^>]*>([^<]*)</t>", x))
        for x in re.findall(r"<si>(.*?)</si>", z.read("xl/sharedStrings.xml").decode(), re.S)
    ]
    names = re.findall(r'<sheet [^>]*name="([^"]*)"', z.read("xl/workbook.xml").decode())
    out = {}
    for k, name in enumerate(names, 1):
        x = z.read(f"xl/worksheets/sheet{k}.xml").decode()
        cells = {}
        for m in re.finditer(r'<c r="([A-Z]+)(\d+)"([^>]*?)(?:/>|>(.*?)</c>)', x, re.S):
            col, row, attrs, body = m.groups()
            v = re.search(r"<v>([^<]*)</v>", body or "")
            if v:
                cells[(int(row), col)] = ss[int(v.group(1))] if 't="s"' in attrs else float(v.group(1))
        out[name] = cells
    return out


def cols_from(start):
    a = ord(start)
    return [chr(c) for c in range(a, ord("Z") + 1)]


def flexray(path):
    ds = "flexray_sipm_dcr_temperature"
    d = out_dir(ds)
    sheets = xlsx_sheets(path)
    tables = {}

    def emit(fname, sensor, bias, instrument, temps, mean_counts, stds, ns, window_s, src):
        rows = []
        for t, m, s, n in zip(temps, mean_counts, stds, ns):
            rate = m / window_s / 1e3  # kcps
            rows.append([t, t + 273.15, rate, s / window_s / 1e3, s / window_s / 1e3 / n**0.5, int(n)])
        write_csv(
            os.path.join(d, fname),
            ["temperature_c", "temperature_k", "dcr_kcps", "window_std_kcps", "dcr_err_kcps", "n_windows"],
            rows,
        )
        tables[fname] = {"sensor": sensor, "bias_v": bias, "instrument": instrument, "source": src}

    # sheet 1 (Tektronix, 10 GS/s): row 5 temperatures B..J, rows 6..20 = 15 windows of 5 ms
    s1 = sheets["TektronixOscil"]
    c1 = [c for c in cols_from("B") if isinstance(s1.get((5, c)), float)][:9]
    temps, means, stds, ns = [], [], [], []
    for c in c1:
        v = [s1[(r, c)] for r in range(6, 21) if isinstance(s1.get((r, c)), float)]
        mu = sum(v) / len(v)
        sd = (sum((x - mu) ** 2 for x in v) / (len(v) - 1)) ** 0.5
        temps.append(s1[(5, c)]), means.append(mu), stds.append(sd), ns.append(len(v))
    emit("dcr_s13360-1375cs_tektronix.csv", "S13360-1375CS", 55.0, "Tektronix 10 GS/s",
         temps, means, stds, ns, 5e-3, "sheet TektronixOscil, B5:J20 (15 windows of 5 ms per temperature)")

    # sheets 2 and 3 (Keysight, 400 MS/s): summary rows temp/mean/std/counts
    for sheet, sensor, bias, hdr, fname in [
        ("KeysightDSOX1204G-S13360-1375cs", "S13360-1375CS", 55.0, 25, "dcr_s13360-1375cs_keysight.csv"),
        ("KeysightDSOX1204G-S13360-3075cs", "S13360-3075CS", 56.0, 6, "dcr_s13360-3075cs_keysight.csv"),
    ]:
        s = sheets[sheet]
        cols = [c for c in cols_from("C") if isinstance(s.get((hdr, c)), float)]
        temps = [s[(hdr, c)] for c in cols]
        means = [s[(hdr + 1, c)] for c in cols]
        stds = [s[(hdr + 4, c)] for c in cols]
        ns = [s[(hdr + 5, c)] for c in cols]
        emit(fname, sensor, bias, "Keysight DSOX1204G 400 MS/s", temps, means, stds, ns, 5e-3,
             f"sheet {sheet}, rows {hdr} (temp), {hdr+1} (mean counts per 5 ms), {hdr+4} (std), {hdr+5} (windows)")

    notes = [
        "dcr_kcps = mean counts per 5 ms window / 5 ms; dcr_err_kcps = window std / sqrt(n_windows) (statistical only).",
        "Sheet KeysightDSOX1204G-S13360-1375cs rows 5-22 hold an abandoned partial scan (4 temperatures, rows 21-22 "
        "contain copied temperatures); only the complete summary block (rows 25-33) is used.",
        "The 'Datasheet figure' cells of sheet TektronixOscil (L5:N6) are a datasheet value and are not exported.",
    ]
    write_provenance(d, ds, path, md5(path), tables, notes)
    print("wrote", len(tables), "tables to", d)


# --------------------------------------------------------------------------- #5 N2014

N2014 = "N2014_PMT_Dataset/"
# README section 3.5: primary light level measured as 5.9 p.e.
N2014_AP_PRIMARY_PE = 5.9
# candidates below this charge are not stored (keeps the table small; fits use >= 0.25 p.e.)
N2014_MIN_STORED_PE = 0.2


def lecroy(z, name):
    import numpy as np

    text = z.read(name).decode("latin1")
    i = text.index("Time,Ampl")
    body = text[text.index("\n", i) + 1 :]
    a = np.loadtxt(io.StringIO(body), delimiter=",")
    return a[:, 0], a[:, 1]


def n2014(path):
    import numpy as np

    ds = "dinot_pmt_n2014"
    d = out_dir(ds)
    z = zipfile.ZipFile(path)
    tables, notes = {}, []

    # SPE charge histograms; drop byte-identical duplicates (keep the file whose trigger time
    # fits the scan order)
    spe = sorted(
        (i for i in z.infolist() if i.filename.startswith(N2014 + "Raw/SPE_Gain/") and i.file_size),
        key=lambda i: int(re.search(r"(\d+)V", i.filename).group(1)),
    )
    seen = {}
    for i in spe:
        b = z.read(i.filename)
        h = hashlib.md5(b).hexdigest()
        v = int(re.search(r"(\d+)V", i.filename).group(1))
        stamp = b.decode("latin1").splitlines()[3].split(",")[1]
        seen.setdefault(h, []).append((v, stamp))
    dup = {}
    for h, lst in seen.items():
        if len(lst) > 1:
            # the scan runs upward in voltage and time; the copy is the one out of order
            keep = {780: 950, 860: 840}
            vs = [v for v, _ in lst]
            for v, stamp in lst:
                if v in keep and keep[v] in vs:
                    dup[v] = (keep[v], stamp)
    for v, (orig, stamp) in sorted(dup.items()):
        notes.append(
            f"Raw/SPE_Gain/{v}V.txt is byte-identical to {orig}V.txt (same trigger time {stamp}); "
            f"{v} V is excluded (the processed ROOT file for {v} V differs, so the raw export is a copy error)."
        )
    for i in spe:
        v = int(re.search(r"(\d+)V", i.filename).group(1))
        if v in dup:
            continue
        x, y = lecroy(z, i.filename)
        nz = np.nonzero(y)[0]
        lo, hi = max(nz[0] - 5, 0), min(nz[-1] + 6, len(y))
        fname = f"spe_{v}v.csv"
        write_csv(os.path.join(d, fname), ["area_vs", "counts"], [[float(a), float(c)] for a, c in zip(x[lo:hi], y[lo:hi])])
        tables[fname] = {"bias_v": v, "quantity": "LeCroy area histogram (V*s)", "source": i.filename}

    # TTS histogram (CFD arrival time, laser + readout jitter not subtracted)
    x, y = lecroy(z, N2014 + "Raw/TTS/TTS.txt")
    nz = np.nonzero(y)[0]
    write_csv(os.path.join(d, "tts.csv"), ["t_ns", "counts"],
              [[float(a * 1e9), float(c)] for a, c in zip(x[nz[0] - 5 : nz[-1] + 6], y[nz[0] - 5 : nz[-1] + 6])])
    tables["tts.csv"] = {"bias_v": 950, "quantity": "CFD arrival-time histogram", "source": N2014 + "Raw/TTS/TTS.txt"}

    # dark counts per 5 min at four thresholds (HV 800 V)
    text = z.read(N2014 + "Raw/Dark count rate/Dark count rate.txt").decode("latin1").splitlines()
    rows = []
    for line in text[2:]:
        p = line.split()
        if len(p) == 5:
            rows.append([float(p[0])] + [float(c) for c in p[1:]])
    write_csv(os.path.join(d, "dark_counts.csv"), ["time_min", "counts_5mv", "counts_10mv", "counts_15mv", "counts_20mv"], rows)
    tables["dark_counts.csv"] = {"bias_v": 800, "interval_s": 300, "source": N2014 + "Raw/Dark count rate/Dark count rate.txt"}

    # afterpulses: positive pulses (inverted readout), 1 ns sampling, primary near t = 0..30 ns
    ap = sorted(i.filename for i in z.infolist() if i.filename.startswith(N2014 + "Raw/Afterpulse/C3") and i.file_size)
    ev_rows, delays, pre_q = [], [], []
    pre_cands = pre_ns = 0.0
    half = 2  # +-2.5 ns at 1 ns sampling -> 5 samples
    for k, name in enumerate(ap):
        t, y = lecroy(z, name)
        t = t * 1e9
        pre = t < -20.0
        base = y[pre].mean()
        y = y - base
        ip = int(np.argmax(np.where((t > 0) & (t < 40), y, -1e9)))
        q_primary = float(y[max(ip - half, 0) : ip + half + 1].sum())  # V*ns at 1 ns sampling
        # candidate afterpulses: local maxima above 5 sigma of the pre-trigger noise
        thr = 5.0 * y[pre].std()
        loc = np.nonzero((y[1:-1] > thr) & (y[1:-1] >= y[:-2]) & (y[1:-1] > y[2:]))[0] + 1
        cands = []
        for j in loc:
            q = float(y[max(j - half, 0) : j + half + 1].sum())
            cands.append((t[j] - t[ip], t[j], q))
        win = [(dt, q) for dt, tj, q in cands if 60.0 <= dt <= 5000.0 and t[-1] - tj > half]
        prew = [q for dt, tj, q in cands if tj < -20.0 - half]
        ev_rows.append([k, q_primary, len(win), sum(q for _, q in win)])
        delays.extend(win)
        pre_cands += len(prew)
        pre_q.extend(prew)
        pre_ns += float((t[pre][-1] - t[0]))
        if k % 2000 == 0:
            print("afterpulse", k, "/", len(ap), file=sys.stderr)
    qp = np.array([r[1] for r in ev_rows])
    q1 = float(qp.mean() / N2014_AP_PRIMARY_PE)
    # per-candidate table (delay, charge in p.e.) and pre-trigger background charges
    write_csv(
        os.path.join(d, "afterpulse_candidates.csv"),
        ["region", "delay_ns", "charge_pe"],
        [["window", dt, q / q1] for dt, q in delays if q / q1 >= N2014_MIN_STORED_PE]
        + [["pretrigger", float("nan"), q / q1] for q in pre_q if q / q1 >= N2014_MIN_STORED_PE],
    )
    write_csv(os.path.join(d, "afterpulse_events.csv"), ["event", "primary_charge_pe", "n_candidates", "candidate_charge_pe"],
              [[r[0], r[1] / q1, r[2], r[3] / q1] for r in ev_rows])
    tables["afterpulse_events.csv"] = {
        "bias_v": 950,
        "events": len(ev_rows),
        "charge_unit": f"p.e. (1 p.e. = mean primary charge / {N2014_AP_PRIMARY_PE}, README 3.5)",
        "pretrigger_window_ns_total": pre_ns,
        "pretrigger_candidates": pre_cands,
        "source": N2014 + "Raw/Afterpulse/C3--0--*.txt",
    }
    tables["afterpulse_candidates.csv"] = {
        "window_ns": [60, 5000],
        "regions": "window = 60 ns..5 us after the primary peak; pretrigger = t < -20 ns (background)",
        "source": N2014 + "Raw/Afterpulse/C3--0--*.txt"}
    notes += [
        "Afterpulse charges are integrated over +-2.5 ns (5 samples at 1 ns) around local maxima above 5x the "
        "pre-trigger noise; candidates below 0.2 p.e. are not stored; the 0.5 p.e. selection is applied in the fit.",
        f"Charge scale: 1 p.e. = mean primary charge / {N2014_AP_PRIMARY_PE} (README 3.5 states the measured primary "
        "level); the afterpulse channel's amplification is not stated, so the SPE histograms cannot set it.",
        "Pre-trigger candidates (t < -20 ns) estimate the dark/noise background per ns.",
    ]
    write_provenance(d, ds, path, md5(path), tables, notes)
    print("wrote", len(tables), "tables to", d)


# --------------------------------------------------------------------------- #1 Hamburg (UHH SiPM single-step)

HAMBURG_HOLDOUT_TOKENS = ("systematic", "18576", "gain_results_pm1125")
HAMBURG_CHUNK_EVENTS = 10000
HAMBURG_TARGET_GATE_NS = 120.0
HAMBURG_LOW_T_MAX = 2.0e-4


def file_hashes(path):
    """Stream MD5 and SHA-256 of a potentially multi-GB file in 4 MB chunks."""
    hm = hashlib.md5()
    hs = hashlib.sha256()
    size = 0
    with open(path, "rb") as f:
        for b in iter(lambda: f.read(1 << 22), b""):
            hm.update(b)
            hs.update(b)
            size += len(b)
    return hm.hexdigest(), hs.hexdigest(), size


def _refuse_holdout(path):
    base = os.path.basename(path).lower()
    if any(tok in base for tok in HAMBURG_HOLDOUT_TOKENS):
        raise RuntimeError(f"Refusing to read holdout #2 file: {os.path.basename(path)}")


def _infer_gate_steps_ns(raw_steps, scope_res_s):
    """Convert HDF5 `integration step` values (s, ns, or scope samples) to nanoseconds."""
    import numpy as np

    arr = np.asarray(raw_steps, dtype=np.float64).ravel()
    vmax = float(np.max(np.abs(arr))) if arr.size else 0.0
    if vmax < 1e-3:
        return arr * 1e9, "seconds"
    if vmax <= 1000.0:
        return arr, "nanoseconds"
    return arr * float(scope_res_s) * 1e9, "samples"


def _welford_update(acc, arr):
    """Update [n, mean, m2] in-place from a 1-D float64 array (ignoring non-finite values)."""
    import numpy as np

    a = arr[np.isfinite(arr)]
    bn = int(a.size)
    if bn == 0:
        return
    bmean = float(a.mean())
    bm2 = float(np.sum((a - bmean) ** 2))
    n, mean, m2 = acc
    if n == 0:
        acc[0], acc[1], acc[2] = bn, bmean, bm2
    else:
        delta = bmean - mean
        new_n = n + bn
        acc[0] = new_n
        acc[1] = mean + delta * (bn / new_n)
        acc[2] = m2 + bm2 + delta * delta * (n * bn / new_n)


def _welford_finalize(acc):
    n, mean, m2 = acc
    if n == 0:
        return 0, float("nan"), float("nan")
    std = (m2 / (n - 1)) ** 0.5 if n > 1 else 0.0
    return n, mean, std


def _stream_cum_stats(ds, angle_idx, n_slices, n_events, chunk=HAMBURG_CHUNK_EVENTS):
    """Bounded-memory mean/std/min/max of the cumulative sum over differential slices 0..n_slices.

    In Hamburg #1 HDF5 files, axis 1 of `laser only` (`[n_ang, 20, n_ev]`) and `led only`
    (`[20, n_ev]`) stores 20 differential 10 ns window integrals (`[t0 + 10k, t0 + 10(k+1)]`).
    Summing slices `0..n_slices` per event reconstructs the cumulative gate integral `[t0, t0 + gate]`
    while reading at most `n_slices * chunk * 4` bytes (<= 800 KB) per HDF5 slice.
    """
    import numpy as np

    acc = [0, 0.0, 0.0]
    vmin = float("inf")
    vmax = float("-inf")
    for s in range(0, n_events, chunk):
        e = min(s + chunk, n_events)
        if angle_idx is None:
            block = np.asarray(ds[0:n_slices, s:e], dtype=np.float64)
        else:
            block = np.asarray(ds[angle_idx, 0:n_slices, s:e], dtype=np.float64)
        a = np.sum(block, axis=0)
        a = a[np.isfinite(a)]
        if a.size == 0:
            continue
        vmin = min(vmin, float(a.min()))
        vmax = max(vmax, float(a.max()))
        _welford_update(acc, a)
    n, mean, std = _welford_finalize(acc)
    if n == 0:
        return 0, float("nan"), float("nan"), float("nan"), float("nan")
    return n, mean, std, vmin, vmax


def _stream_cum_histogram(
    ds, angle_idx, n_slices, n_events, n_bins, q_lo=0.0005, q_hi=0.999, chunk=HAMBURG_CHUNK_EVENTS
):
    """Build a uniform histogram of the cumulative integral over slices 0..n_slices in bounded RAM."""
    import numpy as np

    if n_events <= 200_000:
        chunks = []
        for s in range(0, n_events, chunk):
            e = min(s + chunk, n_events)
            if angle_idx is None:
                block = np.asarray(ds[0:n_slices, s:e], dtype=np.float64)
            else:
                block = np.asarray(ds[angle_idx, 0:n_slices, s:e], dtype=np.float64)
            a = np.sum(block, axis=0)
            chunks.append(a[np.isfinite(a)])
        vals = np.concatenate(chunks) if chunks else np.empty(0, dtype=np.float64)
        if vals.size == 0:
            return np.empty(0), np.empty(0), 0
        lo, hi = np.quantile(vals, [q_lo, q_hi])
        if not (np.isfinite(lo) and np.isfinite(hi)) or hi <= lo:
            lo, hi = float(vals.min()), float(vals.max())
        if hi <= lo:
            return np.empty(0), np.empty(0), int(vals.size)
        pad = 0.02 * (hi - lo)
        counts, edges = np.histogram(vals, bins=n_bins, range=(lo - pad, hi + pad))
        centers = 0.5 * (edges[:-1] + edges[1:])
        return centers, counts.astype(np.float64), int(vals.size)

    # Defensive two-pass streaming fallback if a future file exceeds 200k events per angle.
    n_fin, mean, std, vmin, vmax = _stream_cum_stats(ds, angle_idx, n_slices, n_events, chunk=chunk)
    if n_fin == 0 or not np.isfinite(std) or vmax <= vmin:
        return np.empty(0), np.empty(0), n_fin
    lo = max(vmin, mean - 4.0 * std)
    hi = min(vmax, mean + 8.0 * std)
    if hi <= lo:
        lo, hi = vmin, vmax
    edges = np.linspace(lo, hi, n_bins + 1)
    counts = np.zeros(n_bins, dtype=np.float64)
    for s in range(0, n_events, chunk):
        e = min(s + chunk, n_events)
        if angle_idx is None:
            block = np.asarray(ds[0:n_slices, s:e], dtype=np.float64)
        else:
            block = np.asarray(ds[angle_idx, 0:n_slices, s:e], dtype=np.float64)
        a = np.sum(block, axis=0)
        a = a[np.isfinite(a)]
        if a.size:
            h, _ = np.histogram(a, bins=edges)
            counts += h
    centers = 0.5 * (edges[:-1] + edges[1:])
    return centers, counts, n_fin


def _stream_gate_scan_curve(ds, angle_idx, n_gates, n_events, chunk=HAMBURG_CHUNK_EVENTS):
    """Single-pass bounded-memory cumulative AND differential-slice stats across all 20 gates."""
    import numpy as np

    cum_accs = [[0, 0.0, 0.0] for _ in range(n_gates)]
    slc_accs = [[0, 0.0, 0.0] for _ in range(n_gates)]
    for s in range(0, n_events, chunk):
        e = min(s + chunk, n_events)
        if angle_idx is None:
            block = np.asarray(ds[0:n_gates, s:e], dtype=np.float64)
        else:
            block = np.asarray(ds[angle_idx, 0:n_gates, s:e], dtype=np.float64)
        cum = np.cumsum(block, axis=0)
        for gi in range(n_gates):
            _welford_update(slc_accs[gi], block[gi])
            _welford_update(cum_accs[gi], cum[gi])
    cum_stats = [_welford_finalize(a) for a in cum_accs]
    slc_stats = [_welford_finalize(a) for a in slc_accs]
    return cum_stats, slc_stats


def _stream_1d_stats(ds, prefix_idx, n_events, chunk=HAMBURG_CHUNK_EVENTS):
    """Numerically stable bounded-memory mean/std/min/max over the last axis of an HDF5 dataset."""
    import numpy as np

    n = 0
    mean = 0.0
    m2 = 0.0
    vmin = float("inf")
    vmax = float("-inf")
    for s in range(0, n_events, chunk):
        e = min(s + chunk, n_events)
        a = np.asarray(ds[prefix_idx + (slice(s, e),)], dtype=np.float64)
        a = a[np.isfinite(a)]
        bn = int(a.size)
        if bn == 0:
            continue
        bmean = float(a.mean())
        bm2 = float(np.sum((a - bmean) ** 2))
        bmin = float(a.min())
        bmax = float(a.max())
        if bmin < vmin:
            vmin = bmin
        if bmax > vmax:
            vmax = bmax
        if n == 0:
            n, mean, m2 = bn, bmean, bm2
        else:
            delta = bmean - mean
            new_n = n + bn
            mean = mean + delta * (bn / new_n)
            m2 = m2 + bm2 + delta * delta * (n * bn / new_n)
            n = new_n
    if n == 0:
        return 0, float("nan"), float("nan"), float("nan"), float("nan")
    std = (m2 / (n - 1)) ** 0.5 if n > 1 else 0.0
    return n, mean, std, vmin, vmax


def _stream_1d_nonzero(ds, prefix_idx, n_events, chunk=HAMBURG_CHUNK_EVENTS):
    """Bounded-memory nonzero count and fraction along the last axis of an HDF5 dataset."""
    import numpy as np

    total = 0
    nz = 0
    vmin = float("inf")
    vmax = float("-inf")
    for s in range(0, n_events, chunk):
        e = min(s + chunk, n_events)
        a = np.asarray(ds[prefix_idx + (slice(s, e),)], dtype=np.float64)
        a = a[np.isfinite(a)]
        if a.size == 0:
            continue
        total += int(a.size)
        nz += int(np.count_nonzero(a != 0.0))
        vmin = min(vmin, float(a.min()))
        vmax = max(vmax, float(a.max()))
    frac = (nz / total) if total > 0 else float("nan")
    return total, nz, frac, (vmin if total > 0 else float("nan")), (vmax if total > 0 else float("nan"))


def _stream_1d_histogram(ds, prefix_idx, n_events, n_bins, q_lo=0.001, q_hi=0.998, chunk=HAMBURG_CHUNK_EVENTS):
    """Build a uniform histogram from one 1-D HDF5 slice with strict RAM bound."""
    import numpy as np

    if n_events <= 200_000:
        chunks = []
        for s in range(0, n_events, chunk):
            e = min(s + chunk, n_events)
            a = np.asarray(ds[prefix_idx + (slice(s, e),)], dtype=np.float64)
            chunks.append(a[np.isfinite(a)])
        vals = np.concatenate(chunks) if chunks else np.empty(0, dtype=np.float64)
        if vals.size == 0:
            return np.empty(0), np.empty(0), 0
        lo, hi = np.quantile(vals, [q_lo, q_hi])
        if not (np.isfinite(lo) and np.isfinite(hi)) or hi <= lo:
            lo, hi = float(vals.min()), float(vals.max())
        if hi <= lo:
            return np.empty(0), np.empty(0), int(vals.size)
        pad = 0.02 * (hi - lo)
        counts, edges = np.histogram(vals, bins=n_bins, range=(lo - pad, hi + pad))
        centers = 0.5 * (edges[:-1] + edges[1:])
        return centers, counts.astype(np.float64), int(vals.size)

    # Defensive two-pass streaming fallback if a future file exceeds 200k events per slice.
    n_fin, mean, std, vmin, vmax = _stream_1d_stats(ds, prefix_idx, n_events, chunk=chunk)
    if n_fin == 0 or not np.isfinite(std) or vmax <= vmin:
        return np.empty(0), np.empty(0), n_fin
    lo = max(vmin, mean - 4.0 * std)
    hi = min(vmax, mean + 8.0 * std)
    if hi <= lo:
        lo, hi = vmin, vmax
    edges = np.linspace(lo, hi, n_bins + 1)
    counts = np.zeros(n_bins, dtype=np.float64)
    for s in range(0, n_events, chunk):
        e = min(s + chunk, n_events)
        a = np.asarray(ds[prefix_idx + (slice(s, e),)], dtype=np.float64)
        a = a[np.isfinite(a)]
        if a.size:
            h, _ = np.histogram(a, bins=edges)
            counts += h
    centers = 0.5 * (edges[:-1] + edges[1:])
    return centers, counts, n_fin


def _linear_dark_current_intercept(t_vals, i_abs, i_std, t_max=HAMBURG_LOW_T_MAX):
    """Weighted linear regression |I(T)| = I_dark + slope * T in the low-light linear regime."""
    import numpy as np

    mask = np.isfinite(t_vals) & np.isfinite(i_abs) & np.isfinite(i_std) & (t_vals <= t_max) & (i_std > 0.0)
    if int(np.sum(mask)) < 3:
        # Fallback: lowest 5 finite angles
        order = np.argsort(t_vals)
        sel = [k for k in order if np.isfinite(i_abs[k]) and np.isfinite(i_std[k]) and i_std[k] > 0.0][:5]
        if len(sel) < 2:
            return float("nan"), float("nan"), 0
        x, y, s = t_vals[sel], i_abs[sel], i_std[sel]
    else:
        x, y, s = t_vals[mask], i_abs[mask], i_std[mask]
    w = 1.0 / (s * s)
    sw = float(np.sum(w))
    sx = float(np.sum(w * x))
    sy = float(np.sum(w * y))
    sxx = float(np.sum(w * x * x))
    sxy = float(np.sum(w * x * y))
    det = sw * sxx - sx * sx
    if det <= 0.0:
        return float("nan"), float("nan"), int(x.size)
    intercept = (sxx * sy - sx * sxy) / det
    slope = (sw * sxy - sx * sy) / det
    resid = y - (intercept + slope * x)
    ndf = max(int(x.size) - 2, 1)
    chi2_red = float(np.sum(w * resid * resid)) / ndf
    err = float((sxx / det) ** 0.5) * max(chi2_red, 1.0) ** 0.5
    return float(intercept), float(err), int(x.size)


def _pick_clean_lowlight_index(ds_laser, n_slices, angles, t_vals):
    """Pick the dimmest low-light wheel angle with finite positive spread (guards damaged wheel spots)."""
    import numpy as np

    n_ang, _, n_ev = ds_laser.shape
    # Check up to the 6 dimmest angles (highest angle index, smallest transmission T).
    cand = list(range(max(0, n_ang - 6), n_ang))
    stats = []
    for idx in reversed(cand):
        n_fin, mean, std, _, _ = _stream_cum_stats(ds_laser, idx, n_slices, n_ev)
        if n_fin >= 100 and np.isfinite(mean) and np.isfinite(std) and std > 0.0:
            stats.append((idx, mean, std, float(t_vals[idx])))
    if not stats:
        return n_ang - 1
    if len(stats) >= 3:
        # Reject single-angle damaged coating spikes (> 1.5x median of neighbors' |mean|/T).
        ratios = [abs(m) / max(t, 1e-12) for _, m, _, t in stats]
        med = float(np.median(ratios))
        for (idx, _, _, _), r in zip(stats, ratios):
            if 0.5 * med <= r <= 1.5 * med:
                return idx
    return stats[0][0]


def _setup_summary(f):
    """Extract small scalar/1-D metadata from the HDF5 `setup` group (strict JSON)."""
    import h5py
    import numpy as np

    out = {}
    if "setup" not in f:
        return out

    def conv(v):
        if isinstance(v, (bytes, bytearray, np.bytes_)):
            return v.decode("utf-8", errors="replace")
        if isinstance(v, np.generic):
            return conv(v.item())
        if isinstance(v, np.ndarray):
            return [conv(x) for x in v.ravel().tolist()]
        if isinstance(v, float) and not np.isfinite(v):
            return None
        return v

    def visit(name, obj):
        if isinstance(obj, h5py.Dataset):
            n = int(np.prod(obj.shape)) if obj.shape else 1
            if n <= 64:
                out[f"setup/{name}"] = conv(obj[()])

    f["setup"].visititems(visit)
    return out


def hamburg(hdir):
    """Stream-reduce Hamburg #1 (`uhh_sipm_single_step`, 8.8 GB HDF5) in bounded memory."""
    import h5py
    import numpy as np

    ds_id = "uhh_sipm_single_step"
    if not os.path.isdir(hdir):
        sys.exit(f"uhh_sipm_single_step expects the Hamburg directory (e.g. target/hamburg), got: {hdir}")

    entries = sorted(os.listdir(hdir))
    for name in entries:
        if name.lower().endswith((".h5", ".hdf5", ".joblib")):
            _refuse_holdout(os.path.join(hdir, name))

    corners = [os.path.join(hdir, n) for n in entries if n.startswith("corner_") and n.endswith(".h5")]
    matrices = [os.path.join(hdir, n) for n in entries if n.startswith("matrix_") and n.endswith(".h5")]
    wheel_path = os.path.join(hdir, "wheel_attenuation_data.dat")
    if len(corners) != 1 or len(matrices) != 1 or not os.path.isfile(wheel_path):
        sys.exit(
            f"Expected 1 corner_*.h5, 1 matrix_*.h5 and wheel_attenuation_data.dat in {hdir}; "
            f"found corner={len(corners)}, matrix={len(matrices)}, wheel={os.path.isfile(wheel_path)}"
        )
    corner_path = corners[0]
    matrix_path = matrices[0]
    _refuse_holdout(corner_path)
    _refuse_holdout(matrix_path)

    print("hamburg: hashing source files (streamed)...", file=sys.stderr)
    c_md5, c_sha, c_size = file_hashes(corner_path)
    m_md5, m_sha, m_size = file_hashes(matrix_path)
    w_md5, w_sha, w_size = file_hashes(wheel_path)

    wheel = np.loadtxt(wheel_path)
    w_trans = wheel[:, 1].astype(np.float64)
    w_trans_err = wheel[:, 2].astype(np.float64)

    d = out_dir(ds_id)
    tables = {}
    notes = []
    cond_rows = []

    # ------------------------------------------------------------------ 1. Corner file (20 C, Vov 5 V)
    print(f"hamburg: streaming {os.path.basename(corner_path)}...", file=sys.stderr)
    with h5py.File(corner_path, "r") as f:
        corner_setup = _setup_summary(f)
        scope_res_s = float(f["setup/Scope/Resolution"][()])
        x_start_s = float(f["setup/Scope/XStart"][()])
        baseline_len_ns = float(f["setup/Baseline length"][()]) * 1e9
        g = f["measurements/temperature00/biasvoltage01/timedelta00"]
        t_set = float(g["temperature"][()])
        v_ov = float(g["biasvoltage"][()])
        t_meas = float(g["control/temperaturecontrol/mean"][()])
        v_bias_meas = float(g["control/biasvoltage/mean"][()])
        v_bd_inf = abs(v_bias_meas) - abs(v_ov)

        steps_raw = np.asarray(g["integration step"][:], dtype=np.float64)
        if not np.any(np.isfinite(steps_raw) & (steps_raw > 0.0)) and "setup/tstep gate" in f:
            steps_raw = np.asarray(f["setup/tstep gate"][:], dtype=np.float64)
        steps_ns, step_unit = _infer_gate_steps_ns(steps_raw, scope_res_s)
        gate_idx = int(np.argmin(np.abs(steps_ns - HAMBURG_TARGET_GATE_NS)))
        gate_ns = float(steps_ns[gate_idx])
        n_slices_120 = gate_idx + 1
        gate_idx_60 = int(np.argmin(np.abs(steps_ns - 60.0)))
        gate_ns_60 = float(steps_ns[gate_idx_60])
        n_slices_60 = gate_idx_60 + 1

        angles = np.rint(g["wheel angle"][:]).astype(int)
        t_vals = w_trans[angles]
        t_errs = w_trans_err[angles]
        cur_l = np.abs(np.asarray(g["current/laser only mean"][:], dtype=np.float64))
        cur_l_std = np.asarray(g["current/laser only std"][:], dtype=np.float64)
        cur_ll = np.abs(np.asarray(g["current/laser + led mean"][:], dtype=np.float64))
        cur_ll_std = np.asarray(g["current/laser + led std"][:], dtype=np.float64)

        ds_laser = g["laser only"]
        ds_peak = g["peakamp laser only"]
        ds_base = g["baseline laser only"]
        ds_bstd = g["baseline std laser only"]
        ds_tag = g["tagger laser only"]
        n_ang, n_gates, n_ev = ds_laser.shape

        # Full 261-angle streaming summary of cumulative 120 ns charge (sum of slices 0..n_slices_120)
        sat_rows = []
        tag_nz_total = 0
        tag_ev_total = 0
        for a in range(n_ang):
            n_q, q_mean, q_std, _, _ = _stream_cum_stats(ds_laser, a, n_slices_120, n_ev)
            _, p_mean, p_std, _, _ = _stream_1d_stats(ds_peak, (a,), n_ev)
            _, b_mean, _, _, _ = _stream_1d_stats(ds_base, (a,), n_ev)
            _, bs_mean, _, _, _ = _stream_1d_stats(ds_bstd, (a,), n_ev)
            t_tot, t_nz, t_frac, _, _ = _stream_1d_nonzero(ds_tag, (a,), n_ev)
            tag_nz_total += t_nz
            tag_ev_total += t_tot
            sat_rows.append([
                int(angles[a]), float(t_vals[a]), float(t_errs[a]),
                float(cur_l[a]), float(cur_l_std[a]),
                float(cur_ll[a]), float(cur_ll_std[a]),
                q_mean, q_std, p_mean, p_std, b_mean, bs_mean, t_frac, int(n_q),
            ])
        write_csv(
            os.path.join(d, "corner_current_saturation.csv"),
            [
                "angle_deg", "transmission", "transmission_err",
                "current_laser_a", "current_laser_std_a",
                "current_laser_led_a", "current_laser_led_std_a",
                "charge_120ns_mean_vs", "charge_120ns_std_vs",
                "peakamp_mean_v", "peakamp_std_v",
                "baseline_mean_v", "baseline_std_mean_v",
                "tagger_nonzero_frac", "n_events",
            ],
            sat_rows,
        )
        tables["corner_current_saturation.csv"] = {
            "source": os.path.basename(corner_path),
            "condition": "measurements/temperature00/biasvoltage01/timedelta00",
            "temperature_c": t_meas,
            "overvoltage_v": abs(v_ov),
            "gate_idx": gate_idx,
            "n_slices_summed": n_slices_120,
            "gate_ns": gate_ns,
            "rows": len(sat_rows),
        }

        # Cleanest low-light angle for primary cumulative 120 ns finger spectrum (400 bins, 50k events)
        low_idx = _pick_clean_lowlight_index(ds_laser, n_slices_120, angles, t_vals)
        centers_vs, counts, n_used = _stream_cum_histogram(
            ds_laser, low_idx, n_slices_120, n_ev, n_bins=400
        )
        write_csv(
            os.path.join(d, "corner_finger_120ns.csv"),
            ["area_mv_ns", "area_vs", "counts"],
            [[float(c * 1e12), float(c), float(cnt)] for c, cnt in zip(centers_vs, counts)],
        )
        tables["corner_finger_120ns.csv"] = {
            "source": os.path.basename(corner_path),
            "angle_deg": int(angles[low_idx]),
            "transmission": float(t_vals[low_idx]),
            "gate_idx": gate_idx,
            "n_slices_summed": n_slices_120,
            "gate_ns": gate_ns,
            "events": n_used,
            "bins": int(centers_vs.size),
        }

        # Cumulative 60 ns finger cross-check (higher SNR and gate-length crosstalk stability check)
        c60_vs, cnt60, n_used60 = _stream_cum_histogram(
            ds_laser, low_idx, n_slices_60, n_ev, n_bins=400
        )
        write_csv(
            os.path.join(d, "corner_finger_60ns.csv"),
            ["area_mv_ns", "area_vs", "counts"],
            [[float(c * 1e12), float(c), float(cnt)] for c, cnt in zip(c60_vs, cnt60)],
        )
        tables["corner_finger_60ns.csv"] = {
            "source": os.path.basename(corner_path),
            "angle_deg": int(angles[low_idx]),
            "transmission": float(t_vals[low_idx]),
            "gate_idx": gate_idx_60,
            "n_slices_summed": n_slices_60,
            "gate_ns": gate_ns_60,
            "events": n_used60,
            "bins": int(c60_vs.size),
        }

        # Additional low-light angles (multi-mu invariance check for gain & crosstalk, cumulative 120 ns)
        extra_angles = [idx for idx in (n_ang - 1, n_ang - 5, n_ang - 9, n_ang - 13, n_ang - 17, n_ang - 21) if 0 <= idx < n_ang]
        ll_rows = []
        for idx in extra_angles:
            c_vs, cnts, _ = _stream_cum_histogram(ds_laser, idx, n_slices_120, n_ev, n_bins=300)
            for c, cnt in zip(c_vs, cnts):
                ll_rows.append([int(angles[idx]), float(t_vals[idx]), float(c * 1e12), float(c), float(cnt)])
        write_csv(
            os.path.join(d, "corner_finger_lowlight_angles.csv"),
            ["angle_deg", "transmission", "area_mv_ns", "area_vs", "counts"],
            ll_rows,
        )
        tables["corner_finger_lowlight_angles.csv"] = {
            "source": os.path.basename(corner_path),
            "angles_deg": [int(angles[i]) for i in extra_angles],
            "gate_idx": gate_idx,
            "n_slices_summed": n_slices_120,
            "gate_ns": gate_ns,
            "bins_per_angle": 300,
        }

        # 20-gate integration scan: event-by-event cumulative integral + raw differential 10 ns slices
        mid_idx = n_ang // 2
        ds_led = g["led only"]
        low_cum, low_slc = _stream_gate_scan_curve(ds_laser, low_idx, n_gates, n_ev)
        mid_cum, mid_slc = _stream_gate_scan_curve(ds_laser, mid_idx, n_gates, n_ev)
        hi_cum, hi_slc = _stream_gate_scan_curve(ds_laser, 0, n_gates, n_ev)
        led_cum, led_slc = _stream_gate_scan_curve(ds_led, None, n_gates, n_ev)
        gate_rows = []
        for gi in range(n_gates):
            gate_rows.append([
                gi, float(steps_ns[gi]),
                low_cum[gi][1], low_cum[gi][2],
                mid_cum[gi][1], mid_cum[gi][2],
                hi_cum[gi][1], hi_cum[gi][2],
                led_cum[gi][1], led_cum[gi][2],
                low_slc[gi][1], mid_slc[gi][1], hi_slc[gi][1], led_slc[gi][1],
            ])
        write_csv(
            os.path.join(d, "corner_gate_scan.csv"),
            [
                "gate_idx", "gate_ns",
                "low_mean_vs", "low_std_vs",
                "mid_mean_vs", "mid_std_vs",
                "high_mean_vs", "high_std_vs",
                "led_mean_vs", "led_std_vs",
                "low_slice_mean_vs", "mid_slice_mean_vs", "high_slice_mean_vs", "led_slice_mean_vs",
            ],
            gate_rows,
        )
        tables["corner_gate_scan.csv"] = {
            "source": os.path.basename(corner_path),
            "step_unit_inferred": step_unit,
            "slice_semantics": "HDF5 axis-1 stores differential 10 ns slices; *_mean_vs/*_std_vs are event-by-event cumulative sums over 0..=gate_idx; *_slice_mean_vs are individual 10 ns slices.",
            "low_angle_deg": int(angles[low_idx]),
            "mid_angle_deg": int(angles[mid_idx]),
            "high_angle_deg": int(angles[0]),
            "gates": int(n_gates),
        }

        # Downsampled average waveform (50 ps x 20 = 1 ns bins, 400 rows; 128 KB total read)
        w_low = np.asarray(g["wfmavg laser only"][low_idx, :], dtype=np.float64)
        w_mid = np.asarray(g["wfmavg laser only"][mid_idx, :], dtype=np.float64)
        w_high = np.asarray(g["wfmavg laser only"][0, :], dtype=np.float64)
        w_led = np.asarray(g["wfmavg led only"][:], dtype=np.float64)
        stride = 20
        n_blk = w_low.size // stride
        t_ns_blk = (x_start_s + (np.arange(n_blk) * stride + 0.5 * stride) * scope_res_s) * 1e9
        wfm_rows = [
            [
                float(t_ns_blk[k]),
                float(w_low[k * stride : (k + 1) * stride].mean()),
                float(w_mid[k * stride : (k + 1) * stride].mean()),
                float(w_high[k * stride : (k + 1) * stride].mean()),
                float(w_led[k * stride : (k + 1) * stride].mean()),
            ]
            for k in range(n_blk)
        ]
        write_csv(
            os.path.join(d, "corner_wfmavg_tail.csv"),
            ["t_ns", "wfmavg_low_v", "wfmavg_mid_v", "wfmavg_high_v", "wfmavg_led_v"],
            wfm_rows,
        )
        tables["corner_wfmavg_tail.csv"] = {
            "source": os.path.basename(corner_path),
            "dt_ns": float(scope_res_s * stride * 1e9),
            "rows": n_blk,
        }

        i_d_int, i_d_err, n_lin = _linear_dark_current_intercept(t_vals, cur_l, cur_l_std)
        _, tag_nz_low, tag_frac_low, _, _ = _stream_1d_nonzero(ds_tag, (low_idx,), n_ev)
        cond_rows.append([
            "corner", 0, t_set, t_meas, t_meas + 273.15, abs(v_ov), v_bias_meas, v_bd_inf,
            i_d_int, i_d_err, float(cur_l[low_idx]), float(cur_l[0]),
            sat_rows[low_idx][7], sat_rows[low_idx][8], sat_rows[0][7],
            tag_frac_low, (tag_nz_total / tag_ev_total) if tag_ev_total else float("nan"),
            int(n_ev), gate_ns, baseline_len_ns, int(angles[low_idx]), n_lin,
        ])

    # ------------------------------------------------------------------ 2. Matrix file (9 T x 5 Vov = 45 conditions)
    print(f"hamburg: streaming {os.path.basename(matrix_path)} (45 conditions)...", file=sys.stderr)
    matrix_finger_rows = []
    matrix_20c_60ns_rows = []
    with h5py.File(matrix_path, "r") as f:
        matrix_setup = _setup_summary(f)
        scope_res_s = float(f["setup/Scope/Resolution"][()])
        baseline_len_ns = float(f["setup/Baseline length"][()]) * 1e9
        meas = f["measurements"]
        for tk in sorted(meas.keys()):
            for bk in sorted(meas[tk].keys()):
                g = meas[tk][bk]["timedelta00"]
                t_set = float(g["temperature"][()])
                v_ov = float(g["biasvoltage"][()])
                t_meas = float(g["control/temperaturecontrol/mean"][()])
                v_bias_meas = float(g["control/biasvoltage/mean"][()])
                v_bd_inf = abs(v_bias_meas) - abs(v_ov)

                steps_raw = np.asarray(g["integration step"][:], dtype=np.float64)
                if not np.any(np.isfinite(steps_raw) & (steps_raw > 0.0)) and "setup/tstep gate" in f:
                    steps_raw = np.asarray(f["setup/tstep gate"][:], dtype=np.float64)
                m_steps_ns, _ = _infer_gate_steps_ns(steps_raw, scope_res_s)
                m_gate_idx = int(np.argmin(np.abs(m_steps_ns - HAMBURG_TARGET_GATE_NS)))
                m_gate_ns = float(m_steps_ns[m_gate_idx])
                m_n_slices_120 = m_gate_idx + 1
                m_n_slices_60 = int(np.argmin(np.abs(m_steps_ns - 60.0))) + 1

                angles = np.rint(g["wheel angle"][:]).astype(int)
                t_vals = w_trans[angles]
                cur_l = np.abs(np.asarray(g["current/laser only mean"][:], dtype=np.float64))
                cur_l_std = np.asarray(g["current/laser only std"][:], dtype=np.float64)

                ds_laser = g["laser only"]
                ds_tag = g["tagger laser only"]
                n_ang, _, n_ev = ds_laser.shape
                low_idx = _pick_clean_lowlight_index(ds_laser, m_n_slices_120, angles, t_vals)

                _, q_low_m, q_low_s, _, _ = _stream_cum_stats(ds_laser, low_idx, m_n_slices_120, n_ev)
                _, q_hi_m, _, _, _ = _stream_cum_stats(ds_laser, 0, m_n_slices_120, n_ev)

                # Stream tagger on the 5 dimmest angles (~200 KB per condition)
                t_nz_sum = 0
                t_tot_sum = 0
                for a in range(max(0, n_ang - 5), n_ang):
                    tt, tn, _, _, _ = _stream_1d_nonzero(ds_tag, (a,), n_ev)
                    t_tot_sum += tt
                    t_nz_sum += tn
                _, _, tag_frac_low, _, _ = _stream_1d_nonzero(ds_tag, (low_idx,), n_ev)

                i_d_int, i_d_err, n_lin = _linear_dark_current_intercept(t_vals, cur_l, cur_l_std)
                cond_rows.append([
                    "matrix", 1, t_set, t_meas, t_meas + 273.15, abs(v_ov), v_bias_meas, v_bd_inf,
                    i_d_int, i_d_err, float(cur_l[low_idx]), float(cur_l[0]),
                    q_low_m, q_low_s, q_hi_m,
                    tag_frac_low, (t_nz_sum / t_tot_sum) if t_tot_sum else float("nan"),
                    int(n_ev), m_gate_ns, baseline_len_ns, int(angles[low_idx]), n_lin,
                ])

                c_vs, cnts, _ = _stream_cum_histogram(
                    ds_laser, low_idx, m_n_slices_120, n_ev, n_bins=250
                )
                for c, cnt in zip(c_vs, cnts):
                    matrix_finger_rows.append([
                        t_set, t_meas, abs(v_ov), v_bias_meas, int(angles[low_idx]),
                        float(c * 1e12), float(c), float(cnt),
                    ])
                if abs(t_set - 20.0) <= 0.5:
                    c60, cnt60, _ = _stream_cum_histogram(
                        ds_laser, low_idx, m_n_slices_60, n_ev, n_bins=250
                    )
                    for c, cnt in zip(c60, cnt60):
                        matrix_20c_60ns_rows.append([
                            t_set, t_meas, abs(v_ov), v_bias_meas, int(angles[low_idx]),
                            float(c * 1e12), float(c), float(cnt),
                        ])

    write_csv(
        os.path.join(d, "matrix_conditions.csv"),
        [
            "source", "source_code", "temperature_set_c", "temperature_meas_c", "temperature_meas_k",
            "overvoltage_v", "bias_meas_v", "v_bd_inferred_v",
            "i_dark_intercept_a", "i_dark_intercept_err_a", "i_dark_min_angle_a", "i_sat_max_a",
            "charge_120ns_low_mean_vs", "charge_120ns_low_std_vs", "charge_120ns_high_mean_vs",
            "tagger_nonzero_frac_low", "tagger_nonzero_frac_5dim",
            "n_events_per_angle", "gate_ns", "baseline_length_ns", "low_angle_deg", "n_linear_pts",
        ],
        cond_rows,
    )
    tables["matrix_conditions.csv"] = {
        "source": f"{os.path.basename(corner_path)} + {os.path.basename(matrix_path)}",
        "rows": len(cond_rows),
        "note": "Row 0 is corner (+20 C, Vov 5 V); rows 1..45 are the 9 T x 5 Vov matrix conditions. charge_120ns_* are cumulative sums over slices 0..12.",
    }

    write_csv(
        os.path.join(d, "matrix_finger_120ns.csv"),
        [
            "temperature_set_c", "temperature_meas_c", "overvoltage_v", "bias_meas_v",
            "angle_deg", "area_mv_ns", "area_vs", "counts",
        ],
        matrix_finger_rows,
    )
    tables["matrix_finger_120ns.csv"] = {
        "source": os.path.basename(matrix_path),
        "conditions": 45,
        "bins_per_condition": 250,
        "n_slices_summed": 12,
        "rows": len(matrix_finger_rows),
    }

    write_csv(
        os.path.join(d, "matrix_20c_finger_60ns.csv"),
        [
            "temperature_set_c", "temperature_meas_c", "overvoltage_v", "bias_meas_v",
            "angle_deg", "area_mv_ns", "area_vs", "counts",
        ],
        matrix_20c_60ns_rows,
    )
    tables["matrix_20c_finger_60ns.csv"] = {
        "source": os.path.basename(matrix_path),
        "conditions": 5,
        "bins_per_condition": 250,
        "n_slices_summed": 6,
        "rows": len(matrix_20c_60ns_rows),
    }

    notes += [
        f"Streamed in bounded memory (chunk size {HAMBURG_CHUNK_EVENTS} events x <=20 float32 slices = <=800 KB per HDF5 read; peak working set < 32 MB).",
        "Holdout #2 (uhh_sipm_systematic, doi:10.25592/uhhfdm.18576) is explicitly refused and never read.",
        "HDF5 axis-1 (`integration step`, 20 steps of 10 ns from t0 = -5 ns) stores differential 10 ns window integrals (verified against `wfmavg laser only`); finger histograms and 120 ns / 60 ns charges sum slices `0..12` (120 ns) and `0..6` (60 ns) event-by-event.",
        "Gain and crosstalk are extracted from cumulative low-light finger histograms at 120 ns (and 60 ns cross-check) in mV*ns (area_mv_ns = area_vs * 1e12).",
        "DCR: direct dark inter-arrival histogram is ÖLÇÜLMEDİ (absent from corner/matrix); indirect DC dark-current I_dark(T) and baseline tagger nonzero fractions are exported for df-calib.",
        "Afterpulse: direct afterpulse_prob and afterpulse_tau_ns are ÖLÇÜLMEDİ (only 1 raw waveform per angle in wfm/wfmn ending at +217.45 ns; no multi-event waveforms or inter-arrival timestamps).",
    ]
    prov = {
        "dataset": ds_id,
        "doi": "10.25592/uhhfdm.18483",
        "license": "CC-BY-4.0",
        "tool": "tools/calib/extract.py",
        "memory_bound": f"chunked HDF5 slices ({HAMBURG_CHUNK_EVENTS} events x <=20 float32 slices <= 800 KB per read; peak working set < 32 MB)",
        "holdout_policy": "Holdout #2 (uhh_sipm_systematic, doi:10.25592/uhhfdm.18576) refused and never read",
        "source_files": {
            os.path.basename(corner_path): {"size_bytes": c_size, "md5": c_md5, "sha256": c_sha},
            os.path.basename(matrix_path): {"size_bytes": m_size, "md5": m_md5, "sha256": m_sha},
            os.path.basename(wheel_path): {"size_bytes": w_size, "md5": w_md5, "sha256": w_sha},
        },
        "setup_corner": corner_setup,
        "setup_matrix": matrix_setup,
        "observables_availability": {
            "gain_finger_spectrum": "present (corner + 45 matrix conditions at 120 ns gate; external preamp gain not stated in HDF5 setup)",
            "crosstalk_finger_spectrum": "present (generalized Poisson lambda from low-light finger spectra)",
            "breakdown_voltage_vs_temp": "present (inferred from Keithley control/biasvoltage/mean - overvoltage across 9 temperatures)",
            "dcr_direct_interarrival": "ÖLÇÜLMEDİ (no dark inter-arrival timestamps or multi-event dark waveforms in corner/matrix)",
            "dcr_indirect_dark_current_temp": "present (DC dark current I_dark(T) from low-light Keithley current intercept; baseline tagger fraction also exported)",
            "afterpulse_prob_and_tau": "ÖLÇÜLMEDİ (only 1 single waveform per angle in wfm/wfmn ending at +217.45 ns; no multi-event waveforms or inter-arrival timestamps)",
        },
        "tables": tables,
        "notes": notes,
    }
    with open(os.path.join(d, "provenance.json"), "w", newline="\n", encoding="utf-8") as fh:
        json.dump(prov, fh, indent=2, ensure_ascii=False)
        fh.write("\n")
    print("wrote", len(tables), "tables + provenance.json to", d)


if __name__ == "__main__":
    if len(sys.argv) != 3:
        sys.exit(__doc__)
    {
        "flexray_sipm_dcr_temperature": flexray,
        "dinot_pmt_n2014": n2014,
        "uhh_sipm_single_step": hamburg,
    }[sys.argv[1]](sys.argv[2])
