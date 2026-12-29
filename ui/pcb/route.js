// Interactive PCB router (`X`) and DRC-aware track dragger (`G`):
// - 45-degree mitered and circular-arc rounded corners (`arc_mid`)
// - Magnetic snap to pad centers, via centers, and track centerlines
// - `V` via placement + copper layer switching
// - Real-time clearance checks against pads, tracks, vias, filled zones, cutouts, and board edge
// - Walk-around obstacle avoidance (octagonal detour + bounded 8-directional A* + octilinear smoothing)
// - Default mode blocks committing/dropping any trace or via that causes a DRC violation
// - Step-back (`Backspace`), net-class widths & clearances, live length + `parasitics.rs` impedance,
//   and automatic ratsnest update on connection completion.

import {
  buildRatsnest,
  distToPolyline,
  EDA_THEME,
  isCopperLayer,
  padContains,
  PcbDocument,
  pointInPolygon,
  sampleArcPoints,
} from "./doc.js";
import { appendItems, emptyItems, idAllocator, itemUids, removeItems, replaceItems } from "./edit.js";
import { applyAdvRouteDelta, solvePushAndShoveLeg } from "./adv_route.js";
import { pcbT } from "./i18n.js";

const TAU = Math.PI * 2;
const SQRT2 = Math.SQRT2;
const CLR_EPS = 1e-4;
const TOUCH_TOL = 0.01;
const MIN_SEG_LEN = 1e-4;

const r6 = (v) => {
  const n = Math.round(v * 1e6) / 1e6;
  return n === 0 ? 0 : n;
};

const clamp = (v, lo, hi) => Math.max(lo, Math.min(hi, v));

const distPtPt = (a, b) => Math.hypot(b[0] - a[0], b[1] - a[1]);

/** Closest point on segment `[a, b]` to point `p`. */
export function closestPtOnSeg(p, a, b) {
  const vx = b[0] - a[0];
  const vy = b[1] - a[1];
  const l2 = vx * vx + vy * vy;
  if (l2 <= 1e-18) {
    return { pt: [a[0], a[1]], dist: Math.hypot(p[0] - a[0], p[1] - a[1]), t: 0 };
  }
  const t = clamp(((p[0] - a[0]) * vx + (p[1] - a[1]) * vy) / l2, 0, 1);
  const qx = a[0] + t * vx;
  const qy = a[1] + t * vy;
  return { pt: [qx, qy], dist: Math.hypot(p[0] - qx, p[1] - qy), t };
}

function orient2d(a, b, c) {
  return (b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0]);
}

function onSegment(a, b, p) {
  return (
    Math.abs(orient2d(a, b, p)) <= 1e-11 &&
    p[0] >= Math.min(a[0], b[0]) - 1e-11 &&
    p[0] <= Math.max(a[0], b[0]) + 1e-11 &&
    p[1] >= Math.min(a[1], b[1]) - 1e-11 &&
    p[1] <= Math.max(a[1], b[1]) + 1e-11
  );
}

/** Exact minimum distance and witness points between segments `[a, b]` and `[c, d]`. */
export function distSegSeg(a, b, c, d) {
  const o1 = orient2d(a, b, c);
  const o2 = orient2d(a, b, d);
  const o3 = orient2d(c, d, a);
  const o4 = orient2d(c, d, b);

  if (o1 * o2 < 0 && o3 * o4 < 0) {
    const denom = (a[0] - b[0]) * (c[1] - d[1]) - (a[1] - b[1]) * (c[0] - d[0]);
    if (Math.abs(denom) > 1e-18) {
      const t = ((a[0] - c[0]) * (c[1] - d[1]) - (a[1] - c[1]) * (c[0] - d[0])) / denom;
      const ix = a[0] + t * (b[0] - a[0]);
      const iy = a[1] + t * (b[1] - a[1]);
      return { dist: 0, pt1: [ix, iy], pt2: [ix, iy] };
    }
  }
  if (onSegment(a, b, c)) return { dist: 0, pt1: [c[0], c[1]], pt2: [c[0], c[1]] };
  if (onSegment(a, b, d)) return { dist: 0, pt1: [d[0], d[1]], pt2: [d[0], d[1]] };
  if (onSegment(c, d, a)) return { dist: 0, pt1: [a[0], a[1]], pt2: [a[0], a[1]] };
  if (onSegment(c, d, b)) return { dist: 0, pt1: [b[0], b[1]], pt2: [b[0], b[1]] };

  const c1 = closestPtOnSeg(a, c, d);
  const c2 = closestPtOnSeg(b, c, d);
  const c3 = closestPtOnSeg(c, a, b);
  const c4 = closestPtOnSeg(d, a, b);
  let best = { dist: c1.dist, pt1: a, pt2: c1.pt };
  if (c2.dist < best.dist) best = { dist: c2.dist, pt1: b, pt2: c2.pt };
  if (c3.dist < best.dist) best = { dist: c3.dist, pt1: c3.pt, pt2: c };
  if (c4.dist < best.dist) best = { dist: c4.dist, pt1: c4.pt, pt2: d };
  return best;
}

/** Liang-Barsky test whether segment `[a, b]` intersects axis-aligned box `[-hx, hx] x [-hy, hy]`. */
function segIntersectsAabb(a, b, hx, hy) {
  let t0 = 0;
  let t1 = 1;
  const dx = b[0] - a[0];
  const dy = b[1] - a[1];
  const checks = [
    [-dx, a[0] + hx],
    [dx, hx - a[0]],
    [-dy, a[1] + hy],
    [dy, hy - a[1]],
  ];
  for (const [p, q] of checks) {
    if (Math.abs(p) < 1e-15) {
      if (q < 0) return false;
    } else {
      const t = q / p;
      if (p < 0) {
        if (t > t1) return false;
        if (t > t0) t0 = t;
      } else {
        if (t < t0) return false;
        if (t < t1) t1 = t;
      }
    }
  }
  return t0 <= t1;
}

/** Exact distance from point `p` to a pad's true shape (circle, oval, rect, round_rect, rotated). */
export function distPtPad(p, pad) {
  const rad = -((Number(pad.rot) || 0) * Math.PI) / 180;
  const cos = Math.cos(rad);
  const sin = Math.sin(rad);
  const dx = p[0] - pad.x;
  const dy = p[1] - pad.y;
  const lx = dx * cos - dy * sin;
  const ly = dx * sin + dy * cos;
  const hw = 0.5 * pad.w;
  const hh = 0.5 * pad.h;
  const shape = String(pad.shape || "rect").toLowerCase();

  if (shape === "circle" && Math.abs(pad.w - pad.h) < 1e-4) {
    return Math.max(0, Math.hypot(lx, ly) - hw);
  }
  if (shape === "oval" || shape === "circle") {
    const r = Math.min(hw, hh);
    if (hw >= hh) {
      const e = hw - r;
      const cx = clamp(lx, -e, e);
      return Math.max(0, Math.hypot(lx - cx, ly) - r);
    }
    const e = hh - r;
    const cy = clamp(ly, -e, e);
    return Math.max(0, Math.hypot(lx, ly - cy) - r);
  }
  const rrVal = Number.isFinite(Number(pad.roundrectRatio)) ? Number(pad.roundrectRatio) : 0.25;
  const rc =
    shape === "round_rect" || shape === "roundrect"
      ? Math.min(pad.w, pad.h) * clamp(rrVal, 0, 0.5)
      : 0;
  const ix = Math.max(0, hw - rc);
  const iy = Math.max(0, hh - rc);
  const qx = Math.max(0, Math.abs(lx) - ix);
  const qy = Math.max(0, Math.abs(ly) - iy);
  return Math.max(0, Math.hypot(qx, qy) - rc);
}

/** Exact distance from segment `[a, b]` to a pad's true shape, with world-space witness points. */
export function distSegPad(a, b, pad) {
  const rad = ((Number(pad.rot) || 0) * Math.PI) / 180;
  const cos = Math.cos(rad);
  const sin = Math.sin(rad);
  const toLocal = (pt) => {
    const dx = pt[0] - pad.x;
    const dy = pt[1] - pad.y;
    return [dx * cos + dy * sin, -dx * sin + dy * cos];
  };
  const toWorld = (pt) => [pad.x + pt[0] * cos - pt[1] * sin, pad.y + pt[0] * sin + pt[1] * cos];

  const la = toLocal(a);
  const lb = toLocal(b);
  const hw = 0.5 * pad.w;
  const hh = 0.5 * pad.h;
  const shape = String(pad.shape || "rect").toLowerCase();

  if (shape === "circle" && Math.abs(pad.w - pad.h) < 1e-4) {
    const cl = closestPtOnSeg([0, 0], la, lb);
    return { dist: Math.max(0, cl.dist - hw), pt1: toWorld(cl.pt), pt2: [pad.x, pad.y] };
  }
  if (shape === "oval" || shape === "circle") {
    const r = Math.min(hw, hh);
    const [c0, c1] = hw >= hh ? [[-(hw - r), 0], [hw - r, 0]] : [[0, -(hh - r)], [0, hh - r]];
    const res = distSegSeg(la, lb, c0, c1);
    return { dist: Math.max(0, res.dist - r), pt1: toWorld(res.pt1), pt2: toWorld(res.pt2) };
  }
  const rrVal = Number.isFinite(Number(pad.roundrectRatio)) ? Number(pad.roundrectRatio) : 0.25;
  const rc =
    shape === "round_rect" || shape === "roundrect"
      ? Math.min(pad.w, pad.h) * clamp(rrVal, 0, 0.5)
      : 0;
  const ix = Math.max(0, hw - rc);
  const iy = Math.max(0, hh - rc);

  if (segIntersectsAabb(la, lb, ix, iy)) {
    const mid = [0.5 * (la[0] + lb[0]), 0.5 * (la[1] + lb[1])];
    return { dist: 0, pt1: toWorld(mid), pt2: [pad.x, pad.y] };
  }
  const corners = [
    [-ix, -iy],
    [ix, -iy],
    [ix, iy],
    [-ix, iy],
  ];
  let best = { dist: Infinity, pt1: la, pt2: [0, 0] };
  for (let i = 0; i < 4; i++) {
    const res = distSegSeg(la, lb, corners[i], corners[(i + 1) % 4]);
    if (res.dist < best.dist) best = res;
  }
  return {
    dist: Math.max(0, best.dist - rc),
    pt1: toWorld(best.pt1),
    pt2: toWorld(best.pt2),
  };
}

/** Distance from segment `[a, b]` to the boundary of polygon `poly`. */
function distSegPolyEdges(a, b, poly) {
  let best = { dist: Infinity, pt1: a, pt2: poly[0] || a };
  const n = poly.length;
  for (let i = 0; i < n; i++) {
    const res = distSegSeg(a, b, poly[i], poly[(i + 1) % n]);
    if (res.dist < best.dist) best = res;
  }
  return best;
}

// ---------------------------------------------------------------------------
// 45-degree octilinear & rounded-corner (arc_mid) path geometry
// ---------------------------------------------------------------------------

/** Two-segment 45-degree octilinear path from `a` to `b`.
 * `posture === 0`: horizontal/vertical leg first, then 45° diagonal.
 * `posture === 1`: 45° diagonal first, then horizontal/vertical leg.
 */
export function buildOctilinear(a, b, posture = 0) {
  const dx = b[0] - a[0];
  const dy = b[1] - a[1];
  const adx = Math.abs(dx);
  const ady = Math.abs(dy);
  if (Math.hypot(dx, dy) < MIN_SEG_LEN) return [a];
  const diag = Math.min(adx, ady);
  const straight = Math.abs(adx - ady);
  if (diag < MIN_SEG_LEN || straight < MIN_SEG_LEN) {
    return [[r6(a[0]), r6(a[1])], [r6(b[0]), r6(b[1])]];
  }
  const sx = dx >= 0 ? 1 : -1;
  const sy = dy >= 0 ? 1 : -1;
  let corner;
  if (posture === 0) {
    corner = adx > ady ? [r6(b[0] - sx * diag), r6(a[1])] : [r6(a[0]), r6(b[1] - sy * diag)];
  } else {
    corner = adx > ady ? [r6(a[0] + sx * diag), r6(b[1])] : [r6(b[0]), r6(a[1] + sy * diag)];
  }
  return [[r6(a[0]), r6(a[1])], corner, [r6(b[0]), r6(b[1])]];
}

/** Remove consecutive duplicates and merge collinear consecutive points. */
export function cleanPolyline(rawPts) {
  const pts = [];
  for (const p of rawPts) {
    if (!p) continue;
    const q = [r6(p[0]), r6(p[1])];
    if (!pts.length || distPtPt(pts[pts.length - 1], q) >= MIN_SEG_LEN) pts.push(q);
  }
  if (pts.length <= 2) return pts;
  const out = [pts[0]];
  for (let i = 1; i < pts.length - 1; i++) {
    const prev = out[out.length - 1];
    const cur = pts[i];
    const next = pts[i + 1];
    const ux = cur[0] - prev[0];
    const uy = cur[1] - prev[1];
    const vx = next[0] - cur[0];
    const vy = next[1] - cur[1];
    const lu = Math.hypot(ux, uy);
    const lv = Math.hypot(vx, vy);
    if (lu < MIN_SEG_LEN || lv < MIN_SEG_LEN) continue;
    const cross = Math.abs((ux * vy - uy * vx) / (lu * lv));
    const dot = (ux * vx + uy * vy) / (lu * lv);
    if (cross < 1e-4 && dot > 0) continue; // collinear forward
    out.push(cur);
  }
  out.push(pts[pts.length - 1]);
  return out;
}

function makeTrackSeg(a, b, { net, layer, width, arcMid = null }) {
  const pa = [r6(a[0]), r6(a[1])];
  const pb = [r6(b[0]), r6(b[1])];
  const pts = arcMid ? sampleArcPoints(pa, arcMid, pb, 12) : [pa, pb];
  let lengthMm = 0;
  for (let i = 1; i < pts.length; i++) lengthMm += distPtPt(pts[i - 1], pts[i]);
  return {
    net,
    layer,
    width: r6(width),
    a: pa,
    b: pb,
    arc_mid: arcMid ? [r6(arcMid[0]), r6(arcMid[1])] : null,
    pts,
    lengthMm,
  };
}

/**
 * Convert a polyline into straight or rounded (`arc_mid`) track segments ready for `detforge.pcb/v2`.
 * Every emitted arc satisfies `sample_arc_points` non-collinearity and tangent continuity.
 */
export function polylineToTrackSegs(rawPts, { net, layer, width, cornerMode = "45", filletRadiusMm = null }) {
  const pts = cleanPolyline(rawPts);
  if (pts.length < 2) return [];
  if (cornerMode !== "arc" || pts.length < 3) {
    const out = [];
    for (let i = 1; i < pts.length; i++) {
      if (distPtPt(pts[i - 1], pts[i]) >= MIN_SEG_LEN) {
        out.push(makeTrackSeg(pts[i - 1], pts[i], { net, layer, width }));
      }
    }
    return out;
  }

  const rTarget = filletRadiusMm ?? Math.max(width * 2.2, 0.65);
  // Precompute tangent trim lengths at each interior vertex so adjacent fillets never overlap
  const trims = new Array(pts.length).fill(0);
  const legLens = [];
  for (let i = 0; i < pts.length - 1; i++) legLens.push(distPtPt(pts[i], pts[i + 1]));

  for (let i = 1; i < pts.length - 1; i++) {
    const prev = pts[i - 1];
    const cur = pts[i];
    const next = pts[i + 1];
    const l1 = legLens[i - 1];
    const l2 = legLens[i];
    if (l1 < 0.08 || l2 < 0.08) continue;
    const u1 = [(prev[0] - cur[0]) / l1, (prev[1] - cur[1]) / l1];
    const u2 = [(next[0] - cur[0]) / l2, (next[1] - cur[1]) / l2];
    const dot = clamp(u1[0] * u2[0] + u1[1] * u2[1], -1, 1);
    if (dot > 0.995 || dot < -0.995) continue;
    const half = 0.5 * Math.acos(dot);
    const tanHalf = Math.tan(half);
    if (tanHalf <= 1e-4) continue;
    const avail1 = (i === 1 ? 0.85 : 0.48) * l1;
    const avail2 = (i === pts.length - 2 ? 0.85 : 0.48) * l2;
    const tLen = Math.min(rTarget / tanHalf, avail1, avail2);
    if (tLen >= 0.04 && tLen * tanHalf >= 0.04) trims[i] = tLen;
  }

  const out = [];
  let cursor = pts[0];
  for (let i = 1; i < pts.length - 1; i++) {
    const cur = pts[i];
    const tLen = trims[i];
    if (tLen <= 0) {
      if (distPtPt(cursor, cur) >= MIN_SEG_LEN) {
        out.push(makeTrackSeg(cursor, cur, { net, layer, width }));
        cursor = cur;
      }
      continue;
    }
    const prev = pts[i - 1];
    const next = pts[i + 1];
    const l1 = legLens[i - 1];
    const l2 = legLens[i];
    const u1 = [(prev[0] - cur[0]) / l1, (prev[1] - cur[1]) / l1];
    const u2 = [(next[0] - cur[0]) / l2, (next[1] - cur[1]) / l2];
    const dot = clamp(u1[0] * u2[0] + u1[1] * u2[1], -1, 1);
    const half = 0.5 * Math.acos(dot);
    const r = tLen * Math.tan(half);
    const t1 = [r6(cur[0] + u1[0] * tLen), r6(cur[1] + u1[1] * tLen)];
    const t2 = [r6(cur[0] + u2[0] * tLen), r6(cur[1] + u2[1] * tLen)];
    const bx = u1[0] + u2[0];
    const by = u1[1] + u2[1];
    const bl = Math.hypot(bx, by);
    if (bl < 1e-6) {
      if (distPtPt(cursor, cur) >= MIN_SEG_LEN) {
        out.push(makeTrackSeg(cursor, cur, { net, layer, width }));
        cursor = cur;
      }
      continue;
    }
    const bis = [bx / bl, by / bl];
    const centerDist = r / Math.sin(half);
    const ox = cur[0] + bis[0] * centerDist;
    const oy = cur[1] + bis[1] * centerDist;
    const mid = [r6(ox - bis[0] * r), r6(oy - bis[1] * r)];
    // Verify non-collinearity matching `doc.rs::sample_arc_points`
    const det = Math.abs(
      2 * (t1[0] * (mid[1] - t2[1]) + mid[0] * (t2[1] - t1[1]) + t2[0] * (t1[1] - mid[1])),
    );
    if (det < 1e-7) {
      if (distPtPt(cursor, cur) >= MIN_SEG_LEN) {
        out.push(makeTrackSeg(cursor, cur, { net, layer, width }));
        cursor = cur;
      }
      continue;
    }
    if (distPtPt(cursor, t1) >= MIN_SEG_LEN) {
      out.push(makeTrackSeg(cursor, t1, { net, layer, width }));
    }
    out.push(makeTrackSeg(t1, t2, { net, layer, width, arcMid: mid }));
    cursor = t2;
  }
  const last = pts[pts.length - 1];
  if (distPtPt(cursor, last) >= MIN_SEG_LEN) {
    out.push(makeTrackSeg(cursor, last, { net, layer, width }));
  }
  return out;
}

// ---------------------------------------------------------------------------
// Real-time clearance obstacle model & DRC checks
// ---------------------------------------------------------------------------

/** Build pre-filtered obstacle set for routing/dragging `net` on copper `layer`. */
export function buildLayerObstacles(doc, net, layer, opts = {}) {
  const {
    excludeTrackIds = null,
    excludeViaIds = null,
    allowPadUids = null,
  } = opts;
  const rules = doc.rulesForNet(net);
  const pairClr = (otherNet) =>
    Math.max(rules.clearanceMm, otherNet ? doc.rulesForNet(otherNet).clearanceMm : rules.clearanceMm);

  const pads = [];
  const sameNetPads = [];
  for (const p of doc.pads) {
    if (!p.layers.includes(layer)) continue;
    const isSame = Boolean(net && p.net === net) || Boolean(allowPadUids?.has(p.uid));
    if (isSame) {
      sameNetPads.push(p);
      continue;
    }
    pads.push({
      kind: "pad",
      ref: p,
      otherNet: p.net || `${p.refdes}.${p.num}`,
      reqClr: pairClr(p.net),
      bbox: p.bbox,
      cx: p.x,
      cy: p.y,
    });
  }

  const tracks = [];
  for (const t of doc.tracks) {
    if (t.layer !== layer) continue;
    if (excludeTrackIds?.has(t.id)) continue;
    if (net && t.net === net) continue;
    tracks.push({
      kind: "track",
      ref: t,
      otherNet: t.net || t.id,
      reqClr: pairClr(t.net),
      halfW: 0.5 * t.width,
      bbox: t.bbox,
      cx: 0.5 * (t.a[0] + t.b[0]),
      cy: 0.5 * (t.a[1] + t.b[1]),
    });
  }

  const vias = [];
  for (const v of doc.vias) {
    if (!doc.viaSpansLayer(v, layer)) continue;
    if (excludeViaIds?.has(v.id)) continue;
    if (net && v.net === net) continue;
    vias.push({
      kind: "via",
      ref: v,
      otherNet: v.net || v.id,
      reqClr: pairClr(v.net),
      r: 0.5 * v.dia,
      bbox: v.bbox,
      cx: v.x,
      cy: v.y,
    });
  }

  const zones = [];
  for (const z of doc.zones) {
    if (z.layer !== layer || !z.fill?.length) continue;
    if (net && z.net === net) continue;
    const reqClr = Math.max(pairClr(z.net), Number(z.clearance) || 0);
    for (const poly of z.fill) {
      if (poly.length < 3) continue;
      let x0 = Infinity;
      let y0 = Infinity;
      let x1 = -Infinity;
      let y1 = -Infinity;
      for (const [x, y] of poly) {
        if (x < x0) x0 = x;
        if (x > x1) x1 = x;
        if (y < y0) y0 = y;
        if (y > y1) y1 = y;
      }
      zones.push({
        kind: "zone",
        poly,
        otherNet: z.net || z.id,
        reqClr,
        bbox: [x0, y0, x1, y1],
        cx: 0.5 * (x0 + x1),
        cy: 0.5 * (y0 + y1),
      });
    }
  }

  const cutouts = [];
  const holeClr = Math.max(rules.holeClearanceMm, rules.edgeClearanceMm);
  for (const c of doc.cutouts || []) {
    if (c.kind === "hole" && c.center && Number(c.dia) > 0) {
      const r = 0.5 * Number(c.dia);
      const [cx, cy] = c.center;
      cutouts.push({
        kind: "hole",
        cx,
        cy,
        r,
        reqClr: holeClr,
        bbox: [cx - r, cy - r, cx + r, cy + r],
      });
    } else if (c.kind === "slot" && c.origin && Number(c.width) > 0 && Number(c.height) > 0) {
      const [x0, y0] = c.origin;
      const x1 = x0 + Number(c.width);
      const y1 = y0 + Number(c.height);
      cutouts.push({
        kind: "poly",
        poly: [[x0, y0], [x1, y0], [x1, y1], [x0, y1]],
        reqClr: holeClr,
        bbox: [x0, y0, x1, y1],
        cx: 0.5 * (x0 + x1),
        cy: 0.5 * (y0 + y1),
      });
    } else if (c.kind === "polygon" && Array.isArray(c.poly) && c.poly.length >= 3) {
      let x0 = Infinity;
      let y0 = Infinity;
      let x1 = -Infinity;
      let y1 = -Infinity;
      for (const [x, y] of c.poly) {
        if (x < x0) x0 = x;
        if (x > x1) x1 = x;
        if (y < y0) y0 = y;
        if (y > y1) y1 = y;
      }
      cutouts.push({
        kind: "poly",
        poly: c.poly,
        reqClr: holeClr,
        bbox: [x0, y0, x1, y1],
        cx: 0.5 * (x0 + x1),
        cy: 0.5 * (y0 + y1),
      });
    }
  }

  return {
    net,
    layer,
    rules,
    outlinePoly: doc.outlinePoly || [],
    pads,
    sameNetPads,
    tracks,
    vias,
    zones,
    cutouts,
  };
}

/** Check a single straight segment `[a, b]` of half-width `halfW` against `obs`. */
export function checkSegmentClearance(a, b, halfW, obs, stopAtFirst = false) {
  const violations = [];
  const sMinX = Math.min(a[0], b[0]) - halfW;
  const sMinY = Math.min(a[1], b[1]) - halfW;
  const sMaxX = Math.max(a[0], b[0]) + halfW;
  const sMaxY = Math.max(a[1], b[1]) + halfW;

  const push = (v) => {
    violations.push(v);
    return stopAtFirst;
  };

  // 1. Board outline & edge clearance
  if (obs.outlinePoly.length >= 3) {
    const edgeReq = obs.rules.edgeClearanceMm;
    const mid = [0.5 * (a[0] + b[0]), 0.5 * (a[1] + b[1])];
    const outA = !pointInPolygon(a[0], a[1], obs.outlinePoly);
    const outB = !pointInPolygon(b[0], b[1], obs.outlinePoly);
    const outM = !pointInPolygon(mid[0], mid[1], obs.outlinePoly);
    const ed = distSegPolyEdges(a, b, obs.outlinePoly);
    const clr = outA || outB || outM ? -ed.dist - halfW : ed.dist - halfW;
    if (clr < edgeReq - CLR_EPS) {
      if (
        push({
          kind: "edge",
          x: ed.pt1[0],
          y: ed.pt1[1],
          obsX: ed.pt2[0],
          obsY: ed.pt2[1],
          measuredMm: Math.max(0, clr),
          requiredMm: edgeReq,
          otherNet: "Edge.Cuts",
          obstacle: null,
        })
      ) {
        return violations;
      }
    }
  }

  // 2. Cutouts
  for (let i = 0; i < obs.cutouts.length; i++) {
    const c = obs.cutouts[i];
    if (
      sMaxX + c.reqClr < c.bbox[0] ||
      sMinX - c.reqClr > c.bbox[2] ||
      sMaxY + c.reqClr < c.bbox[1] ||
      sMinY - c.reqClr > c.bbox[3]
    ) {
      continue;
    }
    if (c.kind === "hole") {
      const cl = closestPtOnSeg([c.cx, c.cy], a, b);
      const clr = cl.dist - c.r - halfW;
      if (clr < c.reqClr - CLR_EPS) {
        if (
          push({
            kind: "cutout",
            x: cl.pt[0],
            y: cl.pt[1],
            obsX: c.cx,
            obsY: c.cy,
            measuredMm: Math.max(0, clr),
            requiredMm: c.reqClr,
            otherNet: "Cutout",
            obstacle: c,
          })
        ) {
          return violations;
        }
      }
    } else {
      const inside =
        pointInPolygon(a[0], a[1], c.poly) ||
        pointInPolygon(b[0], b[1], c.poly) ||
        pointInPolygon(0.5 * (a[0] + b[0]), 0.5 * (a[1] + b[1]), c.poly);
      const ed = distSegPolyEdges(a, b, c.poly);
      const clr = inside ? -ed.dist - halfW : ed.dist - halfW;
      if (clr < c.reqClr - CLR_EPS) {
        if (
          push({
            kind: "cutout",
            x: ed.pt1[0],
            y: ed.pt1[1],
            obsX: ed.pt2[0],
            obsY: ed.pt2[1],
            measuredMm: Math.max(0, clr),
            requiredMm: c.reqClr,
            otherNet: "Cutout",
            obstacle: c,
          })
        ) {
          return violations;
        }
      }
    }
  }

  // 3. Different-net / unassigned pads
  for (let i = 0; i < obs.pads.length; i++) {
    const o = obs.pads[i];
    if (
      sMaxX + o.reqClr < o.bbox[0] ||
      sMinX - o.reqClr > o.bbox[2] ||
      sMaxY + o.reqClr < o.bbox[1] ||
      sMinY - o.reqClr > o.bbox[3]
    ) {
      continue;
    }
    const res = distSegPad(a, b, o.ref);
    const clr = res.dist - halfW;
    if (clr < o.reqClr - CLR_EPS) {
      if (
        push({
          kind: clr <= 0 ? "short" : "pad",
          x: res.pt1[0],
          y: res.pt1[1],
          obsX: res.pt2[0],
          obsY: res.pt2[1],
          measuredMm: Math.max(0, clr),
          requiredMm: o.reqClr,
          otherNet: o.otherNet,
          obstacle: o,
        })
      ) {
        return violations;
      }
    }
  }

  // 4. Different-net tracks
  for (let i = 0; i < obs.tracks.length; i++) {
    const o = obs.tracks[i];
    if (
      sMaxX + o.reqClr < o.bbox[0] ||
      sMinX - o.reqClr > o.bbox[2] ||
      sMaxY + o.reqClr < o.bbox[1] ||
      sMinY - o.reqClr > o.bbox[3]
    ) {
      continue;
    }
    const pts = o.ref.pts;
    let best = null;
    for (let k = 1; k < pts.length; k++) {
      const res = distSegSeg(a, b, pts[k - 1], pts[k]);
      const clr = res.dist - halfW - o.halfW;
      if (clr < o.reqClr - CLR_EPS && (!best || clr < best.clr)) {
        best = { clr, pt1: res.pt1, pt2: res.pt2 };
      }
    }
    if (best) {
      if (
        push({
          kind: best.clr <= 0 ? "short" : "track",
          x: best.pt1[0],
          y: best.pt1[1],
          obsX: best.pt2[0],
          obsY: best.pt2[1],
          measuredMm: Math.max(0, best.clr),
          requiredMm: o.reqClr,
          otherNet: o.otherNet,
          obstacle: o,
        })
      ) {
        return violations;
      }
    }
  }

  // 5. Different-net vias
  for (let i = 0; i < obs.vias.length; i++) {
    const o = obs.vias[i];
    if (
      sMaxX + o.reqClr < o.bbox[0] ||
      sMinX - o.reqClr > o.bbox[2] ||
      sMaxY + o.reqClr < o.bbox[1] ||
      sMinY - o.reqClr > o.bbox[3]
    ) {
      continue;
    }
    const cl = closestPtOnSeg([o.cx, o.cy], a, b);
    const clr = cl.dist - halfW - o.r;
    if (clr < o.reqClr - CLR_EPS) {
      if (
        push({
          kind: clr <= 0 ? "short" : "via",
          x: cl.pt[0],
          y: cl.pt[1],
          obsX: o.cx,
          obsY: o.cy,
          measuredMm: Math.max(0, clr),
          requiredMm: o.reqClr,
          otherNet: o.otherNet,
          obstacle: o,
        })
      ) {
        return violations;
      }
    }
  }

  // 6. Different-net filled zone islands
  for (let i = 0; i < obs.zones.length; i++) {
    const o = obs.zones[i];
    if (
      sMaxX + o.reqClr < o.bbox[0] ||
      sMinX - o.reqClr > o.bbox[2] ||
      sMaxY + o.reqClr < o.bbox[1] ||
      sMinY - o.reqClr > o.bbox[3]
    ) {
      continue;
    }
    const inside =
      pointInPolygon(a[0], a[1], o.poly) ||
      pointInPolygon(b[0], b[1], o.poly) ||
      pointInPolygon(0.5 * (a[0] + b[0]), 0.5 * (a[1] + b[1]), o.poly);
    const ed = distSegPolyEdges(a, b, o.poly);
    const clr = inside ? -ed.dist - halfW : ed.dist - halfW;
    if (clr < o.reqClr - CLR_EPS) {
      if (
        push({
          kind: clr <= 0 ? "short" : "zone",
          x: ed.pt1[0],
          y: ed.pt1[1],
          obsX: ed.pt2[0],
          obsY: ed.pt2[1],
          measuredMm: Math.max(0, clr),
          requiredMm: o.reqClr,
          otherNet: o.otherNet,
          obstacle: o,
        })
      ) {
        return violations;
      }
    }
  }

  return violations;
}

/** Check an array of track descriptors (straight or arc) against `obs`. */
export function checkTracksClearance(tracks, obs, stopAtFirst = false) {
  const all = [];
  for (const tr of tracks) {
    const halfW = 0.5 * tr.width;
    const pts = tr.pts || [tr.a, tr.b];
    for (let i = 1; i < pts.length; i++) {
      const vs = checkSegmentClearance(pts[i - 1], pts[i], halfW, obs, stopAtFirst);
      if (vs.length) {
        all.push(...vs);
        if (stopAtFirst) return all;
      }
    }
  }
  return all;
}

/** Check a via placement across all copper layers it spans (plus via-in-pad). */
export function checkViaClearance(doc, via, extraTracks = [], extraVias = []) {
  const violations = [];
  const cu = doc.copperLayers;
  const i0 = cu.indexOf(via.from);
  const i1 = cu.indexOf(via.to);
  const layers =
    i0 >= 0 && i1 >= 0 ? cu.slice(Math.min(i0, i1), Math.max(i0, i1) + 1) : [via.from, via.to];
  const r = 0.5 * via.dia;
  const pt = [via.x, via.y];
  const rules = doc.rulesForNet(via.net);

  for (const layer of layers) {
    const obs = buildLayerObstacles(doc, via.net, layer);
    // Treat a via as a zero-length segment of half-width = via radius
    const vs = checkSegmentClearance(pt, pt, r, obs, false);
    for (const v of vs) violations.push({ ...v, layer });

    // Check via-in-pad against same-net pads when disallowed
    if (!rules.allowViaInPad) {
      for (const p of obs.sameNetPads) {
        if (distPtPad(pt, p) < 0.5 * via.drill - CLR_EPS) {
          violations.push({
            kind: "via_in_pad",
            layer,
            x: via.x,
            y: via.y,
            obsX: p.x,
            obsY: p.y,
            measuredMm: 0,
            requiredMm: 0.5 * via.drill,
            otherNet: `${p.refdes}.${p.num}`,
            obstacle: null,
          });
        }
      }
    }

    // Check against other in-session tracks/vias of different nets (defensive)
    for (const ev of extraVias) {
      if (ev.net && via.net && ev.net === via.net) continue;
      const d = Math.hypot(ev.x - via.x, ev.y - via.y) - r - 0.5 * ev.dia;
      if (d < rules.clearanceMm - CLR_EPS) {
        violations.push({
          kind: "via",
          layer,
          x: via.x,
          y: via.y,
          obsX: ev.x,
          obsY: ev.y,
          measuredMm: Math.max(0, d),
          requiredMm: rules.clearanceMm,
          otherNet: ev.net || "via",
          obstacle: null,
        });
      }
    }
    for (const et of extraTracks) {
      if (et.layer !== layer || (et.net && via.net && et.net === via.net)) continue;
      const d = distToPolyline(via.x, via.y, et.pts) - r - 0.5 * et.width;
      if (d < rules.clearanceMm - CLR_EPS) {
        violations.push({
          kind: "track",
          layer,
          x: via.x,
          y: via.y,
          obsX: et.a[0],
          obsY: et.a[1],
          measuredMm: Math.max(0, d),
          requiredMm: rules.clearanceMm,
          otherNet: et.net || "track",
          obstacle: null,
        });
      }
    }
  }
  return violations;
}

// ---------------------------------------------------------------------------
// Walk-around obstacle avoidance (octagonal detour + bounded 45-deg A* + smoothing)
// ---------------------------------------------------------------------------

/** Slice `obs` to only items intersecting `box = [x0, y0, x1, y1]` for fast A* edge checks. */
function cropObstacles(obs, box) {
  const [x0, y0, x1, y1] = box;
  const keep = (o) => {
    const m = o.reqClr + 1.0;
    return o.bbox[2] + m >= x0 && o.bbox[0] - m <= x1 && o.bbox[3] + m >= y0 && o.bbox[1] - m <= y1;
  };
  return {
    ...obs,
    pads: obs.pads.filter(keep),
    tracks: obs.tracks.filter(keep),
    vias: obs.vias.filter(keep),
    zones: obs.zones.filter(keep),
    cutouts: obs.cutouts.filter(keep),
  };
}

/** Fast geometric detour around a single blocking obstacle's inflated bounding box. */
function trySingleObstacleDetour(start, end, blockingObs, width, posture, cornerMode, obs) {
  if (!blockingObs?.bbox) return null;
  const halfW = 0.5 * width;
  const margin = halfW + (blockingObs.reqClr || obs.rules.clearanceMm) + 0.08;
  const [bx0, by0, bx1, by1] = blockingObs.bbox;
  const x0 = bx0 - margin;
  const y0 = by0 - margin;
  const x1 = bx1 + margin;
  const y1 = by1 + margin;

  // Candidate detour waypoints around all 4 sides & corners of the inflated obstacle
  const mx = 0.5 * (x0 + x1);
  const my = 0.5 * (y0 + y1);
  const candidates = [
    [[x0, my]],
    [[x1, my]],
    [[mx, y0]],
    [[mx, y1]],
    [[x0, y0]],
    [[x1, y0]],
    [[x1, y1]],
    [[x0, y1]],
    [[x0, y0], [x1, y0]],
    [[x0, y1], [x1, y1]],
    [[x0, y0], [x0, y1]],
    [[x1, y0], [x1, y1]],
  ];

  let best = null;
  let bestLen = Infinity;
  for (const wps of candidates) {
    for (const p0 of [posture, 1 - posture]) {
      const chain = [start];
      let prev = start;
      for (const wp of wps) {
        const leg = buildOctilinear(prev, wp, p0);
        chain.push(...leg.slice(1));
        prev = wp;
      }
      const tail = buildOctilinear(prev, end, 1 - p0);
      chain.push(...tail.slice(1));

      const segs = polylineToTrackSegs(chain, {
        net: obs.net,
        layer: obs.layer,
        width,
        cornerMode,
      });
      if (!segs.length) continue;
      if (checkTracksClearance(segs, obs, true).length === 0) {
        const len = segs.reduce((s, k) => s + k.lengthMm, 0);
        if (len < bestLen) {
          bestLen = len;
          best = segs;
        }
      }
    }
  }
  return best;
}

/** Minimal binary min-heap for A*. */
class MinHeap {
  constructor() {
    this.a = [];
  }
  get size() {
    return this.a.length;
  }
  push(item) {
    const a = this.a;
    a.push(item);
    let i = a.length - 1;
    while (i > 0) {
      const p = (i - 1) >> 1;
      if (a[p].f <= a[i].f) break;
      [a[p], a[i]] = [a[i], a[p]];
      i = p;
    }
  }
  pop() {
    const a = this.a;
    const top = a[0];
    const last = a.pop();
    if (a.length) {
      a[0] = last;
      let i = 0;
      const n = a.length;
      while (true) {
        let m = i;
        const l = 2 * i + 1;
        const r = l + 1;
        if (l < n && a[l].f < a[m].f) m = l;
        if (r < n && a[r].f < a[m].f) m = r;
        if (m === i) break;
        [a[i], a[m]] = [a[m], a[i]];
        i = m;
      }
    }
    return top;
  }
}

const DIRS_8 = [
  [1, 0, 1],
  [1, 1, SQRT2],
  [0, 1, 1],
  [-1, 1, SQRT2],
  [-1, 0, 1],
  [-1, -1, SQRT2],
  [0, -1, 1],
  [1, -1, SQRT2],
];

/** Octilinear shortcut smoothing: collapses grid steps into clean minimal-bend 45° polylines. */
function smoothOctilinearPath(pts, halfW, obs) {
  const cleaned = cleanPolyline(pts);
  if (cleaned.length <= 2) return cleaned;
  const out = [cleaned[0]];
  let i = 0;
  while (i < cleaned.length - 1) {
    let jumped = false;
    for (let j = cleaned.length - 1; j > i + 1; j--) {
      for (const p of [0, 1]) {
        const cand = buildOctilinear(cleaned[i], cleaned[j], p);
        let ok = true;
        for (let k = 1; k < cand.length; k++) {
          if (checkSegmentClearance(cand[k - 1], cand[k], halfW, obs, true).length) {
            ok = false;
            break;
          }
        }
        if (ok) {
          out.push(...cand.slice(1));
          i = j;
          jumped = true;
          break;
        }
      }
      if (jumped) break;
    }
    if (!jumped) {
      out.push(cleaned[i + 1]);
      i += 1;
    }
  }
  return cleanPolyline(out);
}

/** Bounded local 8-directional (45°) A* walk-around solver. Always completes in < 10 ms. */
function astarWalkAround(start, end, width, cornerMode, obs) {
  const halfW = 0.5 * width;
  const dist = distPtPt(start, end);
  const clr = obs.rules.clearanceMm;
  let step = clamp(Math.min(width, clr) * 1.15, 0.2, 0.5);
  if (dist > 18) step = Math.max(step, dist / 45);
  if (dist > 40) step = Math.max(step, dist / 60);

  const pad = clamp(dist * 0.55, 3.5, 10.0);
  const box = [
    Math.min(start[0], end[0]) - pad,
    Math.min(start[1], end[1]) - pad,
    Math.max(start[0], end[0]) + pad,
    Math.max(start[1], end[1]) + pad,
  ];
  const localObs = cropObstacles(obs, box);

  const gxMin = Math.floor((box[0] - start[0]) / step);
  const gxMax = Math.ceil((box[2] - start[0]) / step);
  const gyMin = Math.floor((box[1] - start[1]) / step);
  const gyMax = Math.ceil((box[3] - start[1]) / step);

  const toWorld = (ix, iy) => [start[0] + ix * step, start[1] + iy * step];
  const heur = (wx, wy) => {
    const dx = Math.abs(end[0] - wx);
    const dy = Math.abs(end[1] - wy);
    return Math.max(dx, dy) + (SQRT2 - 1) * Math.min(dx, dy);
  };

  const open = new MinHeap();
  const gScore = new Map();
  const cameFrom = new Map();
  const key = (ix, iy) => `${ix},${iy}`;
  const startK = key(0, 0);
  gScore.set(startK, 0);
  open.push({ ix: 0, iy: 0, dir: -1, g: 0, f: heur(start[0], start[1]) });

  let expanded = 0;
  const MAX_EXPANDED = 1400;
  let goalNode = null;
  const bendCost = step * 0.12;
  const snapDist = step * 1.65;

  while (open.size > 0 && expanded < MAX_EXPANDED) {
    const cur = open.pop();
    const ck = key(cur.ix, cur.iy);
    if (cur.g > (gScore.get(ck) ?? Infinity) + 1e-9) continue;
    expanded += 1;

    const cp = toWorld(cur.ix, cur.iy);
    const dEnd = distPtPt(cp, end);
    if (dEnd <= snapDist) {
      if (
        dEnd < MIN_SEG_LEN ||
        checkSegmentClearance(cp, end, halfW, localObs, true).length === 0
      ) {
        goalNode = { ix: cur.ix, iy: cur.iy, k: ck };
        break;
      }
    }

    for (let d = 0; d < 8; d++) {
      const [dx, dy, mult] = DIRS_8[d];
      const nx = cur.ix + dx;
      const ny = cur.iy + dy;
      if (nx < gxMin || nx > gxMax || ny < gyMin || ny > gyMax) continue;
      const nk = key(nx, ny);
      const ng = cur.g + step * mult + (cur.dir >= 0 && cur.dir !== d ? bendCost : 0);
      if (ng >= (gScore.get(nk) ?? Infinity) - 1e-9) continue;
      const np = toWorld(nx, ny);
      if (checkSegmentClearance(cp, np, halfW, localObs, true).length) continue;
      gScore.set(nk, ng);
      cameFrom.set(nk, ck);
      open.push({ ix: nx, iy: ny, dir: d, g: ng, f: ng + heur(np[0], np[1]) * 1.05 });
    }
  }

  if (!goalNode) return null;
  const rev = [end];
  let k = goalNode.k;
  while (k) {
    const [ix, iy] = k.split(",").map(Number);
    rev.push(toWorld(ix, iy));
    k = cameFrom.get(k);
  }
  rev.reverse();
  const smoothed = smoothOctilinearPath(rev, halfW, localObs);

  if (cornerMode === "arc") {
    const arcSegs = polylineToTrackSegs(smoothed, {
      net: obs.net,
      layer: obs.layer,
      width,
      cornerMode: "arc",
    });
    if (arcSegs.length && checkTracksClearance(arcSegs, localObs, true).length === 0) {
      return arcSegs;
    }
  }
  const miterSegs = polylineToTrackSegs(smoothed, {
    net: obs.net,
    layer: obs.layer,
    width,
    cornerMode: "45",
  });
  return miterSegs.length && checkTracksClearance(miterSegs, localObs, true).length === 0
    ? miterSegs
    : null;
}

/**
 * Solve one interactive routing leg from `start` to `end`.
 * - In default `"walk"` mode: tries preferred 45°/rounded posture, alternate posture,
 *   octagonal obstacle detour, and bounded 8-directional A* walk-around. If no clean path
 *   exists, returns `{ valid: false, violations }` so the caller refuses to commit/drop it.
 * - In explicit `"free"` mode: returns the direct path with live violations as advisory only.
 */
export function solveRouteLeg(start, end, { width, posture = 0, cornerMode = "45", drcMode = "walk" }, obs) {
  if (distPtPt(start, end) < MIN_SEG_LEN) {
    return { tracks: [], valid: true, violations: [], walked: false };
  }

  const mkDirect = (p, cm = cornerMode) =>
    polylineToTrackSegs(buildOctilinear(start, end, p), {
      net: obs.net,
      layer: obs.layer,
      width,
      cornerMode: cm,
    });

  const primary = mkDirect(posture);
  const vPrimary = checkTracksClearance(primary, obs, false);

  if (drcMode === "free") {
    return { tracks: primary, valid: true, violations: vPrimary, walked: false };
  }
  if (vPrimary.length === 0) {
    return { tracks: primary, valid: true, violations: [], walked: false };
  }

  // If arc fillet itself clipped clearance, check unrounded 45° before detouring
  if (cornerMode === "arc") {
    const primary45 = mkDirect(posture, "45");
    if (checkTracksClearance(primary45, obs, true).length === 0) {
      return { tracks: primary45, valid: true, violations: [], walked: false };
    }
  }

  // Try alternate posture (45° first vs straight first)
  const alt = mkDirect(1 - posture);
  if (checkTracksClearance(alt, obs, true).length === 0) {
    return { tracks: alt, valid: true, violations: [], walked: true };
  }
  if (cornerMode === "arc") {
    const alt45 = mkDirect(1 - posture, "45");
    if (checkTracksClearance(alt45, obs, true).length === 0) {
      return { tracks: alt45, valid: true, violations: [], walked: true };
    }
  }

  // Fast reject when the target point itself violates clearance (cursor sits inside obstacle)
  const halfW = 0.5 * width;
  if (checkSegmentClearance(end, end, halfW, obs, true).length > 0) {
    return { tracks: primary, valid: false, violations: vPrimary, walked: false };
  }

  // Stage 2a: fast octagonal detour around first blocking obstacle
  const firstObs = vPrimary.find((v) => v.obstacle)?.obstacle || null;
  if (firstObs) {
    const detour = trySingleObstacleDetour(start, end, firstObs, width, posture, cornerMode, obs);
    if (detour) {
      return { tracks: detour, valid: true, violations: [], walked: true };
    }
  }

  // Stage 2b: bounded local 8-directional 45° A* walk-around
  const walked = astarWalkAround(start, end, width, cornerMode, obs);
  if (walked) {
    return { tracks: walked, valid: true, violations: [], walked: true };
  }

  return { tracks: primary, valid: false, violations: vPrimary, walked: false };
}

// ---------------------------------------------------------------------------
// Live impedance service backed by Rust `parasitics.rs` (`/api/pcb-doc/convert` mode=impedance)
// ---------------------------------------------------------------------------

class ImpedanceCache {
  constructor(onUpdate) {
    this.onUpdate = onUpdate;
    this.cache = new Map();
    this.inFlight = new Set();
  }

  _stackupSig(doc) {
    const st = doc?.raw?.board?.stackup;
    if (!st) return "";
    const layers = (st.layers || [])
      .map((l) => `${l.name}:${l.kind}:${l.thickness_mm}:${l.epsilon_r ?? ""}:${l.role ?? ""}`)
      .join("|");
    return `${doc.raw.board?.thickness_mm ?? ""}|${layers}`;
  }

  key(doc, widthMm) {
    return `${this._stackupSig(doc)}@${Number(widthMm).toFixed(4)}`;
  }

  _hasValidStackup(doc) {
    const layers = doc?.raw?.board?.stackup?.layers;
    if (!Array.isArray(layers) || layers.length < 2) return false;
    let hasCu = false;
    let hasDiel = false;
    for (const l of layers) {
      if (l?.kind === "copper") hasCu = true;
      else if (l?.kind === "dielectric") hasDiel = true;
    }
    return hasCu && hasDiel;
  }

  /** Synchronously return cached `LayerTraceImpedance` for `(layer, widthMm)`, or trigger fetch. */
  lookup(doc, layer, widthMm) {
    if (!doc?.raw || !Number.isFinite(widthMm) || widthMm < 0.01) return null;
    if (!this._hasValidStackup(doc)) return null;
    const k = this.key(doc, widthMm);
    const hit = this.cache.get(k);
    if (hit) return hit.get(layer) || null;
    if (!this.inFlight.has(k)) this._fetch(doc, widthMm, k);
    return null;
  }

  async _fetch(doc, widthMm, k) {
    this.inFlight.add(k);
    try {
      const shell = {
        schema: doc.raw.schema || "detforge.pcb/v2",
        name: doc.raw.name || "PCB",
        board: doc.raw.board,
        rules: doc.raw.rules || {},
        nets: doc.raw.nets || [],
        parts: [],
        footprints: {},
        tracks: [],
        vias: [],
        zones: [],
        texts: [],
        dims: [],
        schematic: { symbols: [], wires: [], labels: [] },
      };
      const res = await fetch("/api/pcb-doc/convert", {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({
          mode: "impedance",
          doc: shell,
          trace_width_mm: Number(widthMm),
        }),
      });
      if (!res.ok) return;
      const data = await res.json();
      const map = new Map();
      for (const entry of data.layers || []) {
        if (entry?.layer_name) map.set(entry.layer_name, entry);
      }
      if (this.cache.size > 64) this.cache.clear();
      this.cache.set(k, map);
      this.onUpdate?.();
    } catch (_) {
      // Offline or aborted: keep null so we never fabricate impedance numbers
    } finally {
      this.inFlight.delete(k);
    }
  }
}

/** Names of the pads, nets and copper that a violating path would be joined with. */
export function shortedWith(violations) {
  return [...new Set(violations.filter((v) => v.kind === "short").map((v) => {
    const pad = v.obstacle?.kind === "pad" ? v.obstacle.ref : null;
    return pad?.net ? `${pad.refdes}.${pad.num} (${pad.net === "0" ? "GND" : pad.net})` : v.otherNet;
  }))];
}

/** ` · 1 short(s) · 2 clearance issue(s)` for the readout, or `""`. */
function violationText(violations) {
  const shorts = violations.filter((v) => v.kind === "short").length;
  const n = shortedWith(violations).length;
  const near = violations.length - shorts;
  return (n ? ` · ${pcbT("routeShortCount", { n })}` : "") + (near ? ` · ${pcbT("routeViolationShort", { n: near })}` : "");
}

/** Why a path cannot be dropped: a short circuit first, else the first clearance violation. */
function blockedText(violations) {
  const joined = shortedWith(violations);
  if (joined.length) return pcbT("msgRouteShort", { other: joined.join(", ") });
  const v = violations[0];
  if (!v) return pcbT("msgRouteBlockedGeneric");
  return pcbT("msgRouteBlocked", {
    other: v.otherNet,
    meas: v.measuredMm.toFixed(2),
    req: v.requiredMm.toFixed(2),
  });
}

// ---------------------------------------------------------------------------
// Track Drag Session (`G` on tracks) with real-time DRC & pad breakout
// ---------------------------------------------------------------------------

export class TrackDragSession {
  constructor(tools, router, { tracks, start, byPointer = false }) {
    this.tools = tools;
    this.router = router;
    this.doc = tools.doc;
    this.view = tools.view;
    this.selectedTracks = tracks;
    this.start = start;
    this.byPointer = byPointer;
    this.dx = 0;
    this.dy = 0;
    this.dirty = true;
    this.violations = [];
    this.previewTracks = [];
    this.label = pcbT("cmdDrag");

    const ownIds = new Set(tracks.map((k) => k.id));
    const rawById = new Map((this.doc.raw.tracks || []).map((k) => [k.id, k]));

    // Determine for each selected track whether its endpoints touch pads/vias or T-junctions
    const touchesFixed = (k, pt) =>
      this.doc.pads.some(
        (p) => (!p.net || !k.net || p.net === k.net) && p.layers.includes(k.layer) && padContains(p, pt[0], pt[1], TOUCH_TOL),
      ) ||
      this.doc.vias.some(
        (v) =>
          (!v.net || !k.net || v.net === k.net) &&
          this.doc.viaSpansLayer(v, k.layer) &&
          Math.hypot(pt[0] - v.x, pt[1] - v.y) <= 0.5 * v.dia + TOUCH_TOL,
      ) ||
      this.doc.tracks.some(
        (o) =>
          !ownIds.has(o.id) &&
          o.layer === k.layer &&
          (!o.net || !k.net || o.net === k.net) &&
          distPtPt(pt, o.a) > TOUCH_TOL &&
          distPtPt(pt, o.b) > TOUCH_TOL &&
          distToPolyline(pt[0], pt[1], o.pts) <= 0.5 * o.width + TOUCH_TOL,
      );

    this.ownEntries = tracks.map((k) => ({
      raw: k,
      pinA: touchesFixed(k, k.a),
      pinB: touchesFixed(k, k.b),
    }));

    // An unconnected pad that a track without a net already ends on is part of it, not an obstacle
    const own = this.doc.pads.filter((p) => !p.net && tracks.some((k) => !k.net && p.layers.includes(k.layer)
      && [k.a, k.b].some((q) => padContains(p, q[0], q[1], TOUCH_TOL))));
    this.ownPads = own.length === 1 ? new Set([own[0].uid]) : null;

    // Neighbor tracks (same layer, same net, not selected) that share an endpoint with a moved track
    this.neighbors = [];
    const hideIds = new Set(ownIds);
    const nets = new Set(tracks.map((k) => k.net).filter(Boolean));

    for (const other of this.doc.tracks) {
      if (ownIds.has(other.id)) continue;
      let followA = false;
      let followB = false;
      for (const e of this.ownEntries) {
        if (other.layer !== e.raw.layer) continue;
        if (other.net && e.raw.net && other.net !== e.raw.net) continue;
        if (!e.pinA && distPtPt(other.a, e.raw.a) <= TOUCH_TOL) followA = true;
        if (!e.pinB && distPtPt(other.a, e.raw.b) <= TOUCH_TOL) followA = true;
        if (!e.pinA && distPtPt(other.b, e.raw.a) <= TOUCH_TOL) followB = true;
        if (!e.pinB && distPtPt(other.b, e.raw.b) <= TOUCH_TOL) followB = true;
      }
      if (followA || followB) {
        this.neighbors.push({ raw: rawById.get(other.id), a: followA, b: followB });
        hideIds.add(other.id);
        if (other.net) nets.add(other.net);
      }
    }

    this.excludeTrackIds = hideIds;
    this.anchor = tracks[0].a;
    this.nets = nets;
    this.obsCache = new Map();

    // Hide originals while dragging and build static ratsnest background
    const hideUids = new Set([...hideIds].map((id) => `track:${id}`));
    this.view.beginGhost(hideUids, nets);
    const still = (e) => nets.has(e.net) && !this.view.isHidden(e);
    this.still = {
      pads: this.doc.pads.filter(still),
      tracks: this.doc.tracks.filter(still),
      vias: this.doc.vias.filter(still),
      zones: this.doc.zones.filter(still),
    };
    // Warm impedance cache for dragged track width
    const first = tracks[0];
    this.router.impedance.lookup(this.doc, first.layer, first.width);

    const c = this.view.cursorWorld;
    if (c.inside || byPointer) this.track([c.rawX, c.rawY]);
    this.refresh();
  }

  _obsFor(net, layer) {
    const k = `${net}|${layer}`;
    let obs = this.obsCache.get(k);
    if (!obs) {
      const allowPadUids = net ? null : this.ownPads;
      obs = buildLayerObstacles(this.doc, net, layer, { excludeTrackIds: this.excludeTrackIds, allowPadUids });
      this.obsCache.set(k, obs);
    }
    return obs;
  }

  track(world) {
    if (!this.start) this.start = world;
    const { view, anchor, start } = this;
    const still = Math.hypot(world[0] - start[0], world[1] - start[1]) * view.cam.pxPerMm < 2;
    this.dx = still ? 0 : r6(view.snapCoord(anchor[0] + world[0] - start[0]) - anchor[0]);
    this.dy = still ? 0 : r6(view.snapCoord(anchor[1] + world[1] - start[1]) - anchor[1]);
    this.dirty = true;
    this.view.requestRender();
  }

  rotate() {}
  flip() {}

  _buildMoved() {
    const { dx, dy } = this;
    const shift = (p) => [r6(p[0] + dx), r6(p[1] + dy)];
    const movedOwn = [];
    const added = [];
    const movedNeighbors = [];
    const newId = idAllocator(this.doc.raw);

    for (const e of this.ownEntries) {
      const k = e.raw;
      const na = shift(k.a);
      const nb = shift(k.b);
      const moved = { ...k, a: na, b: nb };
      if (k.arc_mid) moved.arc_mid = shift(k.arc_mid);
      movedOwn.push(moved);

      // Pinned ends stay connected to their pad/via via clean 45° breakout legs
      if ((Math.abs(dx) > 1e-6 || Math.abs(dy) > 1e-6) && e.pinA) {
        const segs = polylineToTrackSegs(buildOctilinear(k.a, na, this.router.posture), {
          net: k.net,
          layer: k.layer,
          width: k.width,
          cornerMode: this.router.cornerMode,
        });
        for (const s of segs) {
          added.push({
            id: newId("trk"),
            net: s.net,
            layer: s.layer,
            width: s.width,
            a: s.a,
            b: s.b,
            ...(s.arc_mid ? { arc_mid: s.arc_mid } : {}),
          });
        }
      }
      if ((Math.abs(dx) > 1e-6 || Math.abs(dy) > 1e-6) && e.pinB) {
        const segs = polylineToTrackSegs(buildOctilinear(k.b, nb, this.router.posture), {
          net: k.net,
          layer: k.layer,
          width: k.width,
          cornerMode: this.router.cornerMode,
        });
        for (const s of segs) {
          added.push({
            id: newId("trk"),
            net: s.net,
            layer: s.layer,
            width: s.width,
            a: s.a,
            b: s.b,
            ...(s.arc_mid ? { arc_mid: s.arc_mid } : {}),
          });
        }
      }
    }

    for (const n of this.neighbors) {
      const k = n.raw;
      const na = n.a ? shift(k.a) : k.a;
      const nb = n.b ? shift(k.b) : k.b;
      const out = { ...k, a: na, b: nb };
      if (k.arc_mid && n.a && n.b) out.arc_mid = shift(k.arc_mid);
      else if (k.arc_mid) delete out.arc_mid;
      movedNeighbors.push(out);
    }

    return { movedOwn, movedNeighbors, added };
  }

  refresh() {
    if (!this.dirty) return;
    this.dirty = false;
    const { movedOwn, movedNeighbors, added } = this._buildMoved();
    const allRaw = [...movedOwn, ...movedNeighbors, ...added].filter(
      (k) => distPtPt(k.a, k.b) >= MIN_SEG_LEN,
    );

    const frag = new PcbDocument().loadFragment({
      board: { stackup: this.doc.raw.board?.stackup },
      footprints: this.doc.raw.footprints,
      tracks: allRaw,
    });

    const netMap = new Map();
    for (const name of this.nets) netMap.set(name, { name, pads: [] });
    for (const p of this.still.pads) netMap.get(p.net)?.pads.push(p);
    const airwires = buildRatsnest(
      netMap,
      [...this.still.tracks, ...frag.tracks],
      this.still.vias,
      this.still.zones,
      this.doc.copperLayers,
    );
    this.view.setGhost(frag, airwires);

    // Real-time clearance check on every moved/stretched/breakout track
    const vs = [];
    for (const tr of frag.tracks) {
      const obs = this._obsFor(tr.net, tr.layer);
      vs.push(...checkTracksClearance([tr], obs, false));
    }
    this.violations = vs;
    this.previewTracks = frag.tracks;
    this._updateHud();
  }

  _updateHud() {
    const { fmt } = this.tools;
    const first = this.selectedTracks[0];
    const imp = this.router.impedance.lookup(this.doc, first.layer, first.width);
    const zTxt = imp ? ` · Z₀ ${imp.z0_ohm.toFixed(1)} Ω` : "";
    const status = violationText(this.violations);
    this.tools.ui.setHud(
      `${this.label} · dX ${fmt(this.dx)} · dY ${fmt(this.dy)}${zTxt}${status} — ${pcbT(this.byPointer ? "hudDrag" : "hudMove")}`,
    );
  }

  draw(ctx) {
    if (!this.violations.length) return;
    this.router.drawViolations(ctx, this.violations, this.previewTracks);
  }

  /** Returns `"blocked"` if DRC violation blocks drop in default mode, or `false` if unchanged. */
  commit() {
    this.dirty = true;
    this.refresh();
    if (Math.abs(this.dx) < 1e-6 && Math.abs(this.dy) < 1e-6) return false;
    if (this.router.drcMode !== "free" && this.violations.length > 0) {
      this.tools.ui.message(blockedText(this.violations));
      return "blocked";
    }
    const { movedOwn, movedNeighbors, added } = this._buildMoved();
    const replaced = [...movedOwn, ...movedNeighbors];
    const gone = replaced.filter((k) => distPtPt(k.a, k.b) < MIN_SEG_LEN);
    const keep = replaced.filter((k) => distPtPt(k.a, k.b) >= MIN_SEG_LEN);
    let after = replaceItems(this.doc.raw, { ...emptyItems(), tracks: keep });
    if (added.length) after = appendItems(after, { ...emptyItems(), tracks: added });
    if (gone.length) after = removeItems(after, { ...emptyItems(), tracks: gone });
    this.doc.commit(this.label, after, itemUids({ ...emptyItems(), tracks: movedOwn }));
    return true;
  }
}

// ---------------------------------------------------------------------------
// Interactive Router (`X`)
// ---------------------------------------------------------------------------

export class PcbRouter {
  constructor(doc, view, ui) {
    this.doc = doc;
    this.view = view;
    this.ui = ui;

    // Routing preferences (default: 45-degree + push-and-shove with walk-around fallback)
    this.cornerMode = "45"; // "45" | "arc"
    this.posture = 0; // 0: H/V first, 1: 45° first
    this.drcMode = "shove"; // "shove" (push-and-shove + walk fallback) | "walk" | "free"
    this.widthOverrideMm = null;

    this.active = null; // active routing session
    this.hoverSnap = null; // magnetic snap indicator before starting
    this.impedance = new ImpedanceCache(() => {
      this._refreshHud();
      this.view.requestRender();
    });
  }

  get isRouting() {
    return Boolean(this.active);
  }

  reset() {
    this.active = null;
    this.hoverSnap = null;
    this.widthOverrideMm = null;
    if (this.doc?.raw && !this.doc.syntheticPerf && this.view.tool === "route") {
      this.impedance.lookup(this.doc, this.view.activeLayer, this.doc.rules.defaultTraceWidthMm);
    }
  }

  setCornerMode(mode) {
    this.cornerMode = mode === "arc" ? "arc" : "45";
    this._recomputePreview();
    this.ui.onRouteState?.();
  }

  toggleCornerMode() {
    this.setCornerMode(this.cornerMode === "45" ? "arc" : "45");
  }

  flipPosture() {
    this.posture = 1 - this.posture;
    this._recomputePreview();
    this.ui.onRouteState?.();
  }

  setDrcMode(mode) {
    this.drcMode = mode === "free" ? "free" : mode === "walk" ? "walk" : "shove";
    this._recomputePreview();
    this.ui.onRouteState?.();
  }

  toggleDrcMode() {
    const next = this.drcMode === "shove" ? "walk" : this.drcMode === "walk" ? "free" : "shove";
    this.setDrcMode(next);
  }

  /** Current effective width for routing (from active net's class unless explicitly overridden). */
  currentWidthMm() {
    if (this.active) return this.active.width;
    const r = this.doc?.rulesForNet(this.hoverSnap?.net || "");
    const base = r?.traceWidthMm || 0.25;
    if (this.widthOverrideMm !== null) {
      return Math.max(this.doc.rules.minTraceWidthMm, this.widthOverrideMm);
    }
    return base;
  }

  stepWidth(deltaMm) {
    const minW = this.doc?.rules.minTraceWidthMm || 0.15;
    const maxW = this.doc?.rules.maxTraceWidthMm || 10.0;
    const next = r6(clamp(this.currentWidthMm() + deltaMm, minW, maxW));
    this.widthOverrideMm = next;
    if (this.active) {
      this.active.width = next;
      this.impedance.lookup(this.doc, this.active.layer, next);
      this._recomputePreview();
    } else if (this.doc?.raw) {
      this.impedance.lookup(this.doc, this.view.activeLayer, next);
      this._refreshHud();
    }
    this.ui.onRouteState?.();
  }

  /** Magnetic snap to pad center, via center, or track centerline; falls back to grid. */
  snapPoint(world, { net = null, layer = this.view.activeLayer, routing = false } = {}) {
    const { view, doc } = this;
    const tol = Math.max(0.35, 12 / view.cam.pxPerMm);
    const cands = view._spatial.query(world[0], world[1], tol + 1.5);

    let bestPad = null;
    let bestPadScore = Infinity;
    let bestVia = null;
    let bestViaD = tol;
    let bestTrack = null;
    let bestTrackD = tol;

    for (const e of cands) {
      if (e.entityType === "pad") {
        const cuLayers = e.layers.filter(isCopperLayer);
        if (!cuLayers.length) continue;
        if (!cuLayers.some((l) => view.layers[l]?.visible)) continue;
        if (routing) {
          if (net && e.net !== net) continue;
          if (!net && e.net) continue;
          if (!cuLayers.includes(layer)) continue;
        }
        const d = Math.hypot(e.x - world[0], e.y - world[1]);
        const inside = padContains(e, world[0], world[1], 0.08);
        if (inside || d <= tol) {
          const layerPen = cuLayers.includes(layer) ? 0 : 0.25;
          const score = d + layerPen;
          if (score < bestPadScore) {
            bestPadScore = score;
            bestPad = {
              pt: [r6(e.x), r6(e.y)],
              kind: "pad",
              entity: e,
              net: e.net || "",
              layer: cuLayers.includes(layer) ? layer : cuLayers[0],
            };
          }
        }
      } else if (e.entityType === "via") {
        if (routing) {
          if (net && e.net !== net) continue;
          if (!net && e.net) continue;
          if (!doc.viaSpansLayer(e, layer)) continue;
        }
        const d = Math.hypot(e.x - world[0], e.y - world[1]);
        if (d <= Math.max(bestViaD, 0.5 * e.dia + 0.05) && d < bestViaD) {
          bestViaD = d;
          bestVia = {
            pt: [r6(e.x), r6(e.y)],
            kind: "via",
            entity: e,
            net: e.net || "",
            layer: doc.viaSpansLayer(e, layer) ? layer : e.from,
          };
        }
      } else if (e.entityType === "track") {
        if (!view.layers[e.layer]?.visible) continue;
        if (routing) {
          if (e.layer !== layer) continue;
          if (net && e.net !== net) continue;
          if (!net && e.net) continue;
        }
        // Prefer track endpoints, else exact centerline projection
        const da = distPtPt(world, e.a);
        const db = distPtPt(world, e.b);
        if (da <= tol && da < bestTrackD) {
          bestTrackD = da;
          bestTrack = { pt: [r6(e.a[0]), r6(e.a[1])], kind: "track", entity: e, net: e.net || "", layer: e.layer };
        }
        if (db <= tol && db < bestTrackD) {
          bestTrackD = db;
          bestTrack = { pt: [r6(e.b[0]), r6(e.b[1])], kind: "track", entity: e, net: e.net || "", layer: e.layer };
        }
        for (let k = 1; k < e.pts.length; k++) {
          const cl = closestPtOnSeg(world, e.pts[k - 1], e.pts[k]);
          const grab = Math.max(0.5 * e.width + 0.08, tol * 0.75);
          if (cl.dist <= grab && cl.dist < bestTrackD) {
            bestTrackD = cl.dist;
            bestTrack = {
              pt: [r6(cl.pt[0]), r6(cl.pt[1])],
              kind: "track",
              entity: e,
              net: e.net || "",
              layer: e.layer,
            };
          }
        }
      }
    }

    if (bestPad) return bestPad;
    if (bestVia) return bestVia;
    if (bestTrack) return bestTrack;
    return {
      pt: [r6(view.snapCoord(world[0])), r6(view.snapCoord(world[1]))],
      kind: "grid",
      entity: null,
      net: net || "",
      layer,
    };
  }

  /** Why no route may start at `snap` (clicked at `world`), as a message; `""` when it may. */
  _startIssue(world, snap, layer, width) {
    const { doc } = this;
    const outside = (p) => doc.outlinePoly.length >= 3 && !pointInPolygon(p[0], p[1], doc.outlinePoly);
    if (outside(world) || outside(snap.pt)) return pcbT("msgRouteOutside");
    const obs = { ...buildLayerObstacles(doc, snap.net, layer), pads: [], tracks: [], vias: [], zones: [] };
    const v = checkSegmentClearance(snap.pt, snap.pt, 0.5 * width, obs, true)[0];
    if (!v) return "";
    return pcbT(v.kind === "edge" ? "msgRouteNearEdge" : "msgRouteInCutout", {
      meas: v.measuredMm.toFixed(2),
      req: v.requiredMm.toFixed(2),
    });
  }

  /** Start a new interactive route from `world`; it must keep the edge clearance in every mode. */
  startAt(world) {
    if (!this.doc?.raw) return false;
    const activeCu = isCopperLayer(this.view.activeLayer)
      ? this.view.activeLayer
      : this.doc.copperLayers[0] || "F.Cu";
    const snap = this.snapPoint(world, { layer: activeCu, routing: false });
    const layer = isCopperLayer(snap.layer) ? snap.layer : activeCu;
    const net = snap.net || "";
    const rules = this.doc.rulesForNet(net);
    const width =
      this.widthOverrideMm !== null
        ? Math.max(this.doc.rules.minTraceWidthMm, this.widthOverrideMm)
        : rules.traceWidthMm;
    const issue = this._startIssue(world, snap, layer, width);
    if (issue) {
      this.ui.message(issue);
      return false;
    }
    if (layer !== this.view.activeLayer) this.view.setActiveLayer(layer);
    const allowPadUids = new Set();
    if (snap.kind === "pad" && !net) allowPadUids.add(snap.entity.uid);

    // Existing routed length on this net before starting
    const existingNetLengthMm = net
      ? this.doc.tracks.filter((t) => t.net === net).reduce((s, t) => s + t.lengthMm, 0)
      : 0;

    // Pads on the same net (for live target airwire & connection-completion detection)
    const netPads = net ? this.doc.pads.filter((p) => p.net === net) : [];

    this.active = {
      net,
      className: rules.className,
      rules,
      layer,
      width,
      allowPadUids,
      startSnap: snap,
      head: snap.pt,
      // Stack of committed steps so Backspace pops exactly one click or via+layer switch
      steps: [], // each: { tracks: [...], via: viaObj|null, prevHead, prevLayer }
      preview: { tracks: [], valid: true, violations: [], walked: false },
      targetSnap: snap,
      obstacles: buildLayerObstacles(this.doc, net, layer, { allowPadUids }),
      existingNetLengthMm,
      netPads,
    };
    this.hoverSnap = null;
    this.impedance.lookup(this.doc, layer, width);
    this._refreshHud();
    this.ui.onRouteState?.();
    this.view.requestRender();
    return true;
  }

  /** Pointer movement while in `"route"` tool. */
  pointerMove(world) {
    if (!this.doc?.raw) return;
    if (!this.active) {
      const cu = isCopperLayer(this.view.activeLayer)
        ? this.view.activeLayer
        : this.doc.copperLayers[0] || "F.Cu";
      this.hoverSnap = this.snapPoint(world, { layer: cu, routing: false });
      this.impedance.lookup(this.doc, this.hoverSnap.layer, this.currentWidthMm());
      this._refreshHud();
      this.view.requestRender();
      return;
    }
    const snap = this.snapPoint(world, {
      net: this.active.net,
      layer: this.active.layer,
      routing: true,
    });
    this.active.targetSnap = snap;
    this._recomputePreview();
  }

  _workingDoc() {
    const a = this.active;
    if (!a || !a.steps.some((s) => s.modifiedTracks?.length || s.addedBreakouts?.length)) {
      return this.doc;
    }
    let raw = this.doc.raw;
    for (const st of a.steps) {
      if (st.modifiedTracks?.length || st.addedBreakouts?.length) {
        raw = applyAdvRouteDelta(raw, {
          modifiedTracks: st.modifiedTracks || [],
          addedBreakouts: st.addedBreakouts || [],
        });
      }
    }
    return new PcbDocument().loadFragment(raw);
  }

  _recomputePreview() {
    const a = this.active;
    if (!a) {
      this._refreshHud();
      this.view.requestRender();
      return;
    }
    const res =
      this.drcMode === "shove"
        ? solvePushAndShoveLeg(
            this._workingDoc(),
            a.head,
            a.targetSnap.pt,
            {
              width: a.width,
              posture: this.posture,
              cornerMode: this.cornerMode,
            },
            a.obstacles,
          )
        : solveRouteLeg(
            a.head,
            a.targetSnap.pt,
            {
              width: a.width,
              posture: this.posture,
              cornerMode: this.cornerMode,
              drcMode: this.drcMode,
            },
            a.obstacles,
          );
    a.preview = res;
    this._refreshHud();
    this.view.requestRender();
  }

  /** Left click in `"route"` tool: starts routing or commits the current segment(s). */
  click(world) {
    if (!this.active) {
      this.startAt(world);
      return;
    }
    this.pointerMove(world);
    const a = this.active;
    const { preview, targetSnap } = a;

    // Enforce DRC in default mode: violating paths CANNOT be dropped
    if (this.drcMode !== "free" && !preview.valid) {
      this.ui.message(blockedText(preview.violations));
      return;
    }

    if (preview.tracks.length) {
      a.steps.push({
        tracks: preview.tracks,
        via: null,
        modifiedTracks: preview.modifiedTracks || [],
        addedBreakouts: preview.addedBreakouts || [],
        shovedTrackIds: preview.shovedTrackIds || [],
        prevHead: a.head,
        prevLayer: a.layer,
      });
      a.head = targetSnap.pt;
      if (preview.modifiedTracks?.length || preview.addedBreakouts?.length) {
        a.obstacles = buildLayerObstacles(this._workingDoc(), a.net, a.layer, {
          allowPadUids: a.allowPadUids,
        });
      }
      a.preview = { tracks: [], valid: true, violations: [], walked: false, shoved: false };
    }

    // Auto-finish when clicking a target pad, via, or track on the same net (different from start)
    const hitCopper = ["pad", "via", "track"].includes(targetSnap.kind);
    const movedFromStart = distPtPt(a.startSnap.pt, targetSnap.pt) > TOUCH_TOL;
    if (hitCopper && movedFromStart && a.steps.length > 0) {
      this.finish();
      return;
    }

    this._refreshHud();
    this.ui.onRouteState?.();
    this.view.requestRender();
  }

  doubleClick() {
    if (this.active) this.finish();
  }

  /** `V`: place a via at the current routing point and switch to the next copper layer. */
  placeViaAndSwitchLayer() {
    if (!this.doc?.raw) return false;
    const cu = this.doc.copperLayers;
    if (cu.length < 2) {
      this.ui.message(pcbT("msgSingleCopper"));
      return false;
    }

    if (!this.active) {
      this.view.cycleCopperLayer(1);
      this._refreshHud();
      return true;
    }

    const a = this.active;
    // Commit current preview leg up to cursor before placing via (if non-zero)
    const hasLeg = a.preview.tracks.length > 0;
    if (hasLeg && this.drcMode !== "free" && !a.preview.valid) {
      this.ui.message(blockedText(a.preview.violations));
      return false;
    }

    const viaPt = hasLeg ? a.targetSnap.pt : a.head;
    const curIdx = cu.indexOf(a.layer);
    const nextLayer = cu[(curIdx < 0 ? 0 : curIdx + 1) % cu.length];
    const fromLayer = a.rules.allowBlindBuried ? a.layer : cu[0];
    const toLayer = a.rules.allowBlindBuried ? nextLayer : cu[cu.length - 1];

    const via = {
      net: a.net,
      x: r6(viaPt[0]),
      y: r6(viaPt[1]),
      drill: r6(a.rules.viaDrillMm),
      dia: r6(a.rules.viaDiaMm),
      from: fromLayer,
      to: toLayer,
    };

    const existingTracks = a.steps.flatMap((s) => s.tracks);
    const existingVias = a.steps.map((s) => s.via).filter(Boolean);
    const viaViolations = checkViaClearance(this.doc, via, existingTracks, existingVias);

    if (this.drcMode !== "free" && viaViolations.length > 0) {
      const v = viaViolations[0];
      this.ui.message(
        pcbT("msgViaBlocked", {
          other: v.otherNet,
          meas: v.measuredMm.toFixed(2),
          req: v.requiredMm.toFixed(2),
        }),
      );
      return false;
    }

    a.steps.push({
      tracks: hasLeg ? a.preview.tracks : [],
      via,
      modifiedTracks: hasLeg ? a.preview.modifiedTracks || [] : [],
      addedBreakouts: hasLeg ? a.preview.addedBreakouts || [] : [],
      shovedTrackIds: hasLeg ? a.preview.shovedTrackIds || [] : [],
      prevHead: a.head,
      prevLayer: a.layer,
    });
    a.head = viaPt;
    a.layer = nextLayer;
    a.obstacles = buildLayerObstacles(this._workingDoc(), a.net, nextLayer, {
      allowPadUids: a.allowPadUids,
    });
    a.preview = { tracks: [], valid: true, violations: [], walked: false, shoved: false };
    this.view.setActiveLayer(nextLayer);
    this.impedance.lookup(this.doc, nextLayer, a.width);
    this._recomputePreview();
    this.ui.onRouteState?.();
    return true;
  }

  /** `Backspace`: undo the last committed segment (and via / layer switch if any). */
  stepBack() {
    const a = this.active;
    if (!a) return false;
    const last = a.steps.pop();
    if (!last) {
      this.cancel();
      return true;
    }
    a.head = last.prevHead;
    if (last.prevLayer !== a.layer) {
      a.layer = last.prevLayer;
      this.view.setActiveLayer(a.layer);
    }
    a.obstacles = buildLayerObstacles(this._workingDoc(), a.net, a.layer, {
      allowPadUids: a.allowPadUids,
    });
    this._recomputePreview();
    this.ui.onRouteState?.();
    return true;
  }

  /** Commit all accumulated segments and vias to `PcbDocument` as one undoable command. */
  finish() {
    const a = this.active;
    if (!a) return false;
    const allSegs = a.steps.flatMap((s) => s.tracks);
    const allVias = a.steps.map((s) => s.via).filter(Boolean);
    if (!allSegs.length && !allVias.length) {
      this.cancel();
      return false;
    }

    const prevAirwires = this.doc.ratsnest.length;
    let nextRaw = this.doc.raw;
    const shoveAlloc = idAllocator(nextRaw);
    for (const st of a.steps) {
      if (st.modifiedTracks?.length || st.addedBreakouts?.length) {
        const reBreakouts = (st.addedBreakouts || []).map((b) => ({ ...b, id: shoveAlloc("trk") }));
        nextRaw = applyAdvRouteDelta(nextRaw, {
          modifiedTracks: st.modifiedTracks || [],
          addedBreakouts: reBreakouts,
        });
      }
    }

    const newId = idAllocator(nextRaw);
    const items = emptyItems();
    for (const s of allSegs) {
      items.tracks.push({
        id: newId("trk"),
        net: s.net,
        layer: s.layer,
        width: s.width,
        a: s.a,
        b: s.b,
        ...(s.arc_mid ? { arc_mid: s.arc_mid } : {}),
      });
    }
    for (const v of allVias) {
      items.vias.push({
        id: newId("via"),
        net: v.net,
        x: v.x,
        y: v.y,
        drill: v.drill,
        dia: v.dia,
        from: v.from,
        to: v.to,
      });
    }

    nextRaw = appendItems(nextRaw, items);
    this.active = null;
    this.doc.commit(pcbT("cmdRoute"), nextRaw, itemUids(items), []);
    const newAirwires = this.doc.ratsnest.length;
    if (newAirwires < prevAirwires) {
      this.ui.message(pcbT("msgRouteConnected", { left: newAirwires }));
    }
    this._refreshHud();
    this.ui.onRouteState?.();
    return true;
  }

  cancel() {
    if (!this.active) return false;
    this.active = null;
    this._refreshHud();
    this.ui.onRouteState?.();
    this.view.requestRender();
    return true;
  }

  /** Compute live length, net total length, characteristic impedance `Z_0`, and delay `t_pd`. */
  liveMetrics() {
    const a = this.active;
    const layer = a ? a.layer : this.hoverSnap?.layer || this.view.activeLayer;
    const width = this.currentWidthMm();
    const imp = this.impedance.lookup(this.doc, layer, width);
    if (!a) {
      return {
        routing: false,
        net: this.hoverSnap?.net || "",
        className: this.doc?.rulesForNet(this.hoverSnap?.net || "")?.className || "default",
        layer,
        widthMm: width,
        routeLengthMm: 0,
        totalNetLengthMm: 0,
        z0Ohm: imp?.z0_ohm ?? null,
        geometry: imp?.geometry ?? null,
        delayPs: null,
        violations: 0,
        shorts: 0,
        walked: false,
      };
    }

    const segs = [...a.steps.flatMap((s) => s.tracks), ...a.preview.tracks];
    let routeLengthMm = 0;
    let delayPs = 0;
    let delayKnown = true;
    for (const s of segs) {
      routeLengthMm += s.lengthMm;
      const sImp = this.impedance.lookup(this.doc, s.layer, s.width);
      if (sImp) delayPs += s.lengthMm * sImp.delay_ps_per_mm;
      else delayKnown = false;
    }

    return {
      routing: true,
      net: a.net,
      className: a.className,
      layer: a.layer,
      widthMm: a.width,
      routeLengthMm,
      totalNetLengthMm: a.existingNetLengthMm + routeLengthMm,
      z0Ohm: imp?.z0_ohm ?? null,
      geometry: imp?.geometry ?? null,
      delayPs: delayKnown && segs.length > 0 ? delayPs : null,
      violations: a.preview.violations.length,
      shorts: shortedWith(a.preview.violations).length,
      walked: Boolean(a.preview.walked),
      shoved: Boolean(a.preview.shoved),
      modeUsed: a.preview.modeUsed || (a.preview.walked ? "walk" : "direct"),
    };
  }

  _refreshHud(force = false) {
    if (!force && this.view.tool !== "route") return;
    const m = this.liveMetrics();
    const fmt = (mm) =>
      this.view.unit === "mil" ? `${((mm * 1000) / 25.4).toFixed(1)} mil` : `${mm.toFixed(2)} mm`;
    const netLabel = m.net === "0" ? "GND" : m.net || pcbT("inspNetNone");
    const zTxt = m.z0Ohm !== null ? `Z₀ ${m.z0Ohm.toFixed(1)} Ω` : "Z₀ …";
    const modeTag = this.cornerMode === "arc" ? pcbT("routeArcTag") : "45°";

    if (!m.routing) {
      this.ui.setHud(
        `${pcbT("toolRouteShort")} · ${m.layer} · ${fmt(m.widthMm)} (${m.className}) · ${zTxt} · ${modeTag} — ${pcbT("hudRouteIdle")}`,
      );
      return;
    }

    const dTxt = m.delayPs !== null ? ` · ${m.delayPs.toFixed(1)} ps` : "";
    const walkTxt = m.shoved ? ` · ${pcbT("routeShoved")}` : m.walked ? ` · ${pcbT("routeWalked")}` : "";
    const vioTxt = violationText(this.active.preview.violations);
    this.ui.setHud(
      `${netLabel} (${m.className}) · ${m.layer} · W ${fmt(m.widthMm)} · L ${fmt(m.routeLengthMm)} (${pcbT("routeNetTotal")} ${fmt(m.totalNetLengthMm)}) · ${zTxt}${dTxt}${walkTxt}${vioTxt}`,
    );
  }

  // --- Canvas2D overlays (called in CSS pixel coordinates) -------------------------------------

  draw(ctx) {
    if (this.view.tool !== "route") return;
    const { view } = this;
    const s = view.cam.pxPerMm;
    const [ox, oy] = view.worldToScreen(0, 0);

    // 1. Snap ring when hovering before starting
    if (!this.active) {
      if (this.hoverSnap && this.hoverSnap.kind !== "grid") {
        this._drawSnapRing(ctx, this.hoverSnap.pt, "#38bdf8");
      }
      return;
    }

    const a = this.active;
    const committed = a.steps.flatMap((st) => st.tracks);
    const vias = a.steps.map((st) => st.via).filter(Boolean);
    const { preview, targetSnap } = a;

    ctx.save();
    ctx.transform(s, 0, 0, -s, ox, oy);
    ctx.lineCap = "round";
    ctx.lineJoin = "round";

    // Live rubber-band guide to nearest remaining pad on the same net
    if (a.netPads.length >= 2) {
      const tip = preview.tracks.length ? targetSnap.pt : a.head;
      let nearest = null;
      let bestD = Infinity;
      for (const p of a.netPads) {
        if (distPtPt([p.x, p.y], a.startSnap.pt) <= TOUCH_TOL) continue;
        const d = distPtPt([p.x, p.y], tip);
        if (d < bestD && d > TOUCH_TOL) {
          bestD = d;
          nearest = p;
        }
      }
      if (nearest) {
        ctx.strokeStyle = "rgba(186, 210, 236, 0.7)";
        ctx.lineWidth = 1.1 / s;
        ctx.setLineDash([4 / s, 3 / s]);
        ctx.beginPath();
        ctx.moveTo(tip[0], tip[1]);
        ctx.lineTo(nearest.x, nearest.y);
        ctx.stroke();
        ctx.setLineDash([]);
      }
    }

    // Shoved foreign tracks preview (displaced positions in cyan)
    const shovedTracks = [
      ...a.steps.flatMap((st) => [...(st.modifiedTracks || []), ...(st.addedBreakouts || [])]),
      ...(preview.modifiedTracks || []),
      ...(preview.addedBreakouts || []),
    ];
    for (const tr of shovedTracks) {
      const pts = tr.arc_mid ? sampleArcPoints(tr.a, tr.arc_mid, tr.b, 12) : [tr.a, tr.b];
      this._strokeTrack(ctx, { ...tr, pts }, "#38bdf8", 0.85);
    }

    // Committed segments of current route
    for (const tr of committed) {
      this._strokeTrack(ctx, tr, EDA_THEME.layers[tr.layer]?.color || "#c2524a", 0.95);
    }

    // Committed vias of current route
    for (const v of vias) {
      ctx.fillStyle = EDA_THEME.viaRing;
      ctx.beginPath();
      ctx.arc(v.x, v.y, 0.5 * v.dia, 0, TAU);
      ctx.fill();
      ctx.fillStyle = EDA_THEME.drillHole;
      ctx.beginPath();
      ctx.arc(v.x, v.y, 0.5 * v.drill, 0, TAU);
      ctx.fill();
    }

    // Live preview leg (copper color + clearance envelope when valid; red when blocked/violating)
    const hasErr = preview.violations.length > 0;
    const layerColor = EDA_THEME.layers[a.layer]?.color || "#c2524a";
    for (const tr of preview.tracks) {
      // Subtle clearance boundary around live track
      ctx.strokeStyle = hasErr ? "rgba(250, 204, 21, 0.20)" : "rgba(56, 189, 248, 0.18)";
      ctx.lineWidth = tr.width + 2 * a.rules.clearanceMm;
      this._tracePath(ctx, tr.pts);
      ctx.stroke();

      this._strokeTrack(ctx, tr, hasErr ? EDA_THEME.violation : layerColor, hasErr ? 0.9 : 0.85, hasErr ? [3 / s, 2 / s] : null);
    }

    ctx.restore();

    // Violation markers in screen space
    if (hasErr) {
      this.drawViolations(ctx, preview.violations, []);
    }

    // Magnetic snap target ring
    if (targetSnap && targetSnap.kind !== "grid") {
      this._drawSnapRing(ctx, targetSnap.pt, hasErr ? EDA_THEME.violation : "#4ade80");
    }
  }

  _tracePath(ctx, pts) {
    if (!pts || pts.length < 2) return;
    ctx.beginPath();
    ctx.moveTo(pts[0][0], pts[0][1]);
    for (let i = 1; i < pts.length; i++) ctx.lineTo(pts[i][0], pts[i][1]);
  }

  _strokeTrack(ctx, tr, color, alpha = 1, dash = null) {
    ctx.save();
    ctx.globalAlpha = alpha;
    ctx.strokeStyle = color;
    ctx.lineWidth = tr.width;
    if (dash) ctx.setLineDash(dash);
    this._tracePath(ctx, tr.pts);
    ctx.stroke();
    ctx.restore();
  }

  _drawSnapRing(ctx, worldPt, color) {
    const [sx, sy] = this.view.worldToScreen(worldPt[0], worldPt[1]);
    ctx.save();
    ctx.strokeStyle = color;
    ctx.lineWidth = 1.8;
    ctx.beginPath();
    ctx.arc(sx, sy, 7, 0, TAU);
    ctx.stroke();
    ctx.beginPath();
    ctx.moveTo(sx - 10, sy);
    ctx.lineTo(sx + 10, sy);
    ctx.moveTo(sx, sy - 10);
    ctx.lineTo(sx, sy + 10);
    ctx.stroke();
    ctx.restore();
  }

  drawViolations(ctx, violations, redTracks = []) {
    const { view } = this;
    const s = view.cam.pxPerMm;
    if (redTracks.length) {
      const [ox, oy] = view.worldToScreen(0, 0);
      ctx.save();
      ctx.transform(s, 0, 0, -s, ox, oy);
      ctx.lineCap = "round";
      ctx.lineJoin = "round";
      for (const tr of redTracks) {
        this._strokeTrack(ctx, tr, EDA_THEME.violation, 0.9, [3 / s, 2 / s]);
      }
      ctx.restore();
    }
    ctx.save();
    for (const v of violations.slice(0, 8)) {
      const [x1, y1] = view.worldToScreen(v.x, v.y);
      const [x2, y2] = view.worldToScreen(v.obsX, v.obsY);
      ctx.strokeStyle = EDA_THEME.violation;
      ctx.fillStyle = "rgba(250, 204, 21, 0.22)";
      ctx.lineWidth = 1.6;
      ctx.beginPath();
      ctx.arc(x1, y1, 8, 0, TAU);
      ctx.fill();
      ctx.stroke();
      ctx.beginPath();
      ctx.moveTo(x1, y1);
      ctx.lineTo(x2, y2);
      ctx.stroke();
    }
    ctx.restore();
  }
}
