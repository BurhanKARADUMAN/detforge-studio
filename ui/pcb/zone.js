// Interactive copper zone drawing (`Z`), polygon vertex editing (drag vertex, double-click edge
// to insert vertex, Del to remove vertex), and stateless Rust copper pour refill (`B`).

import { EDA_THEME, isCopperLayer } from "./doc.js";
import { appendItems, emptyItems, idAllocator, replaceItems } from "./edit.js";
import { pcbT } from "./i18n.js";

const r6 = (v) => {
  const n = Math.round(v * 1e6) / 1e6;
  return n === 0 ? 0 : n;
};

function distSegPt(px, py, a, b) {
  const vx = b[0] - a[0];
  const vy = b[1] - a[1];
  const l2 = vx * vx + vy * vy;
  if (l2 <= 1e-18) return Math.hypot(px - a[0], py - a[1]);
  const t = Math.max(0, Math.min(1, ((px - a[0]) * vx + (py - a[1]) * vy) / l2));
  return Math.hypot(px - (a[0] + t * vx), py - (a[1] + t * vy));
}

function orient2d(o, a, b) {
  return (a[0] - o[0]) * (b[1] - o[1]) - (a[1] - o[1]) * (b[0] - o[0]);
}

function onSegment(a, b, q) {
  return (
    Math.abs(orient2d(a, b, q)) < 1e-9 &&
    q[0] >= Math.min(a[0], b[0]) - 1e-9 &&
    q[0] <= Math.max(a[0], b[0]) + 1e-9 &&
    q[1] >= Math.min(a[1], b[1]) - 1e-9 &&
    q[1] <= Math.max(a[1], b[1]) + 1e-9
  );
}

/** Unsigned polygon area `[mm^2]` via shoelace formula. */
export function polygonAreaMm2(poly) {
  if (!Array.isArray(poly) || poly.length < 3) return 0;
  let sum2 = 0;
  for (let i = 0; i < poly.length; i++) {
    const a = poly[i];
    const b = poly[(i + 1) % poly.length];
    sum2 += a[0] * b[1] - b[0] * a[1];
  }
  return Math.abs(0.5 * sum2);
}

/** True when `poly` has >= 3 vertices, non-degenerate edges, non-zero area, and no self-intersections. */
export function polygonIsSimple(poly) {
  if (!Array.isArray(poly) || poly.length < 3) return false;
  const n = poly.length;
  for (let i = 0; i < n; i++) {
    const a = poly[i];
    const b = poly[(i + 1) % n];
    if (Math.hypot(b[0] - a[0], b[1] - a[1]) < 0.01) return false;
  }
  for (let i = 0; i < n; i++) {
    const a = poly[i];
    const b = poly[(i + 1) % n];
    for (let j = i + 1; j < n; j++) {
      const c = poly[j];
      const d = poly[(j + 1) % n];
      if (j === i + 1 || (i === 0 && j === n - 1)) {
        const [far1, far2] = j === i + 1 ? [a, d] : [b, c];
        const shared = j === i + 1 ? b : a;
        if (onSegment(shared, far1, far2) || onSegment(shared, far2, far1)) return false;
        continue;
      }
      if (orient2d(a, b, c) * orient2d(a, b, d) < 0 && orient2d(c, d, a) * orient2d(c, d, b) < 0) {
        return false;
      }
      if (onSegment(a, b, c) || onSegment(a, b, d) || onSegment(c, d, a) || onSegment(c, d, b)) {
        return false;
      }
    }
  }
  return polygonAreaMm2(poly) > 1e-3;
}

export class PcbZoneTool {
  constructor(doc, view, ui) {
    this.doc = doc;
    this.view = view;
    this.ui = ui;
    this.drawing = null; // { layer, pts: [[x, y], ...] }
    this.edit = null; // { zoneId, vertex: -1, hot: null, drag: null, previewPoly: null }
    this._filling = false;
    this._fillSeq = 0;
  }

  get isDrawing() {
    return Boolean(this.drawing && this.drawing.pts.length > 0);
  }

  get isDraggingVertex() {
    return Boolean(this.edit?.drag);
  }

  reset() {
    this.drawing = null;
    this.edit = null;
  }

  cancel() {
    if (this.edit?.drag) {
      this.edit = { zoneId: this.edit.zoneId, vertex: this.edit.vertex, hot: null, drag: null, previewPoly: null };
      this.view.requestRender();
      return true;
    }
    if (this.drawing) {
      this.drawing = null;
      this.refreshHud();
      this.view.requestRender();
      return true;
    }
    return false;
  }

  /** Currently selected single zone (when editing polygon vertices directly in Select or Zone tool). */
  selectedZone() {
    const sel = this.view.selection;
    if (sel.length === 1 && sel[0]?.entityType === "zone") return sel[0];
    return null;
  }

  activeCopperLayer() {
    const act = this.view.activeLayer;
    if (isCopperLayer(act) && this.doc.copperLayers.includes(act)) return act;
    return this.doc.copperLayers[0] || "F.Cu";
  }

  _snap(world) {
    return [r6(this.view.snapCoord(world[0])), r6(this.view.snapCoord(world[1]))];
  }

  refreshHud() {
    if (this.view.tool !== "zone") return;
    const layer = this.drawing?.layer || this.activeCopperLayer();
    if (!this.drawing || !this.drawing.pts.length) {
      this.ui.setHud(pcbT("hudZoneIdle", { layer }));
      return;
    }
    const pts = this.drawing.pts;
    const cur = this.view.cursorWorld.inside ? this._snap([this.view.cursorWorld.rawX, this.view.cursorWorld.rawY]) : null;
    const preview = cur && Math.hypot(cur[0] - pts[pts.length - 1][0], cur[1] - pts[pts.length - 1][1]) > 1e-4
      ? [...pts, cur]
      : pts;
    const area = preview.length >= 3 ? polygonAreaMm2(preview) : 0;
    this.ui.setHud(
      pcbT("hudZoneDraw", {
        layer,
        n: pts.length,
        area: area.toFixed(1),
      }),
    );
  }

  // --- Drawing a new polygon zone (`Z` tool) ----------------------------------------------------

  pointerMove(world) {
    if (this.view.tool === "zone") {
      if (this.drawing) {
        this.refreshHud();
        this.view.requestRender();
      }
      return true;
    }
    const z = this.selectedZone();
    if (z && this.view.tool === "select") {
      const hot = this.pickHandle(z, world);
      const prev = this.edit?.hot || null;
      if (JSON.stringify(hot) !== JSON.stringify(prev)) {
        this.edit = {
          zoneId: z.id,
          vertex: this.edit?.zoneId === z.id ? this.edit.vertex : -1,
          hot,
          drag: null,
          previewPoly: null,
        };
        this.view.requestRender();
      }
    }
    return false;
  }

  click(world) {
    if (this.view.tool !== "zone") return false;
    const pt = this._snap(world);
    const layer = this.drawing?.layer || this.activeCopperLayer();
    if (!this.drawing) {
      this.drawing = { layer, pts: [pt] };
      this.refreshHud();
      this.view.requestRender();
      return true;
    }
    const pts = this.drawing.pts;
    // Clicking near the starting vertex closes the polygon when >= 3 vertices exist
    if (pts.length >= 3) {
      const [sx0, sy0] = this.view.worldToScreen(pts[0][0], pts[0][1]);
      const [sx1, sy1] = this.view.worldToScreen(world[0], world[1]);
      if (Math.hypot(sx1 - sx0, sy1 - sy0) <= 11) {
        this.finishDrawing();
        return true;
      }
    }
    const last = pts[pts.length - 1];
    if (Math.hypot(pt[0] - last[0], pt[1] - last[1]) < 0.01) return true;
    pts.push(pt);
    this.refreshHud();
    this.view.requestRender();
    return true;
  }

  doubleClick(world) {
    if (this.view.tool === "zone") {
      if (this.drawing && this.drawing.pts.length >= 3) {
        // Remove duplicated vertex from the preceding click if dblclick added an identical point
        const pts = this.drawing.pts;
        if (pts.length >= 4 && Math.hypot(pts[pts.length - 1][0] - pts[pts.length - 2][0], pts[pts.length - 1][1] - pts[pts.length - 2][1]) < 0.01) {
          pts.pop();
        }
        this.finishDrawing();
      }
      return true;
    }
    // Double-clicking an edge of a selected zone inserts a new vertex on that edge
    const z = this.selectedZone();
    if (z && this.view.tool === "select") {
      const hit = this.pickHandle(z, world);
      if (hit?.kind === "edge") {
        const at = this._snap(world);
        const rawZ = this.doc.raw.zones.find((item) => item.id === z.id);
        if (!rawZ) return false;
        const nextPoly = [...rawZ.poly.slice(0, hit.index + 1), at, ...rawZ.poly.slice(hit.index + 1)];
        if (!polygonIsSimple(nextPoly)) {
          this.ui.message(pcbT("msgBadZonePoly"));
          return true;
        }
        this._commitZonePoly(rawZ, nextPoly, hit.index + 1);
        return true;
      }
    }
    return false;
  }

  stepBack() {
    if (!this.drawing || !this.drawing.pts.length) return false;
    this.drawing.pts.pop();
    if (!this.drawing.pts.length) this.drawing = null;
    this.refreshHud();
    this.view.requestRender();
    return true;
  }

  finishDrawing() {
    if (!this.drawing || this.drawing.pts.length < 3) {
      this.ui.message(pcbT("msgZoneNeed3"));
      return false;
    }
    const poly = this.drawing.pts.slice();
    const layer = this.drawing.layer;
    if (!polygonIsSimple(poly)) {
      this.ui.message(pcbT("msgBadZonePoly"));
      return false;
    }
    this.drawing = null;
    this.refreshHud();
    this.view.requestRender();
    this.ui.openZone?.({ poly, layer });
    return true;
  }

  // --- Selected-zone vertex editing (drag vertex, insert vertex, delete vertex) -----------------

  pickHandle(zone, world) {
    if (!zone || !Array.isArray(zone.poly) || zone.poly.length < 3) return null;
    const s = this.view.cam.pxPerMm;
    for (let i = 0; i < zone.poly.length; i++) {
      const p = zone.poly[i];
      if (Math.hypot(p[0] - world[0], p[1] - world[1]) * s <= 9) {
        return { kind: "vertex", index: i };
      }
    }
    const tol = 7 / s;
    for (let i = 0; i < zone.poly.length; i++) {
      const a = zone.poly[i];
      const b = zone.poly[(i + 1) % zone.poly.length];
      if (distSegPt(world[0], world[1], a, b) <= tol) {
        return { kind: "edge", index: i };
      }
    }
    return null;
  }

  /** Try clicking a vertex handle on a selected zone; returns true if consumed. */
  tryClickVertex(world) {
    const z = this.selectedZone();
    if (!z) return false;
    const hit = this.pickHandle(z, world);
    if (hit?.kind === "vertex") {
      this.edit = { zoneId: z.id, vertex: hit.index, hot: hit, drag: null, previewPoly: null };
      this.view.requestRender();
      return true;
    }
    if (this.edit?.zoneId === z.id) {
      this.edit.vertex = -1;
      this.view.requestRender();
    }
    return false;
  }

  /** Try starting a vertex drag on a selected zone; returns true if consumed. */
  tryDragStart(world) {
    const z = this.selectedZone();
    if (!z) return false;
    const hit = this.pickHandle(z, world);
    if (hit?.kind !== "vertex") return false;
    const rawZ = this.doc.raw.zones.find((item) => item.id === z.id);
    if (!rawZ) return false;
    this.edit = {
      zoneId: z.id,
      vertex: hit.index,
      hot: hit,
      drag: { rawZone: rawZ, index: hit.index },
      previewPoly: rawZ.poly.slice(),
    };
    this.view.requestRender();
    return true;
  }

  dragMove(world) {
    if (!this.edit?.drag) return false;
    const { rawZone, index } = this.edit.drag;
    const pt = this._snap(world);
    const nextPoly = rawZone.poly.map((p, i) => (i === index ? pt : p));
    this.edit.previewPoly = nextPoly;
    this.view.requestRender();
    return true;
  }

  dragEnd() {
    if (!this.edit?.drag) return false;
    const { rawZone, index } = this.edit.drag;
    const nextPoly = this.edit.previewPoly;
    this.edit = { zoneId: rawZone.id, vertex: index, hot: null, drag: null, previewPoly: null };
    if (nextPoly && JSON.stringify(nextPoly) !== JSON.stringify(rawZone.poly)) {
      if (polygonIsSimple(nextPoly)) {
        this._commitZonePoly(rawZone, nextPoly, index);
      } else {
        this.ui.message(pcbT("msgBadZonePoly"));
      }
    }
    this.view.requestRender();
    return true;
  }

  /** Delete the currently focused vertex of a selected zone; returns true if consumed. */
  tryRemoveVertex() {
    const z = this.selectedZone();
    if (!z || this.edit?.zoneId !== z.id || !(this.edit.vertex >= 0)) return false;
    const rawZ = this.doc.raw.zones.find((item) => item.id === z.id);
    if (!rawZ || rawZ.poly.length <= 3) {
      this.ui.message(pcbT("msgZoneMin3"));
      return true;
    }
    const nextPoly = rawZ.poly.filter((_, i) => i !== this.edit.vertex);
    if (!polygonIsSimple(nextPoly)) {
      this.ui.message(pcbT("msgBadZonePoly"));
      return true;
    }
    this._commitZonePoly(rawZ, nextPoly, -1);
    return true;
  }

  _commitZonePoly(rawZone, nextPoly, nextVertex) {
    const updated = { ...rawZone, poly: nextPoly };
    delete updated.fill; // outline changed -> old fill is stale until B refill
    this.doc.commit(
      pcbT("cmdZoneEdit"),
      replaceItems(this.doc.raw, { ...emptyItems(), zones: [updated] }),
      [`zone:${rawZone.id}`],
    );
    this.edit = { zoneId: rawZone.id, vertex: nextVertex, hot: null, drag: null, previewPoly: null };
    this.ui.message(pcbT("msgZoneStale"));
  }

  // --- Zone creation & Rust copper pour refill (`B`) --------------------------------------------

  async createZone(poly, fields) {
    if (!this.doc.raw || !polygonIsSimple(poly)) {
      this.ui.message(pcbT("msgBadZonePoly"));
      return null;
    }
    const newId = idAllocator(this.doc.raw);
    const id = newId("zone");
    const zone = {
      id,
      net: String(fields.net || "").trim(),
      layer: String(fields.layer || this.activeCopperLayer()),
      poly: poly.map(([x, y]) => [r6(x), r6(y)]),
      clearance: Math.max(0, Number(fields.clearance) || 0.25),
      min_width: Math.max(0.05, Number(fields.min_width) || 0.2),
      thermal: {
        gap: Math.max(0.05, Number(fields.thermal_gap) || 0.25),
        spoke: Math.max(0.05, Number(fields.thermal_spoke) || 0.3),
      },
      priority: Math.round(Number(fields.priority) || 0),
    };
    const withZone = appendItems(this.doc.raw, { ...emptyItems(), zones: [zone] });
    this.view.setTool("select");

    // Compute initial Rust fill immediately so creation + fill is one clean undoable command
    const res = await this._requestFill(withZone);
    if (res?.doc) {
      this.doc.commit(pcbT("cmdZoneAdd"), res.doc, [`zone:${id}`], []);
      this._announceFill(res.report);
      return res.report;
    }
    this.doc.commit(pcbT("cmdZoneAdd"), withZone, [`zone:${id}`], []);
    return null;
  }

  async refillAll() {
    if (!this.doc.raw) return null;
    if (!this.doc.raw.zones?.length) {
      this.ui.message(pcbT("msgNoZones"));
      return null;
    }
    const keepSel = this.view.selection.map((e) => e.uid);
    const res = await this._requestFill(this.doc.raw);
    if (!res?.doc) return null;
    this.doc.commit(pcbT("cmdFillZones"), res.doc, keepSel, keepSel);
    this._announceFill(res.report);
    return res.report;
  }

  async _requestFill(rawDoc) {
    const seq = ++this._fillSeq;
    this._filling = true;
    try {
      const resp = await fetch("/api/pcb-doc/convert", {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({ mode: "fill_zones", doc: rawDoc }),
      });
      const data = await resp.json().catch(() => null);
      if (seq !== this._fillSeq) return null;
      if (!resp.ok) {
        this.ui.message(pcbT("msgZoneFillErr", { err: data?.error || `HTTP ${resp.status}` }));
        return null;
      }
      return data;
    } catch (err) {
      if (seq === this._fillSeq) {
        this.ui.message(pcbT("msgZoneFillErr", { err: err?.message || String(err) }));
      }
      return null;
    } finally {
      if (seq === this._fillSeq) this._filling = false;
    }
  }

  _announceFill(report) {
    if (!report) return;
    const emptyNetZone = (report.zones || []).find((z) => z.net && z.island_count === 0);
    if (emptyNetZone) {
      this.ui.message(
        pcbT("msgZoneEmptyNet", {
          net: emptyNetZone.net === "0" ? "GND (0)" : emptyNetZone.net,
          layer: emptyNetZone.layer,
        }),
      );
      return;
    }
    this.ui.message(
      pcbT("msgZoneFilled", {
        zones: report.total_zones,
        islands: report.total_islands,
        area: Number(report.total_copper_area_mm2 || 0).toFixed(1),
        ms: Math.round(Number(report.elapsed_ms || 0)),
      }),
    );
  }

  // --- Overlays (canvas in CSS pixels) ---------------------------------------------------------

  draw(ctx) {
    // 1. Live drawing preview when `Z` tool is active
    if (this.view.tool === "zone" && this.drawing && this.drawing.pts.length) {
      const { layer, pts } = this.drawing;
      const color = EDA_THEME.layers[layer]?.color || "#38bdf8";
      const cur = this.view.cursorWorld.inside
        ? this._snap([this.view.cursorWorld.rawX, this.view.cursorWorld.rawY])
        : null;
      const screenPts = pts.map((p) => this.view.worldToScreen(p[0], p[1]));
      const curScr = cur ? this.view.worldToScreen(cur[0], cur[1]) : null;
      const candidate = cur ? [...pts, cur] : pts;
      const invalid = candidate.length >= 3 && !polygonIsSimple(candidate);

      ctx.save();
      if (screenPts.length >= 2) {
        ctx.beginPath();
        screenPts.forEach((p, i) => (i ? ctx.lineTo(p[0], p[1]) : ctx.moveTo(p[0], p[1])));
        if (curScr) ctx.lineTo(curScr[0], curScr[1]);
        ctx.closePath();
        ctx.fillStyle = invalid ? "rgba(248, 113, 113, 0.14)" : "rgba(56, 189, 248, 0.12)";
        ctx.fill();
      }
      ctx.beginPath();
      screenPts.forEach((p, i) => (i ? ctx.lineTo(p[0], p[1]) : ctx.moveTo(p[0], p[1])));
      ctx.strokeStyle = invalid ? "#f87171" : color;
      ctx.lineWidth = 2;
      ctx.stroke();

      if (curScr) {
        const last = screenPts[screenPts.length - 1];
        ctx.beginPath();
        ctx.moveTo(last[0], last[1]);
        ctx.lineTo(curScr[0], curScr[1]);
        if (screenPts.length >= 2) ctx.lineTo(screenPts[0][0], screenPts[0][1]);
        ctx.setLineDash([5, 4]);
        ctx.strokeStyle = invalid ? "#f87171" : "#ffffff";
        ctx.lineWidth = 1.4;
        ctx.stroke();
        ctx.setLineDash([]);
      }

      // Vertex handles + close-loop indicator on vertex 0
      screenPts.forEach(([x, y], i) => {
        const closing =
          i === 0 &&
          pts.length >= 3 &&
          curScr &&
          Math.hypot(curScr[0] - x, curScr[1] - y) <= 11;
        ctx.fillStyle = closing ? "#4ade80" : i === 0 ? "#ffffff" : "#0b0f14";
        ctx.strokeStyle = closing ? "#4ade80" : color;
        ctx.lineWidth = closing ? 2 : 1.5;
        ctx.beginPath();
        if (closing) ctx.arc(x, y, 6, 0, Math.PI * 2);
        else ctx.rect(x - 3.5, y - 3.5, 7, 7);
        ctx.fill();
        ctx.stroke();
      });
      ctx.restore();
    }

    // 2. Draggable vertex handles on a single selected zone
    const z = this.selectedZone();
    if (!z || this.view.tool === "route") return;
    const poly = this.edit?.zoneId === z.id && this.edit.previewPoly ? this.edit.previewPoly : z.poly;
    if (!poly || poly.length < 3) return;
    const isPreview = Boolean(this.edit?.zoneId === z.id && this.edit.previewPoly);
    const bad = isPreview && !polygonIsSimple(poly);
    const color = bad ? "#f87171" : "#38bdf8";

    ctx.save();
    if (isPreview) {
      ctx.beginPath();
      poly.forEach((p, i) => {
        const [x, y] = this.view.worldToScreen(p[0], p[1]);
        if (i) ctx.lineTo(x, y);
        else ctx.moveTo(x, y);
      });
      ctx.closePath();
      ctx.strokeStyle = color;
      ctx.lineWidth = 2;
      ctx.setLineDash([5, 3]);
      ctx.stroke();
      ctx.setLineDash([]);
    }
    const hot = this.edit?.zoneId === z.id ? this.edit.hot : null;
    if (hot?.kind === "edge" && !isPreview) {
      const a = this.view.worldToScreen(...poly[hot.index]);
      const b = this.view.worldToScreen(...poly[(hot.index + 1) % poly.length]);
      ctx.beginPath();
      ctx.moveTo(a[0], a[1]);
      ctx.lineTo(b[0], b[1]);
      ctx.strokeStyle = "#ffffff";
      ctx.lineWidth = 2.6;
      ctx.stroke();
    }
    poly.forEach((p, i) => {
      const [x, y] = this.view.worldToScreen(p[0], p[1]);
      const active = this.edit?.zoneId === z.id && (this.edit.vertex === i || (hot?.kind === "vertex" && hot.index === i));
      ctx.fillStyle = active ? "#ffffff" : "#0b0f14";
      ctx.strokeStyle = active ? "#ffffff" : color;
      ctx.lineWidth = 1.6;
      ctx.beginPath();
      ctx.rect(x - 4, y - 4, 8, 8);
      ctx.fill();
      ctx.stroke();
    });
    ctx.restore();
  }
}
