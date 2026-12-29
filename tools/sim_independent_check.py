#!/usr/bin/env python3
"""Independent pure-Python reference solvers for PCB simulation acceptance (SM.6).

Uses ONLY the Python standard library (zero DetForge code imported, zero third-party
packages). Implements independent models for:
  1. DC copper drop, Joule heating & 2D current density (independent 2D cut-cell
     finite-volume Laplace solver with SSOR-preconditioned Conjugate Gradient)
  2. Power tree (exact Kirchhoff current and global power conservation)
  3. Layered-plate 2D steady-state thermal conduction + convection + nonlinear
     Stefan-Boltzmann radiation + bidirectional DC-thermal Picard coupling
     (finite-volume Newton-Raphson with Jacobi-preconditioned Conjugate Gradient)
  4. SiPM operating-point shift (breakdown voltage, overvoltage, gain, 1-p.e. charge,
     relative PDE, dark count rate)

Pre-registered tolerances (also recorded in `.agent/pcb_sim/acceptance_criteria.md`):
  - DC drop & copper power:            <= 5.0% relative error
  - DC p99 current density (2D FVM):   <= 10.0% relative error
  - DC widening ratio after/before:    <= 5.0% relative error
  - DC independent linear residual:    <= 1e-10 relative L2 residual ||b - A x|| / ||b||
  - DC independent current balance:    <= 1e-6 source-face net current vs load current
  - Power tree metrics:                <= 1e-6 relative error
  - Thermal mean rise (T_mean - Tamb): <= 5.0% relative error
  - Thermal peak / part rise:          <= 8.0% relative error
  - Thermal probe pad rise:            <= 8.0% relative error
  - Thermal coupled copper power:      <= 6.0% relative error
  - Thermal CG linear residual:        <= 1e-10 relative L2 residual ||b - A x|| / ||b||
  - Independent energy conservation:   <= 1e-6 relative residual
  - SiPM direct consistency:           <= 1e-6 relative error
  - SiPM end-to-end breakdown_v:       <= 0.5% relative error
  - SiPM end-to-end Vov, gain, PDE:    <= 4.0% relative error
  - CTR & energy peak comparison:      NOT MEASURED (direction-only check in playwright_sim_e2e.py)
"""

from collections import deque
import math
import sys

# ---------------------------------------------------------------------------
# Physical constants & pre-registered comparison tolerances
# ---------------------------------------------------------------------------

STEFAN_BOLTZMANN_W_M2K4 = 5.670_374_419e-8
KELVIN_OFFSET = 273.15
COPPER_REF_TEMP_C = 20.0
COPPER_ALPHA_PER_K = 0.003_93
E_CHARGE_PC = 1.602_176_634e-7
CORNER_90_SQUARES = 0.559  # Conformal-mapping resistance of a 90-degree flat bend [squares]

TOL_DC_DROP_REL = 0.05
TOL_DC_POWER_REL = 0.05
TOL_DC_P99_REL = 0.10
TOL_DC_WIDEN_RATIO_REL = 0.05
TOL_DC_RESIDUAL_REL = 1.0e-10
TOL_DC_CURRENT_BAL = 1.0e-6

TOL_POWER_TREE_REL = 1.0e-6

TOL_THERMAL_MEAN_RISE_REL = 0.05
TOL_THERMAL_PEAK_RISE_REL = 0.08
TOL_THERMAL_PROBE_RISE_REL = 0.08
TOL_THERMAL_CU_POWER_REL = 0.06
TOL_THERMAL_ENERGY_BAL = 1.0e-6
TOL_THERMAL_CG_RESIDUAL_REL = 1.0e-10

TOL_SIPM_DIRECT_REL = 1.0e-6
TOL_SIPM_VBR_E2E_REL = 0.005
TOL_SIPM_GAIN_E2E_REL = 0.04
TOL_SIPM_PDE_E2E_REL = 0.04


def rel_err(got, ref):
    denom = abs(ref)
    return abs(got - ref) / denom if denom > 0.0 else abs(got - ref)


def range_hi(v):
    return float(v[1]) if isinstance(v, (list, tuple)) else float(v)


def range_lo(v):
    return float(v[0]) if isinstance(v, (list, tuple)) else float(v)


def same_net(a, b):
    a = (a or "").strip().lower()
    b = (b or "").strip().lower()
    gnd = {"0", "gnd", "agnd", "dgnd", "pgnd", "vss"}
    return a == b or (a in gnd and b in gnd)


# ---------------------------------------------------------------------------
# Geometry helpers
# ---------------------------------------------------------------------------

def _sample_arc(a, mid, b, steps=12):
    ax, ay = a
    mx, my = mid
    bx, by = b
    d = 2.0 * (ax * (my - by) + mx * (by - ay) + bx * (ay - my))
    if abs(d) < 1e-12:
        return [a, b]
    a2 = ax * ax + ay * ay
    m2 = mx * mx + my * my
    b2 = bx * bx + by * by
    cx = (a2 * (my - by) + m2 * (by - ay) + b2 * (ay - my)) / d
    cy = (a2 * (bx - mx) + m2 * (ax - bx) + b2 * (mx - ax)) / d
    r = math.hypot(ax - cx, ay - cy)
    ta = math.atan2(ay - cy, ax - cx)
    tm = math.atan2(my - cy, mx - cx)
    tb = math.atan2(by - cy, bx - cx)

    def wrap(ang):
        while ang < 0.0:
            ang += 2.0 * math.pi
        while ang >= 2.0 * math.pi:
            ang -= 2.0 * math.pi
        return ang

    dm = wrap(tm - ta)
    db = wrap(tb - ta)
    sweep = db if dm <= db else db - 2.0 * math.pi
    return [
        [cx + r * math.cos(ta + sweep * k / steps), cy + r * math.sin(ta + sweep * k / steps)]
        for k in range(steps + 1)
    ]


def outline_to_polygon(segments, arc_steps=12):
    pts = []
    for seg in segments:
        if seg.get("kind") == "arc" and seg.get("mid") is not None:
            arc = _sample_arc(seg["a"], seg["mid"], seg["b"], arc_steps)
            for p in arc[:-1]:
                if not pts or math.hypot(p[0] - pts[-1][0], p[1] - pts[-1][1]) > 1e-6:
                    pts.append(p)
        else:
            p = seg["a"]
            if not pts or math.hypot(p[0] - pts[-1][0], p[1] - pts[-1][1]) > 1e-6:
                pts.append(p)
    return pts


def poly_bbox(poly):
    xs = [p[0] for p in poly]
    ys = [p[1] for p in poly]
    return min(xs), min(ys), max(xs), max(ys)


def point_to_seg_dist(px, py, a, b):
    abx = b[0] - a[0]
    aby = b[1] - a[1]
    l2 = abx * abx + aby * aby
    if l2 <= 1e-24:
        return math.hypot(px - a[0], py - a[1])
    t = max(0.0, min(1.0, ((px - a[0]) * abx + (py - a[1]) * aby) / l2))
    return math.hypot(px - (a[0] + t * abx), py - (a[1] + t * aby))


def world_pads(doc):
    """All pads of `doc` in board coordinates, keyed by `refdes.num`."""
    out = {}
    all_list = []
    for part in doc.get("parts", []):
        fp = doc["footprints"][part["footprint_ref"]]
        rad = math.radians(part.get("rot", 0.0))
        sc, cc = math.sin(rad), math.cos(rad)
        is_bot = part.get("side", "top") == "bottom"
        cx, cy = part["x"], part["y"]
        for pad in fp.get("pads", []):
            lx, ly = pad["x"], pad["y"]
            mx = -lx if is_bot else lx
            wx = cx + mx * cc - ly * sc
            wy = cy + mx * sc + ly * cc
            layers = list(pad.get("layers", []))
            if is_bot:
                layers = [
                    "B.Cu" if l == "F.Cu" else "F.Cu" if l == "B.Cu" else l
                    for l in layers
                ]
            info = {
                "label": f"{part['refdes']}.{pad['num']}",
                "refdes": part["refdes"],
                "num": pad["num"],
                "kind": pad.get("kind", "smd"),
                "shape": pad.get("shape", "rect"),
                "x": wx,
                "y": wy,
                "w": pad["w"],
                "h": pad["h"],
                "rot": (part.get("rot", 0.0) + pad.get("rot", 0.0)) % 360.0,
                "drill": pad.get("drill"),
                "layers": layers,
                "net": part.get("pad_nets", {}).get(pad["num"], ""),
            }
            out[info["label"]] = info
            all_list.append(info)
    return out, all_list


def copper_layers(doc):
    """Ordered copper layers from stackup with canonical names (`F.Cu`, ..., `B.Cu`)."""
    layers = doc["board"]["stackup"]["layers"]
    cu_raw = [l for l in layers if l["kind"] == "copper"]
    n = len(cu_raw)
    out = []
    for idx, l in enumerate(cu_raw):
        name = l["name"]
        if name not in ("F.Cu", "B.Cu", "In1.Cu", "In2.Cu"):
            if idx == 0:
                name = "F.Cu"
            elif n >= 2 and idx == n - 1:
                name = "B.Cu"
            else:
                name = f"In{idx}.Cu"
        out.append({
            "name": name,
            "thickness_mm": float(l["thickness_mm"]),
            "conductivity_s_m": float(l.get("conductivity_s_m", 5.8e7)),
        })
    return out


# ---------------------------------------------------------------------------
# 1. Independent DC voltage-drop model (serial trace + conformal 90-deg bends)
# ---------------------------------------------------------------------------

def _trace_chain_squares(doc, net_name, source_pad, load_pad):
    """Returns `(segments_info, total_squares)` for a non-branching single-layer trace chain."""
    pads_by_label, _ = world_pads(doc)
    src = pads_by_label[source_pad]
    dst = pads_by_label[load_pad]
    tracks = [t for t in doc.get("tracks", []) if same_net(t["net"], net_name)]
    if not tracks:
        raise ValueError(f"no tracks on net '{net_name}'")

    # Order segments along the path from source pad to load pad
    remaining = list(tracks)
    ordered = []
    cur = [src["x"], src["y"]]
    while remaining:
        best_i = None
        best_d = math.inf
        best_flip = False
        for i, t in enumerate(remaining):
            da = math.hypot(t["a"][0] - cur[0], t["a"][1] - cur[1])
            db = math.hypot(t["b"][0] - cur[0], t["b"][1] - cur[1])
            if da < best_d:
                best_i, best_d, best_flip = i, da, False
            if db < best_d:
                best_i, best_d, best_flip = i, db, True
        seg = remaining.pop(best_i)
        a, b = (seg["b"], seg["a"]) if best_flip else (seg["a"], seg["b"])
        ordered.append({"a": a, "b": b, "width": float(seg["width"]), "layer": seg["layer"]})
        cur = b

    # Compute effective squares: subtract half-pad extent at source and load ends,
    # and apply conformal 90-deg corner correction at each perpendicular bend.
    def pad_half_along(pad, ux, uy):
        rad = math.radians(pad.get("rot", 0.0))
        cc, ss = math.cos(rad), math.sin(rad)
        lx = abs(ux * cc + uy * ss)
        ly = abs(-ux * ss + uy * cc)
        return 0.5 * (pad["w"] * lx + pad["h"] * ly)

    seg_infos = []
    for k, s in enumerate(ordered):
        dx = s["b"][0] - s["a"][0]
        dy = s["b"][1] - s["a"][1]
        length = math.hypot(dx, dy)
        ux, uy = (dx / length, dy / length) if length > 0.0 else (1.0, 0.0)
        eff_len = length
        if k == 0:
            eff_len = max(0.0, eff_len - pad_half_along(src, ux, uy))
        if k == len(ordered) - 1:
            eff_len = max(0.0, eff_len - pad_half_along(dst, ux, uy))
        seg_infos.append({
            "a": s["a"],
            "b": s["b"],
            "ux": ux,
            "uy": uy,
            "width": s["width"],
            "layer": s["layer"],
            "raw_len": length,
            "eff_len": eff_len,
            "squares": eff_len / s["width"],
        })

    # Apply 90-degree corner correction where consecutive segments turn
    for k in range(len(seg_infos) - 1):
        s0, s1 = seg_infos[k], seg_infos[k + 1]
        dot = abs(s0["ux"] * s1["ux"] + s0["uy"] * s1["uy"])
        if dot < 0.25:  # ~90-degree corner
            # Remove half-square from each leg forming the w x w corner, add conformal bend
            adj_each = 0.5 * (1.0 - CORNER_90_SQUARES)
            s0["squares"] = max(0.0, s0["squares"] - adj_each)
            s1["squares"] = max(0.0, s1["squares"] - adj_each)

    total_sq = sum(s["squares"] for s in seg_infos)
    return seg_infos, total_sq


def _open_frac(da, db):
    """Linear fraction of segment [a, b] where signed distance <= 0."""
    if da <= 0.0 and db <= 0.0:
        return 1.0
    if da > 0.0 and db > 0.0:
        return 0.0
    if da <= 0.0:
        return -da / (db - da)
    return -db / (da - db)


def _pad_sd(pad, px, py):
    """Exact signed distance (negative inside) to a rotated SMD/THT pad."""
    dx = px - pad["x"]
    dy = py - pad["y"]
    rad = math.radians(pad.get("rot", 0.0))
    cc, ss = math.cos(rad), math.sin(rad)
    lx = abs(dx * cc + dy * ss)
    ly = abs(-dx * ss + dy * cc)
    hw = 0.5 * float(pad["w"])
    hh = 0.5 * float(pad["h"])
    shape = pad.get("shape", "rect")
    if shape in ("circle", "oval"):
        r = min(hw, hh)
        qx = lx - (hw - r)
        qy = ly - (hh - r)
        if qx > 0.0 and qy > 0.0:
            return math.hypot(qx, qy) - r
        return max(qx, qy) - r
    if shape == "roundrect":
        r = 0.25 * min(float(pad["w"]), float(pad["h"]))
        qx = lx - (hw - r)
        qy = ly - (hh - r)
        if qx > 0.0 and qy > 0.0:
            return math.hypot(qx, qy) - r
        return max(qx, qy) - r
    qx = lx - hw
    qy = ly - hh
    if qx > 0.0 and qy > 0.0:
        return math.hypot(qx, qy)
    return max(qx, qy)


def _exact_residual_vec(diag, adj, x, rhs):
    """Computes exact residual vector `r = b - A x` and its L2 norm."""
    n = len(rhs)
    r = [0.0] * n
    r_sq = 0.0
    for u in range(n):
        ax_u = diag[u] * x[u]
        for v, g in adj[u]:
            ax_u -= g * x[v]
        ru = rhs[u] - ax_u
        r[u] = ru
        r_sq += ru * ru
    return r, math.sqrt(r_sq)


def _relative_residual(diag, adj, x, rhs):
    """Exact relative L2 residual `||b - A x||_2 / ||b||_2` (not recursive CG `r`)."""
    b_norm = math.sqrt(sum(v * v for v in rhs))
    _, r_norm = _exact_residual_vec(diag, adj, x, rhs)
    if b_norm == 0.0:
        return r_norm
    return r_norm / b_norm


def _ssor_cg_solve(diag, adj, rhs, omega=1.75, tol=1.0e-11, max_iter=4000, raise_on_fail=True):
    """SSOR-preconditioned Conjugate Gradient for SPD finite-volume Laplacians.

    Returns `(x, info)` where `info` carries `converged`, `iterations`, `rel_residual`
    (exact `||b - A x||_2 / ||b||_2`), and `reason`. Raises `RuntimeError` on non-convergence
    or breakdown (`pap <= 0`, non-positive diagonal, `max_iter` exhausted) when `raise_on_fail=True`.
    """
    n = len(rhs)
    x = [0.0] * n
    b_norm = math.sqrt(sum(v * v for v in rhs))
    if not math.isfinite(b_norm):
        info = {"converged": False, "iterations": 0, "rel_residual": math.inf, "reason": "non_finite_rhs"}
        if raise_on_fail:
            raise RuntimeError(f"SSOR-CG failed ({info['reason']})")
        return x, info
    if b_norm == 0.0:
        return x, {"converged": True, "iterations": 0, "rel_residual": 0.0, "reason": "zero_rhs"}
    for d in diag:
        if not math.isfinite(d) or d <= 0.0:
            rel_res = _relative_residual(diag, adj, x, rhs)
            info = {"converged": False, "iterations": 0, "rel_residual": rel_res, "reason": "non_positive_diagonal"}
            if raise_on_fail:
                raise RuntimeError(f"SSOR-CG failed ({info['reason']}): rel_residual={rel_res:.3e}")
            return x, info

    r = list(rhs)
    inv_diag = [1.0 / d for d in diag]
    lower = [[] for _ in range(n)]
    upper = [[] for _ in range(n)]
    for u in range(n):
        lu = lower[u]
        uu = upper[u]
        for v, g in adj[u]:
            if v < u:
                lu.append((v, g))
            elif v > u:
                uu.append((v, g))

    def precond(vec):
        y = [0.0] * n
        for u in range(n):
            s = 0.0
            for v, g in lower[u]:
                s += g * y[v]
            y[u] = (vec[u] + omega * s) * inv_diag[u]
        z = [0.0] * n
        for u in range(n - 1, -1, -1):
            s = 0.0
            for v, g in upper[u]:
                s += g * z[v]
            z[u] = y[u] + (omega * s) * inv_diag[u]
        return z

    z = precond(r)
    p = list(z)
    rz = sum(r[i] * z[i] for i in range(n))
    converged = False
    reason = "max_iter_exceeded"
    iters = 0

    for it in range(1, max_iter + 1):
        iters = it
        if not math.isfinite(rz) or rz <= 0.0:
            reason = "preconditioner_breakdown"
            break
        ap = [0.0] * n
        for u in range(n):
            acc = diag[u] * p[u]
            for v, g in adj[u]:
                acc -= g * p[v]
            ap[u] = acc
        pap = sum(p[i] * ap[i] for i in range(n))
        if not math.isfinite(pap) or pap <= 0.0:
            reason = "non_positive_curvature"
            break
        alpha = rz / pap
        if not math.isfinite(alpha):
            reason = "non_finite_step"
            break
        r_sq = 0.0
        for i in range(n):
            x[i] += alpha * p[i]
            ri = r[i] - alpha * ap[i]
            r[i] = ri
            r_sq += ri * ri
        if math.sqrt(r_sq) <= tol * b_norm:
            r_true, r_true_norm = _exact_residual_vec(diag, adj, x, rhs)
            if r_true_norm <= tol * b_norm:
                converged = True
                reason = "converged"
                break
            # Recursive residual drifted; refresh exact residual and restart search direction.
            r = r_true
            z = precond(r)
            p = list(z)
            rz = sum(r[i] * z[i] for i in range(n))
            continue
        z = precond(r)
        rz_new = sum(r[i] * z[i] for i in range(n))
        if not math.isfinite(rz_new) or rz_new <= 0.0:
            reason = "preconditioner_breakdown"
            break
        beta = rz_new / rz
        for i in range(n):
            p[i] = z[i] + beta * p[i]
        rz = rz_new

    rel_res = _relative_residual(diag, adj, x, rhs)
    if not converged and reason == "max_iter_exceeded" and math.isfinite(rel_res) and rel_res <= tol:
        converged = True
        reason = "converged"
    info = {
        "converged": converged,
        "iterations": iters,
        "rel_residual": rel_res,
        "reason": reason,
    }
    if not converged and raise_on_fail:
        raise RuntimeError(
            f"SSOR-CG failed to converge ({reason}): iter={iters}/{max_iter}, "
            f"rel_residual={rel_res:.3e} > tol={tol:.3e}"
        )
    return x, info


def solve_dc_independent(doc, dc_cfg):
    """Independent 2D cut-cell finite-volume Laplace solver for DC drop, power, and p99 |J|."""
    cu_by_name = {c["name"]: c for c in copper_layers(doc)}
    net_name = dc_cfg["net"]
    src_pad_label = dc_cfg["sources"][0]["pad"]
    load_pad_label = dc_cfg["loads"][0]["pad"]
    current_a = range_hi(dc_cfg["loads"][0]["current_a"])
    temp_c = range_hi(dc_cfg["temperature_c"])

    pads_by_label, all_pads = world_pads(doc)
    src = pads_by_label[src_pad_label]
    dst = pads_by_label[load_pad_label]
    net_tracks = [t for t in doc.get("tracks", []) if same_net(t["net"], net_name)]
    if not net_tracks:
        raise ValueError(f"no tracks on net '{net_name}'")
    layer_name = net_tracks[0]["layer"]
    if any(t["layer"] != layer_name for t in net_tracks):
        raise ValueError(f"independent 2D DC solver expects a single copper layer on net '{net_name}'")
    net_pads = [
        p for p in all_pads
        if p["kind"] != "np_thru_hole"
        and same_net(p["net"], net_name)
        and layer_name in p["layers"]
    ]

    capsules = []
    for t in net_tracks:
        r = 0.5 * float(t["width"])
        if t.get("arc_mid") is not None:
            pts = _sample_arc(t["a"], t["arc_mid"], t["b"], 16)
            for k in range(len(pts) - 1):
                capsules.append((pts[k], pts[k + 1], r))
        else:
            capsules.append((t["a"], t["b"], r))

    min_w = min(float(t["width"]) for t in net_tracks)
    est_area = sum(math.hypot(b[0] - a[0], b[1] - a[1]) * (2.0 * r) for a, b, r in capsules)
    est_area += sum(float(p["w"]) * float(p["h"]) for p in net_pads)
    h = min_w / 8.0
    while est_area / (h * h) > 6000.0:
        h *= 1.05

    bx0 = by0 = math.inf
    bx1 = by1 = -math.inf
    for a, b, r in capsules:
        bx0 = min(bx0, a[0] - r, b[0] - r)
        by0 = min(by0, a[1] - r, b[1] - r)
        bx1 = max(bx1, a[0] + r, b[0] + r)
        by1 = max(by1, a[1] + r, b[1] + r)
    for p in net_pads:
        ext = 0.5 * math.hypot(p["w"], p["h"])
        bx0 = min(bx0, p["x"] - ext)
        by0 = min(by0, p["y"] - ext)
        bx1 = max(bx1, p["x"] + ext)
        by1 = max(by1, p["y"] + ext)

    x0 = bx0 - 2.0 * h
    y0 = by0 - 2.0 * h
    nx = int(math.ceil((bx1 - bx0) / h)) + 5
    ny = int(math.ceil((by1 - by0) / h)) + 5
    lh = 0.5 * h
    lx0 = x0 - 0.5 * h
    ly0 = y0 - 0.5 * h
    lnx = 2 * nx + 1
    lny = 2 * ny + 1
    lat = [1.0e6] * (lnx * lny)
    touched = bytearray(nx * ny)

    def mark_touched(min_x, min_y, max_x, max_y):
        ci0 = max(0, int(math.floor((min_x - x0) / h)))
        ci1 = min(nx - 1, int(math.ceil((max_x - x0) / h)))
        cj0 = max(0, int(math.floor((min_y - y0) / h)))
        cj1 = min(ny - 1, int(math.ceil((max_y - y0) / h)))
        for cj in range(cj0, cj1 + 1):
            row = cj * nx
            for ci in range(ci0, ci1 + 1):
                touched[row + ci] = 1

    for a, b, r in capsules:
        margin = r + 2.0 * h
        min_x = min(a[0], b[0]) - margin
        max_x = max(a[0], b[0]) + margin
        min_y = min(a[1], b[1]) - margin
        max_y = max(a[1], b[1]) + margin
        mark_touched(min_x, min_y, max_x, max_y)
        li0 = max(0, int(math.floor((min_x - lx0) / lh)))
        li1 = min(lnx - 1, int(math.ceil((max_x - lx0) / lh)))
        lj0 = max(0, int(math.floor((min_y - ly0) / lh)))
        lj1 = min(lny - 1, int(math.ceil((max_y - ly0) / lh)))
        for lj in range(lj0, lj1 + 1):
            py = ly0 + lj * lh
            row = lj * lnx
            for li in range(li0, li1 + 1):
                d = point_to_seg_dist(lx0 + li * lh, py, a, b) - r
                if d < lat[row + li]:
                    lat[row + li] = d

    for p in net_pads:
        ext = 0.5 * math.hypot(p["w"], p["h"]) + 2.0 * h
        min_x, max_x = p["x"] - ext, p["x"] + ext
        min_y, max_y = p["y"] - ext, p["y"] + ext
        mark_touched(min_x, min_y, max_x, max_y)
        li0 = max(0, int(math.floor((min_x - lx0) / lh)))
        li1 = min(lnx - 1, int(math.ceil((max_x - lx0) / lh)))
        lj0 = max(0, int(math.floor((min_y - ly0) / lh)))
        lj1 = min(lny - 1, int(math.ceil((max_y - ly0) / lh)))
        for lj in range(lj0, lj1 + 1):
            py = ly0 + lj * lh
            row = lj * lnx
            for li in range(li0, li1 + 1):
                d = _pad_sd(p, lx0 + li * lh, py)
                if d < lat[row + li]:
                    lat[row + li] = d

    cu = cu_by_name[layer_name]
    temp_factor = 1.0 + COPPER_ALPHA_PER_K * (temp_c - COPPER_REF_TEMP_C)
    sigma_t = cu["conductivity_s_m"] / temp_factor
    t_cu = cu["thickness_mm"]
    g_sheet = sigma_t * (t_cu * 1.0e-3)

    raw_faces = []
    copper_cells = set()
    for j in range(ny):
        row = j * nx
        lj = 2 * j + 1
        for i in range(nx):
            k = row + i
            if not touched[k]:
                continue
            li = 2 * i + 1
            if i + 1 < nx:
                c = li + 1
                fx = 0.5 * (
                    _open_frac(lat[(lj - 1) * lnx + c], lat[lj * lnx + c])
                    + _open_frac(lat[lj * lnx + c], lat[(lj + 1) * lnx + c])
                )
                if fx > 0.0:
                    raw_faces.append((k, k + 1, fx * g_sheet, True))
                    copper_cells.add(k)
                    copper_cells.add(k + 1)
            if j + 1 < ny:
                r_top = (lj + 1) * lnx
                fy = 0.5 * (
                    _open_frac(lat[r_top + li - 1], lat[r_top + li])
                    + _open_frac(lat[r_top + li], lat[r_top + li + 1])
                )
                if fy > 0.0:
                    raw_faces.append((k, k + nx, fy * g_sheet, False))
                    copper_cells.add(k)
                    copper_cells.add(k + nx)

    sd_s = {}
    sd_d = {}
    cell_role = {}
    src_cells = []
    dst_cells = []
    for k in copper_cells:
        px = x0 + (k % nx) * h
        py = y0 + (k // nx) * h
        ds = _pad_sd(src, px, py)
        dd = _pad_sd(dst, px, py)
        sd_s[k] = ds
        sd_d[k] = dd
        if ds <= 0.0:
            cell_role[k] = 1
            src_cells.append(k)
        elif dd <= 0.0:
            cell_role[k] = 2
            dst_cells.append(k)
        else:
            cell_role[k] = 0

    if not src_cells:
        k_near = min(copper_cells, key=lambda k: sd_s[k])
        cell_role[k_near] = 1
        src_cells.append(k_near)
    if not dst_cells:
        k_near = min(copper_cells, key=lambda k: sd_d[k])
        cell_role[k_near] = 2
        dst_cells.append(k_near)

    nbrs = {}
    for ka, kb, _, _ in raw_faces:
        nbrs.setdefault(ka, []).append(kb)
        nbrs.setdefault(kb, []).append(ka)
    visited = set(src_cells)
    q = deque(src_cells)
    while q:
        cur = q.popleft()
        for nb in nbrs.get(cur, ()):
            if nb not in visited:
                visited.add(nb)
                q.append(nb)
    if not any(k in visited for k in dst_cells):
        raise ValueError(f"load pad '{load_pad_label}' disconnected from '{src_pad_label}' on '{net_name}'")

    free_cells = sorted(k for k in visited if cell_role[k] == 0)
    unknown_id = {k: idx for idx, k in enumerate(free_cells)}
    n_free = len(free_cells)
    u_dst = n_free
    n = n_free + 1

    diag = [0.0] * n
    adj = [[] for _ in range(n)]
    rhs = [0.0] * n
    rhs[u_dst] = current_a
    active_faces = []

    for ka, kb, g0, is_x in raw_faces:
        if ka not in visited or kb not in visited:
            continue
        ra = cell_role[ka]
        rb = cell_role[kb]
        if ra == rb and ra != 0:
            continue
        theta = 1.0
        if ra == 1 and rb == 0 and sd_s[ka] <= 0.0 and sd_s[kb] > 0.0:
            theta = max(1.0e-3, sd_s[kb] / (sd_s[kb] - sd_s[ka]))
        elif rb == 1 and ra == 0 and sd_s[kb] <= 0.0 and sd_s[ka] > 0.0:
            theta = max(1.0e-3, sd_s[ka] / (sd_s[ka] - sd_s[kb]))
        elif ra == 2 and rb == 0 and sd_d[ka] <= 0.0 and sd_d[kb] > 0.0:
            theta = max(1.0e-3, sd_d[kb] / (sd_d[kb] - sd_d[ka]))
        elif rb == 2 and ra == 0 and sd_d[kb] <= 0.0 and sd_d[ka] > 0.0:
            theta = max(1.0e-3, sd_d[ka] / (sd_d[ka] - sd_d[kb]))
        g = g0 / theta
        ua = -1 if ra == 1 else (u_dst if ra == 2 else unknown_id[ka])
        ub = -1 if rb == 1 else (u_dst if rb == 2 else unknown_id[kb])
        if ua == ub:
            continue
        active_faces.append((ua, ub, g, theta, is_x))
        if ua == -1:
            diag[ub] += g
        elif ub == -1:
            diag[ua] += g
        else:
            diag[ua] += g
            diag[ub] += g
            adj[ua].append((ub, g))
            adj[ub].append((ua, g))

    phi, cg_info = _ssor_cg_solve(
        diag, adj, rhs, omega=1.75, tol=1.0e-11, max_iter=4000, raise_on_fail=True
    )
    drop_v = phi[u_dst]
    drop_mv = 1.0e3 * abs(drop_v)
    power_w = current_a * drop_v
    r_total = abs(drop_v / current_a) if current_a != 0.0 else 0.0

    sigma_t_mm = sigma_t * 1.0e-3
    p_faces = 0.0
    i_source = 0.0
    jx_sum = [0.0] * n_free
    jx_cnt = [0] * n_free
    jy_sum = [0.0] * n_free
    jy_cnt = [0] * n_free
    for ua, ub, g, theta, is_x in active_faces:
        pa = 0.0 if ua < 0 else phi[ua]
        pb = 0.0 if ub < 0 else phi[ub]
        dphi = pb - pa
        p_faces += g * dphi * dphi
        if ua < 0:
            i_source += g * pb
        elif ub < 0:
            i_source += g * pa
        j_face = sigma_t_mm * dphi / (h * theta)
        if is_x:
            if 0 <= ua < n_free:
                jx_sum[ua] += j_face
                jx_cnt[ua] += 1
            if 0 <= ub < n_free:
                jx_sum[ub] += j_face
                jx_cnt[ub] += 1
        else:
            if 0 <= ua < n_free:
                jy_sum[ua] += j_face
                jy_cnt[ua] += 1
            if 0 <= ub < n_free:
                jy_sum[ub] += j_face
                jy_cnt[ub] += 1

    # Note: In zero-initial-guess CG, x_k^T (b - A x_k) = 0 holds by Galerkin orthogonality at
    # every iterate, so power_balance_rel alone does not verify convergence. Convergence and
    # conservation are enforced via exact linear residual `||b - A x||_2 / ||b||_2` and
    # Kirchhoff source-face net current balance `|i_source - I_load| / |I_load|`.
    power_balance_rel = abs(power_w - p_faces) / max(abs(power_w), 1.0e-15)
    current_balance_rel = abs(i_source - current_a) / max(abs(current_a), 1.0e-15)
    residual_rel = cg_info["rel_residual"]
    j_vals = []
    for u in range(n_free):
        jx = jx_sum[u] / jx_cnt[u] if jx_cnt[u] > 0 else 0.0
        jy = jy_sum[u] / jy_cnt[u] if jy_cnt[u] > 0 else 0.0
        jm = math.hypot(jx, jy)
        if jm > 0.0:
            j_vals.append(jm)
    j_vals.sort()
    if j_vals:
        k99 = (len(j_vals) * 99 + 99) // 100 - 1
        p99_density = j_vals[max(0, min(len(j_vals) - 1, k99))]
    else:
        p99_density = 0.0

    uniform_density = abs(current_a) / (min_w * t_cu)
    return {
        "resistance_ohm": r_total,
        "drop_mv": drop_mv,
        "copper_power_w": power_w,
        "p99_density_a_mm2": p99_density,
        "uniform_density_a_mm2": uniform_density,
        "converged": cg_info["converged"],
        "solver_iterations": cg_info["iterations"],
        "residual_rel": residual_rel,
        "current_balance_rel": current_balance_rel,
        "power_balance_rel": power_balance_rel,
        "pitch_mm": h,
        "unknowns": n,
    }


# ---------------------------------------------------------------------------
# 2. Independent Power Tree solver (exact Kirchhoff + energy balance)
# ---------------------------------------------------------------------------

def solve_power_tree_independent(pt_cfg):
    """Independent single-point / upper-end power tree calculation."""
    sources = {s["id"]: s for s in pt_cfg["sources"]}
    regs = {r["id"]: r for r in pt_cfg.get("regulators", [])}
    loads = pt_cfg["loads"]
    amb_c = range_hi(pt_cfg["ambient_c"]) if pt_cfg.get("ambient_c") is not None else None

    # Topological order of regulators
    order = []
    seen = set(sources.keys())
    pending = list(regs.keys())
    while pending:
        progressed = False
        for rid in list(pending):
            if regs[rid]["upstream"] in seen:
                order.append(rid)
                seen.add(rid)
                pending.remove(rid)
                progressed = True
        if not progressed:
            raise ValueError("cycle or unknown upstream in power tree")

    node_v = {sid: range_hi(s["voltage_v"]) for sid, s in sources.items()}
    reg_vin = {}
    for rid in order:
        r = regs[rid]
        drop_v = 1.0e-3 * range_hi(r.get("upstream_drop_mv", 0.0))
        reg_vin[rid] = node_v[r["upstream"]] - drop_v
        node_v[rid] = range_hi(r["vout_v"])

    child_i = {k: 0.0 for k in seen}
    load_results = {}
    total_load_w = 0.0
    total_line_loss_w = 0.0
    for ld in loads:
        up = ld["upstream"]
        drop_v = 1.0e-3 * range_hi(ld.get("upstream_drop_mv", 0.0))
        v_ld = node_v[up] - drop_v
        if ld.get("current_a") is not None:
            i_ld = range_hi(ld["current_a"])
            p_ld = v_ld * i_ld
        else:
            p_ld = range_hi(ld["power_w"])
            i_ld = p_ld / v_ld
        line_w = drop_v * i_ld
        child_i[up] += i_ld
        total_load_w += p_ld
        total_line_loss_w += line_w
        load_results[ld["id"]] = {"voltage_v": v_ld, "current_a": i_ld, "power_w": p_ld}

    reg_results = {}
    total_reg_loss_w = 0.0
    for rid in reversed(order):
        r = regs[rid]
        i_out = child_i[rid]
        v_out = node_v[rid]
        v_in = reg_vin[rid]
        p_out = v_out * i_out
        iq = range_hi(r["quiescent_current_a"])
        if r["kind"] == "ldo":
            i_in = i_out + iq
        else:
            eta = range_hi(r["efficiency"])
            i_in = (p_out / eta) / v_in + iq
        p_in = v_in * i_in
        loss_w = p_in - p_out
        drop_v = 1.0e-3 * range_hi(r.get("upstream_drop_mv", 0.0))
        line_w = drop_v * i_in
        child_i[r["upstream"]] += i_in
        total_reg_loss_w += loss_w
        total_line_loss_w += line_w
        tj = None
        if r.get("theta_ja_k_w") is not None and amb_c is not None:
            tj = amb_c + loss_w * range_hi(r["theta_ja_k_w"])
        reg_results[rid] = {
            "vin_v": v_in,
            "vout_v": v_out,
            "input_current_a": i_in,
            "output_current_a": i_out,
            "output_power_w": p_out,
            "loss_w": loss_w,
            "junction_temp_c": tj,
        }

    total_source_w = sum(node_v[sid] * child_i[sid] for sid in sources)
    total_loss_w = total_reg_loss_w + total_line_loss_w
    power_bal_rel = abs(total_source_w - (total_load_w + total_loss_w)) / max(total_source_w, 1e-15)
    return {
        "regulators": reg_results,
        "loads": load_results,
        "source_power_w": total_source_w,
        "load_power_w": total_load_w,
        "total_loss_w": total_loss_w,
        "system_efficiency": total_load_w / total_source_w if total_source_w > 0.0 else 0.0,
        "power_balance_rel": power_bal_rel,
    }


# ---------------------------------------------------------------------------
# 3. Independent layered-plate 2D FVM steady-state thermal solver (Newton+PCG)
# ---------------------------------------------------------------------------

def _scanline_fill(poly, sx0, sy0, sx, sy, snx, sny, grid_bits, val):
    if len(poly) < 3:
        return
    _, y_min, _, y_max = poly_bbox(poly)
    j0 = max(0, math.ceil((y_min - sy0) / sy))
    j1 = min(sny - 1, math.floor((y_max - sy0) / sy))
    n = len(poly)
    for j in range(j0, j1 + 1):
        y = sy0 + j * sy
        xs = []
        for k in range(n):
            ax, ay = poly[k]
            bx, by = poly[(k + 1) % n]
            if (ay > y) != (by > y):
                xs.append(ax + (y - ay) * (bx - ax) / (by - ay))
        if len(xs) < 2:
            continue
        xs.sort()
        row = j * snx
        for idx in range(0, len(xs) - 1, 2):
            i0 = max(0, math.ceil((xs[idx] - sx0) / sx))
            i1 = min(snx - 1, math.floor((xs[idx + 1] - sx0) / sx))
            for i in range(i0, i1 + 1):
                grid_bits[row + i] = val


def _cg_solve(diag, adj, rhs, tol=1.0e-11, max_iter=1500, raise_on_fail=True):
    """Jacobi-preconditioned Conjugate Gradient for SPD thermal Jacobian.

    Returns `(x, info)` where `info` carries `converged`, `iterations`, `rel_residual`
    (exact `||b - A x||_2 / ||b||_2`), and `reason`. Raises `RuntimeError` on non-convergence
    or breakdown (`pap <= 0`, non-positive diagonal, `max_iter` exhausted) when `raise_on_fail=True`.
    """
    n = len(rhs)
    x = [0.0] * n
    b_norm = math.sqrt(sum(v * v for v in rhs))
    if not math.isfinite(b_norm):
        info = {"converged": False, "iterations": 0, "rel_residual": math.inf, "reason": "non_finite_rhs"}
        if raise_on_fail:
            raise RuntimeError(f"Jacobi-CG failed ({info['reason']})")
        return x, info
    if b_norm == 0.0:
        return x, {"converged": True, "iterations": 0, "rel_residual": 0.0, "reason": "zero_rhs"}
    for d in diag:
        if not math.isfinite(d) or d <= 0.0:
            rel_res = _relative_residual(diag, adj, x, rhs)
            info = {"converged": False, "iterations": 0, "rel_residual": rel_res, "reason": "non_positive_diagonal"}
            if raise_on_fail:
                raise RuntimeError(f"Jacobi-CG failed ({info['reason']}): rel_residual={rel_res:.3e}")
            return x, info

    r = list(rhs)
    z = [r[i] / diag[i] for i in range(n)]
    p = list(z)
    rz = sum(r[i] * z[i] for i in range(n))
    converged = False
    reason = "max_iter_exceeded"
    iters = 0

    for it in range(1, max_iter + 1):
        iters = it
        if not math.isfinite(rz) or rz <= 0.0:
            reason = "preconditioner_breakdown"
            break
        ap = [0.0] * n
        for u in range(n):
            acc = diag[u] * p[u]
            for v, g in adj[u]:
                acc -= g * p[v]
            ap[u] = acc
        pap = sum(p[i] * ap[i] for i in range(n))
        if not math.isfinite(pap) or pap <= 0.0:
            reason = "non_positive_curvature"
            break
        alpha = rz / pap
        if not math.isfinite(alpha):
            reason = "non_finite_step"
            break
        r_sq = 0.0
        for i in range(n):
            x[i] += alpha * p[i]
            ri = r[i] - alpha * ap[i]
            r[i] = ri
            r_sq += ri * ri
        if math.sqrt(r_sq) <= tol * b_norm:
            r_true, r_true_norm = _exact_residual_vec(diag, adj, x, rhs)
            if r_true_norm <= tol * b_norm:
                converged = True
                reason = "converged"
                break
            r = r_true
            z = [r[i] / diag[i] for i in range(n)]
            p = list(z)
            rz = sum(r[i] * z[i] for i in range(n))
            continue
        rz_new = 0.0
        for i in range(n):
            zi = r[i] / diag[i]
            z[i] = zi
            rz_new += r[i] * zi
        if not math.isfinite(rz_new) or rz_new <= 0.0:
            reason = "preconditioner_breakdown"
            break
        beta = rz_new / rz
        for i in range(n):
            p[i] = z[i] + beta * p[i]
        rz = rz_new

    rel_res = _relative_residual(diag, adj, x, rhs)
    if not converged and reason == "max_iter_exceeded" and math.isfinite(rel_res) and rel_res <= tol:
        converged = True
        reason = "converged"
    info = {
        "converged": converged,
        "iterations": iters,
        "rel_residual": rel_res,
        "reason": reason,
    }
    if not converged and raise_on_fail:
        raise RuntimeError(
            f"Jacobi-CG failed to converge ({reason}): iter={iters}/{max_iter}, "
            f"rel_residual={rel_res:.3e} > tol={tol:.3e}"
        )
    return x, info


def solve_thermal_independent(doc, th_cfg, grid_pitch_mm=1.0):
    """Independent layered finite-volume thermal solver with nonlinear radiation & DC coupling."""
    outline = outline_to_polygon(doc["board"]["outline"], arc_steps=16)
    x0, y0, x1, y1 = poly_bbox(outline)
    nx = max(1, math.ceil((x1 - x0) / grid_pitch_mm))
    ny = max(1, math.ceil((y1 - y0) / grid_pitch_mm))
    dx = (x1 - x0) / nx
    dy = (y1 - y0) / ny
    n2d = nx * ny

    # Stackup copper and dielectric thicknesses
    cu_list = copper_layers(doc)
    n_layers = len(cu_list)
    cu_idx_by_name = {c["name"]: idx for idx, c in enumerate(cu_list)}
    all_layers = doc["board"]["stackup"]["layers"]
    cu_stack_pos = [i for i, l in enumerate(all_layers) if l["kind"] == "copper"]
    diel_owned = [0.0] * n_layers
    gap_diel = [0.0] * max(0, n_layers - 1)
    for pos, l in enumerate(all_layers):
        if l["kind"] != "dielectric":
            continue
        t = float(l["thickness_mm"])
        if pos < cu_stack_pos[0]:
            diel_owned[0] += t
        elif pos > cu_stack_pos[-1]:
            diel_owned[-1] += t
        else:
            for k in range(n_layers - 1):
                if cu_stack_pos[k] < pos < cu_stack_pos[k + 1]:
                    gap_diel[k] += t
                    diel_owned[k] += 0.5 * t
                    diel_owned[k + 1] += 0.5 * t
                    break

    # 4x4 sub-grid rasterization of board area and per-layer copper coverage
    sub = 4
    snx, sny = nx * sub, ny * sub
    sx, sy = dx / sub, dy / sub
    sx0, sy0 = x0 + 0.5 * sx, y0 + 0.5 * sy
    board_mask = bytearray(snx * sny)
    _scanline_fill(outline, sx0, sy0, sx, sy, snx, sny, board_mask, 1)
    for cut in doc["board"].get("cutouts", []):
        kind = cut.get("kind")
        if kind == "hole":
            cx, cy = cut["center"]
            rad = 0.5 * float(cut["dia"])
            r2 = rad * rad
            i0 = max(0, math.ceil((cx - rad - sx0) / sx))
            i1 = min(snx - 1, math.floor((cx + rad - sx0) / sx))
            j0 = max(0, math.ceil((cy - rad - sy0) / sy))
            j1 = min(sny - 1, math.floor((cy + rad - sy0) / sy))
            for j in range(j0, j1 + 1):
                dyc = sy0 + j * sy - cy
                row = j * snx
                for i in range(i0, i1 + 1):
                    dxc = sx0 + i * sx - cx
                    if dxc * dxc + dyc * dyc <= r2:
                        board_mask[row + i] = 0
        elif kind == "slot":
            ox, oy = cut["origin"]
            sw, sh = float(cut["width"]), float(cut["height"])
            i0 = max(0, math.ceil((ox - sx0) / sx))
            i1 = min(snx - 1, math.floor((ox + sw - sx0) / sx))
            j0 = max(0, math.ceil((oy - sy0) / sy))
            j1 = min(sny - 1, math.floor((oy + sh - sy0) / sy))
            for j in range(j0, j1 + 1):
                row = j * snx
                for i in range(i0, i1 + 1):
                    board_mask[row + i] = 0
        elif kind == "polygon" and len(cut.get("poly", [])) >= 3:
            _scanline_fill(cut["poly"], sx0, sy0, sx, sy, snx, sny, board_mask, 0)

    area_frac = [0.0] * n2d
    active_2d = [-1] * n2d
    n_act_2d = 0
    sub_tot = float(sub * sub)
    for j in range(ny):
        for i in range(nx):
            cnt = 0
            for sj in range(j * sub, (j + 1) * sub):
                row = sj * snx
                for si in range(i * sub, (i + 1) * sub):
                    cnt += board_mask[row + si]
            if cnt > 0:
                ij = j * nx + i
                area_frac[ij] = cnt / sub_tot
                active_2d[ij] = n_act_2d
                n_act_2d += 1

    # Copper shapes per layer
    pads_map, pads_list = world_pads(doc)
    cu_frac = [[0.0] * n2d for _ in range(n_layers)]
    for l_idx, cu_l in enumerate(cu_list):
        lname = cu_l["name"]
        cmask = bytearray(snx * sny)
        for z in doc.get("zones", []):
            if z.get("layer") == lname and z.get("fill"):
                for poly in z["fill"]:
                    _scanline_fill(poly, sx0, sy0, sx, sy, snx, sny, cmask, 1)
        for trk in doc.get("tracks", []):
            if trk.get("layer") != lname:
                continue
            r = 0.5 * float(trk["width"])
            ax, ay = trk["a"]
            bx, by = trk["b"]
            i0 = max(0, math.ceil((min(ax, bx) - r - sx0) / sx))
            i1 = min(snx - 1, math.floor((max(ax, bx) + r - sx0) / sx))
            j0 = max(0, math.ceil((min(ay, by) - r - sy0) / sy))
            j1 = min(sny - 1, math.floor((max(ay, by) + r - sy0) / sy))
            for j in range(j0, j1 + 1):
                py = sy0 + j * sy
                row = j * snx
                for i in range(i0, i1 + 1):
                    if point_to_seg_dist(sx0 + i * sx, py, trk["a"], trk["b"]) <= r:
                        cmask[row + i] = 1
        for pad in pads_list:
            if pad["kind"] == "np_thru_hole" or lname not in pad["layers"]:
                continue
            rad_ang = math.radians(pad["rot"])
            cc, ss = math.cos(rad_ang), math.sin(rad_ang)
            ext = 0.5 * math.hypot(pad["w"], pad["h"])
            i0 = max(0, math.ceil((pad["x"] - ext - sx0) / sx))
            i1 = min(snx - 1, math.floor((pad["x"] + ext - sx0) / sx))
            j0 = max(0, math.ceil((pad["y"] - ext - sy0) / sy))
            j1 = min(sny - 1, math.floor((pad["y"] + ext - sy0) / sy))
            hw, hh = 0.5 * pad["w"], 0.5 * pad["h"]
            for j in range(j0, j1 + 1):
                py = sy0 + j * sy - pad["y"]
                row = j * snx
                for i in range(i0, i1 + 1):
                    px = sx0 + i * sx - pad["x"]
                    rx = px * cc + py * ss
                    ry = -px * ss + py * cc
                    if abs(rx) <= hw and abs(ry) <= hh:
                        cmask[row + i] = 1
        for via in doc.get("vias", []):
            a_i = cu_idx_by_name.get(via["from"], 0)
            b_i = cu_idx_by_name.get(via["to"], n_layers - 1)
            if not (min(a_i, b_i) <= l_idx <= max(a_i, b_i)):
                continue
            r = 0.5 * float(via["dia"])
            r2 = r * r
            vx, vy = via["x"], via["y"]
            i0 = max(0, math.ceil((vx - r - sx0) / sx))
            i1 = min(snx - 1, math.floor((vx + r - sx0) / sx))
            j0 = max(0, math.ceil((vy - r - sy0) / sy))
            j1 = min(sny - 1, math.floor((vy + r - sy0) / sy))
            for j in range(j0, j1 + 1):
                dyc = sy0 + j * sy - vy
                row = j * snx
                for i in range(i0, i1 + 1):
                    dxc = sx0 + i * sx - vx
                    if dxc * dxc + dyc * dyc <= r2:
                        cmask[row + i] = 1
        for j in range(ny):
            for i in range(nx):
                ij = j * nx + i
                if active_2d[ij] < 0:
                    continue
                bc = 0
                cc_hit = 0
                for sj in range(j * sub, (j + 1) * sub):
                    row = sj * snx
                    for si in range(i * sub, (i + 1) * sub):
                        if board_mask[row + si]:
                            bc += 1
                            cc_hit += cmask[row + si]
                if bc > 0:
                    cu_frac[l_idx][ij] = cc_hit / bc

    # Physical parameters (evaluate upper/hot corner matching single-value or hot-end inputs)
    t_amb = range_hi(th_cfg["ambient_c"])
    h_top = range_lo(th_cfg["convection_top_w_m2k"])
    h_bot = range_lo(th_cfg["convection_bottom_w_m2k"])
    eps_top = range_lo(th_cfg["emissivity_top"])
    eps_bot = range_lo(th_cfg["emissivity_bottom"])
    k_cu = range_lo(th_cfg["copper_k_w_mk"])
    k_diel_xy = range_lo(th_cfg["dielectric_k_in_plane_w_mk"])
    k_diel_z = range_lo(th_cfg["dielectric_k_through_w_mk"])
    plating_mm = range_lo(th_cfg["via_plating_mm"]) if th_cfg.get("via_plating_mm") is not None else None

    # Active 3D node indexing: u = l * n_act_2d + active_2d[ij]
    n_act = n_layers * n_act_2d
    adj = [[] for _ in range(n_act)]
    k_sheet = [[0.0] * n2d for _ in range(n_layers)]
    for l_idx in range(n_layers):
        t_cu_m = cu_list[l_idx]["thickness_mm"] * 1.0e-3
        t_d_m = diel_owned[l_idx] * 1.0e-3
        for ij in range(n2d):
            if active_2d[ij] >= 0:
                k_sheet[l_idx][ij] = cu_frac[l_idx][ij] * k_cu * t_cu_m + k_diel_xy * t_d_m

    rx = dy / dx
    ry = dx / dy
    for l_idx in range(n_layers):
        base = l_idx * n_act_2d
        for j in range(ny):
            for i in range(nx):
                ij = j * nx + i
                a_idx = active_2d[ij]
                if a_idx < 0:
                    continue
                u = base + a_idx
                ku = k_sheet[l_idx][ij]
                fa = area_frac[ij]
                if i + 1 < nx and active_2d[ij + 1] >= 0:
                    kv = k_sheet[l_idx][ij + 1]
                    if ku + kv > 0.0:
                        g = rx * min(fa, area_frac[ij + 1]) * (2.0 * ku * kv / (ku + kv))
                        v = base + active_2d[ij + 1]
                        adj[u].append((v, g))
                        adj[v].append((u, g))
                if j + 1 < ny and active_2d[ij + nx] >= 0:
                    kv = k_sheet[l_idx][ij + nx]
                    if ku + kv > 0.0:
                        g = ry * min(fa, area_frac[ij + nx]) * (2.0 * ku * kv / (ku + kv))
                        v = base + active_2d[ij + nx]
                        adj[u].append((v, g))
                        adj[v].append((u, g))

    # Through-plane dielectric + plated via barrel conductance
    via_g = [[0.0] * n2d for _ in range(max(0, n_layers - 1))]
    hole_a = [[0.0] * n2d for _ in range(max(0, n_layers - 1))]
    via_items = []
    for via in doc.get("vias", []):
        a_i = cu_idx_by_name.get(via["from"], 0)
        b_i = cu_idx_by_name.get(via["to"], n_layers - 1)
        lo_l, hi_l = min(a_i, b_i), max(a_i, b_i)
        if hi_l > lo_l:
            via_items.append((via["x"], via["y"], float(via["drill"]), lo_l, hi_l))
    for pad in pads_list:
        if pad["kind"] == "thru_hole" and pad.get("drill"):
            ls = sorted({cu_idx_by_name[l] for l in pad["layers"] if l in cu_idx_by_name})
            if len(ls) > 1:
                via_items.append((pad["x"], pad["y"], float(pad["drill"]), ls[0], ls[-1]))
    for vx, vy, drill, lo_l, hi_l in via_items:
        ci = int(math.floor((vx - x0) / dx))
        cj = int(math.floor((vy - y0) / dy))
        if 0 <= ci < nx and 0 <= cj < ny and active_2d[cj * nx + ci] >= 0:
            ij = cj * nx + ci
            for l_idx in range(lo_l, hi_l):
                hole_a[l_idx][ij] += 0.25 * math.pi * drill * drill * 1.0e-6
                if plating_mm is not None:
                    t_p = min(plating_mm, 0.5 * drill)
                    a_mm2 = math.pi * t_p * (drill - t_p)
                    length_mm = gap_diel[l_idx] + 0.5 * (
                        cu_list[l_idx]["thickness_mm"] + cu_list[l_idx + 1]["thickness_mm"]
                    )
                    if length_mm > 0.0:
                        via_g[l_idx][ij] += 1.0e-3 * k_cu * a_mm2 / length_mm

    cell_area_m2 = dx * dy * 1.0e-6
    for l_idx in range(n_layers - 1):
        r_z_area = (
            gap_diel[l_idx] * 1.0e-3 / k_diel_z
            + 0.5 * (cu_list[l_idx]["thickness_mm"] + cu_list[l_idx + 1]["thickness_mm"]) * 1.0e-3 / k_cu
        )
        base_a = l_idx * n_act_2d
        base_b = (l_idx + 1) * n_act_2d
        for ij in range(n2d):
            a_idx = active_2d[ij]
            if a_idx < 0:
                continue
            a_diel = max(0.0, area_frac[ij] * cell_area_m2 - hole_a[l_idx][ij])
            g = (a_diel / r_z_area if r_z_area > 0.0 else 0.0) + via_g[l_idx][ij]
            if g > 0.0:
                u, v = base_a + a_idx, base_b + a_idx
                adj[u].append((v, g))
                adj[v].append((u, g))

    # Surface convection and Stefan-Boltzmann radiation coefficients
    g_conv = [0.0] * n_act
    c_rad = [0.0] * n_act
    bot_base = (n_layers - 1) * n_act_2d
    board_area_m2 = 0.0
    for ij in range(n2d):
        a_idx = active_2d[ij]
        if a_idx < 0:
            continue
        a_m2 = area_frac[ij] * cell_area_m2
        board_area_m2 += a_m2
        g_conv[a_idx] += h_top * a_m2
        c_rad[a_idx] += eps_top * STEFAN_BOLTZMANN_W_M2K4 * a_m2
        g_conv[bot_base + a_idx] += h_bot * a_m2
        c_rad[bot_base + a_idx] += eps_bot * STEFAN_BOLTZMANN_W_M2K4 * a_m2

    # Fixed heat from powered parts (uniform over footprint courtyard)
    q_fixed = [0.0] * n_act
    part_weights = {}
    parts_by_ref = {p["refdes"]: p for p in doc.get("parts", [])}
    part_cfg_by_ref = {p["refdes"]: p for p in th_cfg.get("parts", [])}
    for refdes, part in parts_by_ref.items():
        fp = doc["footprints"][part["footprint_ref"]]
        cy_box = fp.get("courtyard")
        if cy_box:
            lx0, ly0, lx1, ly1 = cy_box["min_x"], cy_box["min_y"], cy_box["max_x"], cy_box["max_y"]
        else:
            xs = [p["x"] - 0.5 * p["w"] for p in fp["pads"]] + [p["x"] + 0.5 * p["w"] for p in fp["pads"]]
            ys = [p["y"] - 0.5 * p["h"] for p in fp["pads"]] + [p["y"] + 0.5 * p["h"] for p in fp["pads"]]
            lx0, ly0, lx1, ly1 = min(xs), min(ys), max(xs), max(ys)
        l_idx = 0 if part.get("side", "top") == "top" else n_layers - 1
        base = l_idx * n_act_2d
        rad = math.radians(part.get("rot", 0.0))
        sc, cc = math.sin(rad), math.cos(rad)
        is_bot = part.get("side", "top") == "bottom"
        cx, cy = part["x"], part["y"]
        corners = [(lx0, ly0), (lx1, ly0), (lx1, ly1), (lx0, ly1)]
        wxs, wys = [], []
        for lx, ly in corners:
            mx = -lx if is_bot else lx
            wxs.append(cx + mx * cc - ly * sc)
            wys.append(cy + mx * sc + ly * cc)
        i0 = max(0, math.floor((min(wxs) - x0) / dx))
        i1 = min(nx - 1, math.ceil((max(wxs) - x0) / dx))
        j0 = max(0, math.floor((min(wys) - y0) / dy))
        j1 = min(ny - 1, math.ceil((max(wys) - y0) / dy))
        weights = []
        wsum = 0.0
        for j in range(j0, j1 + 1):
            for i in range(i0, i1 + 1):
                ij = j * nx + i
                a_idx = active_2d[ij]
                if a_idx < 0:
                    continue
                hits = 0
                for sj in range(sub):
                    py = y0 + (j + (sj + 0.5) / sub) * dy - cy
                    for si in range(sub):
                        px = x0 + (i + (si + 0.5) / sub) * dx - cx
                        rx_l = px * cc + py * sc
                        ry_l = -px * sc + py * cc
                        lx = -rx_l if is_bot else rx_l
                        if lx0 <= lx <= lx1 and ly0 <= ry_l <= ly1:
                            hits += 1
                if hits > 0:
                    w = hits * area_frac[ij]
                    weights.append((base + a_idx, w))
                    wsum += w
        if wsum > 0.0:
            norm = [(u, w / wsum) for u, w in weights]
            part_weights[refdes] = norm
            if refdes in part_cfg_by_ref:
                pw = range_hi(part_cfg_by_ref[refdes]["power_w"])
                for u, w in norm:
                    q_fixed[u] += pw * w

    def nearest_active(px, py):
        ci = max(0, min(nx - 1, int(math.floor((px - x0) / dx))))
        cj = max(0, min(ny - 1, int(math.floor((py - y0) / dy))))
        if active_2d[cj * nx + ci] >= 0:
            return active_2d[cj * nx + ci]
        best = None
        for r in range(1, 6):
            for dj in range(-r, r + 1):
                for di in range(-r, r + 1):
                    ni, nj = ci + di, cj + dj
                    if 0 <= ni < nx and 0 <= nj < ny and active_2d[nj * nx + ni] >= 0:
                        d2 = (x0 + (ni + 0.5) * dx - px) ** 2 + (y0 + (nj + 0.5) * dy - py) ** 2
                        if best is None or d2 < best[0]:
                            best = (d2, active_2d[nj * nx + ni])
            if best is not None:
                return best[1]
        return 0

    def sample_temp(temp_vec, l_idx, px, py):
        base = l_idx * n_act_2d
        fx = (px - x0) / dx - 0.5
        fy = (py - y0) / dy - 0.5
        i0 = max(0, min(nx - 1, int(math.floor(fx))))
        j0 = max(0, min(ny - 1, int(math.floor(fy))))
        i1 = min(nx - 1, i0 + 1)
        j1 = min(ny - 1, j0 + 1)
        tx = max(0.0, min(1.0, fx - i0))
        ty = max(0.0, min(1.0, fy - j0))
        num = 0.0
        den = 0.0
        for ii, jj, w in (
            (i0, j0, (1.0 - tx) * (1.0 - ty)),
            (i1, j0, tx * (1.0 - ty)),
            (i0, j1, (1.0 - tx) * ty),
            (i1, j1, tx * ty),
        ):
            a_idx = active_2d[jj * nx + ii]
            if a_idx >= 0 and w > 0.0:
                num += w * temp_vec[base + a_idx]
                den += w
        return num / den if den > 0.0 else temp_vec[base + nearest_active(px, py)]

    # Prepare coupled DC nets
    cu_by_name = {c["name"]: c for c in cu_list}
    dc_chains = []
    for dn in th_cfg.get("dc_nets", []):
        segs, _ = _trace_chain_squares(doc, dn["net"], dn["sources"][0]["pad"], dn["loads"][0]["pad"])
        dc_chains.append((dn["net"], range_hi(dn["loads"][0]["current_a"]), segs))

    # Newton-Raphson steady-state solve wrapped in Picard DC-thermal loop
    t_amb_k4 = (t_amb + KELVIN_OFFSET) ** 4
    temp = [t_amb + 10.0] * n_act
    max_picard = 20 if dc_chains else 1
    copper_power_w = 0.0
    dc_drops_mv = {}
    q_total = list(q_fixed)
    cg_max_res = 0.0
    picard_converged = not dc_chains

    for p_iter in range(max_picard):
        q_total = list(q_fixed)
        copper_power_w = 0.0
        dc_drops_mv = {}
        for net_name, current_a, segs in dc_chains:
            r_net = 0.0
            for s in segs:
                l_idx = cu_idx_by_name[s["layer"]]
                cu = cu_by_name[s["layer"]]
                n_pts = 20
                r_seg = 0.0
                for k in range(n_pts):
                    frac = (k + 0.5) / n_pts
                    px = s["a"][0] + frac * (s["b"][0] - s["a"][0])
                    py = s["a"][1] + frac * (s["b"][1] - s["a"][1])
                    t_loc = t_amb if p_iter == 0 else sample_temp(temp, l_idx, px, py)
                    tf = 1.0 + COPPER_ALPHA_PER_K * (t_loc - COPPER_REF_TEMP_C)
                    r_part = (s["squares"] / n_pts) * tf / (cu["conductivity_s_m"] * cu["thickness_mm"] * 1.0e-3)
                    r_seg += r_part
                    p_part = current_a * current_a * r_part
                    q_total[l_idx * n_act_2d + nearest_active(px, py)] += p_part
                r_net += r_seg
            copper_power_w += current_a * current_a * r_net
            dc_drops_mv[net_name] = 1.0e3 * abs(current_a) * r_net

        prev_temp = list(temp)
        newton_converged = False
        max_step = math.inf
        for _ in range(25):
            rhs = [0.0] * n_act
            diag = [0.0] * n_act
            for u in range(n_act):
                tu = temp[u]
                tk = tu + KELVIN_OFFSET
                flux = g_conv[u] * (tu - t_amb) + c_rad[u] * (tk ** 4 - t_amb_k4)
                d_u = g_conv[u] + 4.0 * c_rad[u] * (tk ** 3)
                for v, g in adj[u]:
                    flux += g * (tu - temp[v])
                    d_u += g
                rhs[u] = q_total[u] - flux
                diag[u] = d_u
            dt_vec, cg_info = _cg_solve(diag, adj, rhs, tol=1.0e-11, max_iter=1500, raise_on_fail=True)
            cg_max_res = max(cg_max_res, cg_info["rel_residual"])
            max_step = max(abs(v) for v in dt_vec)
            damp = 1.0 if max_step <= 100.0 else 100.0 / max_step
            for u in range(n_act):
                temp[u] += damp * dt_vec[u]
            if max_step <= 1.0e-7:
                newton_converged = True
                break
        if not newton_converged:
            raise RuntimeError(f"thermal Newton-Raphson did not converge (max_step={max_step:.3e})")

        if dc_chains and p_iter >= 1:
            picard_dt = max(abs(temp[u] - prev_temp[u]) for u in range(n_act))
            if picard_dt <= 1.0e-4:
                picard_converged = True
                break

    if dc_chains and not picard_converged:
        raise RuntimeError(f"thermal-DC Picard loop did not converge within {max_picard} iterations")

    # Energy balance and summary statistics
    q_gen = sum(q_total)
    q_out = sum(
        g_conv[u] * (temp[u] - t_amb) + c_rad[u] * ((temp[u] + KELVIN_OFFSET) ** 4 - t_amb_k4)
        for u in range(n_act)
    )
    energy_bal_rel = abs(q_gen - q_out) / max(q_gen, 1.0e-15)

    w_sum = 0.0
    t_sum = 0.0
    for l_idx in range(n_layers):
        base = l_idx * n_act_2d
        for ij in range(n2d):
            a_idx = active_2d[ij]
            if a_idx >= 0:
                w = area_frac[ij]
                w_sum += w
                t_sum += w * temp[base + a_idx]
    mean_t = t_sum / w_sum
    max_t = max(temp)
    min_t = min(temp)

    part_results = {}
    for refdes, weights in part_weights.items():
        b_mean = sum(w * temp[u] for u, w in weights)
        b_max = max(temp[u] for u, _ in weights)
        tj = None
        if refdes in part_cfg_by_ref and part_cfg_by_ref[refdes].get("theta_jb_k_w") is not None:
            pw = range_hi(part_cfg_by_ref[refdes]["power_w"])
            tj = b_mean + pw * range_hi(part_cfg_by_ref[refdes]["theta_jb_k_w"])
        part_results[refdes] = {"board_temp_c": b_mean, "max_temp_c": b_max, "junction_temp_c": tj}

    probe_results = {}
    for pad_label in th_cfg.get("probe_pads", []):
        pad = pads_map[pad_label]
        ls = [cu_idx_by_name[l] for l in pad["layers"] if l in cu_idx_by_name]
        l_idx = ls[0] if ls else 0
        probe_results[pad_label] = sample_temp(temp, l_idx, pad["x"], pad["y"])

    return {
        "min_temp_c": min_t,
        "mean_temp_c": mean_t,
        "max_temp_c": max_t,
        "ambient_c": t_amb,
        "copper_power_w": copper_power_w,
        "dc_drops_mv": dc_drops_mv,
        "parts": part_results,
        "probes": probe_results,
        "converged": True,
        "cg_max_residual_rel": cg_max_res,
        "energy_balance_rel": energy_bal_rel,
        "board_area_mm2": board_area_m2 * 1.0e6,
    }


# ---------------------------------------------------------------------------
# 4. Independent SiPM operating-point equations
# ---------------------------------------------------------------------------

def solve_sipm_independent(
    sensor_params,
    bias_v,
    t0_c,
    sipm_temp_c,
    supply_loss_mv,
    dcr_doubling_k,
    breakdown_coeff_mv_k=None,
):
    """Exact analytic SiPM shift equations evaluated independently from DetForge."""
    v_br_ref = float(sensor_params["breakdown_v"])
    v_ov_nom = float(sensor_params["nominal_overvoltage_v"])
    gain_nom = float(sensor_params["gain"])
    v_c = float(sensor_params["pde_saturation_voltage_v"])
    dcr_nom = float(sensor_params["dark_count_rate_kcps"])
    t_ref_c = float(sensor_params["reference_temperature_k"]) - KELVIN_OFFSET
    coeff = (
        float(breakdown_coeff_mv_k)
        if breakdown_coeff_mv_k is not None
        else float(sensor_params["breakdown_temp_coeff_mv_per_k"])
    )

    v_br_t0 = v_br_ref + 1.0e-3 * float(sensor_params["breakdown_temp_coeff_mv_per_k"]) * (t0_c - t_ref_c)
    v_ov_t0 = bias_v - v_br_t0
    v_br = v_br_t0 + 1.0e-3 * coeff * (sipm_temp_c - t0_c)
    v_ov = bias_v - 1.0e-3 * supply_loss_mv - v_br
    gain = gain_nom * (v_ov / v_ov_nom)
    q_1pe_pc = gain * E_CHARGE_PC
    pde_ratio = (1.0 - math.exp(-v_ov / v_c)) / (1.0 - math.exp(-v_ov_t0 / v_c))
    dcr_kcps = dcr_nom * (v_ov / v_ov_nom) * (2.0 ** ((sipm_temp_c - t0_c) / float(dcr_doubling_k)))
    return {
        "breakdown_v": v_br,
        "overvoltage_v": v_ov,
        "gain": gain,
        "single_cell_charge_pc": q_1pe_pc,
        "pde_ratio": pde_ratio,
        "dark_count_rate_kcps": dcr_kcps,
    }


# ---------------------------------------------------------------------------
# Tolerance-checked comparison helpers (using pre-registered tolerances above)
# ---------------------------------------------------------------------------

def compare_dc(df_dc, py_dc, tag):
    failures = []
    if not py_dc.get("converged", False):
        failures.append(f"{tag} py DC solver did not converge")
    if py_dc.get("residual_rel", math.inf) > TOL_DC_RESIDUAL_REL:
        failures.append(
            f"{tag} py DC linear residual {py_dc.get('residual_rel', math.inf):.2e} > {TOL_DC_RESIDUAL_REL:.1e}"
        )
    if py_dc.get("current_balance_rel", math.inf) > TOL_DC_CURRENT_BAL:
        failures.append(
            f"{tag} py DC source current balance {py_dc.get('current_balance_rel', math.inf):.2e} > {TOL_DC_CURRENT_BAL:.1e}"
        )
    if py_dc.get("power_balance_rel", math.inf) > 1.0e-6:
        failures.append(f"{tag} py DC power balance residual {py_dc['power_balance_rel']:.2e} > 1.0e-6")
    got_drop = df_dc["loads"][0]["drop_mv"][1]
    got_p = df_dc["copper_power_w"][1]
    got_p99 = max(l["p99_density_a_mm2"] for l in df_dc["cases"][-1]["layers"])

    e_drop = rel_err(got_drop, py_dc["drop_mv"])
    e_p = rel_err(got_p, py_dc["copper_power_w"])
    e_j = rel_err(got_p99, py_dc["p99_density_a_mm2"])
    if e_drop > TOL_DC_DROP_REL:
        failures.append(f"{tag} DC drop_mv: df={got_drop:.4f} vs py={py_dc['drop_mv']:.4f} (rel={e_drop:.3%} > {TOL_DC_DROP_REL:.1%})")
    if e_p > TOL_DC_POWER_REL:
        failures.append(f"{tag} DC copper_power_w: df={got_p:.6f} vs py={py_dc['copper_power_w']:.6f} (rel={e_p:.3%} > {TOL_DC_POWER_REL:.1%})")
    if e_j > TOL_DC_P99_REL:
        failures.append(f"{tag} DC p99_density: df={got_p99:.3f} vs py={py_dc['p99_density_a_mm2']:.3f} (rel={e_j:.3%} > {TOL_DC_P99_REL:.1%})")
    return failures, {"drop_rel_err": e_drop, "power_rel_err": e_p, "p99_rel_err": e_j}


def compare_power_tree(df_pt, py_pt, tag):
    failures = []
    if py_pt["power_balance_rel"] > TOL_POWER_TREE_REL:
        failures.append(f"{tag} py power-tree balance residual {py_pt['power_balance_rel']:.2e}")
    checks = [
        ("total_loss_w", df_pt["totals"]["total_loss_w"][1], py_pt["total_loss_w"]),
        ("source_power_w", df_pt["totals"]["source_power_w"][1], py_pt["source_power_w"]),
        ("load_power_w", df_pt["totals"]["load_power_w"][1], py_pt["load_power_w"]),
        ("system_efficiency", df_pt["totals"]["system_efficiency"][1], py_pt["system_efficiency"]),
    ]
    for reg in df_pt["regulators"]:
        pr = py_pt["regulators"][reg["id"]]
        checks.append((f"{reg['id']}.loss_w", reg["loss_w"][1], pr["loss_w"]))
        checks.append((f"{reg['id']}.input_current_a", reg["input_current_a"][1], pr["input_current_a"]))
        if pr["junction_temp_c"] is not None and reg.get("junction_temp_c") is not None:
            checks.append((f"{reg['id']}.junction_temp_c", reg["junction_temp_c"][1], pr["junction_temp_c"]))
    errs = {}
    for name, got, ref in checks:
        e = rel_err(got, ref)
        errs[name] = e
        if e > TOL_POWER_TREE_REL:
            failures.append(f"{tag} power-tree {name}: df={got:.6f} vs py={ref:.6f} (rel={e:.2e} > {TOL_POWER_TREE_REL:.1e})")
    return failures, errs


def compare_thermal(df_th, py_th, tag, hot_refdes="U_REG", probe_pad="D_SIPM.K"):
    failures = []
    if not py_th.get("converged", False):
        failures.append(f"{tag} py thermal solver did not converge")
    if py_th.get("cg_max_residual_rel", math.inf) > TOL_THERMAL_CG_RESIDUAL_REL:
        failures.append(
            f"{tag} py thermal CG residual {py_th.get('cg_max_residual_rel', math.inf):.2e} > {TOL_THERMAL_CG_RESIDUAL_REL:.1e}"
        )
    if py_th["energy_balance_rel"] > TOL_THERMAL_ENERGY_BAL:
        failures.append(f"{tag} py thermal energy balance {py_th['energy_balance_rel']:.2e} > {TOL_THERMAL_ENERGY_BAL:.1e}")
    amb = py_th["ambient_c"]
    df_mean_rise = df_th["mean_temp_c"][1] - amb
    py_mean_rise = py_th["mean_temp_c"] - amb
    df_max_rise = df_th["max_temp_c"][1] - amb
    py_max_rise = py_th["max_temp_c"] - amb

    e_mean = rel_err(df_mean_rise, py_mean_rise)
    e_max = rel_err(df_max_rise, py_max_rise)
    if e_mean > TOL_THERMAL_MEAN_RISE_REL:
        failures.append(f"{tag} thermal T_mean rise: df={df_mean_rise:.3f} K vs py={py_mean_rise:.3f} K (rel={e_mean:.3%} > {TOL_THERMAL_MEAN_RISE_REL:.1%})")
    if e_max > TOL_THERMAL_PEAK_RISE_REL:
        failures.append(f"{tag} thermal T_max rise: df={df_max_rise:.3f} K vs py={py_max_rise:.3f} K (rel={e_max:.3%} > {TOL_THERMAL_PEAK_RISE_REL:.1%})")

    errs = {"mean_rise_rel_err": e_mean, "max_rise_rel_err": e_max}
    df_part = next((p for p in df_th["parts"] if p["refdes"] == hot_refdes), None)
    if df_part and hot_refdes in py_th["parts"]:
        e_part = rel_err(df_part["board_temp_c"][1] - amb, py_th["parts"][hot_refdes]["board_temp_c"] - amb)
        errs["part_rise_rel_err"] = e_part
        if e_part > TOL_THERMAL_PEAK_RISE_REL:
            failures.append(f"{tag} thermal {hot_refdes} rise: df={df_part['board_temp_c'][1]-amb:.3f} K vs py={py_th['parts'][hot_refdes]['board_temp_c']-amb:.3f} K (rel={e_part:.3%} > {TOL_THERMAL_PEAK_RISE_REL:.1%})")

    df_probe = next((p for p in df_th.get("probes", []) if p["pad"] == probe_pad), None)
    if df_probe and probe_pad in py_th["probes"]:
        e_pr = rel_err(df_probe["temp_c"][1] - amb, py_th["probes"][probe_pad] - amb)
        errs["probe_rise_rel_err"] = e_pr
        if e_pr > TOL_THERMAL_PROBE_RISE_REL:
            failures.append(f"{tag} thermal probe {probe_pad} rise: df={df_probe['temp_c'][1]-amb:.3f} K vs py={py_th['probes'][probe_pad]-amb:.3f} K (rel={e_pr:.3%} > {TOL_THERMAL_PROBE_RISE_REL:.1%})")

    if df_th.get("dc_nets") and py_th["copper_power_w"] > 0.0:
        df_cu = df_th["copper_power_w"][1]
        e_cu = rel_err(df_cu, py_th["copper_power_w"])
        errs["copper_power_rel_err"] = e_cu
        if e_cu > TOL_THERMAL_CU_POWER_REL:
            failures.append(f"{tag} thermal coupled copper_power_w: df={df_cu:.6f} vs py={py_th['copper_power_w']:.6f} (rel={e_cu:.3%} > {TOL_THERMAL_CU_POWER_REL:.1%})")

    return failures, errs


def compare_sipm(df_det, py_direct, py_e2e, tag):
    """Compares DetForge SiPM `all` scenario against direct and full end-to-end Python models."""
    failures = []
    nom = {m["key"]: m["range"][0] for s in df_det["scenarios"] if s["id"] == "nominal" for m in s["metrics"] if m.get("range")}
    both = {m["key"]: m["range"][0] for s in df_det["scenarios"] if s["id"] == "all" for m in s["metrics"] if m.get("range")}
    df_pde_ratio = both["pde"] / nom["pde"]

    direct_checks = [
        ("breakdown_v", both["breakdown_v"], py_direct["breakdown_v"]),
        ("overvoltage_v", both["overvoltage_v"], py_direct["overvoltage_v"]),
        ("gain", both["gain"], py_direct["gain"]),
        ("single_cell_charge_pc", both["single_cell_charge_pc"], py_direct["single_cell_charge_pc"]),
        ("pde_ratio", df_pde_ratio, py_direct["pde_ratio"]),
        ("dark_count_rate_kcps", both["dark_count_rate_kcps"], py_direct["dark_count_rate_kcps"]),
    ]
    errs = {}
    for name, got, ref in direct_checks:
        e = rel_err(got, ref)
        errs[f"direct_{name}"] = e
        if e > TOL_SIPM_DIRECT_REL:
            failures.append(f"{tag} SiPM direct {name}: df={got:.6g} vs py={ref:.6g} (rel={e:.2e} > {TOL_SIPM_DIRECT_REL:.1e})")

    e2e_checks = [
        ("breakdown_v", both["breakdown_v"], py_e2e["breakdown_v"], TOL_SIPM_VBR_E2E_REL),
        ("overvoltage_v", both["overvoltage_v"], py_e2e["overvoltage_v"], TOL_SIPM_GAIN_E2E_REL),
        ("gain", both["gain"], py_e2e["gain"], TOL_SIPM_GAIN_E2E_REL),
        ("pde_ratio", df_pde_ratio, py_e2e["pde_ratio"], TOL_SIPM_PDE_E2E_REL),
    ]
    for name, got, ref, tol in e2e_checks:
        e = rel_err(got, ref)
        errs[f"e2e_{name}"] = e
        if e > tol:
            failures.append(f"{tag} SiPM e2e {name}: df={got:.6g} vs py={ref:.6g} (rel={e:.3%} > {tol:.1%})")
    return failures, errs


# ---------------------------------------------------------------------------
# Self-tests for linear-solver convergence and non-Galerkin DC verification
# ---------------------------------------------------------------------------

def run_self_tests():
    """Verifies CG convergence/breakdown reporting and residual + current-balance gates."""
    failures = []

    def check(name, ok, detail=""):
        if not ok:
            failures.append(f"sim_independent_check self-test ({name}): {detail}")

    # 1) 1D resistor chain: source (-1) --g-- node 0 --g-- ... --g-- node N-1 (load I = 1 A)
    n = 30
    diag = [2.0] * (n - 1) + [1.0]
    adj = [[] for _ in range(n)]
    for u in range(n - 1):
        adj[u].append((u + 1, 1.0))
        adj[u + 1].append((u, 1.0))
    rhs = [0.0] * (n - 1) + [1.0]

    # 1a) Early stop (max_iter=1) must fail loudly when raise_on_fail=True and report
    #     non-convergence when raise_on_fail=False for both _ssor_cg_solve and _cg_solve.
    for label, fn in (("ssor_cg", _ssor_cg_solve), ("jacobi_cg", _cg_solve)):
        raised = False
        try:
            fn(diag, adj, rhs, tol=1.0e-11, max_iter=1, raise_on_fail=True)
        except RuntimeError:
            raised = True
        check(f"{label} raises on max_iter exhaustion", raised)

        x_early, info_early = fn(diag, adj, rhs, tol=1.0e-11, max_iter=1, raise_on_fail=False)
        check(
            f"{label} reports max_iter non-convergence",
            (not info_early["converged"])
            and info_early["reason"] == "max_iter_exceeded"
            and info_early["rel_residual"] > 1.0e-2,
            info_early,
        )

        # Demonstrate why power_balance_rel alone is insufficient: by CG Galerkin orthogonality,
        # b^T x_1 == x_1^T A x_1 to machine precision even on an unconverged 1-step iterate,
        # whereas exact residual ||b - A x||/||b|| and source-face net current |i_src - I|/|I|
        # both detect the early stop clearly.
        b_tx = sum(rhs[i] * x_early[i] for i in range(n))
        x_tax = x_early[0] * x_early[0] + sum((x_early[u + 1] - x_early[u]) ** 2 for u in range(n - 1))
        galerkin_power_rel = abs(b_tx - x_tax) / max(abs(b_tx), 1.0e-15)
        i_source_early = 1.0 * x_early[0]
        cur_bal_early = abs(i_source_early - 1.0)
        check(
            f"{label} Galerkin trap: power_balance_rel is tiny while residual & current balance catch it",
            galerkin_power_rel < 1.0e-12
            and info_early["rel_residual"] > TOL_DC_RESIDUAL_REL
            and cur_bal_early > TOL_DC_CURRENT_BAL,
            (galerkin_power_rel, info_early["rel_residual"], cur_bal_early),
        )

    # 1b) Full converged solve reproduces exact analytic voltage drop phi[N-1] = N and i_source = 1
    for label, fn in (("ssor_cg", _ssor_cg_solve), ("jacobi_cg", _cg_solve)):
        x_ok, info_ok = fn(diag, adj, rhs, tol=1.0e-11, max_iter=4000, raise_on_fail=True)
        cur_bal_ok = abs(1.0 * x_ok[0] - 1.0)
        check(
            f"{label} converges accurately on 1D chain",
            info_ok["converged"]
            and info_ok["reason"] == "converged"
            and info_ok["rel_residual"] <= TOL_DC_RESIDUAL_REL
            and cur_bal_ok <= TOL_DC_CURRENT_BAL
            and abs(x_ok[-1] - float(n)) <= 1.0e-9,
            (info_ok, cur_bal_ok, x_ok[-1]),
        )

    # 2) Indefinite symmetric matrix A = [[1, -3], [-3, 1]] triggers pap <= 0 breakdown
    indef_diag = [1.0, 1.0]
    indef_adj = [[(1, 3.0)], [(0, 3.0)]]
    indef_rhs = [1.0, 1.0]
    for label, fn in (("ssor_cg", _ssor_cg_solve), ("jacobi_cg", _cg_solve)):
        raised = False
        try:
            fn(indef_diag, indef_adj, indef_rhs, tol=1.0e-11, max_iter=100, raise_on_fail=True)
        except RuntimeError:
            raised = True
        check(f"{label} raises on pap <= 0 breakdown", raised)

        _, info_bad = fn(indef_diag, indef_adj, indef_rhs, tol=1.0e-11, max_iter=100, raise_on_fail=False)
        check(
            f"{label} reports non_positive_curvature on pap <= 0",
            (not info_bad["converged"]) and info_bad["reason"] == "non_positive_curvature",
            info_bad,
        )

    # 3) Non-positive diagonal is rejected loudly
    for label, fn in (("ssor_cg", _ssor_cg_solve), ("jacobi_cg", _cg_solve)):
        raised = False
        try:
            fn([0.0, 1.0], [[], []], [1.0, 1.0], raise_on_fail=True)
        except RuntimeError:
            raised = True
        check(f"{label} raises on non-positive diagonal", raised)

    # 4) compare_dc rejects unconverged / high-residual / imbalanced results even if power_balance_rel == 0
    fake_df = {
        "loads": [{"drop_mv": [10.0, 10.0]}],
        "copper_power_w": [0.01, 0.01],
        "cases": [{"layers": [{"p99_density_a_mm2": 5.0}]}],
    }
    bad_py = {
        "drop_mv": 10.0,
        "copper_power_w": 0.01,
        "p99_density_a_mm2": 5.0,
        "converged": False,
        "residual_rel": 1.0e-3,
        "current_balance_rel": 0.5,
        "power_balance_rel": 0.0,
    }
    f_bad, _ = compare_dc(fake_df, bad_py, "self-test")
    check(
        "compare_dc rejects unconverged/imbalanced DC even when power_balance_rel=0",
        len(f_bad) == 3,
        f_bad,
    )

    return failures


if __name__ == "__main__":
    errs = run_self_tests()
    for err in errs:
        print(f"  [FAIL] {err}")
    print(f"SIM_INDEPENDENT_CHECK_SELF_TESTS={'FAIL' if errs else 'PASS'}")
    sys.exit(1 if errs else 0)
