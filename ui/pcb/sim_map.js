// Colour maps of the board simulation: cells of a solver map -> picture, colour scale, value under the
// pointer. The same map is painted on the 2D editor, on the realistic 2D view and on the faces of the
// 3D view. Cells are drawn as solved, without smoothing, in exactly the colours of the scale.

import { EDA_THEME } from "./doc.js";
import { pcbT } from "./i18n.js";
import { appendPadToPath, appendPolyToPath } from "./view.js";

/** One hue per quantity, dark = low to light = high (lightness always grows). */
export const RAMPS = EDA_THEME.sim.ramps;

const rgb = (hex) => [1, 3, 5].map((i) => parseInt(hex.slice(i, i + 2), 16));
const clamp = (v, lo, hi) => Math.max(lo, Math.min(hi, v));

/** Colour `[r, g, b]` (0-255) at `t` in [0, 1] of a ramp. */
export function rampColor(kind, t) {
  const stops = RAMPS[kind].map(rgb);
  const p = clamp(Number.isFinite(t) ? t : 0, 0, 1) * (stops.length - 1);
  const i = Math.min(stops.length - 2, Math.floor(p));
  return stops[i].map((c, k) => Math.round(c + (p - i) * (stops[i + 1][k] - c)));
}

/** Digits after the point that keep differences inside `span` readable. */
export const digitsFor = (span) => (span > 0 ? clamp(Math.ceil(-Math.log10(span)) + 2, 0, 9) : 3);

const UNITS = { voltage: "V", density: "A/mm²", temperature: "°C" };

/**
 * Map of one quantity on every layer it was solved on, with one scale for all of them.
 * `raw` holds the layer maps of the server. `cap` ends the scale below the maximum: the density at a
 * corner of the copper grows without limit with a finer grid, so its scale ends at the 99th percentile.
 */
export function buildSimMap(kind, raw, {
  cap = null, reference = null, subject = "", caseLabel = "", caseDetail = "",
} = {}) {
  const field = { voltage: "voltage_v", density: "density_a_mm2", temperature: "temp_c" }[kind];
  let lo = Infinity;
  let hi = -Infinity;
  for (const m of raw) {
    for (const v of m[field]) {
      if (v === null) continue;
      if (v < lo) lo = v;
      if (v > hi) hi = v;
    }
  }
  if (!(hi >= lo)) return null;
  const peak = hi;
  if (kind === "density") lo = 0;
  const capped = cap !== null && cap > lo && cap < hi;
  if (capped) hi = cap;
  const span = hi - lo;
  const layers = new Map();
  for (const m of raw) {
    const canvas = document.createElement("canvas");
    canvas.width = m.nx;
    canvas.height = m.ny;
    const ctx = canvas.getContext("2d");
    const img = ctx.createImageData(m.nx, m.ny);
    m[field].forEach((v, i) => {
      if (v === null) return;
      img.data.set(rampColor(kind, span > 0 ? (v - lo) / span : 0.5), 4 * i);
      img.data[4 * i + 3] = 255;
    });
    ctx.putImageData(img, 0, 0);
    layers.set(m.layer, {
      canvas, x0: m.x0_mm, y0: m.y0_mm, nx: m.nx, ny: m.ny, values: m[field],
      dx: m.cell_x_mm ?? m.cell_mm, dy: m.cell_y_mm ?? m.cell_mm,
    });
  }
  return {
    kind, unit: UNITS[kind], lo, hi, peak, capped, layers, reference, subject, caseLabel, caseDetail,
    digits: digitsFor(span), stale: false,
  };
}

/** Solved value of the cell at a board point, or null where the map has none. */
export function sampleMap(map, layer, x, y) {
  const m = map?.layers.get(layer);
  if (!m) return null;
  const [i, j] = [Math.floor((x - m.x0) / m.dx), Math.floor((y - m.y0) / m.dy)];
  return i >= 0 && j >= 0 && i < m.nx && j < m.ny ? m.values[j * m.nx + i] : null;
}

/** Value with its unit; a voltage also says how far it is from the source. */
export function valueText(map, v) {
  if (v === null || v === undefined) return pcbT("simNoValue");
  const text = `${v.toFixed(map.digits)} ${map.unit}`;
  if (map.kind !== "voltage" || map.reference === null) return text;
  const mv = 1e3 * (map.reference - v);
  return `${text} (${pcbT("simDropShort", { mv: mv.toFixed(digitsFor(1e3 * (map.hi - map.lo))) })})`;
}

const outlines = new WeakMap(); // raw document -> layer -> paths
const trackOutlines = new WeakMap(); // raw document -> layer -> track + via paths

function outlineOf(doc, layer) {
  if (!outlines.has(doc.raw)) outlines.set(doc.raw, new Map());
  const byLayer = outlines.get(doc.raw);
  if (!byLayer.has(layer)) {
    const path = new Path2D();
    for (const p of doc.pads) if (p.layers.includes(layer)) appendPadToPath(path, p, 0);
    const side = layer === "F.Cu" ? "top" : layer === "B.Cu" ? "bottom" : null;
    for (const part of doc.parts) if (part.side === side && part.hullPoly) appendPolyToPath(path, part.hullPoly, true);
    appendPolyToPath(path, doc.outlinePoly, true);
    byLayer.set(layer, path);
  }
  return byLayer.get(layer);
}

function tracksOf(doc, layer) {
  if (!trackOutlines.has(doc.raw)) trackOutlines.set(doc.raw, new Map());
  const byLayer = trackOutlines.get(doc.raw);
  if (!byLayer.has(layer)) {
    const path = new Path2D();
    for (const t of doc.tracks) if (t.layer === layer && t.pts?.length >= 2) appendPolyToPath(path, t.pts, false);
    for (const v of doc.vias) {
      if (!doc.viaSpansLayer(v, layer)) continue;
      const r = 0.5 * v.dia;
      path.moveTo(v.x + r, v.y);
      path.arc(v.x, v.y, r, 0, Math.PI * 2);
    }
    byLayer.set(layer, path);
  }
  return byLayer.get(layer);
}

/** Paint the map of `layer`; `ctx` maps board millimetres (y up) to pixels, `px` is mm per pixel. */
export function paintMap(ctx, map, doc, layer, px, { alpha = 1, showTracks = false } = {}) {
  const m = map?.layers.get(layer);
  if (!m) return false;
  ctx.save();
  ctx.imageSmoothingEnabled = false;
  const prevAlpha = ctx.globalAlpha;
  ctx.globalAlpha = prevAlpha * clamp(alpha, 0, 1);
  ctx.drawImage(m.canvas, m.x0, m.y0, m.nx * m.dx, m.ny * m.dy);
  ctx.globalAlpha = prevAlpha;
  if (showTracks) {
    const tPath = tracksOf(doc, layer);
    ctx.lineCap = "round";
    ctx.lineJoin = "round";
    ctx.strokeStyle = EDA_THEME.sim.outlineDark;
    ctx.lineWidth = 3.0 * px;
    ctx.stroke(tPath);
    ctx.strokeStyle = EDA_THEME.sim.trackLight;
    ctx.lineWidth = 1.25 * px;
    ctx.stroke(tPath);
  }
  // Pads and parts for orientation: dark under light, so they show on both ends of the scale
  const path = outlineOf(doc, layer);
  ctx.strokeStyle = EDA_THEME.sim.outlineDark;
  ctx.lineWidth = 2.6 * px;
  ctx.stroke(path);
  ctx.strokeStyle = EDA_THEME.sim.outlineLight;
  ctx.lineWidth = 0.9 * px;
  ctx.stroke(path);
  ctx.restore();
  return true;
}

/** Colour scale with the quantity, its ends and the value under the pointer. */
export class SimLegend {
  constructor(parent, id) {
    const div = (cls, tag = "div") => {
      const e = document.createElement(tag);
      e.className = cls;
      return e;
    };
    this.root = div("pcb-sim-legend hidden");
    this.root.id = id;
    this.title = div("pcb-sim-legend-title");
    this.badge = div("pcb-sim-stale-badge hidden", "span");
    const head = div("pcb-sim-legend-head");
    head.append(this.title, this.badge);
    this.bar = div("pcb-sim-legend-bar hidden", "canvas");
    this.bar.width = 256;
    this.bar.height = 1;
    this.ticks = div("pcb-sim-legend-ticks");
    this.ticks.setAttribute("translate", "no");
    this.note = div("pcb-sim-legend-note");
    this.value = div("pcb-sim-legend-value");
    this.root.append(head, this.bar, this.ticks, this.note, this.value);
    parent.append(this.root);
  }

  show(map, layerText, note = "") {
    this.map = map;
    for (const e of [this.root, this.bar]) e.classList.toggle("hidden", !map);
    if (!map) return;
    const baseTitle = [pcbT(`simQ_${map.kind}`), map.subject, layerText].filter(Boolean).join(" · ");
    this.title.textContent = map.caseLabel ? `${baseTitle} — ${map.caseLabel}` : baseTitle;
    this.badge.textContent = pcbT("simStale");
    this.badge.classList.toggle("hidden", !map.stale);
    const ctx = this.bar.getContext("2d");
    for (let i = 0; i < 256; i++) {
      ctx.fillStyle = `rgb(${rampColor(map.kind, map.hi > map.lo ? i / 255 : 0.5).join(",")})`;
      ctx.fillRect(i, 0, 1, 1);
    }
    const ends = map.hi > map.lo ? [map.lo, 0.5 * (map.lo + map.hi), map.hi] : [map.lo];
    this.ticks.replaceChildren(...ends.map((v, i) => {
      const s = document.createElement("span");
      s.textContent = `${map.capped && i === ends.length - 1 ? "≥ " : ""}${v.toFixed(map.digits)}${i === ends.length - 1 ? ` ${map.unit}` : ""}`;
      return s;
    }));
    const cap = map.capped ? pcbT("simCapNote", { max: map.peak.toFixed(map.digits), unit: map.unit }) : "";
    this.note.textContent = [map.caseDetail, cap, note].filter(Boolean).join(" · ");
    this.setValue(null);
  }

  /** `point` is `{ x, y, layer }` on the board, or null when the pointer is elsewhere. */
  setValue(point) {
    if (!this.map) return;
    this.value.textContent = point
      ? pcbT("simCursor", {
        x: point.x.toFixed(2), y: point.y.toFixed(2),
        v: valueText(this.map, sampleMap(this.map, point.layer, point.x, point.y)),
      })
      : pcbT("simCursorHint");
  }
}
