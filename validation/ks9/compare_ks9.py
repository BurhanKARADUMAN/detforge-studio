"""KS.10: open the KS.9 seal and compare the locked forecast with the measured values.

Reads only the hash-pinned files in this directory (`KOR_SINAMA_4_MUHUR.json`,
`predictions_ks9.json`, `predictions_ks9.sha256`, `criteria_ks9.json`,
`criteria_ks9.sha256`); none of them is ever modified.
Computes K1-K4 on the 8 primary points (M1-M4, M6-M9); M5 is secondary (missing FastIC+
inputs) and enters no criterion. Writes `comparison_ks9.json`.

Usage: python validation/ks9/compare_ks9.py
"""
import hashlib
import json
import math
from pathlib import Path
from statistics import median

HERE = Path(__file__).resolve().parent

SEAL = "KOR_SINAMA_4_MUHUR.json"
PREDICTIONS_FILE = "predictions_ks9.json"
PREDICTIONS_SHA_FILE = "predictions_ks9.sha256"
CRITERIA_FILE = "criteria_ks9.json"
CRITERIA_SHA_FILE = "criteria_ks9.sha256"
COMPARISON_FILE = "comparison_ks9.json"

SEAL_SHA256 = "712142cf53132f1f05bf13da02160454376c6ef30944f164bf54a0d24c912798"
PREDICTIONS_SHA256 = "28923a6a6506f5932d4fd45eab3cc2f3f3fcea51d948f1fdfcf803f7b292e8c5"
CRITERIA_SHA256 = "7cc034009dc2731267dfe100386417e59c9ea08f1f065ffe96f27c9e6fea2398"

PINNED = {
    SEAL: SEAL_SHA256,
    PREDICTIONS_FILE: PREDICTIONS_SHA256,
    CRITERIA_FILE: CRITERIA_SHA256,
}

PRIMARY_IDS = ["M1", "M2", "M3", "M4", "M6", "M7", "M8", "M9"]
CLUSTER_3MM_IDS = ["M1", "M2", "M3", "M4"]
CLUSTER_20MM_IDS = ["M6", "M7", "M8", "M9"]
SECONDARY_IDS = ["M5"]
ALL_IDS = set(PRIMARY_IDS) | set(SECONDARY_IDS)

SCALING_RATIOS = [
    ("M6/M4", "M6", "M4"),
    ("M7/M4", "M7", "M4"),
    ("M4/M3", "M4", "M3"),
]

# Locked limits of criteria_ks9.json (cross-checked against the pinned file at runtime).
K1_MEDIAN = 0.15
K1_MAX = 0.25
K2_RHO = 0.80
K3_RATIO = 0.15
K4_MIN_COVERED = 6
K4_HALF_WIDTH = 0.20

_VALUE_KEYS = (
    "ctr_fwhm_ps",
    "ctr_ps",
    "ctr_ps_fwhm",
    "ctr_fwhm",
    "measured_ps",
    "measured_ctr_ps",
    "ctr_measured_ps",
    "olculen_ctr_ps",
    "fwhm_ps",
    "ctr",
    "value_ps",
    "value",
    "deger_ps",
    "deger",
    "olculen_ps",
    "olculen",
    "mean_ps",
    "mean",
)
_ERROR_KEYS = (
    "measured_err_ps",
    "err_ps",
    "error_ps",
    "stat_err_ps",
    "istatistik_hata_ps",
    "hata_ps",
    "sigma_ps",
    "std_ps",
    "unc_ps",
    "uncertainty_ps",
    "belirsizlik_ps",
    "pm_ps",
    "err",
    "error",
    "stat_err",
    "hata",
    "sigma",
    "std",
    "unc",
    "uncertainty",
    "belirsizlik",
    "pm",
)
_TOP_ERROR_KEYS = (
    "istatistik_hata_ps",
    "stat_err_ps",
    "measured_stat_err_ps",
    "err_ps",
    "ctr_err_ps",
    "hata_ps",
    "ctr_hata_ps",
    "sigma_ps",
    "unc_ps",
    "belirsizlik_ps",
)
_EXPLICIT_CONTAINERS = (
    "ctr_ps",
    "ctr_fwhm_ps",
    "ctr",
    "ana",
    "primary",
    "points",
    "noktalar",
    "measurements",
    "olcumler",
    "results",
    "sonuclar",
    "ikincil",
    "secondary",
    "secondary_not_a_criterion",
    "ikincil_ctr_ps",
    "secondary_ctr_ps",
    "olcut_disi",
)
_SKIP_METADATA_KEYS = {
    "not",
    "notlar",
    "note",
    "notes",
    "aciklama",
    "description",
    "descriptions",
    "kaynak",
    "source",
    "makale",
    "doi",
    "tuz",
    "salt",
    "oranlar",
    "ratios",
    "lte",
    "meta",
    "metadata",
    "setup",
    "kurulum",
    "kristaller",
    "crystals",
    "sipms",
    "sipmler",
}
_ERROR_FRAGMENTS = ("err", "hata", "sigma", "unc", "belirsizlik")


def sha256(path):
    return hashlib.sha256(Path(path).read_bytes()).hexdigest()


def read_sha256_lock(path, expected_filename=None):
    """Parse a standard `<64-hex>  <filename>` SHA-256 lock file."""
    lock_path = Path(path)
    text = lock_path.read_text(encoding="utf-8").strip()
    if not text:
        raise ValueError(f"{lock_path.name}: empty SHA-256 lock file")
    lines = [line.strip() for line in text.splitlines() if line.strip()]
    if len(lines) != 1:
        raise ValueError(f"{lock_path.name}: expected 1 line, got {len(lines)}")
    parts = lines[0].split()
    digest = parts[0].lower()
    if len(digest) != 64 or any(ch not in "0123456789abcdef" for ch in digest):
        raise ValueError(f"{lock_path.name}: invalid SHA-256 digest: {parts[0]!r}")
    if expected_filename is not None and len(parts) >= 2:
        fname = parts[-1].lstrip("*")
        if Path(fname).name != expected_filename:
            raise ValueError(
                f"{lock_path.name}: expected filename {expected_filename!r}, got {fname!r}"
            )
    return digest


def load_pinned(name, expected_sha=None, base_dir=HERE):
    target_sha = PINNED[name] if expected_sha is None else expected_sha
    path = Path(base_dir) / name
    if not path.is_file():
        raise FileNotFoundError(f"{name}: missing locked file at {path}")
    actual = sha256(path)
    if actual != target_sha:
        raise ValueError(f"{name}: SHA-256 does not match the lock ({actual} != {target_sha})")
    return json.loads(path.read_text(encoding="utf-8"))


def verify_locks(base_dir=HERE):
    """Verify SHA-256 hashes of seal, predictions (+ .sha256), and criteria (+ .sha256)."""
    base = Path(base_dir)
    pred_lock = read_sha256_lock(base / PREDICTIONS_SHA_FILE, expected_filename=PREDICTIONS_FILE)
    if pred_lock != PREDICTIONS_SHA256:
        raise ValueError(
            f"{PREDICTIONS_SHA_FILE}: lock digest mismatch ({pred_lock} != {PREDICTIONS_SHA256})"
        )
    crit_lock = read_sha256_lock(base / CRITERIA_SHA_FILE, expected_filename=CRITERIA_FILE)
    if crit_lock != CRITERIA_SHA256:
        raise ValueError(
            f"{CRITERIA_SHA_FILE}: lock digest mismatch ({crit_lock} != {CRITERIA_SHA256})"
        )
    seal = load_pinned(SEAL, SEAL_SHA256, base_dir=base)
    pred = load_pinned(PREDICTIONS_FILE, pred_lock, base_dir=base)
    crit = load_pinned(CRITERIA_FILE, crit_lock, base_dir=base)
    return seal, pred, crit, {PREDICTIONS_SHA_FILE: pred_lock, CRITERIA_SHA_FILE: crit_lock}


def status(ok):
    return "PASS" if ok else "FAIL"


def _is_real_number(value):
    return isinstance(value, (int, float)) and not isinstance(value, bool) and math.isfinite(value)


def _looks_like_measurement(raw):
    if _is_real_number(raw):
        return True
    if isinstance(raw, (list, tuple)):
        if len(raw) == 1 and _is_real_number(raw[0]):
            return True
        if len(raw) == 2 and _is_real_number(raw[0]) and (raw[1] is None or _is_real_number(raw[1])):
            return True
        return False
    if isinstance(raw, dict):
        return any(vk in raw and raw[vk] is not None for vk in _VALUE_KEYS)
    return False


def _parse_measurement_entry(raw, default_err=None):
    if _is_real_number(raw):
        return float(raw), default_err
    if isinstance(raw, (list, tuple)):
        if len(raw) == 2 and _is_real_number(raw[0]):
            if raw[1] is None:
                return float(raw[0]), default_err
            if _is_real_number(raw[1]):
                return float(raw[0]), float(raw[1])
        elif len(raw) == 1 and _is_real_number(raw[0]):
            return float(raw[0]), default_err
        raise ValueError(f"unsupported sequence measurement entry: {raw!r}")
    if isinstance(raw, dict):
        val = None
        err = None
        for ek in _ERROR_KEYS:
            if ek in raw and raw[ek] is not None:
                if not _is_real_number(raw[ek]):
                    raise ValueError(f"non-numeric error field {ek!r}: {raw[ek]!r}")
                err = float(raw[ek])
                break
        for vk in _VALUE_KEYS:
            if vk in raw and raw[vk] is not None:
                inner = raw[vk]
                if isinstance(inner, (list, tuple)):
                    val, parsed_err = _parse_measurement_entry(inner, default_err=err)
                    if err is None:
                        err = parsed_err
                elif _is_real_number(inner):
                    val = float(inner)
                else:
                    raise ValueError(f"non-numeric value field {vk!r}: {inner!r}")
                break
        if val is not None:
            return val, (err if err is not None else default_err)
        raise ValueError(f"dict measurement entry missing CTR value key: {raw!r}")
    raise ValueError(f"unsupported measurement entry: {raw!r}")


def extract_seal_measurements(seal):
    """Extract `(measured_ps, measured_err_ps)` for M1-M9 from any supported seal schema."""
    if not isinstance(seal, dict):
        raise ValueError("seal JSON root must be an object")

    global_err = None
    per_point_err = {}
    for ek in _TOP_ERROR_KEYS:
        if ek not in seal or seal[ek] is None:
            continue
        v = seal[ek]
        if _is_real_number(v):
            if float(v) < 0.0:
                raise ValueError(f"negative global measurement error in {ek!r}: {v}")
            if global_err is None:
                global_err = float(v)
        elif isinstance(v, dict):
            for pid, ev in v.items():
                if pid in ALL_IDS and ev is not None:
                    if not _is_real_number(ev) or float(ev) < 0.0:
                        raise ValueError(f"invalid error for {pid} in {ek!r}: {ev!r}")
                    per_point_err.setdefault(pid, float(ev))

    found = {}

    def record(pid, raw):
        if raw is None:
            return
        default_e = per_point_err.get(pid, global_err)
        val, err = _parse_measurement_entry(raw, default_err=default_e)
        if val <= 0.0:
            raise ValueError(f"non-positive measured CTR for {pid}: {val}")
        if err is not None and err < 0.0:
            raise ValueError(f"negative measurement error for {pid}: {err}")
        if pid in found:
            prev_val, prev_err = found[pid]
            if prev_val != val:
                raise ValueError(f"conflicting measured CTR for {pid}: {prev_val} vs {val}")
            if prev_err is None and err is not None:
                found[pid] = (prev_val, err)
            return
        found[pid] = (val, err)

    def ingest_container(container):
        if isinstance(container, dict):
            for k, v in container.items():
                if k in ALL_IDS:
                    record(k, v)
                elif isinstance(v, dict) and any(sk in ALL_IDS for sk in v):
                    kl = k.lower()
                    if kl in _SKIP_METADATA_KEYS or any(f in kl for f in _ERROR_FRAGMENTS):
                        continue
                    for sk, sv in v.items():
                        if sk in ALL_IDS:
                            record(sk, sv)
                elif isinstance(v, list):
                    for item in v:
                        if isinstance(item, dict) and item.get("id") in ALL_IDS:
                            record(item["id"], item)
        elif isinstance(container, list):
            for item in container:
                if isinstance(item, dict) and item.get("id") in ALL_IDS:
                    record(item["id"], item)

    for key in _EXPLICIT_CONTAINERS:
        if key in seal and seal[key] is not None:
            ingest_container(seal[key])

    for pid in ALL_IDS:
        if pid in seal and seal[pid] is not None and pid not in found:
            record(pid, seal[pid])

    # Fallback scan only if a custom non-error, non-note container holds M1-M9 measurements.
    if any(pid not in found for pid in PRIMARY_IDS):
        for key, value in seal.items():
            kl = key.lower()
            if (
                key in _EXPLICIT_CONTAINERS
                or key in ALL_IDS
                or kl in _SKIP_METADATA_KEYS
                or any(frag in kl for frag in _ERROR_FRAGMENTS)
            ):
                continue
            if isinstance(value, dict):
                matching = [sv for sk, sv in value.items() if sk in ALL_IDS and sv is not None]
                if matching and all(_looks_like_measurement(sv) for sv in matching):
                    ingest_container(value)
            elif isinstance(value, list):
                matching = [
                    it for it in value if isinstance(it, dict) and it.get("id") in ALL_IDS
                ]
                if matching and all(_looks_like_measurement(it) for it in matching):
                    ingest_container(value)

    missing_primary = [pid for pid in PRIMARY_IDS if pid not in found]
    if missing_primary:
        raise ValueError(f"seal is missing primary point(s): {missing_primary}")

    source = (
        seal.get("kaynak")
        or seal.get("source")
        or seal.get("makale")
        or seal.get("doi")
    )
    return found, global_err, source


def ranks(values):
    """1-based ranks; ties share their mean rank."""
    return [
        sum(w < v for w in values) + (sum(w == v for w in values) + 1) / 2.0
        for v in values
    ]


def spearman_values(xs, ys):
    """Spearman rank correlation with mean ranks for ties; returns None if either input is constant."""
    if len(xs) != len(ys) or len(xs) < 2:
        raise ValueError("spearman requires two equal-length sequences with >= 2 values")
    rx, ry = ranks(xs), ranks(ys)
    n = len(rx)
    mx = sum(rx) / n
    my = sum(ry) / n
    vx = sum((x - mx) ** 2 for x in rx)
    vy = sum((y - my) ** 2 for y in ry)
    if vx == 0.0 or vy == 0.0:
        return None
    cov = sum((x - mx) * (y - my) for x, y in zip(rx, ry))
    return max(-1.0, min(1.0, cov / math.sqrt(vx * vy)))


def spearman(points):
    return spearman_values(
        [p["pred_centre_ps"] for p in points],
        [p["measured_ps"] for p in points],
    )


def order(points, key):
    return [p["id"] for p in sorted(points, key=lambda p: (p[key], p["id"]))]


def cluster(points):
    """Order inside one crystal length group. Reported only, enters no criterion."""
    return {
        "spearman": spearman(points),
        "predicted_order_fast_to_slow": order(points, "pred_centre_ps"),
        "measured_order_fast_to_slow": order(points, "measured_ps"),
        "measured_ps": {p["id"]: p["measured_ps"] for p in points},
    }


def judge(points):
    """Compute K1-K4 on the 8 primary points (M1-M4, M6-M9); M5 never enters."""
    if [p["id"] for p in points] != PRIMARY_IDS:
        raise ValueError("criteria are defined on exactly M1, M2, M3, M4, M6, M7, M8, M9")
    for p in points:
        if not _is_real_number(p["pred_centre_ps"]) or p["pred_centre_ps"] <= 0.0:
            raise ValueError(f"{p['id']}: invalid pred_centre_ps: {p['pred_centre_ps']!r}")
        if not _is_real_number(p["measured_ps"]) or p["measured_ps"] <= 0.0:
            raise ValueError(f"{p['id']}: invalid measured_ps: {p['measured_ps']!r}")
        if len(p["p68"]) != 2 or p["p68"][0] > p["p68"][1]:
            raise ValueError(f"{p['id']}: invalid p68 interval: {p['p68']!r}")
        if len(p["p95"]) != 2 or p["p95"][0] > p["p95"][1]:
            raise ValueError(f"{p['id']}: invalid p95 interval: {p['p95']!r}")

    by = {p["id"]: p for p in points}

    abs_devs = {
        p["id"]: abs(p["pred_centre_ps"] - p["measured_ps"]) / p["measured_ps"]
        for p in points
    }
    med = median(abs_devs.values())
    worst_id = max(PRIMARY_IDS, key=lambda pid: abs_devs[pid])
    worst = abs_devs[worst_id]
    failing_25 = [pid for pid in PRIMARY_IDS if abs_devs[pid] > K1_MAX]

    rho = spearman(points)
    pts_3mm = [by[pid] for pid in CLUSTER_3MM_IDS]
    pts_20mm = [by[pid] for pid in CLUSTER_20MM_IDS]

    ratios = {}
    for rid, num, den in SCALING_RATIOS:
        pred_r = by[num]["pred_centre_ps"] / by[den]["pred_centre_ps"]
        meas_r = by[num]["measured_ps"] / by[den]["measured_ps"]
        r_dev = (pred_r - meas_r) / meas_r
        ratios[rid] = {
            "numerator": num,
            "denominator": den,
            "predicted": pred_r,
            "measured": meas_r,
            "rel_dev": r_dev,
            "abs_rel_dev": abs(r_dev),
            "within_limit": abs(r_dev) <= K3_RATIO,
        }
    failing_ratios = [rid for rid, r in ratios.items() if not r["within_limit"]]

    half = {
        p["id"]: 0.5 * (p["p68"][1] - p["p68"][0]) / p["pred_centre_ps"]
        for p in points
    }
    covered_p95 = sum(p["p95"][0] <= p["measured_ps"] <= p["p95"][1] for p in points)
    covered_p68 = sum(p["p68"][0] <= p["measured_ps"] <= p["p68"][1] for p in points)
    uncovered_p95 = [
        p["id"] for p in points if not (p["p95"][0] <= p["measured_ps"] <= p["p95"][1])
    ]
    too_wide = [pid for pid in PRIMARY_IDS if half[pid] > K4_HALF_WIDTH]

    k1 = med <= K1_MEDIAN and worst <= K1_MAX
    k2 = rho is not None and rho >= K2_RHO
    k3 = len(failing_ratios) == 0
    k4 = covered_p95 >= K4_MIN_COVERED and len(too_wide) == 0

    return {
        "K1": {
            "status": status(k1),
            "median_abs_rel_dev": med,
            "limit_median": K1_MEDIAN,
            "max_abs_rel_dev": worst,
            "limit_max": K1_MAX,
            "worst_point_id": worst_id,
            "failing_points_25pct": failing_25,
        },
        "K2": {
            "status": status(k2),
            "spearman": rho,
            "limit": K2_RHO,
            "predicted_order_fast_to_slow": order(points, "pred_centre_ps"),
            "measured_order_fast_to_slow": order(points, "measured_ps"),
            "note": (
                "Weak test: 3 mm (M1-M4) and 20 mm (M6-M9) are two separate clusters. "
                "Ties share their mean rank. within_cluster enters no criterion."
            ),
            "within_cluster": {
                "3mm": cluster(pts_3mm),
                "20mm": cluster(pts_20mm),
            },
        },
        "K3": {
            "status": status(k3),
            "scaling_ratios": ratios,
            "limit_abs_rel_dev": K3_RATIO,
            "failing": failing_ratios,
        },
        "K4": {
            "status": status(k4),
            "n_covered_p95": covered_p95,
            "min_covered_p95": K4_MIN_COVERED,
            "n_primary_points": len(PRIMARY_IDS),
            "uncovered_p95": uncovered_p95,
            "n_covered_p68_info": covered_p68,
            "p68_half_width_over_centre": half,
            "max_p68_half_width_over_centre": max(half.values()),
            "limit_half_width": K4_HALF_WIDTH,
            "too_wide": too_wide,
        },
        "overall": status(k1 and k2 and k3 and k4),
    }


def _verify_locked_metadata(pred, crit):
    if not (pred.get("sealed_answer_sha256") == crit.get("sealed_answer_sha256") == SEAL_SHA256):
        raise ValueError("forecast or criteria were locked against another seal")
    if pred.get("blind") is not True or crit.get("blind") is not True:
        raise ValueError("locked forecast or criteria file is not marked blind=true")
    if pred.get("status") != "MÜHÜR AÇILMADI":
        raise ValueError(f"locked forecast status changed: {pred.get('status')!r}")
    if [p["id"] for p in pred["ctr_predictions"]] != PRIMARY_IDS:
        raise ValueError("predictions_ks9.json primary point IDs do not match M1-M4, M6-M9")
    if [p["id"] for p in crit["points"]] != PRIMARY_IDS:
        raise ValueError("criteria_ks9.json primary point IDs do not match M1-M4, M6-M9")
    if [s["id"] for s in pred["secondary_not_a_criterion"]] != SECONDARY_IDS:
        raise ValueError("predictions_ks9.json secondary IDs do not match [M5]")
    if [s["id"] for s in crit["secondary_not_a_criterion"]] != SECONDARY_IDS:
        raise ValueError("criteria_ks9.json secondary IDs do not match [M5]")

    expected_limits = {
        "k1_median_abs_rel_dev_max": K1_MEDIAN,
        "k1_max_abs_rel_dev_max": K1_MAX,
        "k2_spearman_min": K2_RHO,
        "k3_ratio_abs_rel_dev_max": K3_RATIO,
        "k4_min_covered_p95": K4_MIN_COVERED,
        "k4_p68_half_width_over_centre_max": K4_HALF_WIDTH,
        "n_primary_points": len(PRIMARY_IDS),
    }
    if crit.get("limits") != expected_limits:
        raise ValueError(f"criteria_ks9.json limits mismatch: {crit.get('limits')!r}")
    crit_ratios = [
        (r["id"], r["numerator"], r["denominator"]) for r in crit.get("scaling_ratios", [])
    ]
    if crit_ratios != SCALING_RATIOS:
        raise ValueError(f"criteria_ks9.json scaling_ratios mismatch: {crit_ratios!r}")


def compare(base_dir=HERE):
    seal, pred, crit, lock_files = verify_locks(base_dir=base_dir)
    _verify_locked_metadata(pred, crit)
    measured_map, global_err, source = extract_seal_measurements(seal)

    points = []
    for p in pred["ctr_predictions"]:
        pid = p["id"]
        c = p["ctr_fwhm_ps_centre"]
        m, err = measured_map[pid]
        half_w = 0.5 * (p["p68"][1] - p["p68"][0]) / c
        if abs(half_w - p["p68_half_width_over_centre"]) > 1e-12:
            raise ValueError(f"{pid}: locked p68_half_width_over_centre inconsistency")
        points.append({
            "id": pid,
            "role": p["role"],
            "in_criteria": True,
            "crystal": p["crystal"],
            "crystal_key": p["crystal_key"],
            "sipm": p["sipm"],
            "sipm_key": p["sipm_key"],
            "geom_key": p["geom_key"],
            "dimensions_mm": p["dimensions_mm"],
            "length_group": p["length_group"],
            "pred_centre_ps": c,
            "pred_cherenkov_off_info_ps": p["ctr_fwhm_ps_cherenkov_off_info"],
            "measured_ps": m,
            "measured_err_ps": err,
            "rel_dev": (c - m) / m,
            "abs_rel_dev": abs(c - m) / m,
            "p68": p["p68"],
            "in_p68": p["p68"][0] <= m <= p["p68"][1],
            "p68_half_width_over_centre": half_w,
            "p95": p["p95"],
            "in_p95": p["p95"][0] <= m <= p["p95"][1],
        })

    secondary = []
    for s in pred["secondary_not_a_criterion"]:
        sid = s["id"]
        c = s["ctr_fwhm_ps_centre"]
        entry = {
            "id": sid,
            "role": s["role"],
            "in_criteria": False,
            "status": s["status"],
            "crystal": s["crystal"],
            "crystal_key": s["crystal_key"],
            "sipm": s["sipm"],
            "sipm_key": s["sipm_key"],
            "geom_key": s["geom_key"],
            "dimensions_mm": s["dimensions_mm"],
            "length_group": s["length_group"],
            "pred_centre_ps": c,
            "pred_cherenkov_off_info_ps": s["ctr_fwhm_ps_cherenkov_off_info"],
            "p68": s["p68"],
            "p68_half_width_over_centre": 0.5 * (s["p68"][1] - s["p68"][0]) / c,
            "p95": s["p95"],
        }
        if sid in measured_map:
            m, err = measured_map[sid]
            entry["measured_ps"] = m
            entry["measured_err_ps"] = err
            entry["rel_dev"] = (c - m) / m
            entry["abs_rel_dev"] = abs(c - m) / m
            entry["in_p68"] = s["p68"][0] <= m <= s["p68"][1]
            entry["in_p95"] = s["p95"][0] <= m <= s["p95"][1]
        else:
            entry["measured_ps"] = None
            entry["measured_err_ps"] = None
            entry["rel_dev"] = None
            entry["abs_rel_dev"] = None
            entry["in_p68"] = None
            entry["in_p95"] = None
        secondary.append(entry)

    verdict = judge(points)
    pred_ratios = pred.get("ratio_predictions", {})
    for rid, rinfo in verdict["K3"]["scaling_ratios"].items():
        if rid in pred_ratios:
            pr = pred_ratios[rid]
            if abs(rinfo["predicted"] - pr["ratio_centre"]) > 1e-12:
                raise ValueError(f"{rid}: locked ratio_centre inconsistency")
            meas_r = rinfo["measured"]
            rinfo["description"] = pr["description"]
            rinfo["pred_p68"] = pr["p68"]
            rinfo["pred_p95"] = pr["p95"]
            rinfo["in_p68_info"] = pr["p68"][0] <= meas_r <= pr["p68"][1]
            rinfo["in_p95_info"] = pr["p95"][0] <= meas_r <= pr["p95"][1]

    result = {
        "task": "KS.10",
        "step": "2 (seal opened)",
        "sha256": dict(PINNED),
        "sha256_lock_files": lock_files,
        "source": source,
        "measured_stat_err_ps": global_err,
        "model": pred["model"],
        "model_commit": pred["model_commit"],
        "seed": pred["seed"],
        "note": (
            "Predictions, intervals, model and criteria unchanged. Deviations use the forecast "
            "centre. M5 is secondary (missing FastIC+ inputs) and enters no criterion."
        ),
        "blind_note": crit["blind_note"],
        "criteria": crit["criteria"],
        "limits": crit["limits"],
        "points": points,
        "secondary_not_a_criterion": secondary,
    }
    result.update(verdict)
    return result


def write_comparison(result, output_path=HERE / COMPARISON_FILE):
    Path(output_path).write_text(
        json.dumps(result, indent=2, sort_keys=True, ensure_ascii=False) + "\n",
        encoding="utf-8",
        newline="\n",
    )


def main():
    result = compare()
    write_comparison(result)
    for p in result["points"] + result["secondary_not_a_criterion"]:
        m = p["measured_ps"]
        if m is None:
            print(p["id"], f"{p['pred_centre_ps']:.2f} / N/A ps")
        else:
            flags = {k: p[k] for k in ("in_p68", "in_p95") if p.get(k) is not None}
            print(p["id"], f"{p['pred_centre_ps']:.2f} / {m} ps, {p['rel_dev']:+.2%}", flags)
    for k in ("K1", "K2", "K3", "K4", "overall"):
        print(k, json.dumps(result[k], sort_keys=True))


if __name__ == "__main__":
    main()
