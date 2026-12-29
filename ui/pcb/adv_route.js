// PE.9 Advanced interactive PCB routing tools:
// 1. Push-and-shove solver with bounded cascade and automatic fallback to walk-around
// 2. Differential pair router (`D`): automatic pair detection, coupled parallel 45° geometry,
//    gap control, via-pair layer transitions (`V`), and live length / skew indicator
// 3. Clearance-aware serpentine length tuning (`E`): 45°-chamfered meanders that preserve
//    connectivity and introduce zero new clearance violations
// All commits flow through `PcbDocument.commit` so Ctrl+Z restores the exact prior document.

import { EDA_THEME, isCopperLayer, padContains, PcbDocument, pointInPolygon, sampleArcPoints } from "./doc.js";
import { appendItems, emptyItems, idAllocator, itemUids, removeItems, replaceItems } from "./edit.js";
import { pcbT } from "./i18n.js";
import {
  buildLayerObstacles,
  buildOctilinear,
  checkSegmentClearance,
  checkTracksClearance,
  checkViaClearance,
  cleanPolyline,
  closestPtOnSeg,
  distPtPad,
  distSegPad,
  distSegSeg,
  polylineToTrackSegs,
  solveRouteLeg,
} from "./route.js";

const TAU = Math.PI * 2;
const SQRT2 = Math.SQRT2;
const MIN_SEG_LEN = 1e-4;
const TOUCH_TOL = 0.01;
const CLR_SAFETY = 0.005;
const CLR_EPS = 1e-5;
const MAX_CASCADE_DEPTH = 3;

const r6 = (v) => {
  const n = Math.round(v * 1e6) / 1e6;
  return n === 0 ? 0 : n;
};

const clamp = (v, lo, hi) => Math.max(lo, Math.min(hi, v));
const distPt = (a, b) => Math.hypot(b[0] - a[0], b[1] - a[1]);

function trackPts(tr) {
  if (tr.pts) return tr.pts;
  return tr.arc_mid ? sampleArcPoints(tr.a, tr.arc_mid, tr.b, 12) : [tr.a, tr.b];
}

function trackLen(tr) {
  if (Number.isFinite(tr.lengthMm)) return tr.lengthMm;
  const pts = trackPts(tr);
  let sum = 0;
  for (let i = 1; i < pts.length; i++) sum += distPt(pts[i - 1], pts[i]);
  return sum;
}

function pairClr(doc, netA, netB) {
  const ra = doc.rulesForNet(netA).clearanceMm;
  const rb = netB ? doc.rulesForNet(netB).clearanceMm : ra;
  return Math.max(ra, rb);
}

/** Pure immutable application of new tracks/vias + modified/breakout tracks from a push-and-shove route. */
export function applyAdvRouteDelta(rawDoc, { newTracks = [], newVias = [], modifiedTracks = [], addedBreakouts = [], removedTrackIds = [] }) {
  let next = rawDoc;
  if (modifiedTracks.length) {
    next = replaceItems(next, { ...emptyItems(), tracks: modifiedTracks });
  }
  if (removedTrackIds.length) {
    const gone = (next.tracks || []).filter((t) => removedTrackIds.includes(t.id));
    if (gone.length) next = removeItems(next, { ...emptyItems(), tracks: gone });
  }
  const addItems = {
    ...emptyItems(),
    tracks: [...addedBreakouts, ...newTracks],
    vias: newVias,
  };
  if (addItems.tracks.length || addItems.vias.length) {
    next = appendItems(next, addItems);
  }
  return next;
}

/** Build a lightweight resolved PcbDocument from a raw document without rebuilding ratsnest. */
function resolveQuick(rawDoc) {
  return new PcbDocument().loadFragment(rawDoc);
}

// ---------------------------------------------------------------------------
// 1. Push-and-Shove Solver (with automatic fallback to Walk-Around)
// ---------------------------------------------------------------------------

function endpointPinned(doc, tr, pt, ignoreIds) {
  for (const p of doc.pads) {
    if (!p.layers.includes(tr.layer)) continue;
    if (p.net && tr.net && p.net !== tr.net) continue;
    if (distPtPad(pt, p) <= TOUCH_TOL) return true;
  }
  for (const v of doc.vias) {
    if (!doc.viaSpansLayer(v, tr.layer)) continue;
    if (v.net && tr.net && v.net !== tr.net) continue;
    if (Math.hypot(pt[0] - v.x, pt[1] - v.y) <= 0.5 * v.dia + TOUCH_TOL) return true;
  }
  for (const o of doc.tracks) {
    if (o.id === tr.id || ignoreIds.has(o.id) || o.layer !== tr.layer) continue;
    if (o.net && tr.net && o.net !== tr.net) continue;
    if (distPt(pt, o.a) <= TOUCH_TOL || distPt(pt, o.b) <= TOUCH_TOL) continue;
    for (let i = 1; i < o.pts.length; i++) {
      if (closestPtOnSeg(pt, o.pts[i - 1], o.pts[i]).dist <= 0.5 * o.width + TOUCH_TOL) return true;
    }
  }
  return sameNetFills(doc, tr).some((poly) => pointInPolygon(pt[0], pt[1], poly));
}

function sameNetFills(doc, tr) {
  if (!tr.net) return [];
  return doc.zones
    .filter((z) => z.layer === tr.layer && z.net === tr.net)
    .flatMap((z) => (z.fill || []).filter((poly) => poly.length >= 3));
}

/**
 * Same-net copper joined to the interior of straight track `tr` (tee branches, crossings, pads, vias,
 * fills away from its endpoints) as `{ a, b, dist, at }`: contact span, centerline distance and
 * position along `tr`. Mirrors `interior_attachments` in adv_route.rs.
 */
function interiorAttachments(doc, tr) {
  const { a, b } = tr;
  const net = tr.net || "";
  const reach = 0.5 * tr.width + TOUCH_TOL;
  const point = (c) => {
    const { pt, dist } = closestPtOnSeg(c, a, b);
    return { a: c, b: c, dist, at: distPt(a, pt) };
  };
  const offEnds = (p) => distPt(p, a) > TOUCH_TOL && distPt(p, b) > TOUCH_TOL;
  const out = [];
  for (const p of doc.pads) {
    if ((p.net || "") !== net || !p.layers.includes(tr.layer)) continue;
    if (distPtPad(a, p) <= TOUCH_TOL || distPtPad(b, p) <= TOUCH_TOL) continue;
    if (distSegPad(a, b, p).dist > reach) continue;
    out.push(point([p.x, p.y]));
  }
  for (const v of doc.vias) {
    if ((v.net || "") !== net || !doc.viaSpansLayer(v, tr.layer)) continue;
    const pt = [v.x, v.y];
    const r = 0.5 * v.dia;
    if (distPt(a, pt) <= r + TOUCH_TOL || distPt(b, pt) <= r + TOUCH_TOL) continue;
    if (point(pt).dist <= r + reach) out.push(point(pt));
  }
  for (const o of doc.tracks) {
    if (o.id === tr.id || o.layer !== tr.layer || (o.net || "") !== net) continue;
    for (let i = 1; i < o.pts.length; i++) {
      const res = distSegSeg(a, b, o.pts[i - 1], o.pts[i]);
      if (res.dist <= reach + 0.5 * o.width && offEnds(res.pt1)) {
        out.push({ a: o.pts[i - 1], b: o.pts[i], dist: res.dist, at: distPt(a, res.pt1) });
      }
    }
  }
  for (const poly of sameNetFills(doc, tr)) {
    if (pointInPolygon(a[0], a[1], poly) || pointInPolygon(b[0], b[1], poly)) continue;
    for (let i = 0; i < poly.length; i++) {
      const res = distSegSeg(a, b, poly[i], poly[(i + 1) % poly.length]);
      if (res.dist <= reach && offEnds(res.pt1)) out.push(point(res.pt2));
    }
  }
  return out;
}

const keepsAttachments = (moved, attachments) =>
  attachments.every((c) => distSegSeg(moved.a, moved.b, c.a, c.b).dist <= c.dist + 1e-6);

function candidateShoveVectors(target, pushers, reqSep) {
  const dirs = [];
  const dx = target.b[0] - target.a[0];
  const dy = target.b[1] - target.a[1];
  const len = Math.hypot(dx, dy);
  if (len > MIN_SEG_LEN) {
    const nx = -dy / len;
    const ny = dx / len;
    dirs.push([nx, ny], [-nx, -ny]);
  }
  if (pushers.length) {
    const p0 = pushers[0];
    const pdx = p0.b[0] - p0.a[0];
    const pdy = p0.b[1] - p0.a[1];
    const plen = Math.hypot(pdx, pdy);
    if (plen > MIN_SEG_LEN) {
      const pnx = -pdy / plen;
      const pny = pdx / plen;
      const dup = dirs.some((d) => Math.abs(d[0] * pnx + d[1] * pny) > 0.995);
      if (!dup) dirs.push([pnx, pny], [-pnx, -pny]);
    }
  }
  if (!dirs.length) dirs.push([0, 1], [0, -1], [1, 0], [-1, 0]);

  const out = [];
  for (const dir of dirs) {
    const clears = (shift) => {
      const sa = [target.a[0] + dir[0] * shift, target.a[1] + dir[1] * shift];
      const sb = [target.b[0] + dir[0] * shift, target.b[1] + dir[1] * shift];
      for (const p of pushers) {
        const pts = trackPts(p);
        for (let i = 1; i < pts.length; i++) {
          if (distSegSeg(sa, sb, pts[i - 1], pts[i]).dist < reqSep) return false;
        }
      }
      return true;
    };
    let lo = 0;
    let hi = Math.max(0.2, reqSep);
    let ok = false;
    for (let k = 0; k < 8; k++) {
      if (clears(hi)) {
        ok = true;
        break;
      }
      hi *= 1.8;
      if (hi > 25) break;
    }
    if (!ok) continue;
    for (let k = 0; k < 14; k++) {
      const mid = 0.5 * (lo + hi);
      if (clears(mid)) hi = mid;
      else lo = mid;
    }
    const mag = hi + 0.04;
    out.push([r6(dir[0] * mag), r6(dir[1] * mag)]);
  }
  out.sort((a, b) => Math.hypot(a[0], a[1]) - Math.hypot(b[0], b[1]));
  return out;
}

function tracksClearEachOther(groupA, groupB, reqClr) {
  for (const ca of groupA) {
    const pa = trackPts(ca);
    for (const cb of groupB) {
      if (ca.layer !== cb.layer) continue;
      if (ca.net && cb.net && ca.net === cb.net) continue;
      const pb = trackPts(cb);
      const sep = 0.5 * ca.width + 0.5 * cb.width + reqClr;
      for (let i = 1; i < pa.length; i++) {
        for (let j = 1; j < pb.length; j++) {
          if (distSegSeg(pa[i - 1], pa[i], pb[j - 1], pb[j]).dist < sep - CLR_EPS) return false;
        }
      }
    }
  }
  return true;
}

function tryShoveRecursive(state, targetId, pushers, pusherNet, lockedIds, depth, maxDepth, allocId) {
  if (depth > maxDepth || lockedIds.has(targetId)) return null;
  const rawTr = (state.rawDoc.tracks || []).find((t) => t.id === targetId);
  if (!rawTr || rawTr.arc_mid) return null;

  const doc = state.resolved;
  const reqClr = pairClr(doc, pusherNet, rawTr.net) + CLR_SAFETY;
  const maxPw = pushers.reduce((m, t) => Math.max(m, t.width), 0);
  const reqSep = 0.5 * maxPw + 0.5 * rawTr.width + reqClr + 0.02;

  const cands = candidateShoveVectors(rawTr, pushers, reqSep);
  const ignoreSelf = new Set([rawTr.id]);
  const pinA = endpointPinned(doc, rawTr, rawTr.a, ignoreSelf);
  const pinB = endpointPinned(doc, rawTr, rawTr.b, ignoreSelf);

  const neighbors = [];
  for (const other of state.rawDoc.tracks || []) {
    if (other.id === rawTr.id || other.layer !== rawTr.layer) continue;
    if (rawTr.net && other.net && rawTr.net !== other.net) continue;
    const fa = (!pinA && distPt(other.a, rawTr.a) <= TOUCH_TOL) || (!pinB && distPt(other.a, rawTr.b) <= TOUCH_TOL);
    const fb = (!pinA && distPt(other.b, rawTr.a) <= TOUCH_TOL) || (!pinB && distPt(other.b, rawTr.b) <= TOUCH_TOL);
    if (fa || fb) {
      if (other.arc_mid) return null;
      neighbors.push({ raw: other, fa, fb, att: interiorAttachments(doc, other) });
    }
  }
  // Copper teed into the interior of any track that is about to move must stay connected
  const targetAtt = interiorAttachments(doc, rawTr);

  for (const disp of cands) {
    const na = [r6(rawTr.a[0] + disp[0]), r6(rawTr.a[1] + disp[1])];
    const nb = [r6(rawTr.b[0] + disp[0]), r6(rawTr.b[1] + disp[1])];
    const movedTarget = { ...rawTr, a: na, b: nb };
    if (!keepsAttachments(movedTarget, targetAtt)) continue;

    const breakouts = [];
    if (pinA && distPt(rawTr.a, na) >= MIN_SEG_LEN) {
      for (const s of polylineToTrackSegs(buildOctilinear(rawTr.a, na, 0), {
        net: rawTr.net,
        layer: rawTr.layer,
        width: rawTr.width,
        cornerMode: "45",
      })) {
        breakouts.push({ id: "", net: s.net, layer: s.layer, width: s.width, a: s.a, b: s.b });
      }
    }
    if (pinB && distPt(rawTr.b, nb) >= MIN_SEG_LEN) {
      for (const s of polylineToTrackSegs(buildOctilinear(rawTr.b, nb, 0), {
        net: rawTr.net,
        layer: rawTr.layer,
        width: rawTr.width,
        cornerMode: "45",
      })) {
        breakouts.push({ id: "", net: s.net, layer: s.layer, width: s.width, a: s.a, b: s.b });
      }
    }

    let degNeighbor = false;
    const movedNeighbors = [];
    for (const n of neighbors) {
      const m = {
        ...n.raw,
        a: n.fa ? [r6(n.raw.a[0] + disp[0]), r6(n.raw.a[1] + disp[1])] : n.raw.a,
        b: n.fb ? [r6(n.raw.b[0] + disp[0]), r6(n.raw.b[1] + disp[1])] : n.raw.b,
      };
      if (distPt(m.a, m.b) < MIN_SEG_LEN || !keepsAttachments(m, n.att)) {
        degNeighbor = true;
        break;
      }
      movedNeighbors.push(m);
    }
    if (degNeighbor) continue;

    const candGroup = [movedTarget, ...movedNeighbors, ...breakouts].map((t) => ({ ...t, pts: trackPts(t) }));
    if (!tracksClearEachOther(candGroup, pushers, reqClr)) continue;

    const excludeIds = new Set([rawTr.id, ...movedNeighbors.map((m) => m.id)]);
    const obs = buildLayerObstacles(doc, rawTr.net, rawTr.layer, { excludeTrackIds: excludeIds });
    // Inflate obstacle clearance slightly by CLR_SAFETY to stay strictly clear of Rust DRC
    obs.rules = { ...obs.rules, edgeClearanceMm: obs.rules.edgeClearanceMm + CLR_SAFETY };
    for (const o of obs.pads) o.reqClr += CLR_SAFETY;
    for (const o of obs.tracks) o.reqClr += CLR_SAFETY;
    for (const o of obs.vias) o.reqClr += CLR_SAFETY;
    for (const o of obs.zones) o.reqClr += CLR_SAFETY;
    for (const o of obs.cutouts) o.reqClr += CLR_SAFETY;

    const hits = checkTracksClearance(candGroup, obs, false);
    const cascadeIds = new Set();
    let blockedByFixed = false;
    for (const h of hits) {
      if (h.obstacle?.kind !== "track" || h.obstacle.ref.arcMid || lockedIds.has(h.obstacle.ref.id)) {
        blockedByFixed = true;
        break;
      }
      cascadeIds.add(h.obstacle.ref.id);
    }
    if (blockedByFixed) continue;

    // Assign fresh IDs to breakouts and update state immutably
    const assignedBreakouts = breakouts.map((b) => ({ ...b, id: allocId("trk") }));
    const nextRaw = applyAdvRouteDelta(state.rawDoc, {
      modifiedTracks: [movedTarget, ...movedNeighbors],
      addedBreakouts: assignedBreakouts,
    });
    const nextModified = new Map(state.modifiedById);
    nextModified.set(movedTarget.id, movedTarget);
    for (const m of movedNeighbors) nextModified.set(m.id, m);
    const nextShoved = new Set(state.shovedIds);
    nextShoved.add(rawTr.id);

    let nextState = {
      rawDoc: nextRaw,
      resolved: resolveQuick(nextRaw),
      modifiedById: nextModified,
      addedBreakouts: [...state.addedBreakouts, ...assignedBreakouts],
      shovedIds: nextShoved,
    };

    if (cascadeIds.size === 0) return nextState;

    const nextLocked = new Set(lockedIds);
    nextLocked.add(rawTr.id);
    for (const n of neighbors) nextLocked.add(n.raw.id);

    let cascadeOk = true;
    for (const cid of cascadeIds) {
      const sub = tryShoveRecursive(
        nextState,
        cid,
        candGroup,
        rawTr.net,
        nextLocked,
        depth + 1,
        maxDepth,
        allocId,
      );
      if (!sub) {
        cascadeOk = false;
        break;
      }
      nextState = sub;
    }
    if (cascadeOk) return nextState;
  }

  return null;
}

function verifyUpdatedDocClean(rawDoc, verifyIds) {
  const doc = resolveQuick(rawDoc);
  const byNetLayer = new Map();
  for (const tr of doc.tracks) {
    if (!verifyIds.has(tr.id)) continue;
    const k = `${tr.net}|${tr.layer}`;
    if (!byNetLayer.has(k)) byNetLayer.set(k, { net: tr.net, layer: tr.layer, list: [] });
    byNetLayer.get(k).list.push(tr);
  }
  for (const { net, layer, list } of byNetLayer.values()) {
    const obs = buildLayerObstacles(doc, net, layer);
    obs.rules = { ...obs.rules, edgeClearanceMm: obs.rules.edgeClearanceMm + CLR_SAFETY };
    for (const o of obs.pads) o.reqClr += CLR_SAFETY;
    for (const o of obs.tracks) o.reqClr += CLR_SAFETY;
    for (const o of obs.vias) o.reqClr += CLR_SAFETY;
    for (const o of obs.zones) o.reqClr += CLR_SAFETY;
    for (const o of obs.cutouts) o.reqClr += CLR_SAFETY;
    if (checkTracksClearance(list, obs, true).length > 0) return false;
  }
  return true;
}

/**
 * Push-and-shove solver for one leg (`start -> end`).
 * If shoving movable foreign tracks succeeds with zero clearance violations, returns `modeUsed: "shove"`.
 * Otherwise automatically falls back to `solveRouteLeg` walk-around (`modeUsed: "walk"` or `"blocked"`).
 */
export function solvePushAndShoveLeg(
  doc,
  start,
  end,
  { width, posture = 0, cornerMode = "45", maxCascadeDepth = MAX_CASCADE_DEPTH },
  obs,
) {
  if (distPt(start, end) < MIN_SEG_LEN) {
    return {
      tracks: [],
      valid: true,
      violations: [],
      walked: false,
      shoved: false,
      modeUsed: "direct",
      modifiedTracks: [],
      addedBreakouts: [],
      shovedTrackIds: [],
    };
  }

  const primary = polylineToTrackSegs(buildOctilinear(start, end, posture), {
    net: obs.net,
    layer: obs.layer,
    width,
    cornerMode,
  });
  const vPrimary = checkTracksClearance(primary, obs, false);
  if (vPrimary.length === 0) {
    return {
      tracks: primary,
      valid: true,
      violations: [],
      walked: false,
      shoved: false,
      modeUsed: "direct",
      modifiedTracks: [],
      addedBreakouts: [],
      shovedTrackIds: [],
    };
  }

  // Check if endpoints are clear of fixed obstacles and ALL blockers on primary are movable tracks
  const halfW = 0.5 * width;
  const endsClear =
    checkSegmentClearance(start, start, halfW, obs, true).length === 0 &&
    checkSegmentClearance(end, end, halfW, obs, true).length === 0;
  const allMovable =
    endsClear &&
    vPrimary.length > 0 &&
    vPrimary.every((v) => v.obstacle?.kind === "track" && !v.obstacle.ref.arcMid);

  if (allMovable && doc?.raw) {
    const blockingSet = new Set(vPrimary.map((v) => v.obstacle.ref.id));
    const blockingList = [...blockingSet].sort((aId, bId) => {
      const score = (tid) => {
        const tr = doc.tracks.find((t) => t.id === tid);
        if (!tr) return [3, 0];
        const ign = new Set([tr.id]);
        const pins =
          (endpointPinned(doc, tr, tr.a, ign) ? 1 : 0) +
          (endpointPinned(doc, tr, tr.b, ign) ? 1 : 0);
        return [pins, -distPt(tr.a, tr.b)];
      };
      const sa = score(aId);
      const sb = score(bId);
      return sa[0] !== sb[0] ? sa[0] - sb[0] : sa[1] - sb[1];
    });

    const allocId = idAllocator(doc.raw);
    let state = {
      rawDoc: doc.raw,
      resolved: doc,
      modifiedById: new Map(),
      addedBreakouts: [],
      shovedIds: new Set(),
    };
    const locked = new Set();
    let ok = true;

    for (const tid of blockingList) {
      const curTr = (state.rawDoc.tracks || []).find((t) => t.id === tid);
      if (!curTr) continue;
      const req = pairClr(state.resolved, obs.net, curTr.net) + CLR_SAFETY;
      if (tracksClearEachOther([curTr], primary, req)) continue;
      const nextSt = tryShoveRecursive(
        state,
        tid,
        primary,
        obs.net,
        locked,
        0,
        maxCascadeDepth,
        allocId,
      );
      if (!nextSt) {
        ok = false;
        break;
      }
      state = nextSt;
    }

    if (ok && state.shovedIds.size > 0) {
      const tempNew = primary.map((s) => ({
        id: allocId("trk"),
        net: s.net,
        layer: s.layer,
        width: s.width,
        a: s.a,
        b: s.b,
        ...(s.arc_mid ? { arc_mid: s.arc_mid } : {}),
      }));
      const candRaw = applyAdvRouteDelta(state.rawDoc, { newTracks: tempNew });
      const verifyIds = new Set([
        ...tempNew.map((t) => t.id),
        ...state.modifiedById.keys(),
        ...state.addedBreakouts.map((b) => b.id),
      ]);
      if (verifyUpdatedDocClean(candRaw, verifyIds)) {
        return {
          tracks: primary,
          valid: true,
          violations: [],
          walked: false,
          shoved: true,
          modeUsed: "shove",
          modifiedTracks: [...state.modifiedById.values()],
          addedBreakouts: state.addedBreakouts,
          shovedTrackIds: [...state.shovedIds],
        };
      }
    }
  }

  // Fallback to walk-around when shove fails or obstacle is fixed
  const walk = solveRouteLeg(start, end, { width, posture, cornerMode, drcMode: "walk" }, obs);
  return {
    ...walk,
    shoved: false,
    modeUsed: walk.valid ? "walk" : "blocked",
    modifiedTracks: [],
    addedBreakouts: [],
    shovedTrackIds: [],
  };
}

// ---------------------------------------------------------------------------
// 2. Differential Pair Recognition, Geometry, Skew & Interactive Tool (`D`)
// ---------------------------------------------------------------------------

function parseDiffSuffix(netName) {
  const t = String(netName || "").trim();
  if (t.length < 2) return null;
  const up = t.toUpperCase();
  const pairs = [
    ["_POS", "_NEG"],
    ["_DP", "_DN"],
    ["_P", "_N"],
    ["+", "-"],
  ];
  for (const [pos, neg] of pairs) {
    if (up.endsWith(pos) && t.length > pos.length) {
      return { base: t.slice(0, t.length - pos.length), isPos: true };
    }
    if (up.endsWith(neg) && t.length > neg.length) {
      return { base: t.slice(0, t.length - neg.length), isPos: false };
    }
  }
  return null;
}

/** Detect differential pair mate of `netName` in `doc`. Returns `{ netP, netN, baseName, widthMm, gapMm, clearanceMm, className }` or `null`. */
export function detectDiffPairMate(doc, netName) {
  const parsed = parseDiffSuffix(netName);
  if (!parsed || !doc) return null;
  const clean = String(netName || "").trim();
  const nets = doc.nets || [];
  const self = nets.find((n) => n.name.toLowerCase() === clean.toLowerCase());
  const selfName = self ? self.name : clean;
  const mate = nets.find((n) => {
    if (n.name.toLowerCase() === selfName.toLowerCase()) return false;
    const p2 = parseDiffSuffix(n.name);
    return p2 && p2.base.toLowerCase() === parsed.base.toLowerCase() && p2.isPos !== parsed.isPos;
  });
  if (!mate) return null;

  const netP = parsed.isPos ? selfName : mate.name;
  const netN = parsed.isPos ? mate.name : selfName;
  const rp = doc.rulesForNet(netP);
  const rn = doc.rulesForNet(netN);
  const clearanceMm = Math.max(rp.clearanceMm, rn.clearanceMm);
  const widthMm = Math.max(rp.traceWidthMm, rn.traceWidthMm);
  const gapMm = Math.max(clearanceMm, rp.diffPairGapMm ?? rn.diffPairGapMm ?? Math.max(clearanceMm, 0.2));
  return {
    netP,
    netN,
    baseName: parsed.base,
    className: rp.className,
    widthMm,
    gapMm,
    clearanceMm,
  };
}

/** Total routed copper length `[mm]` of `netName` in `doc`. */
export function netTotalLengthMm(doc, netName) {
  const target = String(netName || "").trim().toLowerCase();
  if (!target || !doc) return 0;
  let sum = 0;
  for (const t of doc.tracks || []) {
    if (String(t.net || "").trim().toLowerCase() === target) sum += trackLen(t);
  }
  return r6(sum);
}

/** Compute live or committed differential pair length difference & skew status. */
export function diffPairSkew(doc, netP, netN, extraP = [], extraN = [], toleranceMm = 0.15) {
  const lenPMm = r6(netTotalLengthMm(doc, netP) + extraP.reduce((s, t) => s + trackLen(t), 0));
  const lenNMm = r6(netTotalLengthMm(doc, netN) + extraN.reduce((s, t) => s + trackLen(t), 0));
  const deltaMm = r6(lenPMm - lenNMm);
  const absDeltaMm = Math.abs(deltaMm);
  return {
    netP,
    netN,
    lenPMm,
    lenNMm,
    deltaMm,
    absDeltaMm,
    toleranceMm,
    withinTol: absDeltaMm <= toleranceMm + 1e-6,
    shorterNet: absDeltaMm <= 1e-6 ? null : lenPMm < lenNMm ? netP : netN,
  };
}

/** Compute exact mitered parallel offset polylines at `±halfPitch` around `centerline`. */
export function buildParallelPolylines(centerline, halfPitch) {
  const pts = cleanPolyline(centerline);
  if (pts.length < 2) return null;
  const normals = [];
  for (let i = 1; i < pts.length; i++) {
    const dx = pts[i][0] - pts[i - 1][0];
    const dy = pts[i][1] - pts[i - 1][1];
    const l = Math.hypot(dx, dy);
    if (l < MIN_SEG_LEN) return null;
    normals.push([-dy / l, dx / l]);
  }
  const plus = [];
  const minus = [];
  for (let i = 0; i < pts.length; i++) {
    const p = pts[i];
    let mx;
    let my;
    if (i === 0) {
      mx = normals[0][0] * halfPitch;
      my = normals[0][1] * halfPitch;
    } else if (i === pts.length - 1) {
      const n = normals[normals.length - 1];
      mx = n[0] * halfPitch;
      my = n[1] * halfPitch;
    } else {
      const n0 = normals[i - 1];
      const n1 = normals[i];
      const denom = 1 + n0[0] * n1[0] + n0[1] * n1[1];
      if (denom < 0.25) {
        const bx = n0[0] + n1[0];
        const by = n0[1] + n1[1];
        const bl = Math.hypot(bx, by) || 1;
        mx = (bx / bl) * halfPitch * 1.4;
        my = (by / bl) * halfPitch * 1.4;
      } else {
        const sc = halfPitch / denom;
        mx = (n0[0] + n1[0]) * sc;
        my = (n0[1] + n1[1]) * sc;
      }
    }
    plus.push([r6(p[0] + mx), r6(p[1] + my)]);
    minus.push([r6(p[0] - mx), r6(p[1] - my)]);
  }
  return { plus: cleanPolyline(plus), minus: cleanPolyline(minus) };
}

/** Measure minimum edge-to-edge gap `[mm]` between P and N track arrays on the same layer. */
export function measurePairMinGap(tracksP, tracksN) {
  let minGap = Infinity;
  for (const tp of tracksP) {
    const pp = trackPts(tp);
    for (const tn of tracksN) {
      if (tp.layer !== tn.layer) continue;
      const pn = trackPts(tn);
      for (let i = 1; i < pp.length; i++) {
        for (let j = 1; j < pn.length; j++) {
          const g = distSegSeg(pp[i - 1], pp[i], pn[j - 1], pn[j]).dist - 0.5 * tp.width - 0.5 * tn.width;
          if (g < minGap) minGap = g;
        }
      }
    }
  }
  return Number.isFinite(minGap) ? r6(minGap) : 0;
}

function materializeDiffPair(centerline, startP, startN, endP, endN, { netP, netN, layer, width, gap, cornerMode }) {
  const halfPitch = 0.5 * (width + gap);
  const par = buildParallelPolylines(centerline, halfPitch);
  if (!par || !par.plus.length || !par.minus.length) return null;

  const { plus, minus } = par;
  const costDirect =
    distPt(startP, plus[0]) +
    distPt(startN, minus[0]) +
    distPt(endP, plus[plus.length - 1]) +
    distPt(endN, minus[minus.length - 1]);
  const costSwap =
    distPt(startP, minus[0]) +
    distPt(startN, plus[0]) +
    distPt(endP, minus[minus.length - 1]) +
    distPt(endN, plus[plus.length - 1]);

  const [trP, trN] = costDirect <= costSwap ? [plus, minus] : [minus, plus];
  const polyP = [];
  if (distPt(startP, trP[0]) >= MIN_SEG_LEN) polyP.push(startP);
  polyP.push(...trP);
  if (distPt(trP[trP.length - 1], endP) >= MIN_SEG_LEN) polyP.push(endP);

  const polyN = [];
  if (distPt(startN, trN[0]) >= MIN_SEG_LEN) polyN.push(startN);
  polyN.push(...trN);
  if (distPt(trN[trN.length - 1], endN) >= MIN_SEG_LEN) polyN.push(endN);

  const tracksP = polylineToTrackSegs(polyP, { net: netP, layer, width, cornerMode });
  const tracksN = polylineToTrackSegs(polyN, { net: netN, layer, width, cornerMode });
  if (!tracksP.length || !tracksN.length) return null;
  return { tracksP, tracksN };
}

function checkDiffPairViolations(doc, tracksP, tracksN, { netP, netN, layer, minPairClr }) {
  const obsP = buildLayerObstacles(doc, netP, layer);
  const obsN = buildLayerObstacles(doc, netN, layer);
  const vP = checkTracksClearance(tracksP, obsP, false);
  const vN = checkTracksClearance(tracksN, obsN, false);
  const all = [...vP, ...vN];

  // Check P against N directly (enforcing minPairClr)
  const gap = measurePairMinGap(tracksP, tracksN);
  if (gap < minPairClr - CLR_EPS) {
    all.push({
      kind: gap <= 0 ? "short" : "track",
      x: tracksP[0].a[0],
      y: tracksP[0].a[1],
      obsX: tracksN[0].a[0],
      obsY: tracksN[0].a[1],
      measuredMm: Math.max(0, gap),
      requiredMm: minPairClr,
      otherNet: netN,
      obstacle: null,
    });
  }
  return all;
}

/** Solve one coupled differential pair leg from `(startP, startN)` to `(endP, endN)`. */
export function solveDiffPairLeg(
  doc,
  startP,
  startN,
  endP,
  endN,
  { netP, netN, layer, width, gap, posture = 0, cornerMode = "45", drcMode = "shove" },
) {
  const rp = doc.rulesForNet(netP);
  const rn = doc.rulesForNet(netN);
  const minPairClr = Math.max(rp.clearanceMm, rn.clearanceMm);
  const startMid = [0.5 * (startP[0] + startN[0]), 0.5 * (startP[1] + startN[1])];
  const endMid = [0.5 * (endP[0] + endN[0]), 0.5 * (endP[1] + endN[1])];
  const travel = [endMid[0] - startMid[0], endMid[1] - startMid[1]];
  const tLen = Math.hypot(travel[0], travel[1]);
  if (tLen < MIN_SEG_LEN) {
    return {
      tracksP: [],
      tracksN: [],
      valid: true,
      violations: [],
      walked: false,
      shoved: false,
      modeUsed: "direct",
      modifiedTracks: [],
      addedBreakouts: [],
      shovedTrackIds: [],
      achievedMinGapMm: gap,
    };
  }

  const pitch = width + gap;
  const leadA = tLen > 2.0 ? clamp(Math.abs(distPt(startP, startN) - pitch) * 0.6, 0, Math.min(1.5, tLen * 0.2)) : 0;
  const leadB = tLen > 2.0 ? clamp(Math.abs(distPt(endP, endN) - pitch) * 0.6, 0, Math.min(1.5, tLen * 0.2)) : 0;
  const ux = travel[0] / tLen;
  const uy = travel[1] / tLen;
  const trunkA = [r6(startMid[0] + ux * leadA), r6(startMid[1] + uy * leadA)];
  const trunkB = [r6(endMid[0] - ux * leadB), r6(endMid[1] - uy * leadB)];

  let primaryPair = null;
  let primaryVios = [];
  for (let idx = 0; idx < 2; idx++) {
    const p = idx === 0 ? posture : 1 - posture;
    const mat = materializeDiffPair(buildOctilinear(trunkA, trunkB, p), startP, startN, endP, endN, {
      netP,
      netN,
      layer,
      width,
      gap,
      cornerMode,
    });
    if (!mat) continue;
    const vios = checkDiffPairViolations(doc, mat.tracksP, mat.tracksN, { netP, netN, layer, minPairClr });
    if (drcMode === "free" && idx === 0) {
      return {
        ...mat,
        valid: true,
        violations: vios,
        walked: false,
        shoved: false,
        modeUsed: "direct",
        modifiedTracks: [],
        addedBreakouts: [],
        shovedTrackIds: [],
        achievedMinGapMm: measurePairMinGap(mat.tracksP, mat.tracksN),
      };
    }
    if (vios.length === 0) {
      return {
        ...mat,
        valid: true,
        violations: [],
        walked: idx > 0,
        shoved: false,
        modeUsed: idx === 0 ? "direct" : "walk",
        modifiedTracks: [],
        addedBreakouts: [],
        shovedTrackIds: [],
        achievedMinGapMm: measurePairMinGap(mat.tracksP, mat.tracksN),
      };
    }
    if (idx === 0) {
      primaryPair = mat;
      primaryVios = vios;
    }
  }

  // Stage 2: Push-and-shove foreign movable tracks out of the coupled pair corridor
  if (
    drcMode === "shove" &&
    primaryPair &&
    primaryVios.length > 0 &&
    primaryVios.every((v) => v.obstacle?.kind === "track" && !v.obstacle.ref.arcMid)
  ) {
    const blockingIds = [...new Set(primaryVios.map((v) => v.obstacle.ref.id))];
    const allocId = idAllocator(doc.raw);
    const combined = [...primaryPair.tracksP, ...primaryPair.tracksN];
    let state = {
      rawDoc: doc.raw,
      resolved: doc,
      modifiedById: new Map(),
      addedBreakouts: [],
      shovedIds: new Set(),
    };
    const locked = new Set();
    let ok = true;
    for (const tid of blockingIds) {
      const curTr = (state.rawDoc.tracks || []).find((t) => t.id === tid);
      if (!curTr) continue;
      const req = Math.max(pairClr(state.resolved, netP, curTr.net), pairClr(state.resolved, netN, curTr.net)) + CLR_SAFETY;
      if (tracksClearEachOther([curTr], combined, req)) continue;
      const st = tryShoveRecursive(state, tid, combined, netP, locked, 0, MAX_CASCADE_DEPTH, allocId);
      if (!st) {
        ok = false;
        break;
      }
      state = st;
    }
    if (ok && state.shovedIds.size > 0) {
      const vAfter = checkDiffPairViolations(state.resolved, primaryPair.tracksP, primaryPair.tracksN, {
        netP,
        netN,
        layer,
        minPairClr,
      });
      const tempNew = combined.map((s) => ({
        id: allocId("trk"),
        net: s.net,
        layer: s.layer,
        width: s.width,
        a: s.a,
        b: s.b,
        ...(s.arc_mid ? { arc_mid: s.arc_mid } : {}),
      }));
      const candRaw = applyAdvRouteDelta(state.rawDoc, { newTracks: tempNew });
      const verifyIds = new Set([
        ...tempNew.map((t) => t.id),
        ...state.modifiedById.keys(),
        ...state.addedBreakouts.map((b) => b.id),
      ]);
      if (vAfter.length === 0 && verifyUpdatedDocClean(candRaw, verifyIds)) {
        return {
          ...primaryPair,
          valid: true,
          violations: [],
          walked: false,
          shoved: true,
          modeUsed: "shove",
          modifiedTracks: [...state.modifiedById.values()],
          addedBreakouts: state.addedBreakouts,
          shovedTrackIds: [...state.shovedIds],
          achievedMinGapMm: measurePairMinGap(primaryPair.tracksP, primaryPair.tracksN),
        };
      }
    }
  }

  // Stage 3: Fallback to coupled-corridor walk-around (corridor width = 2*width + gap)
  const corridorW = 2 * width + gap;
  const obsCorridor = buildLayerObstacles(doc, netP, layer);
  obsCorridor.pads = obsCorridor.pads.filter((p) => p.ref.net !== netN);
  obsCorridor.tracks = obsCorridor.tracks.filter((t) => t.ref.net !== netN);
  obsCorridor.vias = obsCorridor.vias.filter((v) => v.ref.net !== netN);

  const walkRes = solveRouteLeg(
    trunkA,
    trunkB,
    { width: corridorW, posture, cornerMode: "45", drcMode: "walk" },
    obsCorridor,
  );
  if (walkRes.valid && walkRes.tracks.length) {
    const cl = [walkRes.tracks[0].a];
    for (const seg of walkRes.tracks) cl.push(seg.b);
    const mat = materializeDiffPair(cl, startP, startN, endP, endN, {
      netP,
      netN,
      layer,
      width,
      gap,
      cornerMode,
    });
    if (mat) {
      const vios = checkDiffPairViolations(doc, mat.tracksP, mat.tracksN, { netP, netN, layer, minPairClr });
      if (vios.length === 0) {
        return {
          ...mat,
          valid: true,
          violations: [],
          walked: true,
          shoved: false,
          modeUsed: "walk",
          modifiedTracks: [],
          addedBreakouts: [],
          shovedTrackIds: [],
          achievedMinGapMm: measurePairMinGap(mat.tracksP, mat.tracksN),
        };
      }
    }
  }

  return {
    tracksP: primaryPair?.tracksP || [],
    tracksN: primaryPair?.tracksN || [],
    valid: false,
    violations: primaryVios,
    walked: false,
    shoved: false,
    modeUsed: "blocked",
    modifiedTracks: [],
    addedBreakouts: [],
    shovedTrackIds: [],
    achievedMinGapMm: primaryPair ? measurePairMinGap(primaryPair.tracksP, primaryPair.tracksN) : 0,
  };
}

/** Interactive Differential Pair Router (`D`). */
export class PcbDiffPairTool {
  constructor(doc, view, ui, router) {
    this.doc = doc;
    this.view = view;
    this.ui = ui;
    this.router = router;

    this.gapOverrideMm = null;
    this.skewToleranceMm = 0.15;
    this.active = null;
    this.hoverInfo = null; // { snap, pair }
  }

  get isRouting() {
    return Boolean(this.active);
  }

  reset() {
    this.active = null;
    this.hoverInfo = null;
    this.gapOverrideMm = null;
  }

  currentGapMm() {
    if (this.active) return this.active.gap;
    if (this.gapOverrideMm !== null) return this.gapOverrideMm;
    return this.hoverInfo?.pair?.gapMm ?? Math.max(this.doc?.rules?.minClearanceMm || 0.15, 0.2);
  }

  stepGap(deltaMm) {
    const minClr = this.active
      ? Math.max(this.doc.rulesForNet(this.active.netP).clearanceMm, this.doc.rulesForNet(this.active.netN).clearanceMm)
      : this.doc?.rules?.minClearanceMm || 0.15;
    const next = r6(clamp(this.currentGapMm() + deltaMm, minClr, 5.0));
    this.gapOverrideMm = next;
    if (this.active) {
      this.active.gap = next;
      this._recomputePreview();
    } else {
      this.refreshHud();
    }
    this.ui.onRouteState?.();
  }

  _findNearestMatePad(refPt, mateNet, layer) {
    let best = null;
    let bestD = Infinity;
    for (const p of this.doc.pads) {
      if (p.net !== mateNet) continue;
      if (!p.layers.includes(layer)) continue;
      const d = distPt(refPt, [p.x, p.y]);
      if (d < bestD) {
        bestD = d;
        best = p;
      }
    }
    return best;
  }

  startAt(world) {
    if (!this.doc?.raw) return false;
    const activeCu = isCopperLayer(this.view.activeLayer)
      ? this.view.activeLayer
      : this.doc.copperLayers[0] || "F.Cu";
    const snap = this.router.snapPoint(world, { layer: activeCu, routing: false });
    const layer = isCopperLayer(snap.layer) ? snap.layer : activeCu;
    const pair = snap.net ? detectDiffPairMate(this.doc, snap.net) : null;
    if (!pair) {
      this.ui.message(pcbT("msgDiffPairNeedPair"));
      return false;
    }

    const isP = snap.net.toLowerCase() === pair.netP.toLowerCase();
    const mateNet = isP ? pair.netN : pair.netP;
    const matePad = this._findNearestMatePad(snap.pt, mateNet, layer);
    if (!matePad) {
      this.ui.message(pcbT("msgDiffPairNoMatePad", { mate: mateNet, layer }));
      return false;
    }

    const startP = isP ? snap.pt : [r6(matePad.x), r6(matePad.y)];
    const startN = isP ? [r6(matePad.x), r6(matePad.y)] : snap.pt;
    const width =
      this.router.widthOverrideMm !== null
        ? Math.max(this.doc.rules.minTraceWidthMm, this.router.widthOverrideMm)
        : pair.widthMm;
    const gap = Math.max(pair.clearanceMm, this.gapOverrideMm ?? pair.gapMm);

    if (layer !== this.view.activeLayer) this.view.setActiveLayer(layer);
    this.active = {
      netP: pair.netP,
      netN: pair.netN,
      baseName: pair.baseName,
      className: pair.className,
      layer,
      width,
      gap,
      startP,
      startN,
      headP: startP,
      headN: startN,
      targetP: startP,
      targetN: startN,
      snappedTarget: false,
      steps: [], // { tracksP, tracksN, viaP, viaN, modifiedTracks, addedBreakouts, prevHeadP, prevHeadN, prevLayer }
      preview: {
        tracksP: [],
        tracksN: [],
        valid: true,
        violations: [],
        walked: false,
        shoved: false,
        modeUsed: "direct",
        modifiedTracks: [],
        addedBreakouts: [],
        shovedTrackIds: [],
        achievedMinGapMm: gap,
      },
    };
    this.router.impedance.lookup(this.doc, layer, width);
    this.refreshHud();
    this.ui.onRouteState?.();
    this.view.requestRender();
    return true;
  }

  _workingDoc() {
    if (!this.active || !this.active.steps.length) return this.doc;
    let raw = this.doc.raw;
    const allocId = idAllocator(raw);
    for (const st of this.active.steps) {
      const addT = [...st.tracksP, ...st.tracksN].map((s) => ({
        id: allocId("trk"),
        net: s.net,
        layer: s.layer,
        width: s.width,
        a: s.a,
        b: s.b,
        ...(s.arc_mid ? { arc_mid: s.arc_mid } : {}),
      }));
      const addV = [st.viaP, st.viaN].filter(Boolean).map((v) => ({ ...v, id: allocId("via") }));
      const addBreakouts = (st.addedBreakouts || []).map((b) => ({ ...b, id: allocId("trk") }));
      raw = applyAdvRouteDelta(raw, {
        newTracks: addT,
        newVias: addV,
        modifiedTracks: st.modifiedTracks || [],
        addedBreakouts: addBreakouts,
      });
    }
    return resolveQuick(raw);
  }

  pointerMove(world) {
    if (!this.doc?.raw) return;
    if (!this.active) {
      const cu = isCopperLayer(this.view.activeLayer)
        ? this.view.activeLayer
        : this.doc.copperLayers[0] || "F.Cu";
      const snap = this.router.snapPoint(world, { layer: cu, routing: false });
      const pair = snap.net ? detectDiffPairMate(this.doc, snap.net) : null;
      this.hoverInfo = { snap, pair };
      this.refreshHud();
      this.view.requestRender();
      return;
    }

    const a = this.active;
    // Check if cursor snaps to a target pad of either netP or netN on a.layer (distinct from start)
    const tol = Math.max(0.5, 14 / this.view.cam.pxPerMm);
    let hitPad = null;
    for (const p of this.doc.pads) {
      if ((p.net !== a.netP && p.net !== a.netN) || !p.layers.includes(a.layer)) continue;
      if (distPt([p.x, p.y], a.startP) <= TOUCH_TOL || distPt([p.x, p.y], a.startN) <= TOUCH_TOL) continue;
      if (padContains(p, world[0], world[1], 0.15) || distPt(world, [p.x, p.y]) <= tol) {
        hitPad = p;
        break;
      }
    }

    if (hitPad) {
      const mateNet = hitPad.net === a.netP ? a.netN : a.netP;
      const matePad = this._findNearestMatePad([hitPad.x, hitPad.y], mateNet, a.layer);
      if (matePad) {
        a.targetP = hitPad.net === a.netP ? [r6(hitPad.x), r6(hitPad.y)] : [r6(matePad.x), r6(matePad.y)];
        a.targetN = hitPad.net === a.netN ? [r6(hitPad.x), r6(hitPad.y)] : [r6(matePad.x), r6(matePad.y)];
        a.snappedTarget = true;
        this._recomputePreview();
        return;
      }
    }

    // Otherwise place coupled endpoints perpendicular to travel direction centered at snapped cursor
    const mid = [r6(this.view.snapCoord(world[0])), r6(this.view.snapCoord(world[1]))];
    const hMid = [0.5 * (a.headP[0] + a.headN[0]), 0.5 * (a.headP[1] + a.headN[1])];
    const dx = mid[0] - hMid[0];
    const dy = mid[1] - hMid[1];
    const l = Math.hypot(dx, dy);
    const halfPitch = 0.5 * (a.width + a.gap);
    let nx = 0;
    let ny = 1;
    if (l > MIN_SEG_LEN) {
      nx = -dy / l;
      ny = dx / l;
    }
    const signP = (a.headP[0] - hMid[0]) * nx + (a.headP[1] - hMid[1]) * ny >= 0 ? 1 : -1;
    a.targetP = [r6(mid[0] + nx * signP * halfPitch), r6(mid[1] + ny * signP * halfPitch)];
    a.targetN = [r6(mid[0] - nx * signP * halfPitch), r6(mid[1] - ny * signP * halfPitch)];
    a.snappedTarget = false;
    this._recomputePreview();
  }

  _recomputePreview() {
    const a = this.active;
    if (!a) {
      this.refreshHud();
      this.view.requestRender();
      return;
    }
    const wdoc = this._workingDoc();
    a.preview = solveDiffPairLeg(wdoc, a.headP, a.headN, a.targetP, a.targetN, {
      netP: a.netP,
      netN: a.netN,
      layer: a.layer,
      width: a.width,
      gap: a.gap,
      posture: this.router.posture,
      cornerMode: this.router.cornerMode,
      drcMode: this.router.drcMode,
    });
    this.refreshHud();
    this.view.requestRender();
  }

  click(world) {
    if (!this.active) {
      this.startAt(world);
      return;
    }
    this.pointerMove(world);
    const a = this.active;
    const prev = a.preview;
    if (this.router.drcMode !== "free" && !prev.valid) {
      const v = prev.violations[0];
      this.ui.message(
        v
          ? pcbT("msgRouteBlocked", {
              other: v.otherNet,
              meas: v.measuredMm.toFixed(2),
              req: v.requiredMm.toFixed(2),
            })
          : pcbT("msgRouteBlockedGeneric"),
      );
      return;
    }
    if (prev.tracksP.length || prev.tracksN.length) {
      a.steps.push({
        tracksP: prev.tracksP,
        tracksN: prev.tracksN,
        viaP: null,
        viaN: null,
        modifiedTracks: prev.modifiedTracks || [],
        addedBreakouts: prev.addedBreakouts || [],
        prevHeadP: a.headP,
        prevHeadN: a.headN,
        prevLayer: a.layer,
      });
      a.headP = a.targetP;
      a.headN = a.targetN;
      a.preview = {
        tracksP: [],
        tracksN: [],
        valid: true,
        violations: [],
        walked: false,
        shoved: false,
        modeUsed: "direct",
        modifiedTracks: [],
        addedBreakouts: [],
        shovedTrackIds: [],
        achievedMinGapMm: a.gap,
      };
    }
    if (a.snappedTarget && a.steps.length > 0) {
      this.finish();
      return;
    }
    this.refreshHud();
    this.ui.onRouteState?.();
    this.view.requestRender();
  }

  doubleClick() {
    if (this.active) this.finish();
  }

  /** `V`: place a symmetric clearance-safe via pair and switch copper layer. */
  placeViaPairAndSwitchLayer() {
    if (!this.doc?.raw) return false;
    const cu = this.doc.copperLayers;
    if (cu.length < 2) {
      this.ui.message(pcbT("msgSingleCopper"));
      return false;
    }
    if (!this.active) {
      this.view.cycleCopperLayer(1);
      this.refreshHud();
      return true;
    }
    const a = this.active;
    const hasLeg = a.preview.tracksP.length > 0 || a.preview.tracksN.length > 0;
    if (hasLeg && this.router.drcMode !== "free" && !a.preview.valid) {
      this.ui.message(pcbT("msgRouteBlockedGeneric"));
      return false;
    }
    const hp = hasLeg ? a.targetP : a.headP;
    const hn = hasLeg ? a.targetN : a.headN;
    const prevMid = [0.5 * (a.headP[0] + a.headN[0]), 0.5 * (a.headP[1] + a.headN[1])];
    const curMid = [0.5 * (hp[0] + hn[0]), 0.5 * (hp[1] + hn[1])];
    const dx = curMid[0] - prevMid[0];
    const dy = curMid[1] - prevMid[1];
    const l = Math.hypot(dx, dy);
    const [ux, uy] = l > MIN_SEG_LEN ? [dx / l, dy / l] : [1, 0];
    const [nx, ny] = [-uy, ux];

    const rp = this.doc.rulesForNet(a.netP);
    const rn = this.doc.rulesForNet(a.netN);
    const viaDia = Math.max(rp.viaDiaMm, rn.viaDiaMm);
    const viaDrill = Math.max(rp.viaDrillMm, rn.viaDrillMm);
    const clr = Math.max(rp.clearanceMm, rn.clearanceMm);
    const sep = Math.max(distPt(hp, hn), viaDia + clr + 0.06);
    const halfSep = 0.5 * sep;
    const signP = (hp[0] - curMid[0]) * nx + (hp[1] - curMid[1]) * ny >= 0 ? 1 : -1;
    const vpPt = [r6(curMid[0] + nx * signP * halfSep), r6(curMid[1] + ny * signP * halfSep)];
    const vnPt = [r6(curMid[0] - nx * signP * halfSep), r6(curMid[1] - ny * signP * halfSep)];

    const curIdx = cu.indexOf(a.layer);
    const nextLayer = cu[(curIdx < 0 ? 0 : curIdx + 1) % cu.length];
    const fromL = rp.allowBlindBuried && rn.allowBlindBuried ? a.layer : cu[0];
    const toL = rp.allowBlindBuried && rn.allowBlindBuried ? nextLayer : cu[cu.length - 1];

    const viaP = { net: a.netP, x: vpPt[0], y: vpPt[1], drill: r6(viaDrill), dia: r6(viaDia), from: fromL, to: toL };
    const viaN = { net: a.netN, x: vnPt[0], y: vnPt[1], drill: r6(viaDrill), dia: r6(viaDia), from: fromL, to: toL };

    const wdoc = this._workingDoc();
    const viosP = checkViaClearance(wdoc, viaP, [], [viaN]);
    const viosN = checkViaClearance(wdoc, viaN, [], [viaP]);
    if (this.router.drcMode !== "free" && (viosP.length || viosN.length)) {
      const v = viosP[0] || viosN[0];
      this.ui.message(
        pcbT("msgViaBlocked", {
          other: v.otherNet,
          meas: v.measuredMm.toFixed(2),
          req: v.requiredMm.toFixed(2),
        }),
      );
      return false;
    }

    const fanP = distPt(hp, vpPt) >= MIN_SEG_LEN
      ? polylineToTrackSegs([hp, vpPt], { net: a.netP, layer: a.layer, width: a.width, cornerMode: "45" })
      : [];
    const fanN = distPt(hn, vnPt) >= MIN_SEG_LEN
      ? polylineToTrackSegs([hn, vnPt], { net: a.netN, layer: a.layer, width: a.width, cornerMode: "45" })
      : [];

    const fanVios = [
      ...checkTracksClearance(fanP, buildLayerObstacles(wdoc, a.netP, a.layer), true),
      ...checkTracksClearance(fanN, buildLayerObstacles(wdoc, a.netN, a.layer), true),
    ];
    if (this.router.drcMode !== "free" && fanVios.length) {
      const v = fanVios[0];
      this.ui.message(
        pcbT("msgRouteBlocked", {
          other: v.otherNet,
          meas: v.measuredMm.toFixed(2),
          req: v.requiredMm.toFixed(2),
        }),
      );
      return false;
    }

    a.steps.push({
      tracksP: [...(hasLeg ? a.preview.tracksP : []), ...fanP],
      tracksN: [...(hasLeg ? a.preview.tracksN : []), ...fanN],
      viaP,
      viaN,
      modifiedTracks: hasLeg ? a.preview.modifiedTracks || [] : [],
      addedBreakouts: hasLeg ? a.preview.addedBreakouts || [] : [],
      prevHeadP: a.headP,
      prevHeadN: a.headN,
      prevLayer: a.layer,
    });
    a.headP = vpPt;
    a.headN = vnPt;
    a.layer = nextLayer;
    this.view.setActiveLayer(nextLayer);
    this.router.impedance.lookup(this.doc, nextLayer, a.width);
    this._recomputePreview();
    this.ui.onRouteState?.();
    return true;
  }

  stepBack() {
    const a = this.active;
    if (!a) return false;
    const last = a.steps.pop();
    if (!last) {
      this.cancel();
      return true;
    }
    a.headP = last.prevHeadP;
    a.headN = last.prevHeadN;
    if (last.prevLayer !== a.layer) {
      a.layer = last.prevLayer;
      this.view.setActiveLayer(a.layer);
    }
    this._recomputePreview();
    this.ui.onRouteState?.();
    return true;
  }

  finish() {
    const a = this.active;
    if (!a) return false;
    const allP = a.steps.flatMap((s) => s.tracksP);
    const allN = a.steps.flatMap((s) => s.tracksN);
    const allVias = a.steps.flatMap((s) => [s.viaP, s.viaN].filter(Boolean));
    if (!allP.length && !allN.length && !allVias.length) {
      this.cancel();
      return false;
    }

    let nextRaw = this.doc.raw;
    const allocId = idAllocator(nextRaw);
    const addedUids = [];
    for (const st of a.steps) {
      const newTracks = [...st.tracksP, ...st.tracksN].map((s) => {
        const id = allocId("trk");
        addedUids.push(`track:${id}`);
        return {
          id,
          net: s.net,
          layer: s.layer,
          width: s.width,
          a: s.a,
          b: s.b,
          ...(s.arc_mid ? { arc_mid: s.arc_mid } : {}),
        };
      });
      const newVias = [st.viaP, st.viaN].filter(Boolean).map((v) => {
        const id = allocId("via");
        addedUids.push(`via:${id}`);
        return { ...v, id };
      });
      const addBreakouts = (st.addedBreakouts || []).map((b) => ({ ...b, id: allocId("trk") }));
      nextRaw = applyAdvRouteDelta(nextRaw, {
        newTracks,
        newVias,
        modifiedTracks: st.modifiedTracks || [],
        addedBreakouts: addBreakouts,
      });
    }

    this.active = null;
    this.doc.commit(pcbT("cmdDiffPair"), nextRaw, addedUids, []);
    this.refreshHud();
    this.ui.onRouteState?.();
    return true;
  }

  cancel() {
    if (!this.active) return false;
    this.active = null;
    this.refreshHud();
    this.ui.onRouteState?.();
    this.view.requestRender();
    return true;
  }

  liveMetrics() {
    const a = this.active;
    if (!a) {
      const pair = this.hoverInfo?.pair || null;
      return {
        routing: false,
        pair,
        gapMm: this.currentGapMm(),
        skew: pair ? diffPairSkew(this.doc, pair.netP, pair.netN, [], [], this.skewToleranceMm) : null,
      };
    }
    const extraP = [...a.steps.flatMap((s) => s.tracksP), ...a.preview.tracksP];
    const extraN = [...a.steps.flatMap((s) => s.tracksN), ...a.preview.tracksN];
    const skew = diffPairSkew(this.doc, a.netP, a.netN, extraP, extraN, this.skewToleranceMm);
    const imp = this.router.impedance.lookup(this.doc, a.layer, a.width);
    const skewPs = imp ? r6(skew.deltaMm * imp.delay_ps_per_mm) : null;
    return {
      routing: true,
      netP: a.netP,
      netN: a.netN,
      layer: a.layer,
      widthMm: a.width,
      gapMm: a.gap,
      achievedMinGapMm: a.preview.achievedMinGapMm,
      skew,
      skewPs,
      modeUsed: a.preview.modeUsed,
      violations: a.preview.violations.length,
    };
  }

  refreshHud(force = false) {
    if (!force && this.view.tool !== "diffpair") return;
    const fmt = (mm) =>
      this.view.unit === "mil" ? `${((mm * 1000) / 25.4).toFixed(1)} mil` : `${mm.toFixed(2)} mm`;
    const m = this.liveMetrics();
    if (!m.routing) {
      const pTxt = m.pair ? `${m.pair.netP}/${m.pair.netN} · ` : "";
      this.ui.setHud(`${pcbT("toolDiffPairShort")} · ${pTxt}${pcbT("dpGapLbl")} ${fmt(m.gapMm)} — ${pcbT("hudDiffPairIdle")}`);
      return;
    }
    const s = m.skew;
    const sign = s.deltaMm >= 0 ? "+" : "";
    const psTxt = m.skewPs !== null ? ` (${sign}${m.skewPs.toFixed(1)} ps)` : "";
    const tag = s.withinTol ? "✓" : "⚠";
    const modeNote =
      m.modeUsed === "shove"
        ? ` · ${pcbT("routeShoved")}`
        : m.modeUsed === "walk"
          ? ` · ${pcbT("routeWalked")}`
          : "";
    this.ui.setHud(
      `${m.netP}/${m.netN} · ${pcbT("dpGapLbl")} ${fmt(m.gapMm)} · P ${fmt(s.lenPMm)} · N ${fmt(s.lenNMm)} · ΔL ${sign}${fmt(s.deltaMm)}${psTxt} ${tag}${modeNote}`,
    );
  }

  draw(ctx) {
    if (this.view.tool !== "diffpair") return;
    const { view } = this;
    if (!this.active) {
      if (this.hoverInfo?.snap && this.hoverInfo.snap.kind !== "grid") {
        this.router._drawSnapRing(ctx, this.hoverInfo.snap.pt, this.hoverInfo.pair ? "#4ade80" : "#38bdf8");
      }
      return;
    }

    const a = this.active;
    const s = view.cam.pxPerMm;
    const [ox, oy] = view.worldToScreen(0, 0);
    const hasErr = a.preview.violations.length > 0;
    const color = EDA_THEME.layers[a.layer]?.color || "#c2524a";

    ctx.save();
    ctx.transform(s, 0, 0, -s, ox, oy);
    ctx.lineCap = "round";
    ctx.lineJoin = "round";

    // Draw shoved foreign tracks at their new displaced positions in cyan highlight
    const shovedMods = [...a.steps.flatMap((st) => st.modifiedTracks || []), ...(a.preview.modifiedTracks || [])];
    const shovedBrk = [...a.steps.flatMap((st) => st.addedBreakouts || []), ...(a.preview.addedBreakouts || [])];
    for (const tr of [...shovedMods, ...shovedBrk]) {
      this.router._strokeTrack(ctx, { ...tr, pts: trackPts(tr) }, "#38bdf8", 0.85);
    }

    for (const st of a.steps) {
      for (const tr of [...st.tracksP, ...st.tracksN]) {
        this.router._strokeTrack(ctx, tr, EDA_THEME.layers[tr.layer]?.color || color, 0.95);
      }
      for (const v of [st.viaP, st.viaN].filter(Boolean)) {
        ctx.fillStyle = EDA_THEME.viaRing;
        ctx.beginPath();
        ctx.arc(v.x, v.y, 0.5 * v.dia, 0, TAU);
        ctx.fill();
        ctx.fillStyle = EDA_THEME.drillHole;
        ctx.beginPath();
        ctx.arc(v.x, v.y, 0.5 * v.drill, 0, TAU);
        ctx.fill();
      }
    }

    for (const tr of [...a.preview.tracksP, ...a.preview.tracksN]) {
      this.router._strokeTrack(
        ctx,
        tr,
        hasErr ? EDA_THEME.violation : color,
        hasErr ? 0.9 : 0.88,
        hasErr ? [3 / s, 2 / s] : null,
      );
    }
    ctx.restore();

    if (hasErr) this.router.drawViolations(ctx, a.preview.violations, []);

    // On-canvas live length / skew badge near cursor
    const m = this.liveMetrics();
    const mid = [0.5 * (a.targetP[0] + a.targetN[0]), 0.5 * (a.targetP[1] + a.targetN[1])];
    const [sx, sy] = view.worldToScreen(mid[0], mid[1]);
    const sign = m.skew.deltaMm >= 0 ? "+" : "";
    const label = `ΔL ${sign}${m.skew.deltaMm.toFixed(2)} mm ${m.skew.withinTol ? "✓" : "!"}`;
    drawCanvasBadge(ctx, view, sx + 14, sy - 18, label, m.skew.withinTol ? "#4ade80" : EDA_THEME.violation);
  }
}

// ---------------------------------------------------------------------------
// 3. Clearance-Aware Serpentine Length Tuning Tool (`E`)
// ---------------------------------------------------------------------------

function meanderBumpPoints(origin, u, n, s0, h, c, wTop, side) {
  const pt = (s, t) => [r6(origin[0] + u[0] * s + n[0] * t * side), r6(origin[1] + u[1] * s + n[1] * t * side)];
  const riser = Math.max(0, h - 2 * c);
  const pts = [pt(s0, 0), pt(s0 + c, c)];
  if (riser > MIN_SEG_LEN) pts.push(pt(s0 + c, h - c));
  pts.push(pt(s0 + 2 * c, h), pt(s0 + 2 * c + wTop, h));
  if (riser > MIN_SEG_LEN) pts.push(pt(s0 + 3 * c + wTop, h - c));
  pts.push(pt(s0 + 3 * c + wTop, c), pt(s0 + 4 * c + wTop, 0));
  return cleanPolyline(pts);
}

function bumpAddedLen(h, c) {
  return Math.max(0, 2 * h - (8 - 4 * SQRT2) * c);
}

function bumpIsClear(bumpPts, halfW, obs, sameNetOthers, selfClr) {
  for (let i = 1; i < bumpPts.length; i++) {
    if (checkSegmentClearance(bumpPts[i - 1], bumpPts[i], halfW, obs, true).length > 0) return false;
    for (const o of sameNetOthers) {
      const sep = halfW + 0.5 * o.width + selfClr;
      for (let j = 1; j < o.pts.length; j++) {
        if (distSegSeg(bumpPts[i - 1], bumpPts[i], o.pts[j - 1], o.pts[j]).dist < sep - CLR_EPS) return false;
      }
    }
  }
  return true;
}

/** Generate a clearance-aware 45°-chamfered serpentine meander for `rawTrack` to approach `targetLengthMm`. */
export function generateLengthTuneMeander(
  doc,
  rawTrack,
  { targetLengthMm, maxAmplitudeMm = 2.0, pitchMm = 0.8, cornerMode = "45", preferredSide = 0 },
) {
  if (!doc || !rawTrack || rawTrack.arc_mid) {
    return { applied: false, replacementTracks: [], bumpCount: 0, addedLengthMm: 0 };
  }
  const origNetLen = rawTrack.net ? netTotalLengthMm(doc, rawTrack.net) : trackLen(rawTrack);
  const needed = targetLengthMm - origNetLen;
  const dx = rawTrack.b[0] - rawTrack.a[0];
  const dy = rawTrack.b[1] - rawTrack.a[1];
  const segLen = Math.hypot(dx, dy);
  if (!Number.isFinite(needed) || needed <= 0.01 || segLen < 0.8) {
    return {
      applied: false,
      trackId: rawTrack.id,
      net: rawTrack.net,
      origNetLenMm: r6(origNetLen),
      targetLengthMm: r6(targetLengthMm),
      achievedNetLenMm: r6(origNetLen),
      addedLengthMm: 0,
      bumpCount: 0,
      replacementTracks: [],
    };
  }

  const u = [dx / segLen, dy / segLen];
  const n = [-u[1], u[0]];
  const rules = doc.rulesForNet(rawTrack.net);
  const halfW = 0.5 * rawTrack.width;
  const selfClr = Math.max(rules.clearanceMm, rawTrack.width) + 0.04;

  const baseC = clamp(rawTrack.width * 1.1, 0.15, 0.4);
  const wTop = Math.max(0.25, Math.max(rawTrack.width + selfClr, pitchMm * 0.5));
  const gapBetween = Math.max(0.15, rawTrack.width + selfClr - 2 * baseC);
  const slotSpan = 4 * baseC + wTop;
  const leadMargin = Math.min(segLen * 0.2, rawTrack.width + rules.clearanceMm + 0.25);

  const obs = buildLayerObstacles(doc, rawTrack.net, rawTrack.layer, { excludeTrackIds: new Set([rawTrack.id]) });
  obs.rules = { ...obs.rules, edgeClearanceMm: obs.rules.edgeClearanceMm + CLR_SAFETY };
  for (const o of obs.pads) o.reqClr += CLR_SAFETY;
  for (const o of obs.tracks) o.reqClr += CLR_SAFETY;
  for (const o of obs.vias) o.reqClr += CLR_SAFETY;
  for (const o of obs.zones) o.reqClr += CLR_SAFETY;
  for (const o of obs.cutouts) o.reqClr += CLR_SAFETY;

  const sameNetOthers = doc.tracks.filter(
    (o) =>
      o.id !== rawTrack.id &&
      o.layer === rawTrack.layer &&
      rawTrack.net &&
      o.net === rawTrack.net &&
      distPt(o.a, rawTrack.a) > TOUCH_TOL &&
      distPt(o.b, rawTrack.a) > TOUCH_TOL &&
      distPt(o.a, rawTrack.b) > TOUCH_TOL &&
      distPt(o.b, rawTrack.b) > TOUCH_TOL,
  );

  // Bumps replace straight copper, so keep them (plus corner-fillet trim) off every spot where a
  // branch, pad, via or fill of the same net joins the segment.
  const keepOut = Math.max(0.42 * Math.max(rawTrack.width * 2.2, 0.65), rawTrack.width);
  const contacts = interiorAttachments(doc, rawTrack).map((c) => c.at);

  const maxAmp = clamp(maxAmplitudeMm, 2 * baseC + 0.05, 12.0);
  const minFullDl = bumpAddedLen(2 * baseC, baseC);

  const poly = [rawTrack.a];
  let s = leadMargin;
  const sLimit = segLen - leadMargin;
  let remaining = needed;
  let bumpCount = 0;
  let altSign = preferredSide < 0 ? -1 : 1;

  while (remaining > 0.008 && s + slotSpan <= sLimit + 1e-6) {
    const hit = Math.max(...contacts.filter((c) => c > s - keepOut && c < s + slotSpan + keepOut));
    if (Number.isFinite(hit)) {
      s = hit + keepOut + 1e-6;
      continue;
    }
    const sides = preferredSide === 0 ? [altSign, -altSign] : [preferredSide > 0 ? 1 : -1, preferredSide > 0 ? -1 : 1];
    let placed = false;

    for (const side of sides) {
      if (remaining < minFullDl) {
        const cSmall = clamp(remaining / (4 * (SQRT2 - 1)), 0.03, baseC);
        const hSmall = 2 * cSmall;
        const pts = meanderBumpPoints(rawTrack.a, u, n, s, hSmall, cSmall, wTop, side);
        if (bumpIsClear(pts, halfW, obs, sameNetOthers, selfClr)) {
          poly.push(...pts);
          remaining = Math.max(0, remaining - bumpAddedLen(hSmall, cSmall));
          bumpCount += 1;
          s += 4 * cSmall + wTop + gapBetween;
          altSign = -side;
          placed = true;
          break;
        }
      } else {
        const hNeeded = (remaining + (8 - 4 * SQRT2) * baseC) * 0.5;
        const hCap = Math.min(hNeeded, maxAmp);
        const minH = 2 * baseC;
        const testMin = meanderBumpPoints(rawTrack.a, u, n, s, minH, baseC, wTop, side);
        if (!bumpIsClear(testMin, halfW, obs, sameNetOthers, selfClr)) continue;

        let bestH = minH;
        let bestPts = testMin;
        const testCap = meanderBumpPoints(rawTrack.a, u, n, s, hCap, baseC, wTop, side);
        if (bumpIsClear(testCap, halfW, obs, sameNetOthers, selfClr)) {
          bestH = hCap;
          bestPts = testCap;
        } else {
          let lo = minH;
          let hi = hCap;
          for (let k = 0; k < 10; k++) {
            const mid = 0.5 * (lo + hi);
            const cand = meanderBumpPoints(rawTrack.a, u, n, s, mid, baseC, wTop, side);
            if (bumpIsClear(cand, halfW, obs, sameNetOthers, selfClr)) {
              lo = mid;
              bestH = mid;
              bestPts = cand;
            } else {
              hi = mid;
            }
          }
        }
        poly.push(...bestPts);
        remaining = Math.max(0, remaining - bumpAddedLen(bestH, baseC));
        bumpCount += 1;
        s += slotSpan + gapBetween;
        altSign = -side;
        placed = true;
        break;
      }
    }
    if (!placed) s += Math.max(0.35, wTop * 0.5);
  }

  if (bumpCount === 0) {
    return {
      applied: false,
      trackId: rawTrack.id,
      net: rawTrack.net,
      origNetLenMm: r6(origNetLen),
      targetLengthMm: r6(targetLengthMm),
      achievedNetLenMm: r6(origNetLen),
      addedLengthMm: 0,
      bumpCount: 0,
      replacementTracks: [],
    };
  }

  poly.push(rawTrack.b);
  let segs = polylineToTrackSegs(poly, {
    net: rawTrack.net,
    layer: rawTrack.layer,
    width: rawTrack.width,
    cornerMode,
  });
  if (!segs.length || checkTracksClearance(segs, obs, true).length > 0) {
    segs = polylineToTrackSegs(poly, {
      net: rawTrack.net,
      layer: rawTrack.layer,
      width: rawTrack.width,
      cornerMode: "45",
    });
  }
  if (!segs.length || checkTracksClearance(segs, obs, true).length > 0) {
    return {
      applied: false,
      trackId: rawTrack.id,
      net: rawTrack.net,
      origNetLenMm: r6(origNetLen),
      targetLengthMm: r6(targetLengthMm),
      achievedNetLenMm: r6(origNetLen),
      addedLengthMm: 0,
      bumpCount: 0,
      replacementTracks: [],
    };
  }

  const newLen = segs.reduce((acc, k) => acc + k.lengthMm, 0);
  const added = Math.max(0, newLen - segLen);
  return {
    applied: true,
    trackId: rawTrack.id,
    net: rawTrack.net,
    origNetLenMm: r6(origNetLen),
    targetLengthMm: r6(targetLengthMm),
    achievedNetLenMm: r6(origNetLen + added),
    addedLengthMm: r6(added),
    bumpCount,
    replacementTracks: segs,
  };
}

/** Interactive Length Tuning Tool (`E`). */
export class PcbLengthTuneTool {
  constructor(doc, view, ui, router) {
    this.doc = doc;
    this.view = view;
    this.ui = ui;
    this.router = router;

    this.targetLengthMm = null; // null => auto-match diff-pair mate or +2.0 mm
    this.maxAmplitudeMm = 2.0;
    this.pitchMm = 0.8;
    this.hoveredTrack = null;
    this.preview = null;
  }

  reset() {
    this.hoveredTrack = null;
    this.preview = null;
  }

  setTargetLengthMm(v) {
    const n = Number(v);
    this.targetLengthMm = Number.isFinite(n) && n > 0 ? r6(n) : null;
    this._recomputePreview();
    this.ui.onRouteState?.();
  }

  stepAmplitude(deltaMm) {
    this.maxAmplitudeMm = r6(clamp(this.maxAmplitudeMm + deltaMm, 0.5, 10.0));
    this._recomputePreview();
    this.ui.onRouteState?.();
  }

  _effectiveTarget(tr) {
    const curLen = tr.net ? netTotalLengthMm(this.doc, tr.net) : tr.lengthMm;
    if (this.targetLengthMm !== null) return this.targetLengthMm;
    const pair = tr.net ? detectDiffPairMate(this.doc, tr.net) : null;
    if (pair) {
      const mateNet = tr.net.toLowerCase() === pair.netP.toLowerCase() ? pair.netN : pair.netP;
      const mateLen = netTotalLengthMm(this.doc, mateNet);
      if (mateLen > curLen + 0.02) return r6(mateLen);
    }
    return r6(curLen + 2.0);
  }

  _findTrackUnder(world) {
    const tol = Math.max(0.35, 10 / this.view.cam.pxPerMm);
    const cands = this.view._spatial.query(world[0], world[1], tol + 1.0);
    let best = null;
    let bestD = Infinity;
    for (const e of cands) {
      if (e.entityType !== "track" || e.arcMid) continue;
      if (!this.view.layers[e.layer]?.visible) continue;
      const d = closestPtOnSeg(world, e.a, e.b).dist;
      const grab = Math.max(0.5 * e.width + 0.15, tol);
      if (d <= grab && d < bestD) {
        bestD = d;
        best = e;
      }
    }
    return best;
  }

  pointerMove(world) {
    if (!this.doc?.raw) return;
    const tr = this._findTrackUnder(world);
    this.hoveredTrack = tr;
    this._recomputePreview();
  }

  _recomputePreview() {
    if (!this.hoveredTrack || !this.doc?.raw) {
      this.preview = null;
      this.refreshHud();
      this.view.requestRender();
      return;
    }
    const rawTr = (this.doc.raw.tracks || []).find((t) => t.id === this.hoveredTrack.id);
    if (!rawTr) {
      this.preview = null;
      this.refreshHud();
      this.view.requestRender();
      return;
    }
    const target = this._effectiveTarget(this.hoveredTrack);
    this.preview = generateLengthTuneMeander(this.doc, rawTr, {
      targetLengthMm: target,
      maxAmplitudeMm: this.maxAmplitudeMm,
      pitchMm: this.pitchMm,
      cornerMode: this.router.cornerMode,
      preferredSide: 0,
    });
    this.refreshHud();
    this.view.requestRender();
  }

  /** Apply length tuning to the track at `world` (or an explicit `trackId`) as one undoable command. */
  click(world) {
    if (!this.doc?.raw) return false;
    this.pointerMove(world);
    return this.applyCurrent();
  }

  applyTrackById(trackId, targetLengthMm = null) {
    if (!this.doc?.raw) return false;
    const tr = this.doc.tracks.find((t) => t.id === trackId);
    if (!tr) return false;
    if (targetLengthMm !== null) this.targetLengthMm = r6(Number(targetLengthMm));
    this.hoveredTrack = tr;
    this._recomputePreview();
    return this.applyCurrent();
  }

  applyCurrent() {
    const prev = this.preview;
    if (!prev || !prev.applied || !prev.replacementTracks.length) {
      this.ui.message(pcbT("msgTuneNoRoom"));
      return false;
    }
    const allocId = idAllocator(this.doc.raw);
    const newTracks = prev.replacementTracks.map((s) => ({
      id: allocId("trk"),
      net: s.net,
      layer: s.layer,
      width: s.width,
      a: s.a,
      b: s.b,
      ...(s.arc_mid ? { arc_mid: s.arc_mid } : {}),
    }));
    const nextRaw = applyAdvRouteDelta(this.doc.raw, {
      newTracks,
      removedTrackIds: [prev.trackId],
    });
    this.hoveredTrack = null;
    this.preview = null;
    this.doc.commit(pcbT("cmdLengthTune"), nextRaw, newTracks.map((t) => `track:${t.id}`), [`track:${prev.trackId}`]);
    this.ui.message(
      pcbT("msgTuneApplied", {
        net: prev.net || prev.trackId,
        len: prev.achievedNetLenMm.toFixed(2),
        added: prev.addedLengthMm.toFixed(2),
      }),
    );
    this.refreshHud();
    this.ui.onRouteState?.();
    return true;
  }

  cancel() {
    if (!this.hoveredTrack && !this.preview) return false;
    this.hoveredTrack = null;
    this.preview = null;
    this.refreshHud();
    this.view.requestRender();
    return true;
  }

  refreshHud(force = false) {
    if (!force && this.view.tool !== "tune") return;
    const fmt = (mm) =>
      this.view.unit === "mil" ? `${((mm * 1000) / 25.4).toFixed(1)} mil` : `${mm.toFixed(2)} mm`;
    if (!this.hoveredTrack || !this.preview) {
      const tTxt = this.targetLengthMm !== null ? `${pcbT("tuneTargetLbl")} ${fmt(this.targetLengthMm)}` : pcbT("tuneAutoTarget");
      this.ui.setHud(`${pcbT("toolTuneShort")} · ${tTxt} · A ${fmt(this.maxAmplitudeMm)} — ${pcbT("hudTuneIdle")}`);
      return;
    }
    const p = this.preview;
    const netLabel = p.net === "0" ? "GND" : p.net || p.trackId;
    const diff = p.achievedNetLenMm - p.targetLengthMm;
    const sign = diff >= 0 ? "+" : "";
    const tag = Math.abs(diff) <= 0.15 ? "✓" : "…";
    this.ui.setHud(
      `${netLabel} · ${fmt(p.origNetLenMm)} → ${fmt(p.achievedNetLenMm)} / ${fmt(p.targetLengthMm)} (Δ ${sign}${fmt(diff)}) ${tag}`,
    );
  }

  draw(ctx) {
    if (this.view.tool !== "tune" || !this.hoveredTrack) return;
    const { view } = this;
    const s = view.cam.pxPerMm;
    const [ox, oy] = view.worldToScreen(0, 0);
    const tr = this.hoveredTrack;
    const p = this.preview;

    ctx.save();
    ctx.transform(s, 0, 0, -s, ox, oy);
    ctx.lineCap = "round";
    ctx.lineJoin = "round";

    // Highlight original segment
    this.router._strokeTrack(ctx, tr, "#38bdf8", 0.55, [4 / s, 3 / s]);

    // Draw meander preview
    if (p?.applied && p.replacementTracks.length) {
      const col = EDA_THEME.layers[tr.layer]?.color || "#c2524a";
      for (const seg of p.replacementTracks) {
        this.router._strokeTrack(ctx, seg, col, 0.95);
      }
    }
    ctx.restore();

    if (p) {
      const mid = [0.5 * (tr.a[0] + tr.b[0]), 0.5 * (tr.a[1] + tr.b[1])];
      const [sx, sy] = view.worldToScreen(mid[0], mid[1]);
      const ok = p.applied && Math.abs(p.achievedNetLenMm - p.targetLengthMm) <= 0.15;
      const badge = p.applied
        ? `L ${p.achievedNetLenMm.toFixed(2)} / ${p.targetLengthMm.toFixed(2)} mm ${ok ? "✓" : ""}`
        : pcbT("tuneNoRoomShort");
      drawCanvasBadge(ctx, view, sx + 10, sy - 18, badge, ok ? "#4ade80" : "#38bdf8");
    }
  }
}

function drawCanvasBadge(ctx, view, x, y, text, accentColor) {
  ctx.save();
  ctx.font = "600 11px ui-monospace, Consolas, monospace";
  const w = ctx.measureText(text).width + 12;
  const bx = clamp(x, 6, view.cssW - w - 6);
  const by = clamp(y, 6, view.cssH - 22);
  ctx.fillStyle = "rgba(11, 15, 20, 0.93)";
  ctx.fillRect(bx, by, w, 19);
  ctx.strokeStyle = accentColor;
  ctx.lineWidth = 1.2;
  ctx.strokeRect(bx, by, w, 19);
  ctx.fillStyle = accentColor;
  ctx.textAlign = "left";
  ctx.textBaseline = "middle";
  ctx.fillText(text, bx + 6, by + 9.5);
  ctx.restore();
}
