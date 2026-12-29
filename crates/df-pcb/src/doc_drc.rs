//! Document-level DRC extensions and unified DRC + ERC + Waiver audit for `detforge.pcb/v2`.
//!
//! Adds true-geometry checks that operate directly on [`PcbDoc`] footprint bodies and board
//! annotations rather than the simplified round-pad legacy placement model:
//! 1. True pad shape trace-to-pad clearance (rectangle / roundrect / oval / rotated pads)
//! 2. True pad shape pad-to-pad clearance & short circuits across distinct nets or parts
//! 3. True pad shape board edge clearance
//! 4. Through-hole pad drill diameter and annular ring checks (`DRC-PAD-DRILL`, `DRC-PAD-RING`)
//! 5. Silkscreen-to-pad clearance (`DRC-SILK-PAD`) for both footprint graphics (`F.SilkS`/`B.SilkS`)
//!    and board text annotations (`doc.texts`)
//! 6. Deterministic violation fingerprinting and waiver reconciliation (`DocAuditReport`).

use crate::board::{ipc2221_min_clearance_mm, BoardOutline};
use crate::doc::{
    is_copper_layer, outline_segments_to_ccw_polygon, sample_arc_points, DocDrcWaiver, PcbDoc,
};
use crate::drc::{DrcCategory, DrcConfig, DrcReport, DrcSeverity, DrcViolation, DrcViolationKind};
use crate::erc::{run_erc, ErcReport, ErcViolation};
use crate::footprint::{PadKind, PadShape};
use crate::placement::BoardSide;
use df_core::DfError;
use df_schema::pcb::{point_in_polygon, point_to_segment_dist};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

/// Per-finding waiver and fingerprint metadata aligned by index with `drc.violations` / `erc.violations`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FindingAuditMeta {
    pub fingerprint: String,
    pub waived: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub waiver_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub waiver_reason: Option<String>,
}

/// Combined DRC + ERC + waiver summary counts.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DocAuditSummary {
    /// True iff zero unwaived DRC errors AND zero unwaived ERC errors remain.
    pub passed: bool,
    pub drc_errors: usize,
    pub drc_warnings: usize,
    pub drc_waived: usize,
    pub erc_errors: usize,
    pub erc_warnings: usize,
    pub erc_waived: usize,
    pub active_errors: usize,
    pub active_warnings: usize,
    pub total_waivers: usize,
}

/// Complete stateless DRC + ERC + Waiver audit response for a [`PcbDoc`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DocAuditReport {
    pub summary: DocAuditSummary,
    pub drc: DrcReport,
    pub erc: ErcReport,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub drc_meta: Vec<FindingAuditMeta>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub erc_meta: Vec<FindingAuditMeta>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub waivers: Vec<DocDrcWaiver>,
}

fn q001(v: f64) -> f64 {
    if !v.is_finite() {
        return 0.0;
    }
    let x = (v * 100.0).round() / 100.0;
    if x == 0.0 {
        0.0
    } else {
        x
    }
}

/// Computes a deterministic, position-quantized fingerprint for a DRC violation so waivers
/// stay stable across JSON round-trips and minor non-conflicting edits elsewhere on the board.
pub fn violation_fingerprint_drc(v: &DrcViolation) -> String {
    format!(
        "{}|{}|{}|{}|{}|{:.2}|{:.2}",
        v.code,
        v.net.trim().to_ascii_lowercase(),
        v.other_net
            .as_deref()
            .unwrap_or("")
            .trim()
            .to_ascii_lowercase(),
        v.refdes
            .as_deref()
            .unwrap_or("")
            .trim()
            .to_ascii_lowercase(),
        v.layer_name.as_deref().unwrap_or(""),
        q001(v.position_mm[0]),
        q001(v.position_mm[1]),
    )
}

/// Returns the deterministic fingerprint for an ERC violation.
pub fn violation_fingerprint_erc(v: &ErcViolation) -> String {
    v.fingerprint.clone()
}

/// Runs combined DRC + ERC on `doc` and reconciles every violation against `doc.drc_waivers`.
pub fn run_doc_audit(doc: &PcbDoc, config: &DrcConfig) -> Result<DocAuditReport, Vec<DfError>> {
    let drc = doc.run_drc(config)?;
    let erc = run_erc(doc);

    let mut waiver_by_fp: BTreeMap<String, &DocDrcWaiver> = BTreeMap::new();
    for w in &doc.drc_waivers {
        let key = w.fingerprint.trim().to_string();
        if !key.is_empty() && !w.reason.trim().is_empty() {
            waiver_by_fp.entry(key).or_insert(w);
        }
    }

    let mut drc_errors = 0usize;
    let mut drc_warnings = 0usize;
    let mut drc_waived = 0usize;
    let mut drc_meta = Vec::with_capacity(drc.violations.len());
    for v in &drc.violations {
        let fp = violation_fingerprint_drc(v);
        if let Some(w) = waiver_by_fp.get(&fp) {
            drc_waived += 1;
            drc_meta.push(FindingAuditMeta {
                fingerprint: fp,
                waived: true,
                waiver_id: Some(w.id.clone()),
                waiver_reason: Some(w.reason.clone()),
            });
        } else {
            match v.severity {
                DrcSeverity::Error => drc_errors += 1,
                DrcSeverity::Warning => drc_warnings += 1,
            }
            drc_meta.push(FindingAuditMeta {
                fingerprint: fp,
                waived: false,
                waiver_id: None,
                waiver_reason: None,
            });
        }
    }

    let mut erc_errors = 0usize;
    let mut erc_warnings = 0usize;
    let mut erc_waived = 0usize;
    let mut erc_meta = Vec::with_capacity(erc.violations.len());
    for v in &erc.violations {
        let fp = violation_fingerprint_erc(v);
        if let Some(w) = waiver_by_fp.get(&fp) {
            erc_waived += 1;
            erc_meta.push(FindingAuditMeta {
                fingerprint: fp,
                waived: true,
                waiver_id: Some(w.id.clone()),
                waiver_reason: Some(w.reason.clone()),
            });
        } else {
            match v.severity {
                DrcSeverity::Error => erc_errors += 1,
                DrcSeverity::Warning => erc_warnings += 1,
            }
            erc_meta.push(FindingAuditMeta {
                fingerprint: fp,
                waived: false,
                waiver_id: None,
                waiver_reason: None,
            });
        }
    }

    let active_errors = drc_errors + erc_errors;
    let active_warnings = drc_warnings + erc_warnings;

    Ok(DocAuditReport {
        summary: DocAuditSummary {
            passed: active_errors == 0,
            drc_errors,
            drc_warnings,
            drc_waived,
            erc_errors,
            erc_warnings,
            erc_waived,
            active_errors,
            active_warnings,
            total_waivers: doc.drc_waivers.len(),
        },
        drc,
        erc,
        drc_meta,
        erc_meta,
        waivers: doc.drc_waivers.clone(),
    })
}

// ---------------------------------------------------------------------------
// True-shape pad, drill/annular-ring, and silkscreen-to-pad geometry checks
// ---------------------------------------------------------------------------

/// Exact convex skeleton (`Core`) of a pad whose true boundary is `Core ⊕ Ball(radius)`.
#[derive(Debug, Clone, Copy)]
enum PadCore {
    Point([f64; 2]),
    Segment([f64; 2], [f64; 2]),
    Rect {
        center: [f64; 2],
        ux: [f64; 2],
        uy: [f64; 2],
        hx: f64,
        hy: f64,
        corners: [[f64; 2]; 4],
    },
}

/// Returns `true` iff `message` contains the exact pad identifier token `pad <label>`
/// (delimited on both sides so e.g. `pad U1.1` never matches `pad U1.10` or `pad U1.1+`).
fn message_mentions_pad_exact(message: &str, label: &str) -> bool {
    if label.is_empty() {
        return false;
    }
    let needle = format!("pad {label}");
    let bytes = message.as_bytes();
    let mut start = 0usize;
    while let Some(rel) = message[start..].find(&needle) {
        let idx = start + rel;
        let left_ok = idx == 0 || {
            let prev = message[..idx].chars().next_back().unwrap_or(' ');
            !prev.is_ascii_alphanumeric() && prev != '_'
        };
        let end = idx + needle.len();
        let right_ok = end == bytes.len() || {
            let next = message[end..].chars().next().unwrap_or(' ');
            next.is_whitespace() || matches!(next, ',' | ';' | ':' | ')')
        };
        if left_ok && right_ok {
            return true;
        }
        start = idx + 4; // advance past ASCII "pad "
    }
    false
}

/// Severity rank for pairwise copper violations so stricter true-shape findings
/// (`ShortCircuit` > clearance > `VoltageClearance`) supersede weaker round-pad findings.
fn copper_pair_rank(kind: DrcViolationKind) -> Option<u8> {
    match kind {
        DrcViolationKind::ShortCircuit => Some(3),
        DrcViolationKind::PadToPadClearance | DrcViolationKind::TraceToPadClearance => Some(2),
        DrcViolationKind::VoltageClearance => Some(1),
        _ => None,
    }
}

#[inline]
fn dist2(a: [f64; 2], b: [f64; 2]) -> f64 {
    (a[0] - b[0]).hypot(a[1] - b[1])
}

#[inline]
fn orient2d(a: [f64; 2], b: [f64; 2], c: [f64; 2]) -> f64 {
    (b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0])
}

fn closest_pt_on_seg(p: [f64; 2], a: [f64; 2], b: [f64; 2]) -> ([f64; 2], f64) {
    let abx = b[0] - a[0];
    let aby = b[1] - a[1];
    let l2 = abx * abx + aby * aby;
    if l2 <= 1e-24 {
        return (a, dist2(p, a));
    }
    let t = (((p[0] - a[0]) * abx + (p[1] - a[1]) * aby) / l2).clamp(0.0, 1.0);
    let q = [a[0] + t * abx, a[1] + t * aby];
    (q, dist2(p, q))
}

fn segments_intersect_inclusive(a: [f64; 2], b: [f64; 2], c: [f64; 2], d: [f64; 2]) -> bool {
    let eps = 1e-10;
    if a[0].max(b[0]) < c[0].min(d[0]) - eps
        || c[0].max(d[0]) < a[0].min(b[0]) - eps
        || a[1].max(b[1]) < c[1].min(d[1]) - eps
        || c[1].max(d[1]) < a[1].min(b[1]) - eps
    {
        return false;
    }
    if point_to_segment_dist(a, c, d) <= eps
        || point_to_segment_dist(b, c, d) <= eps
        || point_to_segment_dist(c, a, b) <= eps
        || point_to_segment_dist(d, a, b) <= eps
    {
        return true;
    }
    let o1 = orient2d(a, b, c);
    let o2 = orient2d(a, b, d);
    let o3 = orient2d(c, d, a);
    let o4 = orient2d(c, d, b);
    ((o1 > 0.0 && o2 < 0.0) || (o1 < 0.0 && o2 > 0.0))
        && ((o3 > 0.0 && o4 < 0.0) || (o3 < 0.0 && o4 > 0.0))
}

fn seg_to_seg_closest(
    a: [f64; 2],
    b: [f64; 2],
    c: [f64; 2],
    d: [f64; 2],
) -> (f64, [f64; 2], [f64; 2]) {
    if segments_intersect_inclusive(a, b, c, d) {
        let rx = b[0] - a[0];
        let ry = b[1] - a[1];
        let sx = d[0] - c[0];
        let sy = d[1] - c[1];
        let denom = rx * sy - ry * sx;
        if denom.abs() > 1e-12 {
            let t = (((c[0] - a[0]) * sy - (c[1] - a[1]) * sx) / denom).clamp(0.0, 1.0);
            let pt = [a[0] + t * rx, a[1] + t * ry];
            return (0.0, pt, pt);
        }
        let mut best_d = f64::INFINITY;
        let mut best_p = [0.5 * (a[0] + b[0]), 0.5 * (a[1] + b[1])];
        for (p, (q, dd)) in [
            (a, closest_pt_on_seg(a, c, d)),
            (b, closest_pt_on_seg(b, c, d)),
            (c, closest_pt_on_seg(c, a, b)),
            (d, closest_pt_on_seg(d, a, b)),
        ] {
            if dd < best_d {
                best_d = dd;
                best_p = [0.5 * (p[0] + q[0]), 0.5 * (p[1] + q[1])];
            }
        }
        return (0.0, best_p, best_p);
    }
    let (q1, d1) = closest_pt_on_seg(a, c, d);
    let mut best = (d1, a, q1);
    let (q2, d2) = closest_pt_on_seg(b, c, d);
    if d2 < best.0 {
        best = (d2, b, q2);
    }
    let (p3, d3) = closest_pt_on_seg(c, a, b);
    if d3 < best.0 {
        best = (d3, p3, c);
    }
    let (p4, d4) = closest_pt_on_seg(d, a, b);
    if d4 < best.0 {
        best = (d4, p4, d);
    }
    best
}

fn point_to_rect_signed(
    p: [f64; 2],
    center: [f64; 2],
    ux: [f64; 2],
    uy: [f64; 2],
    hx: f64,
    hy: f64,
) -> (f64, [f64; 2]) {
    let dx = p[0] - center[0];
    let dy = p[1] - center[1];
    let lx = dx * ux[0] + dy * ux[1];
    let ly = dx * uy[0] + dy * uy[1];
    let qx = lx.abs() - hx;
    let qy = ly.abs() - hy;
    let sd = qx.max(0.0).hypot(qy.max(0.0)) + qx.max(qy).min(0.0);
    let clx = lx.clamp(-hx, hx);
    let cly = ly.clamp(-hy, hy);
    let closest = [
        center[0] + clx * ux[0] + cly * uy[0],
        center[1] + clx * ux[1] + cly * uy[1],
    ];
    (sd, closest)
}

#[allow(clippy::too_many_arguments)]
fn seg_to_rect_signed(
    a: [f64; 2],
    b: [f64; 2],
    center: [f64; 2],
    ux: [f64; 2],
    uy: [f64; 2],
    hx: f64,
    hy: f64,
    corners: &[[f64; 2]; 4],
) -> (f64, [f64; 2], [f64; 2]) {
    let (da, qa) = point_to_rect_signed(a, center, ux, uy, hx, hy);
    let (db, qb) = point_to_rect_signed(b, center, ux, uy, hx, hy);
    let mid = [0.5 * (a[0] + b[0]), 0.5 * (a[1] + b[1])];
    let (dm, qm) = point_to_rect_signed(mid, center, ux, uy, hx, hy);

    let mut best = if da <= db { (da, a, qa) } else { (db, b, qb) };
    if dm < best.0 {
        best = (dm, mid, qm);
    }
    for i in 0..4 {
        let (d, p_s, p_r) = seg_to_seg_closest(a, b, corners[i], corners[(i + 1) % 4]);
        if d < best.0 {
            best = (d, p_s, p_r);
        }
    }
    best
}

fn project_corners(corners: &[[f64; 2]; 4], axis: [f64; 2]) -> (f64, f64) {
    let mut mn = f64::INFINITY;
    let mut mx = f64::NEG_INFINITY;
    for &p in corners {
        let v = p[0] * axis[0] + p[1] * axis[1];
        mn = mn.min(v);
        mx = mx.max(v);
    }
    (mn, mx)
}

#[allow(clippy::too_many_arguments)]
fn rect_to_rect_signed(
    ca: [f64; 2],
    uxa: [f64; 2],
    uya: [f64; 2],
    hxa: f64,
    hya: f64,
    corners_a: &[[f64; 2]; 4],
    cb: [f64; 2],
    uxb: [f64; 2],
    uyb: [f64; 2],
    hxb: f64,
    hyb: f64,
    corners_b: &[[f64; 2]; 4],
) -> (f64, [f64; 2], [f64; 2]) {
    let mut min_overlap = f64::INFINITY;
    let mut separated = false;
    for axis in [uxa, uya, uxb, uyb] {
        let (mina, maxa) = project_corners(corners_a, axis);
        let (minb, maxb) = project_corners(corners_b, axis);
        let ov = maxa.min(maxb) - mina.max(minb);
        if ov < 0.0 {
            separated = true;
            break;
        }
        min_overlap = min_overlap.min(ov);
    }
    if !separated {
        let mut witness = [0.5 * (ca[0] + cb[0]), 0.5 * (ca[1] + cb[1])];
        if point_to_rect_signed(cb, ca, uxa, uya, hxa, hya).0 <= 0.0 {
            witness = cb;
        } else if point_to_rect_signed(ca, cb, uxb, uyb, hxb, hyb).0 <= 0.0 {
            witness = ca;
        } else {
            let mut found = false;
            for &p in corners_a {
                if point_to_rect_signed(p, cb, uxb, uyb, hxb, hyb).0 <= 1e-9 {
                    witness = p;
                    found = true;
                    break;
                }
            }
            if !found {
                for &p in corners_b {
                    if point_to_rect_signed(p, ca, uxa, uya, hxa, hya).0 <= 1e-9 {
                        witness = p;
                        break;
                    }
                }
            }
        }
        return (-min_overlap, witness, witness);
    }

    let mut best = (f64::INFINITY, ca, cb);
    for i in 0..4 {
        let a0 = corners_a[i];
        let a1 = corners_a[(i + 1) % 4];
        for j in 0..4 {
            let b0 = corners_b[j];
            let b1 = corners_b[(j + 1) % 4];
            let (d, pa, pb) = seg_to_seg_closest(a0, a1, b0, b1);
            if d < best.0 {
                best = (d, pa, pb);
            }
        }
    }
    best
}

/// Exact signed distance and closest points `(dist, on_a, on_b)` between two convex pad cores.
fn core_to_core_signed(ca: PadCore, cb: PadCore) -> (f64, [f64; 2], [f64; 2]) {
    match (ca, cb) {
        (PadCore::Point(a), PadCore::Point(b)) => (dist2(a, b), a, b),
        (PadCore::Point(a), PadCore::Segment(b0, b1)) => {
            let (q, d) = closest_pt_on_seg(a, b0, b1);
            (d, a, q)
        }
        (PadCore::Segment(a0, a1), PadCore::Point(b)) => {
            let (q, d) = closest_pt_on_seg(b, a0, a1);
            (d, q, b)
        }
        (
            PadCore::Point(a),
            PadCore::Rect {
                center,
                ux,
                uy,
                hx,
                hy,
                ..
            },
        ) => {
            let (d, q) = point_to_rect_signed(a, center, ux, uy, hx, hy);
            (d, a, q)
        }
        (
            PadCore::Rect {
                center,
                ux,
                uy,
                hx,
                hy,
                ..
            },
            PadCore::Point(b),
        ) => {
            let (d, q) = point_to_rect_signed(b, center, ux, uy, hx, hy);
            (d, q, b)
        }
        (PadCore::Segment(a0, a1), PadCore::Segment(b0, b1)) => seg_to_seg_closest(a0, a1, b0, b1),
        (
            PadCore::Segment(a0, a1),
            PadCore::Rect {
                center,
                ux,
                uy,
                hx,
                hy,
                corners,
            },
        ) => seg_to_rect_signed(a0, a1, center, ux, uy, hx, hy, &corners),
        (
            PadCore::Rect {
                center,
                ux,
                uy,
                hx,
                hy,
                corners,
            },
            PadCore::Segment(b0, b1),
        ) => {
            let (d, pb, pa) = seg_to_rect_signed(b0, b1, center, ux, uy, hx, hy, &corners);
            (d, pa, pb)
        }
        (
            PadCore::Rect {
                center: ca,
                ux: uxa,
                uy: uya,
                hx: hxa,
                hy: hya,
                corners: corners_a,
            },
            PadCore::Rect {
                center: cb,
                ux: uxb,
                uy: uyb,
                hx: hxb,
                hy: hyb,
                corners: corners_b,
            },
        ) => rect_to_rect_signed(
            ca, uxa, uya, hxa, hya, &corners_a, cb, uxb, uyb, hxb, hyb, &corners_b,
        ),
    }
}

/// Extra document-level DRC findings plus indices of weaker legacy findings superseded by them.
pub(crate) struct DocExtraViolations {
    pub added: Vec<DrcViolation>,
    pub superseded_indices: BTreeSet<usize>,
}

struct AuditPad {
    refdes: String,
    label: String,
    x: f64,
    y: f64,
    w: f64,
    h: f64,
    cos_pos: f64,
    sin_pos: f64,
    cos_neg: f64,
    sin_neg: f64,
    shape: PadShape,
    roundrect_ratio: f64,
    net: String,
    net_lc: String,
    copper_layers: Vec<String>,
    bbox: [f64; 4],
    clearance_mm: f64,
    ipc_clearance_mm: f64,
}

impl AuditPad {
    #[inline]
    fn to_local(&self, wx: f64, wy: f64) -> [f64; 2] {
        let dx = wx - self.x;
        let dy = wy - self.y;
        [
            dx * self.cos_neg - dy * self.sin_neg,
            dx * self.sin_neg + dy * self.cos_neg,
        ]
    }

    #[inline]
    fn to_world(&self, lx: f64, ly: f64) -> [f64; 2] {
        [
            self.x + lx * self.cos_pos - ly * self.sin_pos,
            self.y + lx * self.sin_pos + ly * self.cos_pos,
        ]
    }

    /// Exact signed distance from `(wx, wy)` to this pad (`<= 0` inside, `> 0` outside).
    fn signed_dist(&self, wx: f64, wy: f64) -> f64 {
        let [lx, ly] = self.to_local(wx, wy);
        let hw = 0.5 * self.w;
        let hh = 0.5 * self.h;
        match self.shape {
            PadShape::Circle if (self.w - self.h).abs() < 1e-6 => lx.hypot(ly) - hw,
            PadShape::Oval | PadShape::Circle => {
                let r = hw.min(hh);
                if hw >= hh {
                    let e = hw - r;
                    let cx = lx.clamp(-e, e);
                    (lx - cx).hypot(ly) - r
                } else {
                    let e = hh - r;
                    let cy = ly.clamp(-e, e);
                    lx.hypot(ly - cy) - r
                }
            }
            PadShape::Rect => {
                let dx = lx.abs() - hw;
                let dy = ly.abs() - hh;
                dx.max(0.0).hypot(dy.max(0.0)) + dx.max(dy).min(0.0)
            }
            PadShape::RoundRect => {
                // KiCad `roundrect_rratio` convention (matching fab_export/fab_verify/kicad_io):
                // corner radius rc = ratio * min(w, h), with ratio in [0.0, 0.5].
                let rc = self.w.min(self.h) * self.roundrect_ratio.clamp(0.0, 0.5);
                let bx = (hw - rc).max(0.0);
                let by = (hh - rc).max(0.0);
                let dx = lx.abs() - bx;
                let dy = ly.abs() - by;
                dx.max(0.0).hypot(dy.max(0.0)) + dx.max(dy).min(0.0) - rc
            }
        }
    }

    /// Exact Minkowski decomposition `(core, radius)` such that the pad is `core ⊕ Ball(radius)`.
    fn core_and_radius(&self) -> (PadCore, f64) {
        let hw = 0.5 * self.w;
        let hh = 0.5 * self.h;
        let make_rect = |hx: f64, hy: f64| PadCore::Rect {
            center: [self.x, self.y],
            ux: [self.cos_pos, self.sin_pos],
            uy: [-self.sin_pos, self.cos_pos],
            hx,
            hy,
            corners: [
                self.to_world(-hx, -hy),
                self.to_world(hx, -hy),
                self.to_world(hx, hy),
                self.to_world(-hx, hy),
            ],
        };
        match self.shape {
            PadShape::Circle if (self.w - self.h).abs() < 1e-9 => {
                (PadCore::Point([self.x, self.y]), hw)
            }
            PadShape::Oval | PadShape::Circle => {
                let r = hw.min(hh);
                if hw >= hh {
                    let e = hw - r;
                    if e <= 1e-12 {
                        (PadCore::Point([self.x, self.y]), r)
                    } else {
                        (
                            PadCore::Segment(self.to_world(-e, 0.0), self.to_world(e, 0.0)),
                            r,
                        )
                    }
                } else {
                    let e = hh - r;
                    if e <= 1e-12 {
                        (PadCore::Point([self.x, self.y]), r)
                    } else {
                        (
                            PadCore::Segment(self.to_world(0.0, -e), self.to_world(0.0, e)),
                            r,
                        )
                    }
                }
            }
            PadShape::Rect => (make_rect(hw, hh), 0.0),
            PadShape::RoundRect => {
                let rc = self.w.min(self.h) * self.roundrect_ratio.clamp(0.0, 0.5);
                let bx = (hw - rc).max(0.0);
                let by = (hh - rc).max(0.0);
                if bx <= 1e-12 && by <= 1e-12 {
                    (PadCore::Point([self.x, self.y]), rc)
                } else if by <= 1e-12 {
                    (
                        PadCore::Segment(self.to_world(-bx, 0.0), self.to_world(bx, 0.0)),
                        rc,
                    )
                } else if bx <= 1e-12 {
                    (
                        PadCore::Segment(self.to_world(0.0, -by), self.to_world(0.0, by)),
                        rc,
                    )
                } else {
                    (make_rect(bx, by), rc)
                }
            }
        }
    }
}

fn flip_layer(layer: &str, is_bottom: bool) -> String {
    if !is_bottom {
        return layer.to_string();
    }
    if let Some(rest) = layer.strip_prefix("F.") {
        format!("B.{rest}")
    } else if let Some(rest) = layer.strip_prefix("B.") {
        format!("F.{rest}")
    } else {
        layer.to_string()
    }
}

fn expand_pad_copper_layers(
    raw_layers: &[String],
    kind: PadKind,
    is_bottom: bool,
    cu_layers: &[String],
) -> Vec<String> {
    if kind == PadKind::NpThruHole {
        return Vec::new();
    }
    let defaults: Vec<String> = if raw_layers.is_empty() {
        if kind == PadKind::ThruHole {
            vec!["*.Cu".to_string()]
        } else {
            vec!["F.Cu".to_string()]
        }
    } else {
        raw_layers.to_vec()
    };
    let mut out = Vec::new();
    for l in &defaults {
        if l == "*.Cu" {
            for cu in cu_layers {
                if !out.contains(cu) {
                    out.push(cu.clone());
                }
            }
        } else {
            let flipped = flip_layer(l, is_bottom);
            if is_copper_layer(&flipped) && !out.contains(&flipped) {
                out.push(flipped);
            }
        }
    }
    out
}

/// Exact signed distance from segment `[a, b]` to `pad` via Minkowski skeleton geometry.
fn seg_to_pad_signed(a: [f64; 2], b: [f64; 2], pad: &AuditPad) -> (f64, [f64; 2]) {
    let (core, r) = pad.core_and_radius();
    let (d_core, pt_seg, _) = core_to_core_signed(PadCore::Segment(a, b), core);
    (d_core - r, pt_seg)
}

/// Exact distance (negative/zero on overlap) between two convex true-shape pads via exact
/// Minkowski skeleton (`core + radius`) geometry — zero chord discretization error.
fn pad_to_pad_dist(a: &AuditPad, b: &AuditPad) -> (f64, [f64; 2]) {
    let (ca, ra) = a.core_and_radius();
    let (cb, rb) = b.core_and_radius();
    let (d_core, pa, pb) = core_to_core_signed(ca, cb);
    let gap = d_core - ra - rb;
    let witness = if d_core > 1e-12 {
        let ux = (pb[0] - pa[0]) / d_core;
        let uy = (pb[1] - pa[1]) / d_core;
        let qa = [pa[0] + ra * ux, pa[1] + ra * uy];
        let qb = [pb[0] - rb * ux, pb[1] - rb * uy];
        [0.5 * (qa[0] + qb[0]), 0.5 * (qa[1] + qb[1])]
    } else {
        [0.5 * (pa[0] + pb[0]), 0.5 * (pa[1] + pb[1])]
    };
    (gap, witness)
}

/// Exact signed inward clearance `[mm]` from a true-shape pad to a closed simple polygon board
/// outline (`> 0` strictly inside, `<= 0` touching, crossed by, or outside the outline).
/// Checks skeleton inward clearance, exact edge-to-skeleton distances, and every contour vertex
/// (catching concave notches / L-corners intruding into long pad edges and exact curved tangents).
fn pad_to_outline_clearance(
    pad: &AuditPad,
    outline: &BoardOutline,
    outline_poly: &[[f64; 2]],
) -> (f64, [f64; 2]) {
    let (core, r) = pad.core_and_radius();
    let mut worst_clr = f64::INFINITY;
    let mut worst_pt = [pad.x, pad.y];

    let mut check_core_pt = |pt: [f64; 2]| {
        let c = outline.signed_inward_clearance_mm(pt) - r;
        if c < worst_clr {
            worst_clr = c;
            worst_pt = pt;
        }
    };
    match core {
        PadCore::Point(p) => check_core_pt(p),
        PadCore::Segment(a, b) => {
            check_core_pt(a);
            check_core_pt(b);
        }
        PadCore::Rect {
            center, corners, ..
        } => {
            check_core_pt(center);
            for c in corners {
                check_core_pt(c);
            }
        }
    }

    let n = outline_poly.len();
    for i in 0..n {
        let v0 = outline_poly[i];
        let v1 = outline_poly[(i + 1) % n];
        let (d_core, pt_edge, pt_core) = core_to_core_signed(PadCore::Segment(v0, v1), core);
        let clr = d_core - r;
        if clr < worst_clr {
            worst_clr = clr;
            worst_pt = if d_core > 1e-12 {
                let ux = (pt_edge[0] - pt_core[0]) / d_core;
                let uy = (pt_edge[1] - pt_core[1]) / d_core;
                [pt_core[0] + r * ux, pt_core[1] + r * uy]
            } else {
                pt_edge
            };
        }
    }

    for &v in outline_poly {
        let d = pad.signed_dist(v[0], v[1]);
        if d < worst_clr {
            worst_clr = d;
            worst_pt = v;
        }
    }

    (worst_clr, worst_pt)
}

fn net_clearance_for(doc: &PcbDoc, net: &str, config: &DrcConfig) -> (f64, f64) {
    let mut clr = doc.rules.min_clearance_mm;
    let mut ipc = 0.0_f64;
    let needle = net.trim();
    if !needle.is_empty() {
        if let Some(dn) = doc
            .nets
            .iter()
            .find(|n| n.name.trim().eq_ignore_ascii_case(needle))
        {
            if let Some(cls) = doc.rules.net_classes.get(dn.class.trim()) {
                if let Some(c) = cls.clearance_mm {
                    clr = clr.max(c);
                }
                if let Some(v) = cls.max_voltage_v.filter(|_| config.check_voltage_clearance) {
                    if let Ok(req) = ipc2221_min_clearance_mm(v, config.voltage_environment) {
                        ipc = ipc.max(req);
                    }
                }
            }
        }
    }
    (clr, ipc)
}

fn bbox_within(a: [f64; 4], b: [f64; 4], margin: f64) -> bool {
    a[0] <= b[2] + margin && a[2] >= b[0] - margin && a[1] <= b[3] + margin && a[3] >= b[1] - margin
}

fn layer_idx_of(cu_layers: &[String], layer: &str) -> Option<usize> {
    cu_layers.iter().position(|l| l == layer)
}

enum SilkPrimitive {
    Segment {
        layer: String,
        source: String,
        a: [f64; 2],
        b: [f64; 2],
        half_w: f64,
        bbox: [f64; 4],
    },
    Circle {
        layer: String,
        source: String,
        center: [f64; 2],
        radius: f64,
        half_w: f64,
        bbox: [f64; 4],
    },
    Box {
        layer: String,
        source: String,
        corners: [[f64; 2]; 4],
        bbox: [f64; 4],
    },
}

fn collect_silkscreen_primitives(doc: &PcbDoc) -> Vec<SilkPrimitive> {
    let mut out = Vec::new();
    for part in &doc.parts {
        let Some(fp) = doc.footprints.get(&part.footprint_ref) else {
            continue;
        };
        let is_bottom = part.side == BoardSide::Bottom;
        let (s, c) = part.rot.to_radians().sin_cos();
        let to_world = |p: [f64; 2]| {
            let mx = if is_bottom { -p[0] } else { p[0] };
            [part.x + mx * c - p[1] * s, part.y + mx * s + p[1] * c]
        };
        for g in &fp.graphics {
            let layer = flip_layer(&g.layer, is_bottom);
            if layer != "F.SilkS" && layer != "B.SilkS" {
                continue;
            }
            let hw = 0.5 * g.width.max(0.01);
            let src = format!("{} ({})", part.refdes, g.kind);
            if g.kind == "line" {
                if let (Some(a), Some(b)) = (g.a, g.b) {
                    let wa = to_world(a);
                    let wb = to_world(b);
                    out.push(SilkPrimitive::Segment {
                        layer,
                        source: src,
                        a: wa,
                        b: wb,
                        half_w: hw,
                        bbox: [
                            wa[0].min(wb[0]) - hw,
                            wa[1].min(wb[1]) - hw,
                            wa[0].max(wb[0]) + hw,
                            wa[1].max(wb[1]) + hw,
                        ],
                    });
                }
            } else if g.kind == "circle" {
                if let (Some(ctr), Some(rad)) = (g.center, g.radius) {
                    let wc = to_world(ctr);
                    let r = rad.max(0.0);
                    let reach = r + hw;
                    out.push(SilkPrimitive::Circle {
                        layer,
                        source: src,
                        center: wc,
                        radius: r,
                        half_w: hw,
                        bbox: [wc[0] - reach, wc[1] - reach, wc[0] + reach, wc[1] + reach],
                    });
                }
            } else if g.kind == "rect" {
                if let (Some(a), Some(b)) = (g.a, g.b) {
                    let pts = [
                        to_world([a[0], a[1]]),
                        to_world([b[0], a[1]]),
                        to_world([b[0], b[1]]),
                        to_world([a[0], b[1]]),
                    ];
                    for i in 0..4 {
                        let wa = pts[i];
                        let wb = pts[(i + 1) % 4];
                        out.push(SilkPrimitive::Segment {
                            layer: layer.clone(),
                            source: src.clone(),
                            a: wa,
                            b: wb,
                            half_w: hw,
                            bbox: [
                                wa[0].min(wb[0]) - hw,
                                wa[1].min(wb[1]) - hw,
                                wa[0].max(wb[0]) + hw,
                                wa[1].max(wb[1]) + hw,
                            ],
                        });
                    }
                }
            } else if g.poly.len() >= 2 {
                let pts: Vec<[f64; 2]> = g.poly.iter().map(|&p| to_world(p)).collect();
                let closed = g.kind == "polygon";
                let n = pts.len();
                let seg_count = if closed { n } else { n - 1 };
                for i in 0..seg_count {
                    let wa = pts[i];
                    let wb = pts[(i + 1) % n];
                    out.push(SilkPrimitive::Segment {
                        layer: layer.clone(),
                        source: src.clone(),
                        a: wa,
                        b: wb,
                        half_w: hw,
                        bbox: [
                            wa[0].min(wb[0]) - hw,
                            wa[1].min(wb[1]) - hw,
                            wa[0].max(wb[0]) + hw,
                            wa[1].max(wb[1]) + hw,
                        ],
                    });
                }
            }
        }
    }

    for tx in &doc.texts {
        if tx.layer != "F.SilkS" && tx.layer != "B.SilkS" {
            continue;
        }
        let sz = tx.size.max(0.3);
        let est_w = sz.max((tx.text.chars().count() as f64) * sz * 0.60);
        let hw = 0.5 * est_w;
        let hh = 0.5 * sz;
        let (s, c) = tx.rot.to_radians().sin_cos();
        let pt = |lx: f64, ly: f64| [tx.x + lx * c - ly * s, tx.y + lx * s + ly * c];
        let corners = [pt(-hw, -hh), pt(hw, -hh), pt(hw, hh), pt(-hw, hh)];
        let mut min_x = f64::INFINITY;
        let mut min_y = f64::INFINITY;
        let mut max_x = f64::NEG_INFINITY;
        let mut max_y = f64::NEG_INFINITY;
        for p in corners {
            min_x = min_x.min(p[0]);
            min_y = min_y.min(p[1]);
            max_x = max_x.max(p[0]);
            max_y = max_y.max(p[1]);
        }
        out.push(SilkPrimitive::Box {
            layer: tx.layer.clone(),
            source: format!("text '{}' ({})", tx.text, tx.id),
            corners,
            bbox: [min_x, min_y, max_x, max_y],
        });
    }
    out
}

/// Collects document-specific DRC findings not already reported by the legacy round-pad engine:
/// true-shape trace-to-pad clearance, true-shape pad-to-pad clearance/shorts, true-shape pad edge
/// clearance, THT pad drill & annular ring, and silkscreen-to-pad clearance.
pub(crate) fn collect_doc_extra_violations(
    doc: &PcbDoc,
    existing: &DrcReport,
    config: &DrcConfig,
) -> Result<DocExtraViolations, Vec<DfError>> {
    let cu_layers = doc.board.stackup.copper_layer_names();
    let rules = &doc.rules;
    let mut pads: Vec<AuditPad> = Vec::new();
    let mut out: Vec<DrcViolation> = Vec::new();
    let mut superseded_indices: BTreeSet<usize> = BTreeSet::new();

    for part in &doc.parts {
        let Some(fp) = doc.footprints.get(&part.footprint_ref) else {
            continue;
        };
        let is_bottom = part.side == BoardSide::Bottom;
        let (ps, pc) = part.rot.to_radians().sin_cos();
        for rp in &fp.pads {
            let mx = if is_bottom { -rp.x } else { rp.x };
            let wx = part.x + mx * pc - rp.y * ps;
            let wy = part.y + mx * ps + rp.y * pc;
            let wrot = part.rot + if is_bottom { -rp.rot } else { rp.rot };
            let (sin_pos, cos_pos) = wrot.to_radians().sin_cos();
            let (sin_neg, cos_neg) = (-sin_pos, cos_pos);
            let copper_layers =
                expand_pad_copper_layers(&rp.layers, rp.kind, is_bottom, &cu_layers);
            let net = if rp.kind == PadKind::NpThruHole {
                String::new()
            } else {
                part.pad_nets
                    .get(&rp.num)
                    .map(|s| s.trim().to_string())
                    .unwrap_or_default()
            };
            let net_lc = net.to_ascii_lowercase();
            let (clearance_mm, ipc_clearance_mm) = net_clearance_for(doc, &net, config);
            let half_diag = 0.5 * rp.w.hypot(rp.h);
            let label = format!("{}.{}", part.refdes, rp.num);

            // 1. THT / NPTH pad drill & annular ring checks
            if let (PadKind::ThruHole | PadKind::NpThruHole, Some(drill)) = (rp.kind, rp.drill) {
                if drill < rules.min_via_drill_mm - 1e-9 {
                    let ln = copper_layers.first().cloned();
                    let li = ln.as_deref().and_then(|l| layer_idx_of(&cu_layers, l));
                    out.push(DrcViolation {
                        code: DrcViolationKind::PadDrill.code().to_string(),
                        severity: DrcSeverity::Error,
                        category: DrcCategory::Manufacturing,
                        kind: DrcViolationKind::PadDrill,
                        net: net.clone(),
                        other_net: None,
                        refdes: Some(part.refdes.clone()),
                        layer: li,
                        layer_name: ln,
                        position_mm: [wx, wy],
                        secondary_position_mm: None,
                        actual_value: drill,
                        required_value: rules.min_via_drill_mm,
                        unit: "mm".to_string(),
                        message: format!(
                            "pad {label} drill diameter is {drill:.4} mm < required {:.4} mm",
                            rules.min_via_drill_mm
                        ),
                        recommendation: format!(
                            "Increase drill diameter of pad {label} to at least {:.4} mm.",
                            rules.min_via_drill_mm
                        ),
                        recommendation_tr: format!(
                            "'{label}' pad delik çapını en az {:.4} mm değerine çıkarın.",
                            rules.min_via_drill_mm
                        ),
                    });
                }
                if rp.kind == PadKind::ThruHole {
                    let ring = 0.5 * (rp.w.min(rp.h) - drill);
                    if ring < rules.min_annular_ring_mm - 1e-9 {
                        let ln = copper_layers.first().cloned();
                        let li = ln.as_deref().and_then(|l| layer_idx_of(&cu_layers, l));
                        out.push(DrcViolation {
                            code: DrcViolationKind::PadAnnularRing.code().to_string(),
                            severity: DrcSeverity::Error,
                            category: DrcCategory::Manufacturing,
                            kind: DrcViolationKind::PadAnnularRing,
                            net: net.clone(),
                            other_net: None,
                            refdes: Some(part.refdes.clone()),
                            layer: li,
                            layer_name: ln,
                            position_mm: [wx, wy],
                            secondary_position_mm: None,
                            actual_value: ring,
                            required_value: rules.min_annular_ring_mm,
                            unit: "mm".to_string(),
                            message: format!(
                                "pad {label} annular ring is {ring:.4} mm < required {:.4} mm",
                                rules.min_annular_ring_mm
                            ),
                            recommendation: format!(
                                "Enlarge pad {label} to at least {:.4} mm (or shrink drill) so annular ring >= {:.4} mm.",
                                drill + 2.0 * rules.min_annular_ring_mm,
                                rules.min_annular_ring_mm
                            ),
                            recommendation_tr: format!(
                                "'{label}' pad halka genişliğini >= {:.4} mm yapmak için pad ölçüsünü en az {:.4} mm değerine büyütün.",
                                rules.min_annular_ring_mm,
                                drill + 2.0 * rules.min_annular_ring_mm
                            ),
                        });
                    }
                }
            }

            if !copper_layers.is_empty() {
                pads.push(AuditPad {
                    refdes: part.refdes.clone(),
                    label,
                    x: wx,
                    y: wy,
                    w: rp.w,
                    h: rp.h,
                    cos_pos,
                    sin_pos,
                    cos_neg,
                    sin_neg,
                    shape: rp.shape,
                    roundrect_ratio: rp.roundrect_ratio.unwrap_or(0.25),
                    net,
                    net_lc,
                    copper_layers,
                    bbox: [
                        wx - half_diag,
                        wy - half_diag,
                        wx + half_diag,
                        wy + half_diag,
                    ],
                    clearance_mm,
                    ipc_clearance_mm,
                });
            }
        }
    }

    // 2. True pad shape board edge clearance (catches long/rotated SMD pads, curved tangents,
    //    and concave contour vertices / notches intruding near or into pad edges)
    if let Ok(outline_poly) = outline_segments_to_ccw_polygon(&doc.board.outline, 12) {
        let outline = BoardOutline::Polygon {
            points_mm: outline_poly.clone(),
        };
        let req_edge = rules.edge_clearance_mm;
        for pad in &pads {
            let already = existing.violations.iter().any(|v| {
                v.kind == DrcViolationKind::EdgeClearance
                    && v.refdes.as_deref() == Some(pad.refdes.as_str())
                    && message_mentions_pad_exact(&v.message, &pad.label)
            });
            if already {
                continue;
            }
            let (worst_clr, worst_pt) = pad_to_outline_clearance(pad, &outline, &outline_poly);
            if worst_clr < req_edge - 1e-4 {
                let ln = pad.copper_layers.first().cloned();
                let li = ln.as_deref().and_then(|l| layer_idx_of(&cu_layers, l));
                let deficit = (req_edge - worst_clr).max(0.0);
                out.push(DrcViolation {
                    code: DrcViolationKind::EdgeClearance.code().to_string(),
                    severity: DrcSeverity::Error,
                    category: DrcCategory::Clearance,
                    kind: DrcViolationKind::EdgeClearance,
                    net: pad.net.clone(),
                    other_net: None,
                    refdes: Some(pad.refdes.clone()),
                    layer: li,
                    layer_name: ln,
                    position_mm: worst_pt,
                    secondary_position_mm: None,
                    actual_value: worst_clr,
                    required_value: req_edge,
                    unit: "mm".to_string(),
                    message: format!(
                        "pad {} true-shape edge clearance is {worst_clr:.4} mm < required {req_edge:.4} mm",
                        pad.label
                    ),
                    recommendation: format!(
                        "Move component '{}' inward by at least {deficit:.4} mm so pad {} clears the board outline.",
                        pad.refdes, pad.label
                    ),
                    recommendation_tr: format!(
                        "'{}' bileşenini kart kenarından içeri doğru en az {deficit:.4} mm çekin ('{}' pad boşluğu >= {req_edge:.4} mm).",
                        pad.refdes, pad.label
                    ),
                });
            }
        }
    }

    // 3. True pad shape pad-to-pad clearances & shorts (catches overlapping rectangular pads like R_OUT over X_TIA)
    for i in 0..pads.len() {
        let a = &pads[i];
        for b in pads.iter().skip(i + 1) {
            let same_net = !a.net_lc.is_empty() && a.net_lc == b.net_lc;
            if same_net {
                continue;
            }
            // Same-component unconnected pads (e.g. unplaced helper) still need clearance if they overlap
            let shared_layer = a
                .copper_layers
                .iter()
                .find(|l| b.copper_layers.contains(l))
                .cloned();
            let Some(layer_name) = shared_layer else {
                continue;
            };
            let req = a.clearance_mm.max(b.clearance_mm);
            let ipc = a.ipc_clearance_mm.max(b.ipc_clearance_mm);
            let limit = req.max(ipc);
            if !bbox_within(a.bbox, b.bbox, limit + 0.05) {
                continue;
            }
            let (gap, pos) = pad_to_pad_dist(a, b);
            let new_kind = if gap <= 1e-9 {
                DrcViolationKind::ShortCircuit
            } else if gap < req - 1e-4 {
                DrcViolationKind::PadToPadClearance
            } else if config.check_voltage_clearance && gap < ipc - 1e-4 {
                DrcViolationKind::VoltageClearance
            } else {
                continue;
            };
            let new_rank = copper_pair_rank(new_kind).unwrap_or(0);
            let li = layer_idx_of(&cu_layers, &layer_name);

            let mut already_same_or_stricter = false;
            let mut to_supersede = Vec::new();
            for (ei, v) in existing.violations.iter().enumerate() {
                if !matches!(
                    v.kind,
                    DrcViolationKind::ShortCircuit
                        | DrcViolationKind::PadToPadClearance
                        | DrcViolationKind::VoltageClearance
                ) {
                    continue;
                }
                if li.is_some_and(|layer_i| v.layer.is_some() && v.layer != Some(layer_i)) {
                    continue;
                }
                if message_mentions_pad_exact(&v.message, &a.label)
                    && message_mentions_pad_exact(&v.message, &b.label)
                {
                    let existing_rank = copper_pair_rank(v.kind).unwrap_or(0);
                    if existing_rank >= new_rank {
                        already_same_or_stricter = true;
                        break;
                    }
                    to_supersede.push(ei);
                }
            }
            if already_same_or_stricter {
                continue;
            }
            for ei in to_supersede {
                superseded_indices.insert(ei);
            }
            let (first, second) = if a.label.to_ascii_lowercase() <= b.label.to_ascii_lowercase() {
                (a, b)
            } else {
                (b, a)
            };
            let net_a = first.net.clone();
            let net_b = (!second.net.is_empty()).then(|| second.net.clone());
            match new_kind {
                DrcViolationKind::ShortCircuit => {
                    out.push(DrcViolation {
                        code: DrcViolationKind::ShortCircuit.code().to_string(),
                        severity: DrcSeverity::Error,
                        category: DrcCategory::ShortCircuit,
                        kind: DrcViolationKind::ShortCircuit,
                        net: net_a,
                        other_net: net_b,
                        refdes: Some(first.refdes.clone()),
                        layer: li,
                        layer_name: Some(layer_name),
                        position_mm: pos,
                        secondary_position_mm: Some([second.x, second.y]),
                        actual_value: gap,
                        required_value: req,
                        unit: "mm".to_string(),
                        message: format!(
                            "short circuit between pad {} ('{}') and pad {} ('{}'): true-shape gap {gap:.4} mm <= 0 mm",
                            first.label,
                            if first.net.is_empty() { "(unassigned)" } else { &first.net },
                            second.label,
                            if second.net.is_empty() { "(unassigned)" } else { &second.net },
                        ),
                        recommendation: format!(
                            "Separate components '{}' and '{}' so pad {} and pad {} have at least {req:.4} mm clearance.",
                            first.refdes, second.refdes, first.label, second.label
                        ),
                        recommendation_tr: format!(
                            "'{}' ile '{}' bileşenlerini '{}' ve '{}' pad'leri arasında en az {req:.4} mm boşluk kalacak şekilde ayırın.",
                            first.refdes, second.refdes, first.label, second.label
                        ),
                    });
                }
                DrcViolationKind::PadToPadClearance => {
                    let deficit = (req - gap).max(0.0);
                    out.push(DrcViolation {
                        code: DrcViolationKind::PadToPadClearance.code().to_string(),
                        severity: DrcSeverity::Error,
                        category: DrcCategory::Clearance,
                        kind: DrcViolationKind::PadToPadClearance,
                        net: net_a,
                        other_net: net_b,
                        refdes: Some(first.refdes.clone()),
                        layer: li,
                        layer_name: Some(layer_name),
                        position_mm: pos,
                        secondary_position_mm: Some([second.x, second.y]),
                        actual_value: gap,
                        required_value: req,
                        unit: "mm".to_string(),
                        message: format!(
                            "pad {} to pad {} true-shape clearance is {gap:.4} mm < required {req:.4} mm",
                            first.label, second.label
                        ),
                        recommendation: format!(
                            "Increase spacing between pad {} and pad {} by at least {deficit:.4} mm.",
                            first.label, second.label
                        ),
                        recommendation_tr: format!(
                            "'{}' ile '{}' pad'leri arasındaki boşluğu en az {deficit:.4} mm artırın (hedef >= {req:.4} mm).",
                            first.label, second.label
                        ),
                    });
                }
                DrcViolationKind::VoltageClearance => {
                    let deficit = (ipc - gap).max(0.0);
                    out.push(DrcViolation {
                        code: DrcViolationKind::VoltageClearance.code().to_string(),
                        severity: DrcSeverity::Error,
                        category: DrcCategory::Clearance,
                        kind: DrcViolationKind::VoltageClearance,
                        net: net_a,
                        other_net: net_b,
                        refdes: Some(first.refdes.clone()),
                        layer: li,
                        layer_name: Some(layer_name),
                        position_mm: pos,
                        secondary_position_mm: Some([second.x, second.y]),
                        actual_value: gap,
                        required_value: ipc,
                        unit: "mm".to_string(),
                        message: format!(
                            "IPC-2221B voltage clearance between pad {} and pad {} is {gap:.4} mm < required {ipc:.4} mm",
                            first.label, second.label
                        ),
                        recommendation: format!(
                            "Increase spacing between pad {} and pad {} by at least {deficit:.4} mm for IPC-2221B.",
                            first.label, second.label
                        ),
                        recommendation_tr: format!(
                            "IPC-2221B gerilim güvenliği için '{}' ve '{}' pad boşluğunu en az {deficit:.4} mm artırın.",
                            first.label, second.label
                        ),
                    });
                }
                _ => {}
            }
        }
    }

    // 4. True pad shape trace-to-pad clearance (supplements round-pad clearance & short checks)
    let mut emitted_trace_pad: BTreeMap<(usize, String, String), (usize, u8, f64)> =
        BTreeMap::new();
    for tr in &doc.tracks {
        let Some(li) = layer_idx_of(&cu_layers, &tr.layer) else {
            continue;
        };
        let hw = 0.5 * tr.width;
        let tr_net_lc = tr.net.trim().to_ascii_lowercase();
        let (tr_clr, tr_ipc) = net_clearance_for(doc, &tr.net, config);
        let segs: Vec<([f64; 2], [f64; 2])> = if let Some(mid) = tr.arc_mid {
            match sample_arc_points(tr.a, mid, tr.b, 8) {
                Ok(pts) => pts.windows(2).map(|w| (w[0], w[1])).collect(),
                Err(_) => continue,
            }
        } else {
            vec![(tr.a, tr.b)]
        };

        for pad in &pads {
            if !pad.copper_layers.contains(&tr.layer) {
                continue;
            }
            let same_net = !tr_net_lc.is_empty() && tr_net_lc == pad.net_lc;
            if same_net {
                continue;
            }
            let req = tr_clr.max(pad.clearance_mm);
            let ipc = tr_ipc.max(pad.ipc_clearance_mm);
            let limit = req.max(ipc);

            let mut best_gap = f64::INFINITY;
            let mut best_pos = [pad.x, pad.y];
            for &(sa, sb) in &segs {
                let s_bbox = [
                    sa[0].min(sb[0]) - hw,
                    sa[1].min(sb[1]) - hw,
                    sa[0].max(sb[0]) + hw,
                    sa[1].max(sb[1]) + hw,
                ];
                if !bbox_within(s_bbox, pad.bbox, limit + 0.05) {
                    continue;
                }
                let (d, pt) = seg_to_pad_signed(sa, sb, pad);
                let gap = d - hw;
                if gap < best_gap {
                    best_gap = gap;
                    best_pos = pt;
                }
            }

            if best_gap <= 1e-9 {
                // Shorts (<= 0) are already reported by track_pad_shorts in run_drc_with_pad_shorts.
                continue;
            }
            let new_kind = if best_gap < req - 1e-4 {
                DrcViolationKind::TraceToPadClearance
            } else if config.check_voltage_clearance && best_gap < ipc - 1e-4 {
                DrcViolationKind::VoltageClearance
            } else {
                continue;
            };
            let new_rank = copper_pair_rank(new_kind).unwrap_or(0);

            let mut already_same_or_stricter = false;
            let mut to_supersede = Vec::new();
            for (ei, v) in existing.violations.iter().enumerate() {
                if !matches!(
                    v.kind,
                    DrcViolationKind::ShortCircuit
                        | DrcViolationKind::TraceToPadClearance
                        | DrcViolationKind::VoltageClearance
                ) {
                    continue;
                }
                if v.layer == Some(li)
                    && v.net.trim().eq_ignore_ascii_case(tr.net.trim())
                    && message_mentions_pad_exact(&v.message, &pad.label)
                {
                    let existing_rank = copper_pair_rank(v.kind).unwrap_or(0);
                    if existing_rank >= new_rank {
                        already_same_or_stricter = true;
                        break;
                    }
                    to_supersede.push(ei);
                }
            }
            if already_same_or_stricter {
                continue;
            }
            let tp_key = (li, tr_net_lc.clone(), pad.label.to_ascii_lowercase());
            if emitted_trace_pad
                .get(&tp_key)
                .is_some_and(|&(_, prev_rank, prev_gap)| {
                    prev_rank > new_rank || (prev_rank == new_rank && prev_gap <= best_gap + 1e-12)
                })
            {
                continue;
            }
            for ei in to_supersede {
                superseded_indices.insert(ei);
            }

            let other_net = (!pad.net.is_empty()).then(|| pad.net.clone());
            let violation = match new_kind {
                DrcViolationKind::TraceToPadClearance => {
                    let deficit = (req - best_gap).max(0.0);
                    DrcViolation {
                        code: DrcViolationKind::TraceToPadClearance.code().to_string(),
                        severity: DrcSeverity::Error,
                        category: DrcCategory::Clearance,
                        kind: DrcViolationKind::TraceToPadClearance,
                        net: tr.net.clone(),
                        other_net,
                        refdes: Some(pad.refdes.clone()),
                        layer: Some(li),
                        layer_name: Some(tr.layer.clone()),
                        position_mm: best_pos,
                        secondary_position_mm: Some([pad.x, pad.y]),
                        actual_value: best_gap,
                        required_value: req,
                        unit: "mm".to_string(),
                        message: format!(
                            "trace ('{}') to pad {} ('{}') true-shape clearance on {} is {best_gap:.4} mm < required {req:.4} mm",
                            tr.net,
                            pad.label,
                            if pad.net.is_empty() { "(unassigned)" } else { &pad.net },
                            tr.layer
                        ),
                        recommendation: format!(
                            "Reroute trace on net '{}' at least {deficit:.4} mm farther from pad {}.",
                            tr.net, pad.label
                        ),
                        recommendation_tr: format!(
                            "'{}' izini '{}' pad'inden en az {deficit:.4} mm daha uzağa (hedef >= {req:.4} mm) yönlendirin.",
                            tr.net, pad.label
                        ),
                    }
                }
                _ => {
                    let deficit = (ipc - best_gap).max(0.0);
                    DrcViolation {
                        code: DrcViolationKind::VoltageClearance.code().to_string(),
                        severity: DrcSeverity::Error,
                        category: DrcCategory::Clearance,
                        kind: DrcViolationKind::VoltageClearance,
                        net: tr.net.clone(),
                        other_net,
                        refdes: Some(pad.refdes.clone()),
                        layer: Some(li),
                        layer_name: Some(tr.layer.clone()),
                        position_mm: best_pos,
                        secondary_position_mm: Some([pad.x, pad.y]),
                        actual_value: best_gap,
                        required_value: ipc,
                        unit: "mm".to_string(),
                        message: format!(
                            "IPC-2221B voltage clearance between trace ('{}') and pad {} on {} is {best_gap:.4} mm < required {ipc:.4} mm",
                            tr.net, pad.label, tr.layer
                        ),
                        recommendation: format!(
                            "Increase spacing between trace ('{}') and pad {} by at least {deficit:.4} mm for IPC-2221B.",
                            tr.net, pad.label
                        ),
                        recommendation_tr: format!(
                            "IPC-2221B için '{}' izi ile '{}' pad'i arasındaki boşluğu en az {deficit:.4} mm artırın.",
                            tr.net, pad.label
                        ),
                    }
                }
            };
            if let Some(&(prev_idx, _, _)) = emitted_trace_pad.get(&tp_key) {
                out[prev_idx] = violation;
                emitted_trace_pad.insert(tp_key, (prev_idx, new_rank, best_gap));
            } else {
                let idx = out.len();
                out.push(violation);
                emitted_trace_pad.insert(tp_key, (idx, new_rank, best_gap));
            }
        }
    }

    // 5. Silkscreen-to-pad clearance (`F.SilkS` vs `F.Cu` pads; `B.SilkS` vs `B.Cu` pads)
    let silk_req = rules.silkscreen_clearance_mm;
    if silk_req.is_finite() && silk_req > 0.0 {
        let silk_prims = collect_silkscreen_primitives(doc);
        for prim in &silk_prims {
            let (silk_layer, copper_match, src, p_bbox) = match prim {
                SilkPrimitive::Segment {
                    layer,
                    source,
                    bbox,
                    ..
                }
                | SilkPrimitive::Circle {
                    layer,
                    source,
                    bbox,
                    ..
                }
                | SilkPrimitive::Box {
                    layer,
                    source,
                    bbox,
                    ..
                } => (
                    layer.as_str(),
                    if layer == "B.SilkS" { "B.Cu" } else { "F.Cu" },
                    source.as_str(),
                    *bbox,
                ),
            };
            for pad in &pads {
                if !pad.copper_layers.iter().any(|l| l == copper_match) {
                    continue;
                }
                if !bbox_within(p_bbox, pad.bbox, silk_req + 0.05) {
                    continue;
                }
                let (gap, pos) = match prim {
                    SilkPrimitive::Segment { a, b, half_w, .. } => {
                        let (d, pt) = seg_to_pad_signed(*a, *b, pad);
                        (d - *half_w, pt)
                    }
                    SilkPrimitive::Circle {
                        center,
                        radius,
                        half_w,
                        ..
                    } => {
                        let d = pad.signed_dist(center[0], center[1]) - *radius - *half_w;
                        (d, *center)
                    }
                    SilkPrimitive::Box { corners, .. } => {
                        let center = [
                            0.25 * (corners[0][0] + corners[1][0] + corners[2][0] + corners[3][0]),
                            0.25 * (corners[0][1] + corners[1][1] + corners[2][1] + corners[3][1]),
                        ];
                        if point_in_polygon([pad.x, pad.y], corners)
                            || pad.signed_dist(center[0], center[1]) <= 0.0
                        {
                            let min_e = (0..4)
                                .map(|k| {
                                    point_to_segment_dist(
                                        [pad.x, pad.y],
                                        corners[k],
                                        corners[(k + 1) % 4],
                                    )
                                })
                                .fold(f64::INFINITY, f64::min);
                            (-min_e.max(0.01), [pad.x, pad.y])
                        } else {
                            let mut best = (f64::INFINITY, center);
                            for k in 0..4 {
                                let (d, pt) =
                                    seg_to_pad_signed(corners[k], corners[(k + 1) % 4], pad);
                                if d < best.0 {
                                    best = (d, pt);
                                }
                            }
                            best
                        }
                    }
                };
                if gap < silk_req - 1e-4 {
                    let deficit = (silk_req - gap).max(0.0);
                    out.push(DrcViolation {
                        code: DrcViolationKind::SilkscreenToPadClearance.code().to_string(),
                        severity: DrcSeverity::Error,
                        category: DrcCategory::Manufacturing,
                        kind: DrcViolationKind::SilkscreenToPadClearance,
                        net: pad.net.clone(),
                        other_net: None,
                        refdes: Some(pad.refdes.clone()),
                        layer: None,
                        layer_name: Some(silk_layer.to_string()),
                        position_mm: pos,
                        secondary_position_mm: Some([pad.x, pad.y]),
                        actual_value: gap,
                        required_value: silk_req,
                        unit: "mm".to_string(),
                        message: format!(
                            "silkscreen {src} on {silk_layer} clears pad {} by {gap:.4} mm < required {silk_req:.4} mm",
                            pad.label
                        ),
                        recommendation: format!(
                            "Move or trim silkscreen {src} at least {deficit:.4} mm away from exposed copper pad {}.",
                            pad.label
                        ),
                        recommendation_tr: format!(
                            "'{src}' serigrafi öğesini '{}' pad'inden en az {deficit:.4} mm uzağa taşıyın (gerekli >= {silk_req:.4} mm).",
                            pad.label
                        ),
                    });
                    break;
                }
            }
        }
    }

    Ok(DocExtraViolations {
        added: out,
        superseded_indices,
    })
}
