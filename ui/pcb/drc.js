// DRC & ERC panel, configurable rules & net classes editor, waiver manager,
// incremental live DRC during component/copper movement, and library footprint diff notice.

import { EDA_THEME, isCopperLayer, pointInPolygon } from "./doc.js";
import { idAllocator } from "./edit.js";
import { currentPcbLang, pcbT } from "./i18n.js";
import {
  buildLayerObstacles,
  checkSegmentClearance,
  closestPtOnSeg,
  distPtPad,
  distSegPad,
} from "./route.js";

const TAU = Math.PI * 2;
const CLR_EPS = 1e-4;

function esc(s) {
  return String(s ?? "").replace(/[&<>"']/g, (c) => ({
    "&": "&amp;",
    "<": "&lt;",
    ">": "&gt;",
    '"': "&quot;",
    "'": "&#39;",
  })[c]);
}

function polyEdgesDist(polyA, polyB) {
  if (!polyA?.length || !polyB?.length) return Infinity;
  for (const p of polyA) if (pointInPolygon(p[0], p[1], polyB)) return -0.01;
  for (const p of polyB) if (pointInPolygon(p[0], p[1], polyA)) return -0.01;
  let best = Infinity;
  for (let i = 0; i < polyA.length; i++) {
    const a = polyA[i];
    const b = polyA[(i + 1) % polyA.length];
    for (let j = 0; j < polyB.length; j++) {
      const c = polyB[j];
      const d = polyB[(j + 1) % polyB.length];
      const d1 = closestPtOnSeg(a, c, d).dist;
      const d2 = closestPtOnSeg(b, c, d).dist;
      const d3 = closestPtOnSeg(c, a, b).dist;
      const d4 = closestPtOnSeg(d, a, b).dist;
      const m = Math.min(d1, d2, d3, d4);
      if (m < best) best = m;
    }
  }
  return best;
}

function polyToOutlineMinClearance(poly, outlinePoly) {
  if (!poly?.length || !outlinePoly || outlinePoly.length < 3) return { clr: Infinity, pt: [0, 0] };
  let worst = Infinity;
  let worstPt = poly[0];
  const n = outlinePoly.length;
  for (const p of poly) {
    const inside = pointInPolygon(p[0], p[1], outlinePoly);
    let minD = Infinity;
    for (let i = 0; i < n; i++) {
      const d = closestPtOnSeg(p, outlinePoly[i], outlinePoly[(i + 1) % n]).dist;
      if (d < minD) minD = d;
    }
    const signed = inside ? minD : -minD;
    if (signed < worst) {
      worst = signed;
      worstPt = p;
    }
  }
  return { clr: worst, pt: worstPt };
}

function padApproxGap(a, b) {
  // Fast conservative check + exact corner-to-pad distance for true shapes
  const dCenter = Math.hypot(a.x - b.x, a.y - b.y);
  const maxR = 0.5 * (Math.hypot(a.w, a.h) + Math.hypot(b.w, b.h));
  if (dCenter > maxR + 1.0) return Infinity;
  const cornersOf = (p) => {
    const hw = 0.5 * p.w;
    const hh = 0.5 * p.h;
    const rad = ((Number(p.rot) || 0) * Math.PI) / 180;
    const c = Math.cos(rad);
    const s = Math.sin(rad);
    const pt = (lx, ly) => [p.x + lx * c - ly * s, p.y + lx * s + ly * c];
    return [pt(-hw, -hh), pt(hw, -hh), pt(hw, hh), pt(-hw, hh)];
  };
  if (distPtPad([b.x, b.y], a) <= 0 || distPtPad([a.x, a.y], b) <= 0) return -0.01;
  const ca = cornersOf(a);
  const cb = cornersOf(b);
  let best = Infinity;
  for (let i = 0; i < 4; i++) {
    const ra = distSegPad(ca[i], ca[(i + 1) % 4], b).dist;
    if (ra < best) best = ra;
    const rb = distSegPad(cb[i], cb[(i + 1) % 4], a).dist;
    if (rb < best) best = rb;
  }
  return best;
}

/**
 * Incremental live DRC for items currently being moved or dragged (`frag`) against all stationary
 * items on `doc`. Only checks moved entities and their local bounding-box neighbors (< 1 ms).
 */
export function liveCheckFragment(doc, frag, hiddenUids = null, opts = {}) {
  if (!doc?.raw || !frag) return [];
  const compClr = Number.isFinite(Number(opts.componentClearanceMm))
    ? Number(opts.componentClearanceMm)
    : 0.5;
  const rules = doc.rules;
  const edgeReq = rules.edgeClearanceMm;
  const holeReq = Math.max(edgeReq, rules.minHoleToCopperMm);
  const out = [];
  const isHidden = (e) =>
    Boolean(hiddenUids) &&
    hiddenUids.has(e.entityType === "pad" ? `part:${e.partId}` : e.uid);
  const bboxHit = (a, b, m) =>
    a[0] <= b[2] + m && a[2] >= b[0] - m && a[1] <= b[3] + m && a[3] >= b[1] - m;

  // 1. Moved parts: courtyard overlap with stationary same-side parts + board edge/cutouts
  const stillParts = doc.parts.filter((p) => !isHidden(p));
  for (const mp of frag.parts || []) {
    const poly = mp.courtyardPoly || mp.hullPoly;
    if (!poly || poly.length < 3) continue;
    const edgeCheck = polyToOutlineMinClearance(poly, doc.outlinePoly);
    if (edgeCheck.clr < edgeReq - CLR_EPS) {
      out.push({
        kind: "edge",
        code: "DRC-EDGE",
        severity: "error",
        x: edgeCheck.pt[0],
        y: edgeCheck.pt[1],
        label: `${mp.refdes} ↔ Edge.Cuts`,
        measuredMm: edgeCheck.clr,
        requiredMm: edgeReq,
      });
    }
    for (const sp of stillParts) {
      if (sp.side !== mp.side) continue;
      if (!bboxHit(mp.bbox, sp.bbox, compClr + 0.1)) continue;
      const sPoly = sp.courtyardPoly || sp.hullPoly;
      const sep = polyEdgesDist(poly, sPoly);
      if (sep < compClr - CLR_EPS) {
        out.push({
          kind: "courtyard",
          code: "DRC-PLACE",
          severity: "error",
          x: 0.5 * (mp.x + sp.x),
          y: 0.5 * (mp.y + sp.y),
          obsX: sp.x,
          obsY: sp.y,
          label: `${mp.refdes} ↔ ${sp.refdes}`,
          measuredMm: Math.max(0, sep),
          requiredMm: compClr,
        });
      }
    }
    for (const cut of doc.cutouts || []) {
      if (cut.kind === "hole" && cut.center && Number(cut.dia) > 0) {
        const r = 0.5 * Number(cut.dia);
        const inside = pointInPolygon(cut.center[0], cut.center[1], poly);
        let minD = Infinity;
        for (let i = 0; i < poly.length; i++) {
          const d = closestPtOnSeg(cut.center, poly[i], poly[(i + 1) % poly.length]).dist;
          if (d < minD) minD = d;
        }
        const clr = inside ? -r : minD - r;
        if (clr < holeReq - CLR_EPS) {
          out.push({
            kind: "cutout",
            code: "DRC-CUTOUT",
            severity: "error",
            x: cut.center[0],
            y: cut.center[1],
            label: `${mp.refdes} ↔ ${cut.id || "Hole"}`,
            measuredMm: Math.max(0, clr),
            requiredMm: holeReq,
          });
        }
      }
    }
  }

  // 2. Moved pads against stationary copper pads, tracks, and vias
  const stillPads = doc.pads.filter((p) => !isHidden(p));
  const stillTracks = doc.tracks.filter((t) => !isHidden(t));
  const stillVias = doc.vias.filter((v) => !isHidden(v));
  for (const mp of frag.pads || []) {
    const mpCu = mp.layers.filter(isCopperLayer);
    if (!mpCu.length) continue;
    const mpRules = doc.rulesForNet(mp.net);
    const pairReq = (otherNet) =>
      Math.max(mpRules.clearanceMm, otherNet ? doc.rulesForNet(otherNet).clearanceMm : mpRules.clearanceMm);

    for (const sp of stillPads) {
      if (mp.net && sp.net === mp.net) continue;
      if (!mpCu.some((l) => sp.layers.includes(l))) continue;
      const req = pairReq(sp.net);
      if (!bboxHit(mp.bbox, sp.bbox, req + 0.1)) continue;
      const gap = padApproxGap(mp, sp);
      if (gap < req - CLR_EPS) {
        out.push({
          kind: gap <= 0 ? "short" : "pad",
          code: gap <= 0 ? "DRC-SHORT" : "DRC-CLR-PP",
          severity: "error",
          x: 0.5 * (mp.x + sp.x),
          y: 0.5 * (mp.y + sp.y),
          obsX: sp.x,
          obsY: sp.y,
          label: `${mp.refdes}.${mp.num} ↔ ${sp.refdes}.${sp.num}`,
          measuredMm: Math.max(0, gap),
          requiredMm: req,
        });
      }
    }
    for (const tr of stillTracks) {
      if (!mpCu.includes(tr.layer)) continue;
      if (mp.net && tr.net === mp.net) continue;
      const req = pairReq(tr.net);
      const hw = 0.5 * tr.width;
      if (!bboxHit(mp.bbox, tr.bbox, req + 0.1)) continue;
      for (let k = 1; k < tr.pts.length; k++) {
        const res = distSegPad(tr.pts[k - 1], tr.pts[k], mp);
        const gap = res.dist - hw;
        if (gap < req - CLR_EPS) {
          out.push({
            kind: gap <= 0 ? "short" : "track",
            code: gap <= 0 ? "DRC-SHORT" : "DRC-CLR-TP",
            severity: "error",
            x: res.pt1[0],
            y: res.pt1[1],
            obsX: mp.x,
            obsY: mp.y,
            label: `${mp.refdes}.${mp.num} ↔ ${tr.net || tr.id}`,
            measuredMm: Math.max(0, gap),
            requiredMm: req,
          });
          break;
        }
      }
    }
    for (const v of stillVias) {
      if (!mpCu.some((l) => doc.viaSpansLayer(v, l))) continue;
      if (mp.net && v.net === mp.net) continue;
      const req = pairReq(v.net);
      if (!bboxHit(mp.bbox, v.bbox, req + 0.1)) continue;
      const gap = distPtPad([v.x, v.y], mp) - 0.5 * v.dia;
      if (gap < req - CLR_EPS) {
        out.push({
          kind: gap <= 0 ? "short" : "via",
          code: gap <= 0 ? "DRC-SHORT" : "DRC-CLR-VP",
          severity: "error",
          x: v.x,
          y: v.y,
          obsX: mp.x,
          obsY: mp.y,
          label: `${mp.refdes}.${mp.num} ↔ via`,
          measuredMm: Math.max(0, gap),
          requiredMm: req,
        });
      }
    }
  }

  // 3. Moved / stretched tracks via existing obstacle model
  const excludeTrackIds = new Set();
  const excludeViaIds = new Set();
  for (const uid of hiddenUids || []) {
    if (uid.startsWith("track:")) excludeTrackIds.add(uid.slice(6));
    else if (uid.startsWith("via:")) excludeViaIds.add(uid.slice(4));
  }
  const obsCache = new Map();
  const getObs = (net, layer) => {
    const key = `${net}|${layer}`;
    let o = obsCache.get(key);
    if (!o) {
      o = buildLayerObstacles(doc, net, layer, { excludeTrackIds, excludeViaIds });
      // Drop hidden pads (moved along with this fragment)
      if (hiddenUids?.size) {
        o.pads = o.pads.filter((p) => !hiddenUids.has(`part:${p.ref.partId}`));
      }
      obsCache.set(key, o);
    }
    return o;
  };
  for (const tr of frag.tracks || []) {
    const obs = getObs(tr.net, tr.layer);
    const hw = 0.5 * tr.width;
    for (let k = 1; k < tr.pts.length; k++) {
      const hits = checkSegmentClearance(tr.pts[k - 1], tr.pts[k], hw, obs, true);
      if (hits.length) {
        const h = hits[0];
        out.push({
          kind: h.kind,
          code: h.kind === "short" ? "DRC-SHORT" : h.kind === "edge" ? "DRC-EDGE" : "DRC-CLR-TT",
          severity: "error",
          x: h.x,
          y: h.y,
          obsX: h.obsX,
          obsY: h.obsY,
          label: `${tr.net || tr.id} ↔ ${h.otherNet}`,
          measuredMm: h.measuredMm,
          requiredMm: h.requiredMm,
        });
        break;
      }
    }
  }

  // 4. Moved vias against board outline and stationary copper
  for (const mv of frag.vias || []) {
    const mvRules = doc.rulesForNet(mv.net);
    const r = 0.5 * mv.dia;
    if (doc.outlinePoly.length >= 3) {
      const inside = pointInPolygon(mv.x, mv.y, doc.outlinePoly);
      let minD = Infinity;
      for (let i = 0; i < doc.outlinePoly.length; i++) {
        const d = closestPtOnSeg([mv.x, mv.y], doc.outlinePoly[i], doc.outlinePoly[(i + 1) % doc.outlinePoly.length]).dist;
        if (d < minD) minD = d;
      }
      const clr = (inside ? minD : -minD) - r;
      if (clr < edgeReq - CLR_EPS) {
        out.push({
          kind: "edge",
          code: "DRC-EDGE",
          severity: "error",
          x: mv.x,
          y: mv.y,
          label: `via ↔ Edge.Cuts`,
          measuredMm: Math.max(0, clr),
          requiredMm: edgeReq,
        });
      }
    }
    for (const sv of stillVias) {
      if (mv.net && sv.net === mv.net) continue;
      const req = Math.max(mvRules.clearanceMm, sv.net ? doc.rulesForNet(sv.net).clearanceMm : mvRules.clearanceMm);
      const gap = Math.hypot(mv.x - sv.x, mv.y - sv.y) - r - 0.5 * sv.dia;
      if (gap < req - CLR_EPS) {
        out.push({
          kind: gap <= 0 ? "short" : "via",
          code: gap <= 0 ? "DRC-SHORT" : "DRC-CLR-VV",
          severity: "error",
          x: 0.5 * (mv.x + sv.x),
          y: 0.5 * (mv.y + sv.y),
          label: `${mv.net || mv.id} ↔ ${sv.net || sv.id}`,
          measuredMm: Math.max(0, gap),
          requiredMm: req,
        });
      }
    }
  }

  return out;
}

/** Draw live incremental violations while moving/dragging (uses `EDA_THEME.violation` yellow). */
export function drawLiveViolations(ctx, view, violations) {
  if (!violations?.length) return;
  ctx.save();
  const color = EDA_THEME.violation;
  ctx.strokeStyle = color;
  ctx.fillStyle = color;
  ctx.lineWidth = 2;
  for (let i = 0; i < Math.min(violations.length, 24); i++) {
    const v = violations[i];
    const [sx, sy] = view.worldToScreen(v.x, v.y);
    ctx.beginPath();
    ctx.arc(sx, sy, 9, 0, TAU);
    ctx.stroke();
    ctx.beginPath();
    ctx.moveTo(sx - 5, sy - 5);
    ctx.lineTo(sx + 5, sy + 5);
    ctx.moveTo(sx + 5, sy - 5);
    ctx.lineTo(sx - 5, sy + 5);
    ctx.stroke();
    if (Number.isFinite(v.obsX) && Number.isFinite(v.obsY)) {
      const [ox, oy] = view.worldToScreen(v.obsX, v.obsY);
      ctx.setLineDash([4, 3]);
      ctx.beginPath();
      ctx.moveTo(sx, sy);
      ctx.lineTo(ox, oy);
      ctx.stroke();
      ctx.setLineDash([]);
    }
  }
  ctx.restore();
}

/**
 * PLAN.md §8.3: Compare footprint pads in a loaded document against the current built-in library
 * without mutating the document. Returns the list of footprint names whose pad geometry differs.
 */
export function detectFootprintLibraryDiffs(rawDoc, builtinLibrary) {
  if (!rawDoc?.footprints || !builtinLibrary) return [];
  const diffs = [];
  const TOL = 0.02;
  for (const [key, fp] of Object.entries(rawDoc.footprints)) {
    const libFp = builtinLibrary[key] || builtinLibrary[fp?.name];
    if (!libFp) continue;
    const aPads = Array.isArray(fp.pads) ? fp.pads : [];
    const bPads = Array.isArray(libFp.pads) ? libFp.pads : [];
    let differs = aPads.length !== bPads.length;
    if (!differs) {
      for (let i = 0; i < aPads.length; i++) {
        const a = aPads[i];
        const b = bPads[i];
        if (
          Math.abs((Number(a.x) || 0) - (Number(b.x) || 0)) > TOL ||
          Math.abs((Number(a.y) || 0) - (Number(b.y) || 0)) > TOL ||
          Math.abs((Number(a.w) || 0) - (Number(b.w) || 0)) > TOL ||
          Math.abs((Number(a.h) || 0) - (Number(b.h) || 0)) > TOL ||
          String(a.kind || "smd") !== String(b.kind || "smd")
        ) {
          differs = true;
          break;
        }
      }
    }
    if (differs) diffs.push(key);
  }
  return diffs;
}

/**
 * Interactive DRC & ERC Panel:
 * - Full-board audit via Rust `/api/pcb-doc/convert` (`mode: "audit"`)
 * - DRC & ERC tabs with severity / waiver filters
 * - Click-to-locate: pans/zooms canvas and highlights exact coordinates + secondary airwire
 * - Waiver creation with mandatory engineering rationale (undoable, persisted in `doc.drc_waivers`)
 * - Configurable global rules & net classes editor (undoable, persisted in `doc.rules` & `doc.nets`)
 */
const LIMIT_CODES = /^DRC-(CLR-|WIDTH-|EDGE|CUTOUT|SILK-PAD|IPC2221|VIA-(DRILL|DIAM|RING)|PAD-)/;

/** What is wrong, in the language of the editor. The server words it in English only. */
export function violationText(v) {
  if (currentPcbLang() === "en") return v.message;
  const key = `drcWhat_${v.code}`;
  const what = pcbT(key);
  if (what === key) return v.message;
  const nets = [v.net, v.other_net].filter(Boolean).join(" ↔ ");
  const pins = [[v.refdes, v.pin], [v.other_refdes, v.other_pin]].filter((p) => p[0]).map((p) => p.filter(Boolean).join(".")).join(" ↔ ");
  const parts = [what, nets, pins, v.layer_name || v.layer].filter((x) => typeof x === "string" && x);
  if (v.unit === "mm" && LIMIT_CODES.test(v.code) && Number.isFinite(v.actual_value) && Number.isFinite(v.required_value)) {
    parts.push(pcbT("drcWhatLimit", { is: v.actual_value.toFixed(3), limit: v.required_value.toFixed(3) }));
  }
  return parts.join(" · ");
}

export class PcbDrcPanel {
  constructor(host, doc, view, { onToast, onDrawerToggle } = {}) {
    this.host = host;
    this.doc = doc;
    this.view = view;
    this.onToast = onToast;
    this.onDrawerToggle = onDrawerToggle;

    this.open = false;
    this.tab = "drc"; // "drc" | "erc" | "rules" | "waivers"
    this.filter = "active"; // "active" | "all" | "error" | "warning" | "waived"
    this.showMarkers = true;
    this.componentClearanceMm = 0.5;
    this.audit = null; // last DocAuditReport from Rust
    this._auditRaw = null; // exact doc.raw snapshot that `this.audit` belongs to
    this.activeFinding = null; // { domain: "drc"|"erc", index, violation, meta }
    this.waiverTarget = null; // { domain, violation, meta }
    this.busy = false;
    this._seq = 0;
    this._autoTimer = null;

    this.$ = (id) => host.querySelector(`#${id}`);
    this._bind();
    this.refreshTexts();
  }

  _bind() {
    this.$("pcbEdDrcBtn")?.addEventListener("click", () => this.toggle());
    this.$("pcbDrcCloseBtn")?.addEventListener("click", () => this.toggle(false));
    this.$("pcbDrcRunBtn")?.addEventListener("click", () => this.runAudit());
    this.$("pcbDrcMarkersBtn")?.addEventListener("click", () => {
      this.showMarkers = !this.showMarkers;
      this.$("pcbDrcMarkersBtn")?.classList.toggle("active", this.showMarkers);
      this.view.requestRender();
    });
    this.$("pcbDrcFilterSel")?.addEventListener("change", (e) => {
      this.filter = e.target.value;
      this.renderBody();
    });
    this.host.querySelectorAll("[data-drc-tab]").forEach((btn) => {
      btn.addEventListener("click", () => {
        this.setTab(btn.dataset.drcTab);
      });
    });

    // Prevent typing in drawer forms/inputs from triggering canvas shortcuts
    const drawer = this.$("pcbEdDrcDrawer");
    drawer?.addEventListener("keydown", (e) => {
      e.stopPropagation();
      if (e.key === "Escape") {
        if (this.waiverTarget) {
          this.waiverTarget = null;
          this.renderBody();
        } else {
          this.toggle(false);
        }
      }
    });

    // Delegate clicks inside drawer body
    this.$("pcbDrcBody")?.addEventListener("click", (e) => {
      const locBtn = e.target.closest("[data-drc-goto]");
      if (locBtn) {
        const domain = locBtn.dataset.drcDomain;
        const idx = Number(locBtn.dataset.drcGoto);
        this.focusFinding(domain, idx);
        return;
      }
      const waiveBtn = e.target.closest("[data-drc-waive]");
      if (waiveBtn) {
        e.stopPropagation();
        const domain = waiveBtn.dataset.drcDomain;
        const idx = Number(waiveBtn.dataset.drcWaive);
        this._openWaiverPrompt(domain, idx);
        return;
      }
      const row = e.target.closest("[data-drc-row]");
      if (row && !e.target.closest("button, input, select, form")) {
        this.focusFinding(row.dataset.drcDomain, Number(row.dataset.drcRow));
        return;
      }
      const rmWaiver = e.target.closest("[data-waiver-rm]");
      if (rmWaiver) {
        this.removeWaiver(rmWaiver.dataset.waiverRm);
        return;
      }
      if (e.target.closest("#pcbDrcWaiverCancel")) {
        this.waiverTarget = null;
        this.renderBody();
        return;
      }
      const delCls = e.target.closest("[data-nc-del]");
      if (delCls) {
        this._deleteNetClass(delCls.dataset.ncDel);
        return;
      }
      if (e.target.closest("#pcbDrcAddNcBtn")) {
        this._addNetClassFromInput();
        return;
      }
      if (e.target.closest("#pcbDrcApplyRulesBtn")) {
        this._applyRulesFromForm();
      }
    });

    this.$("pcbDrcBody")?.addEventListener("submit", (e) => {
      if (e.target?.id === "pcbDrcWaiverForm") {
        e.preventDefault();
        const inp = this.$("pcbDrcWaiverReason");
        const reason = (inp?.value || "").trim();
        if (!reason) {
          this.onToast?.(pcbT("drcWaiverReasonReq"));
          inp?.focus();
          return;
        }
        this.addWaiver(this.waiverTarget, reason);
      }
    });

    this.$("pcbDrcBody")?.addEventListener("change", (e) => {
      const netSel = e.target.closest("[data-net-assign]");
      if (netSel) {
        this._assignNetClass(netSel.dataset.netAssign, netSel.value);
      }
    });
  }

  isAuditCurrent() {
    return Boolean(this.audit) && this._auditRaw === this.doc.raw;
  }

  toggle(force = null) {
    const next = force === null ? !this.open : Boolean(force);
    this.open = next;
    const drawer = this.$("pcbEdDrcDrawer");
    drawer?.classList.toggle("hidden", !next);
    this.$("pcbEdDrcBtn")?.classList.toggle("active", next);
    if (next) {
      this.render();
      if (!this.isAuditCurrent() && !this.busy && this.doc.raw) this.runAudit();
    }
    this.onDrawerToggle?.(next);
    this.view.resize();
  }

  setTab(tab) {
    this.tab = tab;
    this.waiverTarget = null;
    this.host.querySelectorAll("[data-drc-tab]").forEach((btn) => {
      const on = btn.dataset.drcTab === tab;
      btn.classList.toggle("active", on);
      btn.setAttribute("aria-selected", String(on));
    });
    const filterSel = this.$("pcbDrcFilterSel");
    if (filterSel) filterSel.style.display = tab === "drc" || tab === "erc" ? "" : "none";
    this.renderBody();
  }

  onDocumentLoaded() {
    clearTimeout(this._autoTimer);
    this._autoTimer = null;
    this._seq += 1;
    this.busy = false;
    this.audit = null;
    this.stale = false;
    this._auditRaw = null;
    this.activeFinding = null;
    this.waiverTarget = null;
    this.updateBadge();
    if (this.open) this.runAudit();
    else this.scheduleBackgroundAudit();
  }

  onDocumentEdited() {
    clearTimeout(this._autoTimer);
    this._autoTimer = null;
    this._seq += 1; // an answer still on its way belongs to the board before this edit
    this.busy = false;
    this._auditRaw = null;
    this.stale = true; // markers of the last audit may point at places that have moved
    this.activeFinding = null;
    this.waiverTarget = null;
    this.$("pcbEdDrcBadge")?.classList.toggle("stale", Boolean(this.audit)); // updateBadge() clears it
    if (this.open) this._syncHeader();
    if (this.doc.syntheticPerf) return;
    if (this.open) this.scheduleBackgroundAudit(160);
    else this.scheduleBackgroundAudit(450);
  }

  scheduleBackgroundAudit(delayMs = 250) {
    clearTimeout(this._autoTimer);
    if (!this.doc.raw || this.doc.syntheticPerf) return;
    this._autoTimer = setTimeout(() => {
      this._autoTimer = null;
      this.runAudit({ quiet: true });
    }, delayMs);
  }

  async runAudit({ quiet = false } = {}) {
    if (!this.doc.raw || this.doc.syntheticPerf) return null;
    if (this._autoTimer) {
      clearTimeout(this._autoTimer);
      this._autoTimer = null;
    }
    const raw = this.doc.raw;
    const seq = ++this._seq;
    this.busy = true;
    this._syncHeader();
    try {
      const resp = await fetch("/api/pcb-doc/convert", {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({
          mode: "audit",
          doc: raw,
          drc_config: {
            component_clearance_mm: this.componentClearanceMm,
          },
        }),
      });
      const data = await resp.json().catch(() => null);
      if (seq !== this._seq || this.doc.raw !== raw) return null;
      if (!resp.ok) {
        if (!quiet) {
          this.onToast?.(pcbT("drcErr", { err: data?.error || `HTTP ${resp.status}` }));
        }
        return null;
      }
      this.audit = data.audit;
      this.stale = false;
      this._auditRaw = raw;
      this.updateBadge();
      if (this.open) this.render();
      this.view.requestRender();
      if (!quiet) {
        const s = this.audit.summary;
        this.onToast?.(
          pcbT("drcDoneToast", {
            err: s.active_errors,
            warn: s.active_warnings,
            waived: s.drc_waived + s.erc_waived,
          }),
        );
      }
      return this.audit;
    } catch (err) {
      if (seq === this._seq && !quiet) {
        this.onToast?.(pcbT("drcErr", { err: err?.message || String(err) }));
      }
      return null;
    } finally {
      if (seq === this._seq) {
        this.busy = false;
        this._syncHeader();
      }
    }
  }

  focusFinding(domain, index) {
    if (!this.audit) return null;
    const list = domain === "erc" ? this.audit.erc?.violations || [] : this.audit.drc?.violations || [];
    const metas = domain === "erc" ? this.audit.erc_meta || [] : this.audit.drc_meta || [];
    const violation = list[index];
    if (!violation) return null;
    const meta = metas[index] || { fingerprint: violation.fingerprint || "", waived: false };
    this.activeFinding = { domain, index, violation, meta };

    const pos = violation.position_mm;
    if (Array.isArray(pos) && pos.length === 2 && Number.isFinite(pos[0]) && Number.isFinite(pos[1])) {
      if (violation.layer_name && this.view.layers[violation.layer_name] && !this.view.layers[violation.layer_name].visible) {
        this.view.setLayerState(violation.layer_name, { visible: true });
      }
      this.view.focusPoint(pos[0], pos[1], 22);
    }
    this.renderBody();
    this.view.requestRender();
    return this.activeFinding;
  }

  _openWaiverPrompt(domain, index) {
    if (!this.audit) return;
    const list = domain === "erc" ? this.audit.erc?.violations || [] : this.audit.drc?.violations || [];
    const metas = domain === "erc" ? this.audit.erc_meta || [] : this.audit.drc_meta || [];
    const violation = list[index];
    const meta = metas[index];
    if (!violation || !meta) return;
    this.waiverTarget = { domain, index, violation, meta };
    this.renderBody();
    this.$("pcbDrcWaiverReason")?.focus();
  }

  addWaiver(target, reason) {
    if (!target || !this.doc.raw) return false;
    const cleanReason = String(reason || "").trim();
    if (!cleanReason) return false;
    const { violation, meta } = target;
    const newId = idAllocator(this.doc.raw);
    const id = newId("waiv");
    const note = violation.refdes
      ? `${violation.code} · ${violation.refdes}${violation.pin ? `.${violation.pin}` : ""}`
      : `${violation.code} · ${violation.net || "board"}`;
    const waiver = {
      id,
      fingerprint: meta.fingerprint,
      code: violation.code,
      reason: cleanReason,
      note,
    };
    const prev = Array.isArray(this.doc.raw.drc_waivers) ? this.doc.raw.drc_waivers : [];
    const nextDoc = { ...this.doc.raw, drc_waivers: [...prev, waiver] };
    this.waiverTarget = null;
    this.doc.commit(pcbT("cmdDrcWaiver"), nextDoc);
    this.onToast?.(pcbT("drcWaiverAdded", { code: violation.code }));
    this.runAudit({ quiet: true });
    return true;
  }

  removeWaiver(waiverId) {
    if (!this.doc.raw) return false;
    const prev = Array.isArray(this.doc.raw.drc_waivers) ? this.doc.raw.drc_waivers : [];
    const next = prev.filter((w) => w.id !== waiverId);
    if (next.length === prev.length) return false;
    this.doc.commit(pcbT("cmdDrcWaiverRm"), { ...this.doc.raw, drc_waivers: next });
    this.onToast?.(pcbT("drcWaiverRemoved"));
    this.runAudit({ quiet: true });
    return true;
  }

  _applyRulesFromForm() {
    if (!this.doc.raw) return;
    const num = (id, fallback, lo, hi) => {
      const el = this.$(id);
      const v = Number(el?.value);
      if (!Number.isFinite(v) || v < lo || v > hi) return fallback;
      return Math.round(v * 1e6) / 1e6;
    };
    const oldRules = this.doc.raw.rules || {};
    const minW = num("pcbRuleMinW", oldRules.min_trace_width_mm ?? 0.15, 0.05, 20);
    const defW = Math.max(minW, num("pcbRuleDefW", oldRules.default_trace_width_mm ?? 0.25, 0.05, 20));
    const minClr = num("pcbRuleClr", oldRules.min_clearance_mm ?? 0.15, 0.05, 20);
    const edgeClr = num("pcbRuleEdge", oldRules.edge_clearance_mm ?? 0.30, 0, 20);
    const holeClr = num("pcbRuleHole", oldRules.min_hole_to_copper_mm ?? 0.25, 0.05, 20);
    const silkClr = num("pcbRuleSilk", oldRules.silkscreen_clearance_mm ?? 0.15, 0, 10);
    const minDrill = num("pcbRuleDrill", oldRules.min_via_drill_mm ?? 0.30, 0.1, 10);
    const minRing = num("pcbRuleRing", oldRules.min_annular_ring_mm ?? 0.125, 0.05, 5);
    const minViaDia = Math.max(
      minDrill + 2 * minRing,
      num("pcbRuleViaDia", oldRules.min_via_dia_mm ?? 0.60, 0.2, 20),
    );
    const defDrill = Math.max(minDrill, Number(oldRules.default_via_drill_mm) || minDrill);
    const defViaDia = Math.max(
      minViaDia,
      defDrill + 2 * minRing,
      Number(oldRules.default_via_dia_mm) || minViaDia,
    );
    const rawMaxW = oldRules.max_trace_width_mm;
    const maxW = rawMaxW != null && rawMaxW !== "" && Number.isFinite(Number(rawMaxW)) && Number(rawMaxW) > 0
      ? Math.max(defW, Number(rawMaxW))
      : undefined;
    this.componentClearanceMm = num("pcbRuleCompClr", this.componentClearanceMm, 0, 20);

    // Collect edited net classes from table and keep overrides consistent with global floors
    const nextClasses = {};
    this.$("pcbDrcBody")?.querySelectorAll("tr[data-nc-row]").forEach((tr) => {
      const name = tr.dataset.ncRow;
      const prevCls = oldRules.net_classes?.[name] || {};
      const optNum = (sel, lo, hi) => {
        const raw = tr.querySelector(sel)?.value?.trim() || "";
        if (!raw) return undefined;
        const v = Number(raw);
        return Number.isFinite(v) && v >= lo && v <= hi ? Math.round(v * 1e6) / 1e6 : undefined;
      };
      const cls = { ...prevCls };
      let tw = optNum(".nc-tw", 0.05, 20);
      let cl = optNum(".nc-clr", 0.05, 20);
      let vd = optNum(".nc-vd", 0.2, 20);
      let vr = optNum(".nc-vr", 0.1, 10);
      const mv = optNum(".nc-mv", 0, 10000);
      if (tw !== undefined) {
        tw = Math.max(minW, tw);
        if (maxW !== undefined) tw = Math.min(maxW, tw);
        cls.trace_width_mm = Math.round(tw * 1e6) / 1e6;
      } else {
        delete cls.trace_width_mm;
      }
      if (cl !== undefined) cls.clearance_mm = Math.round(Math.max(minClr, cl) * 1e6) / 1e6;
      else delete cls.clearance_mm;
      if (vr !== undefined) cls.via_drill_mm = Math.round(Math.max(minDrill, vr) * 1e6) / 1e6;
      else delete cls.via_drill_mm;
      if (vd !== undefined) {
        const refDrill = cls.via_drill_mm ?? defDrill;
        vd = Math.max(minViaDia, refDrill + 2 * minRing, vd);
        cls.via_dia_mm = Math.round(vd * 1e6) / 1e6;
      } else {
        delete cls.via_dia_mm;
      }
      if (mv !== undefined) cls.max_voltage_v = mv;
      else delete cls.max_voltage_v;
      nextClasses[name] = cls;
    });

    const nextRules = {
      ...oldRules,
      min_trace_width_mm: minW,
      default_trace_width_mm: defW,
      ...(maxW !== undefined ? { max_trace_width_mm: maxW } : {}),
      min_clearance_mm: minClr,
      edge_clearance_mm: edgeClr,
      min_hole_to_copper_mm: holeClr,
      silkscreen_clearance_mm: silkClr,
      min_via_drill_mm: minDrill,
      default_via_drill_mm: defDrill,
      min_annular_ring_mm: minRing,
      min_via_dia_mm: minViaDia,
      default_via_dia_mm: defViaDia,
      allow_via_in_pad: Boolean(this.$("pcbRuleVip")?.checked),
      allow_blind_buried: Boolean(this.$("pcbRuleBlind")?.checked),
      net_classes: nextClasses,
    };
    this.doc.commit(pcbT("cmdRules"), { ...this.doc.raw, rules: nextRules });
    this.renderBody();
    this.onToast?.(pcbT("drcRulesApplied"));
    this.runAudit({ quiet: true });
  }

  _addNetClassFromInput() {
    if (!this.doc.raw) return;
    const inp = this.$("pcbDrcNewNcName");
    const name = (inp?.value || "").trim().replace(/\s+/g, "_");
    if (!name || name.toLowerCase() === "default") {
      this.onToast?.(pcbT("drcNcBadName"));
      return;
    }
    const oldRules = this.doc.raw.rules || {};
    const cur = oldRules.net_classes || {};
    if (Object.keys(cur).some((k) => k.toLowerCase() === name.toLowerCase())) {
      this.onToast?.(pcbT("drcNcExists", { name }));
      return;
    }
    const nextRules = {
      ...oldRules,
      net_classes: {
        ...cur,
        [name]: {
          description: "",
          trace_width_mm: Math.max(oldRules.min_trace_width_mm ?? 0.15, oldRules.default_trace_width_mm ?? 0.25),
          clearance_mm: oldRules.min_clearance_mm ?? 0.15,
        },
      },
    };
    this.doc.commit(pcbT("cmdRules"), { ...this.doc.raw, rules: nextRules });
    this.renderBody();
  }

  _deleteNetClass(name) {
    if (!this.doc.raw || !name) return;
    const oldRules = this.doc.raw.rules || {};
    const cur = { ...(oldRules.net_classes || {}) };
    if (!(name in cur)) return;
    delete cur[name];
    const nextNets = (this.doc.raw.nets || []).map((n) =>
      String(n.class || "").toLowerCase() === name.toLowerCase() ? { ...n, class: "default" } : n,
    );
    this.doc.commit(pcbT("cmdRules"), {
      ...this.doc.raw,
      rules: { ...oldRules, net_classes: cur },
      nets: nextNets,
    });
    this.renderBody();
    this.runAudit({ quiet: true });
  }

  _assignNetClass(netName, className) {
    if (!this.doc.raw || !netName) return;
    const nextNets = (this.doc.raw.nets || []).map((n) =>
      n.name === netName ? { ...n, class: className || "default" } : n,
    );
    this.doc.commit(pcbT("cmdRules"), { ...this.doc.raw, nets: nextNets });
    this.runAudit({ quiet: true });
  }

  updateBadge() {
    const badge = this.$("pcbEdDrcBadge");
    if (!badge) return;
    if (!this.audit) {
      badge.textContent = "—";
      badge.className = "pcb-ed-drc-badge";
      return;
    }
    const s = this.audit.summary;
    if (s.active_errors > 0) {
      badge.textContent = String(s.active_errors);
      badge.className = "pcb-ed-drc-badge err";
    } else if (s.active_warnings > 0) {
      badge.textContent = `${s.active_warnings}!`;
      badge.className = "pcb-ed-drc-badge warn";
    } else {
      badge.textContent = "0";
      badge.className = "pcb-ed-drc-badge ok";
    }
  }

  refreshTexts() {
    const set = (id, key) => {
      const el = this.$(id);
      if (el) el.textContent = pcbT(key);
    };
    const setTitle = (id, key) => {
      const el = this.$(id);
      if (el) el.title = pcbT(key);
    };
    set("pcbEdDrcBtnLbl", "btnDrc");
    setTitle("pcbEdDrcBtn", "ttlDrc");
    set("pcbDrcTitle", "drcPanelTitle");
    set("pcbDrcRunBtn", "drcRunAll");
    set("pcbDrcMarkersBtn", "drcMarkers");
    set("pcbDrcCloseBtn", "helpClose");

    const fSel = this.$("pcbDrcFilterSel");
    if (fSel && fSel.options.length >= 5) {
      fSel.options[0].textContent = pcbT("drcFilterActive");
      fSel.options[1].textContent = pcbT("drcFilterAll");
      fSel.options[2].textContent = pcbT("drcFilterErrors");
      fSel.options[3].textContent = pcbT("drcFilterWarnings");
      fSel.options[4].textContent = pcbT("drcFilterWaived");
    }
    this._syncHeader();
    if (this.open) this.renderBody();
  }

  _syncHeader() {
    const s = this.audit?.summary;
    const setTabLbl = (tab, key, count) => {
      const btn = this.host.querySelector(`[data-drc-tab="${tab}"]`);
      if (btn) btn.textContent = count !== null ? `${pcbT(key)} (${count})` : pcbT(key);
    };
    setTabLbl("drc", "drcTabDrc", s ? s.drc_errors + s.drc_warnings : null);
    setTabLbl("erc", "drcTabErc", s ? s.erc_errors + s.erc_warnings : null);
    setTabLbl("rules", "drcTabRules", null);
    setTabLbl("waivers", "drcTabWaivers", s ? s.total_waivers : (this.doc.raw?.drc_waivers?.length ?? 0));

    const sumEl = this.$("pcbDrcSummary");
    if (sumEl) {
      if (this.busy) {
        sumEl.textContent = pcbT("drcRunning");
        sumEl.className = "pcb-drc-summary";
      } else if (!s) {
        sumEl.textContent = pcbT("drcNotRun");
        sumEl.className = "pcb-drc-summary";
      } else {
        sumEl.textContent = pcbT("drcSummaryText", {
          err: s.active_errors,
          warn: s.active_warnings,
          waived: s.drc_waived + s.erc_waived,
        });
        sumEl.className = `pcb-drc-summary ${s.active_errors > 0 ? "err" : s.active_warnings > 0 ? "warn" : "ok"}`;
      }
    }
    const runBtn = this.$("pcbDrcRunBtn");
    if (runBtn) runBtn.disabled = this.busy || !this.doc.raw;
  }

  render() {
    this._syncHeader();
    this.renderBody();
  }

  renderBody() {
    const body = this.$("pcbDrcBody");
    if (!body) return;
    if (this.tab === "rules") {
      body.innerHTML = this._renderRulesHtml();
      return;
    }
    if (this.tab === "waivers") {
      body.innerHTML = this._renderWaiversHtml();
      return;
    }
    body.innerHTML = this._renderFindingsHtml(this.tab);
  }

  _renderFindingsHtml(domain) {
    if (!this.audit) {
      return `<div class="pcb-drc-empty">${esc(pcbT("drcNotRun"))}</div>`;
    }
    const lang = currentPcbLang();
    const list = domain === "erc" ? this.audit.erc?.violations || [] : this.audit.drc?.violations || [];
    const metas = domain === "erc" ? this.audit.erc_meta || [] : this.audit.drc_meta || [];

    const rows = [];
    for (let i = 0; i < list.length; i++) {
      const v = list[i];
      const m = metas[i] || { fingerprint: v.fingerprint || "", waived: false };
      if (this.filter === "active" && m.waived) continue;
      if (this.filter === "error" && (m.waived || v.severity !== "error")) continue;
      if (this.filter === "warning" && (m.waived || v.severity !== "warning")) continue;
      if (this.filter === "waived" && !m.waived) continue;
      rows.push({ i, v, m });
    }

    let formHtml = "";
    if (this.waiverTarget && this.waiverTarget.domain === domain) {
      const tv = this.waiverTarget.violation;
      formHtml = `
        <form id="pcbDrcWaiverForm" class="pcb-drc-waiver-form">
          <strong>${esc(pcbT("drcWaiverFormTitle", { code: tv.code }))}</strong>
          <input id="pcbDrcWaiverReason" type="text" maxlength="240" placeholder="${esc(pcbT("drcWaiverReasonPh"))}" required />
          <button type="submit" class="pcb-ed-btn pcb-ed-btn-xs active">${esc(pcbT("drcWaiverSave"))}</button>
          <button id="pcbDrcWaiverCancel" type="button" class="pcb-ed-btn pcb-ed-btn-xs">${esc(pcbT("btnCancel"))}</button>
        </form>`;
    }

    if (!rows.length) {
      return formHtml + `<div class="pcb-drc-empty ok">${esc(pcbT(domain === "erc" ? "ercClean" : "drcClean"))}</div>`;
    }

    const htmlRows = rows.map(({ i, v, m }) => {
      const isAct = this.activeFinding?.domain === domain && this.activeFinding?.index === i;
      const sevCls = m.waived ? "waived" : v.severity === "error" ? "err" : "warn";
      const sevTxt = m.waived ? pcbT("drcSevWaived") : pcbT(v.severity === "error" ? "drcSevErr" : "drcSevWarn");
      const pos = Array.isArray(v.position_mm)
        ? `(${Number(v.position_mm[0]).toFixed(2)}, ${Number(v.position_mm[1]).toFixed(2)})`
        : "—";
      const whereParts = [];
      if (v.net) whereParts.push(v.other_net ? `${v.net}↔${v.other_net}` : v.net);
      if (v.refdes) whereParts.push(v.pin ? `${v.refdes}.${v.pin}` : v.refdes);
      if (v.layer_name) whereParts.push(v.layer_name);
      const meas =
        domain === "drc" && Number.isFinite(v.actual_value) && Number.isFinite(v.required_value)
          ? `${Number(v.actual_value).toFixed(3)} / ${Number(v.required_value).toFixed(3)} ${v.unit || ""}`
          : "";
      const tip = lang === "tr" ? v.recommendation_tr || v.message : v.recommendation || v.message;
      const waiverNote = m.waived && m.waiver_reason
        ? `<div class="pcb-drc-waiver-note">${esc(pcbT("drcWaiverReasonLbl"))}: ${esc(m.waiver_reason)}</div>`
        : "";
      return `
        <div class="pcb-drc-row${isAct ? " active" : ""}${m.waived ? " is-waived" : ""}" data-drc-row="${i}" data-drc-domain="${domain}">
          <span class="pcb-drc-sev ${sevCls}">${esc(sevTxt)}</span>
          <span class="pcb-drc-code" translate="no">${esc(v.code)}</span>
          <div class="pcb-drc-msg">
            <div class="pcb-drc-main-txt" title="${esc(v.message)}">${esc(violationText(v))}</div>
            <div class="pcb-drc-sub-txt">${esc(tip)}</div>
            ${waiverNote}
          </div>
          <span class="pcb-drc-meta" translate="no">${esc(whereParts.join(" · "))}${meas ? ` · ${esc(meas)}` : ""}</span>
          <span class="pcb-drc-pos" translate="no">${esc(pos)}</span>
          <span class="pcb-drc-row-acts">
            <button type="button" class="pcb-ed-btn pcb-ed-btn-xs" data-drc-goto="${i}" data-drc-domain="${domain}">${esc(pcbT("drcGoto"))}</button>
            ${m.waived
              ? `<button type="button" class="pcb-ed-btn pcb-ed-btn-xs" data-waiver-rm="${esc(m.waiver_id || "")}">${esc(pcbT("drcWaiverRemove"))}</button>`
              : `<button type="button" class="pcb-ed-btn pcb-ed-btn-xs" data-drc-waive="${i}" data-drc-domain="${domain}">${esc(pcbT("drcWaiveBtn"))}</button>`}
          </span>
        </div>`;
    });

    return formHtml + `<div class="pcb-drc-list">${htmlRows.join("")}</div>`;
  }

  _renderWaiversHtml() {
    const waivers = Array.isArray(this.doc.raw?.drc_waivers) ? this.doc.raw.drc_waivers : [];
    if (!waivers.length) {
      return `<div class="pcb-drc-empty">${esc(pcbT("drcWaiversEmpty"))}</div>`;
    }
    return `<div class="pcb-drc-list">${waivers.map((w) => `
      <div class="pcb-drc-row">
        <span class="pcb-drc-sev waived">${esc(pcbT("drcSevWaived"))}</span>
        <span class="pcb-drc-code" translate="no">${esc(w.code || "WAIV")}</span>
        <div class="pcb-drc-msg">
          <div class="pcb-drc-main-txt">${esc(w.reason)}</div>
          <div class="pcb-drc-sub-txt" translate="no">${esc(w.note || w.fingerprint)}</div>
        </div>
        <span class="pcb-drc-row-acts">
          <button type="button" class="pcb-ed-btn pcb-ed-btn-xs" data-waiver-rm="${esc(w.id)}">${esc(pcbT("drcWaiverRemove"))}</button>
        </span>
      </div>`).join("")}</div>`;
  }

  _renderRulesHtml() {
    const r = this.doc.raw?.rules || {};
    const numField = (id, key, val, step = 0.05) => `
      <label class="pcb-drc-rule-field">
        <span>${esc(pcbT(key))}</span>
        <input id="${id}" type="number" step="${step}" min="0" max="50" value="${esc(val)}" />
      </label>`;
    const classes = Object.entries(r.net_classes || {});
    const classNames = ["default", ...classes.map(([k]) => k)];
    const ncRows = classes.map(([name, cls]) => `
      <tr data-nc-row="${esc(name)}">
        <td translate="no"><strong>${esc(name)}</strong></td>
        <td><input class="nc-tw" type="number" step="0.05" min="0.05" value="${esc(cls.trace_width_mm ?? "")}" /></td>
        <td><input class="nc-clr" type="number" step="0.05" min="0.05" value="${esc(cls.clearance_mm ?? "")}" /></td>
        <td><input class="nc-vd" type="number" step="0.05" min="0.2" value="${esc(cls.via_dia_mm ?? "")}" /></td>
        <td><input class="nc-vr" type="number" step="0.05" min="0.1" value="${esc(cls.via_drill_mm ?? "")}" /></td>
        <td><input class="nc-mv" type="number" step="10" min="0" value="${esc(cls.max_voltage_v ?? "")}" /></td>
        <td><button type="button" class="pcb-ed-btn pcb-ed-btn-xs" data-nc-del="${esc(name)}">✕</button></td>
      </tr>`).join("");

    const netRows = (this.doc.raw?.nets || []).slice(0, 32).map((n) => {
      const opts = classNames
        .map((cn) => `<option value="${esc(cn)}"${(n.class || "default") === cn ? " selected" : ""}>${esc(cn)}</option>`)
        .join("");
      return `
        <label class="pcb-drc-net-assign">
          <span translate="no">${esc(n.name === "0" ? "GND (0)" : n.name)}</span>
          <select data-net-assign="${esc(n.name)}" translate="no">${opts}</select>
        </label>`;
    }).join("");

    return `
      <div class="pcb-drc-rules-wrap">
        <div class="pcb-drc-rules-col">
          <div class="pcb-drc-sec-head">
            <strong>${esc(pcbT("drcRulesGlobal"))}</strong>
            <button id="pcbDrcApplyRulesBtn" type="button" class="pcb-ed-btn pcb-ed-btn-xs active">${esc(pcbT("drcRulesApply"))}</button>
          </div>
          <div class="pcb-drc-rules-grid">
            ${numField("pcbRuleMinW", "ruleMinTraceW", r.min_trace_width_mm ?? 0.15)}
            ${numField("pcbRuleDefW", "ruleDefTraceW", r.default_trace_width_mm ?? 0.25)}
            ${numField("pcbRuleClr", "ruleMinClr", r.min_clearance_mm ?? 0.15)}
            ${numField("pcbRuleEdge", "ruleEdgeClr", r.edge_clearance_mm ?? 0.30)}
            ${numField("pcbRuleHole", "ruleHoleClr", r.min_hole_to_copper_mm ?? 0.25)}
            ${numField("pcbRuleSilk", "ruleSilkClr", r.silkscreen_clearance_mm ?? 0.15)}
            ${numField("pcbRuleDrill", "ruleMinDrill", r.min_via_drill_mm ?? 0.30)}
            ${numField("pcbRuleViaDia", "ruleMinViaDia", r.min_via_dia_mm ?? 0.60)}
            ${numField("pcbRuleRing", "ruleMinRing", r.min_annular_ring_mm ?? 0.125, 0.025)}
            ${numField("pcbRuleCompClr", "ruleCompClr", this.componentClearanceMm)}
          </div>
          <div class="pcb-drc-rule-checks">
            <label><input id="pcbRuleVip" type="checkbox"${r.allow_via_in_pad ? " checked" : ""} /> ${esc(pcbT("ruleAllowVip"))}</label>
            <label><input id="pcbRuleBlind" type="checkbox"${r.allow_blind_buried ? " checked" : ""} /> ${esc(pcbT("ruleAllowBlind"))}</label>
          </div>
        </div>
        <div class="pcb-drc-rules-col">
          <div class="pcb-drc-sec-head">
            <strong>${esc(pcbT("drcNetClasses"))}</strong>
            <span class="pcb-drc-nc-add">
              <input id="pcbDrcNewNcName" type="text" maxlength="32" placeholder="${esc(pcbT("drcNcNewPh"))}" />
              <button id="pcbDrcAddNcBtn" type="button" class="pcb-ed-btn pcb-ed-btn-xs">${esc(pcbT("drcNcAdd"))}</button>
            </span>
          </div>
          <table class="pcb-drc-nc-table">
            <thead>
              <tr>
                <th>${esc(pcbT("drcNcName"))}</th>
                <th>${esc(pcbT("drcNcW"))}</th>
                <th>${esc(pcbT("drcNcClr"))}</th>
                <th>${esc(pcbT("drcNcDia"))}</th>
                <th>${esc(pcbT("drcNcDrill"))}</th>
                <th>${esc(pcbT("drcNcVolt"))}</th>
                <th></th>
              </tr>
            </thead>
            <tbody>${ncRows || `<tr><td colspan="7" class="pcb-drc-empty">${esc(pcbT("drcNcNone"))}</td></tr>`}</tbody>
          </table>
          ${netRows ? `<div class="pcb-drc-sec-head" style="margin-top:6px;"><strong>${esc(pcbT("drcNetAssignTitle"))}</strong></div><div class="pcb-drc-net-assign-grid">${netRows}</div>` : ""}
        </div>
      </div>`;
  }

  /** Draw DRC/ERC violation markers and focused violation crosshair on canvas (CSS px). */
  draw(ctx) {
    if (!this.audit || !this.showMarkers || this.stale) return;
    const color = EDA_THEME.violation;
    ctx.save();

    const drawMarker = (v, waived, isActive) => {
      if (waived && !isActive) return;
      const pos = v.position_mm;
      if (!Array.isArray(pos) || pos.length < 2) return;
      const [sx, sy] = this.view.worldToScreen(pos[0], pos[1]);
      if (sx < -40 || sx > this.view.cssW + 40 || sy < -40 || sy > this.view.cssH + 40) return;

      if (isActive) {
        // Prominent yellow target crosshair + optional secondary position link
        ctx.strokeStyle = color;
        ctx.lineWidth = 2.4;
        ctx.beginPath();
        ctx.arc(sx, sy, 14, 0, TAU);
        ctx.stroke();
        ctx.beginPath();
        ctx.moveTo(sx - 20, sy);
        ctx.lineTo(sx - 7, sy);
        ctx.moveTo(sx + 7, sy);
        ctx.lineTo(sx + 20, sy);
        ctx.moveTo(sx, sy - 20);
        ctx.lineTo(sx, sy - 7);
        ctx.moveTo(sx, sy + 7);
        ctx.lineTo(sx, sy + 20);
        ctx.stroke();

        const sec = v.secondary_position_mm;
        if (Array.isArray(sec) && sec.length === 2) {
          const [tx, ty] = this.view.worldToScreen(sec[0], sec[1]);
          ctx.setLineDash([6, 4]);
          ctx.beginPath();
          ctx.moveTo(sx, sy);
          ctx.lineTo(tx, ty);
          ctx.stroke();
          ctx.setLineDash([]);
          ctx.beginPath();
          ctx.arc(tx, ty, 7, 0, TAU);
          ctx.stroke();
        }

        // High-contrast label tag
        const lbl = v.code || "DRC";
        ctx.font = "700 11px ui-monospace, Consolas, monospace";
        const tw = ctx.measureText(lbl).width + 10;
        const bx = Math.max(4, Math.min(this.view.cssW - tw - 4, sx + 16));
        const by = Math.max(4, Math.min(this.view.cssH - 22, sy - 22));
        ctx.fillStyle = "rgba(11, 15, 20, 0.94)";
        ctx.fillRect(bx, by, tw, 18);
        ctx.strokeStyle = color;
        ctx.lineWidth = 1.2;
        ctx.strokeRect(bx, by, tw, 18);
        ctx.fillStyle = color;
        ctx.textAlign = "left";
        ctx.textBaseline = "middle";
        ctx.fillText(lbl, bx + 5, by + 9);
      } else {
        // Subtle violation pin marker
        ctx.strokeStyle = color;
        ctx.fillStyle = "rgba(11, 15, 20, 0.85)";
        ctx.lineWidth = 1.6;
        ctx.beginPath();
        ctx.moveTo(sx, sy - 7);
        ctx.lineTo(sx + 7, sy + 5);
        ctx.lineTo(sx - 7, sy + 5);
        ctx.closePath();
        ctx.fill();
        ctx.stroke();
      }
    };

    const drcList = this.audit.drc?.violations || [];
    const drcMeta = this.audit.drc_meta || [];
    for (let i = 0; i < drcList.length; i++) {
      const isAct = this.activeFinding?.domain === "drc" && this.activeFinding?.index === i;
      if (!isAct) drawMarker(drcList[i], Boolean(drcMeta[i]?.waived), false);
    }
    const ercList = this.audit.erc?.violations || [];
    const ercMeta = this.audit.erc_meta || [];
    for (let i = 0; i < ercList.length; i++) {
      const isAct = this.activeFinding?.domain === "erc" && this.activeFinding?.index === i;
      if (!isAct) drawMarker(ercList[i], Boolean(ercMeta[i]?.waived), false);
    }
    if (this.activeFinding?.violation) {
      drawMarker(this.activeFinding.violation, false, true);
    }
    ctx.restore();
  }
}
