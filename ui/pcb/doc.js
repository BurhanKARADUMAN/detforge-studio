// Client-side PCB document model (`detforge.pcb/v2`), command stack, geometry resolver,
// MST ratsnest builder, and synthetic 5,000-pad / 20,000-track stress-test generator.

export const EDA_THEME = {
  bg: "#0b0f14",
  gridMinor: "rgba(148, 163, 184, 0.08)",
  gridMajor: "rgba(148, 163, 184, 0.19)",
  gridOrigin: "rgba(56, 189, 248, 0.35)",
  selection: "#ffffff",
  hover: "rgba(255, 255, 255, 0.65)",
  ratsnest: "rgba(186, 210, 236, 0.75)",
  viaRing: "#cfd8e3",
  drillHole: "#0b0f14",
  drillRim: "rgba(226, 232, 240, 0.45)",
  boardFill: "#17212d",
  dimColor: "#cbd5e1",
  violation: "#facc15", // must stand apart from every copper color
  padText: "#1b1308",
  sch: {
    body: "#1b2430", outline: "#c98b86", pin: "#c98b86", pinText: "#a9b8cb", refdes: "#7dd3fc", value: "#e2e8f0",
    wire: "#6fbf8b", label: "#e8e4c9", power: "#f0b27a", open: "#facc15", highlight: "#ffffff", frame: "#38bdf8",
  },
  sim: {
    ramps: {
      voltage: ["#173a6e", "#2f6fc4", "#7fb5f0", "#e6f2ff"],
      density: ["#43206e", "#8a48c8", "#c79bf0", "#f8eeff"],
      temperature: ["#5e2208", "#c0520f", "#f3a34e", "#fff1da"],
    },
    outlineDark: "rgba(8, 12, 18, 0.78)",
    outlineLight: "rgba(255, 255, 255, 0.85)",
    trackLight: "rgba(224, 242, 254, 0.92)",
    backdrop: "rgba(9, 13, 20, 0.62)",
  },
  asm: {
    crystal: "#63c7e6", coupling: "#e6c65c", sipm: "#a88be0", board: "#b9a56a", parts: "#8d97a6", enclosure: "#a9bdd2",
    collision: "#ff4b4b", collisionEdge: "#ffd6d6", edge: "#dbe6f2", measure: "#facc15", mark: "#ffffff",
    label: "rgba(11, 15, 20, 0.92)", background: "#131820",
  },
  layers: {
    "F.Cu": { color: "#c2524a", pad: "#dfa965", group: "copper", defaultVisible: true, defaultOpacity: 0.92, drawOrder: 40 },
    "In1.Cu": { color: "#6fb58a", pad: "#a5d3b4", group: "copper", defaultVisible: true, defaultOpacity: 0.85, drawOrder: 30 },
    "In2.Cu": { color: "#c08a4a", pad: "#dcb98c", group: "copper", defaultVisible: true, defaultOpacity: 0.85, drawOrder: 25 },
    "B.Cu": { color: "#4f86c6", pad: "#93bbe6", group: "copper", defaultVisible: true, defaultOpacity: 0.88, drawOrder: 20 },
    "F.SilkS": { color: "#e8e4c9", group: "tech", defaultVisible: true, defaultOpacity: 0.9, drawOrder: 70 },
    "B.SilkS": { color: "#c9b3bd", group: "tech", defaultVisible: true, defaultOpacity: 0.75, drawOrder: 65 },
    "F.Mask": { color: "#4f8f5c", group: "tech", defaultVisible: false, defaultOpacity: 0.32, drawOrder: 55 },
    "B.Mask": { color: "#3b6ea5", group: "tech", defaultVisible: false, defaultOpacity: 0.32, drawOrder: 50 },
    "F.Paste": { color: "#a0aec0", group: "tech", defaultVisible: false, defaultOpacity: 0.45, drawOrder: 58 },
    "B.Paste": { color: "#718096", group: "tech", defaultVisible: false, defaultOpacity: 0.45, drawOrder: 52 },
    "F.CrtYd": { color: "#9a7fc0", group: "tech", defaultVisible: true, defaultOpacity: 0.5, drawOrder: 75 },
    "B.CrtYd": { color: "#7d6a99", group: "tech", defaultVisible: true, defaultOpacity: 0.45, drawOrder: 72 },
    "F.Fab": { color: "#afafaf", group: "tech", defaultVisible: true, defaultOpacity: 0.5, drawOrder: 62 },
    "B.Fab": { color: "#787878", group: "tech", defaultVisible: true, defaultOpacity: 0.4, drawOrder: 60 },
    "Edge.Cuts": { color: "#d0d2cd", group: "tech", defaultVisible: true, defaultOpacity: 1.0, drawOrder: 90 },
    Ratsnest: { color: "#9bb4cc", group: "assist", defaultVisible: true, defaultOpacity: 0.8, drawOrder: 85 },
  },
};

export const CANONICAL_LAYER_ORDER = [
  "F.Cu",
  "In1.Cu",
  "In2.Cu",
  "B.Cu",
  "F.SilkS",
  "B.SilkS",
  "F.Mask",
  "B.Mask",
  "F.Paste",
  "B.Paste",
  "F.CrtYd",
  "B.CrtYd",
  "F.Fab",
  "B.Fab",
  "Edge.Cuts",
  "Ratsnest",
];

export const COPPER_LAYERS = ["F.Cu", "In1.Cu", "In2.Cu", "B.Cu"];

export function isCopperLayer(layer) {
  return COPPER_LAYERS.includes(layer);
}

/** Undo/redo stack of `{ label, do, undo }` commands. */
export class CommandStack {
  constructor(limit = 200) {
    this.limit = limit;
    this.undoList = [];
    this.redoList = [];
    this._listeners = new Set();
  }
  onChange(fn) {
    this._listeners.add(fn);
    return () => this._listeners.delete(fn);
  }
  _emit() {
    for (const fn of this._listeners) fn();
  }
  execute(cmd) {
    cmd.do();
    this.undoList.push(cmd);
    if (this.undoList.length > this.limit) this.undoList.shift();
    this.redoList = [];
    this._emit();
  }
  undo() {
    const cmd = this.undoList.pop();
    if (!cmd) return false;
    cmd.undo();
    this.redoList.push(cmd);
    this._emit();
    return true;
  }
  redo() {
    const cmd = this.redoList.pop();
    if (!cmd) return false;
    cmd.do();
    this.undoList.push(cmd);
    this._emit();
    return true;
  }
  clear() {
    this.undoList = [];
    this.redoList = [];
    this._emit();
  }
  canUndo() {
    return this.undoList.length > 0;
  }
  canRedo() {
    return this.redoList.length > 0;
  }
}

/** Sample a 3-point circular arc (a -> mid -> b) in mathematical Y-up mm. */
export function sampleArcPoints(a, mid, b, steps = 16) {
  if (!a || !mid || !b) return [a, b].filter(Boolean);
  const [ax, ay] = a;
  const [mx, my] = mid;
  const [bx, by] = b;
  const d = 2 * (ax * (my - by) + mx * (by - ay) + bx * (ay - my));
  if (!Number.isFinite(d) || Math.abs(d) < 1e-9) return [a, b];
  const a2 = ax * ax + ay * ay;
  const m2 = mx * mx + my * my;
  const b2 = bx * bx + by * by;
  const ux = (a2 * (my - by) + m2 * (by - ay) + b2 * (ay - my)) / d;
  const uy = (a2 * (bx - mx) + m2 * (ax - bx) + b2 * (mx - ax)) / d;
  const r = Math.hypot(ax - ux, ay - uy);
  if (!Number.isFinite(r) || r <= 1e-6 || r > 1e6) return [a, b];
  const ta = Math.atan2(ay - uy, ax - ux);
  const tm = Math.atan2(my - uy, mx - ux);
  const tb = Math.atan2(by - uy, bx - ux);
  const modTau = (x) => ((x % (2 * Math.PI)) + 2 * Math.PI) % (2 * Math.PI);
  const dAm = modTau(tm - ta);
  const dAb = modTau(tb - ta);
  const sweep = dAm < dAb ? dAb : -modTau(ta - tb);
  const n = Math.max(4, steps);
  const pts = [];
  for (let k = 0; k <= n; k++) {
    if (k === 0) pts.push([ax, ay]);
    else if (k === n) pts.push([bx, by]);
    else {
      const ang = ta + (sweep * k) / n;
      pts.push([ux + r * Math.cos(ang), uy + r * Math.sin(ang)]);
    }
  }
  return pts;
}

export function flipLayerName(layer, isBottom) {
  if (!isBottom || !layer) return layer;
  if (layer.startsWith("F.")) return "B." + layer.slice(2);
  if (layer.startsWith("B.")) return "F." + layer.slice(2);
  return layer;
}

function expandPadLayers(rawLayers, kind, isBottom, copperLayers) {
  const list = Array.isArray(rawLayers) && rawLayers.length
    ? rawLayers
    : kind === "thru_hole"
      ? ["*.Cu", "*.Mask"]
      : kind === "np_thru_hole"
        ? ["*.Mask"]
        : ["F.Cu", "F.Mask", "F.Paste"];
  const out = new Set();
  for (const raw of list) {
    if (raw === "*.Cu") {
      for (const cu of copperLayers) out.add(cu);
    } else if (raw === "*.Mask") {
      out.add("F.Mask");
      out.add("B.Mask");
    } else if (raw === "*.Paste") {
      out.add("F.Paste");
      out.add("B.Paste");
    } else if (raw === "*.SilkS") {
      out.add("F.SilkS");
      out.add("B.SilkS");
    } else {
      out.add(flipLayerName(raw, isBottom));
    }
  }
  return [...out];
}

export function localToWorld(part, lx, ly) {
  const isBottom = String(part.side || "top").toLowerCase() === "bottom";
  const mx = isBottom ? -lx : lx;
  const rad = ((Number(part.rot) || 0) * Math.PI) / 180;
  const c = Math.cos(rad);
  const s = Math.sin(rad);
  return [
    (Number(part.x) || 0) + mx * c - ly * s,
    (Number(part.y) || 0) + mx * s + ly * c,
  ];
}

export function pointInPolygon(x, y, poly) {
  let inside = false;
  for (let i = 0, j = poly.length - 1; i < poly.length; j = i++) {
    const [xi, yi] = poly[i];
    const [xj, yj] = poly[j];
    if (yi > y !== yj > y && x < ((xj - xi) * (y - yi)) / (yj - yi) + xi) inside = !inside;
  }
  return inside;
}

/** Is (x, y) within `tol` of the pad's (rotated) rectangle? */
export function padContains(p, x, y, tol) {
  const rad = (-(p.rot || 0) * Math.PI) / 180;
  const dx = x - p.x;
  const dy = y - p.y;
  const lx = dx * Math.cos(rad) - dy * Math.sin(rad);
  const ly = dx * Math.sin(rad) + dy * Math.cos(rad);
  return Math.abs(lx) <= 0.5 * p.w + tol && Math.abs(ly) <= 0.5 * p.h + tol;
}

export function distToPolyline(x, y, pts) {
  let best = Infinity;
  for (let i = 1; i < pts.length; i++) {
    const [ax, ay] = pts[i - 1];
    const vx = pts[i][0] - ax;
    const vy = pts[i][1] - ay;
    const l2 = vx * vx + vy * vy;
    const t = l2 > 0 ? Math.max(0, Math.min(1, ((x - ax) * vx + (y - ay) * vy) / l2)) : 0;
    best = Math.min(best, Math.hypot(x - ax - t * vx, y - ay - t * vy));
  }
  return best;
}

/**
 * Airwires still missing per net. Pads, track ends, vias and computed zone fills are joined where
 * they touch on a shared copper layer; a minimum spanning tree (Prim) then links the pad groups
 * that remain apart. A zone without a computed fill joins nothing.
 */
export function buildRatsnest(netMap, tracks, vias, zones, copperLayers) {
  const TOL = 0.01;
  const CELL = 2;
  const byNet = new Map();
  const items = (net) => {
    let e = byNet.get(net);
    if (!e) {
      e = { tracks: [], vias: [], islands: [] };
      byNet.set(net, e);
    }
    return e;
  };
  for (const t of tracks) if (t.net) items(t.net).tracks.push(t);
  for (const v of vias) if (v.net) items(v.net).vias.push(v);
  for (const z of zones) {
    if (!z.net) continue;
    for (const poly of z.fill || []) items(z.net).islands.push({ layer: z.layer, poly });
  }

  const out = [];
  for (const ne of netMap.values()) {
    const pads = ne.pads;
    if (pads.length < 2) continue;
    const g = items(ne.name);
    const nodes = [];
    for (const p of pads) nodes.push({ kind: "pad", ref: p, layers: p.layers.filter(isCopperLayer), bbox: p.bbox });
    for (const t of g.tracks) nodes.push({ kind: "track", ref: t, layers: [t.layer], bbox: t.bbox });
    for (const v of g.vias) {
      const i0 = copperLayers.indexOf(v.from);
      const i1 = copperLayers.indexOf(v.to);
      const layers = i0 < 0 || i1 < 0
        ? [v.from, v.to]
        : copperLayers.slice(Math.min(i0, i1), Math.max(i0, i1) + 1);
      nodes.push({ kind: "via", ref: v, layers, bbox: v.bbox });
    }

    const parent = Int32Array.from({ length: nodes.length + g.islands.length }, (_, i) => i);
    const find = (i) => {
      while (parent[i] !== i) {
        parent[i] = parent[parent[i]];
        i = parent[i];
      }
      return i;
    };
    const join = (i, j) => {
      parent[find(i)] = find(j);
    };

    // Anchor points of each item are looked up in a grid of the other items' bounding boxes
    const grid = new Map();
    nodes.forEach((nd, i) => {
      const [x0, y0, x1, y1] = nd.bbox;
      for (let ix = Math.floor((x0 - TOL) / CELL); ix <= Math.floor((x1 + TOL) / CELL); ix++) {
        for (let iy = Math.floor((y0 - TOL) / CELL); iy <= Math.floor((y1 + TOL) / CELL); iy++) {
          const k = `${ix},${iy}`;
          if (grid.has(k)) grid.get(k).push(i);
          else grid.set(k, [i]);
        }
      }
    });
    const touches = (nd, x, y) => {
      if (nd.kind === "pad") return padContains(nd.ref, x, y, TOL);
      if (nd.kind === "via") return Math.hypot(x - nd.ref.x, y - nd.ref.y) <= 0.5 * nd.ref.dia + TOL;
      return distToPolyline(x, y, nd.ref.pts) <= 0.5 * nd.ref.width + TOL;
    };
    nodes.forEach((nd, i) => {
      const anchors = nd.kind === "track" ? [nd.ref.a, nd.ref.b] : [[nd.ref.x, nd.ref.y]];
      for (const [x, y] of anchors) {
        for (const j of grid.get(`${Math.floor(x / CELL)},${Math.floor(y / CELL)}`) || []) {
          if (j === i || find(i) === find(j)) continue;
          if (nd.layers.some((l) => nodes[j].layers.includes(l)) && touches(nodes[j], x, y)) join(i, j);
        }
        g.islands.forEach((isl, k) => {
          if (nd.layers.includes(isl.layer) && pointInPolygon(x, y, isl.poly)) join(i, nodes.length + k);
        });
      }
    });

    // Prim over pads; distance inside one copper group is zero, so only real gaps give an edge
    const n = pads.length;
    const group = pads.map((_, i) => find(i));
    const used = new Uint8Array(n);
    const minD = new Float64Array(n).fill(Infinity);
    const from = new Int32Array(n).fill(-1);
    minD[0] = 0;
    for (let step = 0; step < n; step++) {
      let u = -1;
      for (let i = 0; i < n; i++) if (!used[i] && (u < 0 || minD[i] < minD[u])) u = i;
      used[u] = 1;
      const pu = pads[u];
      if (from[u] >= 0 && group[from[u]] !== group[u]) {
        const q = pads[from[u]];
        out.push({ net: ne.name, ax: q.x, ay: q.y, bx: pu.x, by: pu.y });
      }
      for (let v = 0; v < n; v++) {
        if (used[v]) continue;
        const d = group[u] === group[v] ? 0 : Math.hypot(pu.x - pads[v].x, pu.y - pads[v].y);
        if (d < minD[v]) {
          minD[v] = d;
          from[v] = u;
        }
      }
    }
  }
  return out;
}

export class PcbDocument {
  constructor() {
    this.raw = null;
    this.commands = new CommandStack();
    this.copperLayers = ["F.Cu", "B.Cu"];
    this.availableLayers = [];
    this.outlinePoly = [];
    this.outlineSegments = [];
    this.cutouts = [];
    this.parts = [];
    this.pads = [];
    this.tracks = [];
    this.vias = [];
    this.zones = [];
    this.texts = [];
    this.dims = [];
    this.nets = [];
    this.netMap = new Map();
    this.ratsnest = [];
    this.bounds = { minX: 0, minY: 0, maxX: 60, maxY: 40, width: 60, height: 40 };
    this.syntheticPerf = false;
    this.savedRaw = null;
    /** Called after every edit, undo or redo with the uids to select. */
    this.onEdited = null;
  }

  load(rawDoc, opts = {}) {
    this.raw = rawDoc;
    this.savedRaw = rawDoc;
    this.syntheticPerf = Boolean(opts.syntheticPerf);
    this._resolve();
    this.commands.clear();
    return this;
  }

  /** Resolve a partial document (items being moved or placed): geometry only, no airwires. */
  loadFragment(rawDoc) {
    this.raw = rawDoc;
    this._resolve(false);
    return this;
  }

  /**
   * Replace the document by `after` as one undoable command. Raw documents are never changed in
   * place: `after` shares every untouched object with the current one, so undo restores the exact
   * earlier document.
   */
  commit(label, after, selAfter = null, selBefore = null) {
    const before = this.raw;
    if (after === before) return false;
    const set = (raw, sel) => {
      this.raw = raw;
      this._resolve();
      this.onEdited?.(sel);
    };
    this.commands.execute({
      label,
      do: () => set(after, selAfter),
      undo: () => set(before, selBefore ?? selAfter),
    });
    return true;
  }

  get dirty() {
    return this.raw !== this.savedRaw;
  }

  markSaved() {
    this.savedRaw = this.raw;
  }

  /** Entity with this uid, or null when it is not in the document. */
  find(uid) {
    if (!this._byUid) {
      this._byUid = new Map();
      for (const list of [this.parts, this.pads, this.tracks, this.vias, this.zones, this.texts]) {
        for (const e of list) this._byUid.set(e.uid, e);
      }
    }
    return this._byUid.get(uid) || null;
  }

  get name() {
    return this.raw?.name || "Untitled PCB";
  }

  get schema() {
    return this.raw?.schema || "detforge.pcb/v2";
  }

  get rules() {
    const r = this.raw?.rules || {};
    return {
      defaultTraceWidthMm: Number(r.default_trace_width_mm) || 0.25,
      minTraceWidthMm: Number(r.min_trace_width_mm) || 0.15,
      maxTraceWidthMm: Number.isFinite(Number(r.max_trace_width_mm)) ? Number(r.max_trace_width_mm) : null,
      minClearanceMm: Number(r.min_clearance_mm) || 0.15,
      minHoleToCopperMm: Number(r.min_hole_to_copper_mm) || 0.25,
      edgeClearanceMm: Number.isFinite(Number(r.edge_clearance_mm)) ? Number(r.edge_clearance_mm) : 0.3,
      defaultViaDiaMm: Number(r.default_via_dia_mm) || 0.6,
      minViaDiaMm: Number(r.min_via_dia_mm) || 0.6,
      defaultViaDrillMm: Number(r.default_via_drill_mm) || 0.3,
      minViaDrillMm: Number(r.min_via_drill_mm) || 0.3,
      minAnnularRingMm: Number(r.min_annular_ring_mm) || 0.125,
      allowBlindBuried: Boolean(r.allow_blind_buried),
      allowViaInPad: Boolean(r.allow_via_in_pad),
      netClasses: r.net_classes && typeof r.net_classes === "object" ? r.net_classes : {},
    };
  }

  /** Effective routing and clearance rules for `netName`, inheriting its net class overrides. */
  rulesForNet(netName) {
    const r = this.rules;
    const clean = String(netName || "").trim();
    let entry = clean ? this.netMap.get(clean) : null;
    if (!entry && clean) {
      const low = clean.toLowerCase();
      for (const n of this.netMap.values()) {
        if (n.name.toLowerCase() === low) {
          entry = n;
          break;
        }
      }
    }
    const className = entry?.class || "default";
    let cls = r.netClasses[className] || null;
    if (!cls && className) {
      const lowCls = className.toLowerCase();
      for (const [k, v] of Object.entries(r.netClasses)) {
        if (k.toLowerCase() === lowCls) {
          cls = v;
          break;
        }
      }
    }
    const rawW = Number(cls?.trace_width_mm) || r.defaultTraceWidthMm;
    const traceWidthMm = r.maxTraceWidthMm
      ? Math.min(r.maxTraceWidthMm, Math.max(r.minTraceWidthMm, rawW))
      : Math.max(r.minTraceWidthMm, rawW);
    const maxV = Number.isFinite(Number(cls?.max_voltage_v)) ? Number(cls.max_voltage_v) : null;
    let ipcClr = 0;
    if (maxV !== null && maxV >= 0) {
      // IPC-2221B Table 6-1 Column B4 (external coated), matching board.rs
      if (maxV <= 30) ipcClr = 0.05;
      else if (maxV <= 100) ipcClr = 0.13;
      else if (maxV <= 300) ipcClr = 0.4;
      else if (maxV <= 500) ipcClr = 0.8;
      else ipcClr = 0.8 + 0.00305 * (maxV - 500);
    }
    const clearanceMm = Math.max(r.minClearanceMm, Number(cls?.clearance_mm) || 0, ipcClr);
    const viaDrillMm = Math.max(r.minViaDrillMm, Number(cls?.via_drill_mm) || r.defaultViaDrillMm);
    const viaDiaMm = Math.max(
      r.minViaDiaMm,
      viaDrillMm + 2 * r.minAnnularRingMm,
      Number(cls?.via_dia_mm) || r.defaultViaDiaMm,
    );
    const diffPairGapMm = Number.isFinite(Number(cls?.diff_pair_gap_mm)) && Number(cls.diff_pair_gap_mm) > 0
      ? Number(cls.diff_pair_gap_mm)
      : null;
    return {
      net: entry?.name || clean,
      className,
      traceWidthMm,
      clearanceMm,
      viaDiaMm,
      viaDrillMm,
      diffPairGapMm,
      edgeClearanceMm: r.edgeClearanceMm,
      holeClearanceMm: r.minHoleToCopperMm,
      allowViaInPad: r.allowViaInPad,
      allowBlindBuried: r.allowBlindBuried,
      maxVoltageV: maxV,
    };
  }

  /** True if `via` connects through copper `layer`. */
  viaSpansLayer(via, layer) {
    const i = this.copperLayers.indexOf(layer);
    const f = this.copperLayers.indexOf(via.from);
    const t = this.copperLayers.indexOf(via.to);
    if (i < 0 || f < 0 || t < 0) return via.from === layer || via.to === layer;
    return i >= Math.min(f, t) && i <= Math.max(f, t);
  }

  _resolve(withRatsnest = true) {
    const doc = this.raw;
    if (!doc) return;
    this._byUid = null;

    // 1. Copper layers from stackup
    const stackLayers = Array.isArray(doc.board?.stackup?.layers) ? doc.board.stackup.layers : [];
    const cuList = [];
    for (const l of stackLayers) {
      if (String(l.kind || "").toLowerCase() === "copper" || isCopperLayer(l.name)) {
        if (isCopperLayer(l.name) && !cuList.includes(l.name)) cuList.push(l.name);
      }
    }
    this.copperLayers = cuList.length >= 2 ? cuList : ["F.Cu", "B.Cu"];
    // Canonical order filtered for stackup (hide In1/In2 on 2-layer boards unless tracks exist there)
    const usedInner = new Set();
    for (const t of doc.tracks || []) {
      if (t.layer === "In1.Cu" || t.layer === "In2.Cu") usedInner.add(t.layer);
    }
    for (const z of doc.zones || []) {
      if (z.layer === "In1.Cu" || z.layer === "In2.Cu") usedInner.add(z.layer);
    }
    this.availableLayers = CANONICAL_LAYER_ORDER.filter((name) => {
      if (name === "In1.Cu" || name === "In2.Cu") {
        return this.copperLayers.includes(name) || usedInner.has(name);
      }
      return true;
    });

    // 2. Outline polygon & bounds
    const rawOutline = Array.isArray(doc.board?.outline) ? doc.board.outline : [];
    const outlinePoly = [];
    const outlineSegs = [];
    let minX = Infinity;
    let minY = Infinity;
    let maxX = -Infinity;
    let maxY = -Infinity;
    const expandBBox = (x, y) => {
      if (!Number.isFinite(x) || !Number.isFinite(y)) return;
      if (x < minX) minX = x;
      if (x > maxX) maxX = x;
      if (y < minY) minY = y;
      if (y > maxY) maxY = y;
    };

    for (const seg of rawOutline) {
      if (!seg?.a || !seg?.b) continue;
      if (seg.kind === "arc" && seg.mid) {
        const pts = sampleArcPoints(seg.a, seg.mid, seg.b, 16);
        outlineSegs.push(pts);
        for (let i = 0; i < pts.length - 1; i++) {
          outlinePoly.push(pts[i]);
          expandBBox(pts[i][0], pts[i][1]);
        }
        expandBBox(seg.b[0], seg.b[1]);
      } else {
        outlineSegs.push([seg.a, seg.b]);
        outlinePoly.push(seg.a);
        expandBBox(seg.a[0], seg.a[1]);
        expandBBox(seg.b[0], seg.b[1]);
      }
    }
    this.outlinePoly = outlinePoly;
    this.outlineSegments = outlineSegs;
    this.cutouts = Array.isArray(doc.board?.cutouts) ? doc.board.cutouts : [];

    // 3. Parts, footprints & pads
    const footprints = doc.footprints || {};
    const parts = [];
    const pads = [];
    const netMap = new Map();
    const ensureNet = (netName) => {
      const name = String(netName || "").trim();
      if (!name) return null;
      let entry = netMap.get(name);
      if (!entry) {
        entry = { id: "", name, class: "default", pads: [], padCount: 0, trackCount: 0, viaCount: 0, lengthMm: 0 };
        netMap.set(name, entry);
      }
      return entry;
    };
    for (const n of doc.nets || []) {
      const e = ensureNet(n.name);
      if (e) {
        e.id = n.id || "";
        e.class = n.class || "default";
      }
    }

    for (const rawPart of doc.parts || []) {
      const fp = footprints[rawPart.footprint_ref] || null;
      const isBottom = String(rawPart.side || "top").toLowerCase() === "bottom";
      const padNets = rawPart.pad_nets || {};
      const partPads = [];
      let padSeq = 0;

      let pMinX = Infinity;
      let pMinY = Infinity;
      let pMaxX = -Infinity;
      let pMaxY = -Infinity;
      const expandPart = (x, y) => {
        if (x < pMinX) pMinX = x;
        if (x > pMaxX) pMaxX = x;
        if (y < pMinY) pMinY = y;
        if (y > pMaxY) pMaxY = y;
      };

      const rawPads = Array.isArray(fp?.pads) ? fp.pads : [];
      for (const rp of rawPads) {
        const [wx, wy] = localToWorld(rawPart, Number(rp.x) || 0, Number(rp.y) || 0);
        const w = Math.max(0.05, Number(rp.w) || 0.5);
        const h = Math.max(0.05, Number(rp.h) || w);
        // A bottom-side part is mirrored in X, which reverses the pad's own rotation
        const rot = ((Number(rawPart.rot) || 0) + (isBottom ? -1 : 1) * (Number(rp.rot) || 0)) % 360;
        const layers = expandPadLayers(rp.layers, rp.kind, isBottom, this.copperLayers);
        const net = String(padNets[rp.num] || "").trim();
        const halfR = 0.5 * Math.hypot(w, h);
        const padObj = {
          entityType: "pad",
          uid: `pad:${rawPart.id}:${padSeq++}`,
          partId: rawPart.id,
          refdes: rawPart.refdes,
          num: String(rp.num ?? ""),
          kind: rp.kind || "smd",
          shape: rp.shape || "rect",
          x: wx,
          y: wy,
          w,
          h,
          rot,
          drill: Number.isFinite(Number(rp.drill)) ? Number(rp.drill) : null,
          roundrectRatio: Number.isFinite(Number(rp.roundrect_ratio)) ? Number(rp.roundrect_ratio) : 0.25,
          layers,
          net,
          side: isBottom ? "bottom" : "top",
          bbox: [wx - halfR, wy - halfR, wx + halfR, wy + halfR],
        };
        pads.push(padObj);
        partPads.push(padObj);
        expandPart(wx - halfR, wy - halfR);
        expandPart(wx + halfR, wy + halfR);
        expandBBox(wx, wy);
        if (net) {
          const ne = ensureNet(net);
          if (ne) {
            ne.padCount += 1;
            ne.pads.push(padObj);
          }
        }
      }

      // `hullPoly` is only the pick / selection frame. `crtydPoly` is drawn on the CrtYd layer and
      // stays null when the footprint defines no courtyard: no geometry is invented.
      let crtydPoly = null;
      let hullPoly = null;
      if (fp?.courtyard) {
        const c = fp.courtyard;
        crtydPoly = [
          localToWorld(rawPart, c.min_x, c.min_y),
          localToWorld(rawPart, c.max_x, c.min_y),
          localToWorld(rawPart, c.max_x, c.max_y),
          localToWorld(rawPart, c.min_x, c.max_y),
        ];
        for (const [cx, cy] of crtydPoly) {
          expandPart(cx, cy);
          expandBBox(cx, cy);
        }
        hullPoly = crtydPoly;
      } else if (Number.isFinite(pMinX)) {
        const m = 0.25;
        hullPoly = [
          [pMinX - m, pMinY - m],
          [pMaxX + m, pMinY - m],
          [pMaxX + m, pMaxY + m],
          [pMinX - m, pMaxY + m],
        ];
      } else {
        const x = Number(rawPart.x) || 0;
        const y = Number(rawPart.y) || 0;
        hullPoly = [
          [x - 1, y - 1],
          [x + 1, y - 1],
          [x + 1, y + 1],
          [x - 1, y + 1],
        ];
        expandPart(x - 1, y - 1);
        expandPart(x + 1, y + 1);
      }

      // Footprint graphics transformed to world
      const graphics = [];
      for (const g of fp?.graphics || []) {
        const layer = flipLayerName(g.layer || "F.SilkS", isBottom);
        const width = Number(g.width) || 0.12;
        if (g.kind === "line" && g.a && g.b) {
          graphics.push({
            kind: "line",
            layer,
            width,
            a: localToWorld(rawPart, g.a[0], g.a[1]),
            b: localToWorld(rawPart, g.b[0], g.b[1]),
          });
        } else if (g.kind === "circle" && g.center && Number(g.radius) > 0) {
          graphics.push({
            kind: "circle",
            layer,
            width,
            center: localToWorld(rawPart, g.center[0], g.center[1]),
            radius: Number(g.radius),
          });
        } else if (g.kind === "rect" && g.a && g.b) {
          const [x0, y0] = g.a;
          const [x1, y1] = g.b;
          graphics.push({
            kind: "poly",
            layer,
            width,
            closed: true,
            poly: [
              localToWorld(rawPart, x0, y0),
              localToWorld(rawPart, x1, y0),
              localToWorld(rawPart, x1, y1),
              localToWorld(rawPart, x0, y1),
            ],
          });
        } else if (Array.isArray(g.poly) && g.poly.length >= 2) {
          graphics.push({
            kind: "poly",
            layer,
            width,
            closed: g.kind === "polygon",
            poly: g.poly.map((p) => localToWorld(rawPart, p[0], p[1])),
          });
        }
      }

      const partObj = {
        entityType: "part",
        uid: `part:${rawPart.id}`,
        id: rawPart.id,
        refdes: rawPart.refdes || rawPart.id,
        value: rawPart.value || "",
        mpn: rawPart.mpn || "",
        footprintRef: rawPart.footprint_ref || "",
        x: Number(rawPart.x) || 0,
        y: Number(rawPart.y) || 0,
        rot: Number(rawPart.rot) || 0,
        side: isBottom ? "bottom" : "top",
        locked: Boolean(rawPart.locked),
        model3d: rawPart.model3d || null,
        datasheet: rawPart.datasheet || null,
        pads: partPads,
        courtyardPoly: crtydPoly,
        hullPoly,
        crtydLayer: isBottom ? "B.CrtYd" : "F.CrtYd",
        silkLayer: isBottom ? "B.SilkS" : "F.SilkS",
        fabLayer: isBottom ? "B.Fab" : "F.Fab",
        graphics,
        bbox: [pMinX, pMinY, pMaxX, pMaxY],
      };
      parts.push(partObj);
    }

    // 4. Tracks
    const tracks = [];
    for (const rt of doc.tracks || []) {
      if (!rt?.a || !rt?.b) continue;
      const width = Math.max(0.05, Number(rt.width) || 0.25);
      const hw = 0.5 * width;
      const pts = rt.arc_mid ? sampleArcPoints(rt.a, rt.arc_mid, rt.b, 12) : [rt.a, rt.b];
      let len = 0;
      let tMinX = Infinity;
      let tMinY = Infinity;
      let tMaxX = -Infinity;
      let tMaxY = -Infinity;
      for (let i = 0; i < pts.length; i++) {
        const [x, y] = pts[i];
        if (x < tMinX) tMinX = x;
        if (x > tMaxX) tMaxX = x;
        if (y < tMinY) tMinY = y;
        if (y > tMaxY) tMaxY = y;
        expandBBox(x, y);
        if (i > 0) len += Math.hypot(x - pts[i - 1][0], y - pts[i - 1][1]);
      }
      const net = String(rt.net || "").trim();
      const trObj = {
        entityType: "track",
        uid: `track:${rt.id}`,
        id: rt.id,
        net,
        layer: rt.layer || "F.Cu",
        width,
        a: rt.a,
        b: rt.b,
        arcMid: rt.arc_mid || null,
        pts,
        lengthMm: len,
        bbox: [tMinX - hw, tMinY - hw, tMaxX + hw, tMaxY + hw],
      };
      tracks.push(trObj);
      if (net) {
        const ne = ensureNet(net);
        if (ne) {
          ne.trackCount += 1;
          ne.lengthMm += len;
        }
      }
    }

    // 5. Vias
    const vias = [];
    for (const rv of doc.vias || []) {
      const x = Number(rv.x) || 0;
      const y = Number(rv.y) || 0;
      const dia = Math.max(0.15, Number(rv.dia) || 0.6);
      const drill = Math.max(0.08, Math.min(dia * 0.9, Number(rv.drill) || 0.3));
      const r = 0.5 * dia;
      const net = String(rv.net || "").trim();
      expandBBox(x, y);
      vias.push({
        entityType: "via",
        uid: `via:${rv.id}`,
        id: rv.id,
        net,
        x,
        y,
        dia,
        drill,
        from: rv.from || "F.Cu",
        to: rv.to || "B.Cu",
        bbox: [x - r, y - r, x + r, y + r],
      });
      if (net) {
        const ne = ensureNet(net);
        if (ne) ne.viaCount += 1;
      }
    }

    // 6. Zones
    const zones = [];
    for (const rz of doc.zones || []) {
      const poly = Array.isArray(rz.poly) ? rz.poly : [];
      if (poly.length < 3) continue;
      let zMinX = Infinity;
      let zMinY = Infinity;
      let zMaxX = -Infinity;
      let zMaxY = -Infinity;
      for (const [x, y] of poly) {
        if (x < zMinX) zMinX = x;
        if (x > zMaxX) zMaxX = x;
        if (y < zMinY) zMinY = y;
        if (y > zMaxY) zMaxY = y;
        expandBBox(x, y);
      }
      const fillList = Array.isArray(rz.fill) ? rz.fill : null;
      let fillAreaMm2 = 0;
      if (fillList) {
        for (const isl of fillList) {
          if (!Array.isArray(isl) || isl.length < 3) continue;
          let sum2 = 0;
          for (let k = 0; k < isl.length; k++) {
            const a = isl[k];
            const b = isl[(k + 1) % isl.length];
            sum2 += a[0] * b[1] - b[0] * a[1];
          }
          fillAreaMm2 += Math.abs(0.5 * sum2);
        }
      }
      zones.push({
        entityType: "zone",
        uid: `zone:${rz.id}`,
        id: rz.id,
        net: String(rz.net || "").trim(),
        layer: rz.layer || "F.Cu",
        poly,
        fill: fillList,
        islandCount: fillList ? fillList.length : 0,
        fillAreaMm2,
        clearance: Number.isFinite(Number(rz.clearance)) ? Number(rz.clearance) : 0.25,
        minWidth: Number(rz.min_width) || 0.2,
        thermalGap: Number(rz.thermal?.gap) || 0.25,
        thermalSpoke: Number(rz.thermal?.spoke) || 0.3,
        priority: Number(rz.priority) || 0,
        bbox: [zMinX, zMinY, zMaxX, zMaxY],
      });
    }

    // 7. Texts & dims
    const texts = (doc.texts || []).map((tx) => {
      const x = Number(tx.x) || 0;
      const y = Number(tx.y) || 0;
      const sz = Math.max(0.3, Number(tx.size) || 1.0);
      const estW = Math.max(sz, String(tx.text || "").length * sz * 0.62);
      const rad = ((Number(tx.rot) || 0) * Math.PI) / 180;
      const [ac, as] = [Math.abs(Math.cos(rad)), Math.abs(Math.sin(rad))];
      const hx = 0.5 * estW * ac + 0.6 * sz * as;
      const hy = 0.5 * estW * as + 0.6 * sz * ac;
      return {
        entityType: "text",
        uid: `text:${tx.id}`,
        id: tx.id,
        text: String(tx.text || ""),
        layer: tx.layer || "F.SilkS",
        x,
        y,
        size: sz,
        thickness: Number(tx.thickness) || 0.15,
        rot: Number(tx.rot) || 0,
        bbox: [x - hx, y - hy, x + hx, y + hy],
      };
    });

    const dims = (doc.dims || []).map((dm) => ({
      entityType: "dim",
      uid: `dim:${dm.id}`,
      id: dm.id,
      layer: dm.layer || "F.Fab",
      a: dm.a || [0, 0],
      b: dm.b || [0, 0],
      offset: Number(dm.offset) || 0,
      text: dm.text || null,
    }));

    // 8. Ratsnest: airwires only between pads the copper does not already join
    const ratsnest = withRatsnest
      ? buildRatsnest(netMap, tracks, vias, zones, this.copperLayers)
      : [];

    if (!Number.isFinite(minX)) {
      minX = 0;
      minY = 0;
      maxX = 60;
      maxY = 40;
    }

    this.parts = parts;
    this.pads = pads;
    this.tracks = tracks;
    this.vias = vias;
    this.zones = zones;
    this.texts = texts;
    this.dims = dims;
    this.netMap = netMap;
    this.nets = [...netMap.values()].sort((a, b) => a.name.localeCompare(b.name));
    this.ratsnest = ratsnest;
    this.bounds = {
      minX,
      minY,
      maxX,
      maxY,
      width: Math.max(1, maxX - minX),
      height: Math.max(1, maxY - minY),
    };
  }
}

/**
 * Generates a deterministic synthetic `detforge.pcb/v2` board with `padCount` pads (default 5,000)
 * and `trackCount` track segments (default 20,000) strictly for frame-time benchmarking.
 */
export function buildSyntheticPerfDoc(padCount = 5000, trackCount = 20000) {
  const padsPerPart = 100;
  const partCount = Math.ceil(padCount / padsPerPart);
  const cols = 10;
  const rows = Math.ceil(partCount / cols);
  const pitchX = 24;
  const pitchY = 24;
  const boardW = cols * pitchX + 20;
  const boardH = rows * pitchY + 20;

  const fpPads = [];
  for (let r = 0; r < 10; r++) {
    for (let c = 0; c < 10; c++) {
      fpPads.push({
        num: String(r * 10 + c + 1),
        kind: (r === 0 && c === 0) ? "thru_hole" : "smd",
        shape: (r === 0 && c === 0) ? "circle" : "round_rect",
        x: (c - 4.5) * 1.2,
        y: (r - 4.5) * 1.2,
        rot: 0,
        w: 0.72,
        h: 0.72,
        drill: (r === 0 && c === 0) ? 0.35 : undefined,
        roundrect_ratio: 0.2,
        layers: (r === 0 && c === 0) ? ["*.Cu", "*.Mask"] : ["F.Cu", "F.Mask", "F.Paste"],
      });
    }
  }

  const parts = [];
  const nets = [];
  const netCount = 64;
  for (let i = 0; i < netCount; i++) {
    nets.push({ id: `n-${i}`, name: i === 0 ? "GND" : i === 1 ? "VCC_3V3" : `SIG_${i}`, class: "default" });
  }

  let placedPads = 0;
  for (let i = 0; i < partCount; i++) {
    const col = i % cols;
    const row = Math.floor(i / cols);
    const padNets = {};
    const take = Math.min(padsPerPart, padCount - placedPads);
    for (let p = 1; p <= take; p++) {
      padNets[String(p)] = nets[(i * 7 + p) % netCount].name;
    }
    placedPads += take;
    parts.push({
      id: `perf-u-${i}`,
      refdes: `U${i + 1}`,
      value: "BGA100",
      mpn: "",
      footprint_ref: "SYNTH_BGA100",
      x: 20 + col * pitchX,
      y: 20 + row * pitchY,
      rot: 0,
      side: "top",
      locked: false,
      pad_nets: padNets,
    });
  }

  const cuLayers = ["F.Cu", "B.Cu", "In1.Cu", "In2.Cu"];
  const tracks = new Array(trackCount);
  for (let i = 0; i < trackCount; i++) {
    const layer = cuLayers[i % 4];
    const width = i % 11 === 0 ? 0.45 : 0.2;
    const net = nets[i % netCount].name;
    const band = Math.floor(i / 40);
    const seg = i % 40;
    const horiz = (i & 1) === 0;
    const x0 = 8 + ((seg * 5.8 + (band % 7) * 0.7) % (boardW - 22));
    const y0 = 8 + ((band * 0.35 + (seg % 5) * 0.4) % (boardH - 18));
    const x1 = horiz ? x0 + 4.8 : x0 + 1.6;
    const y1 = horiz ? y0 + 0.4 : y0 + 4.2;
    tracks[i] = {
      id: `perf-t-${i}`,
      net,
      layer,
      width,
      a: [x0, y0],
      b: [x1, y1],
    };
  }

  const vias = [];
  for (let i = 0; i < 400; i++) {
    vias.push({
      id: `perf-v-${i}`,
      net: nets[i % netCount].name,
      x: 12 + (i % 25) * ((boardW - 24) / 25),
      y: 12 + Math.floor(i / 25) * ((boardH - 24) / 16),
      drill: 0.3,
      dia: 0.6,
      from: "F.Cu",
      to: "B.Cu",
    });
  }

  return {
    schema: "detforge.pcb/v2",
    name: `Synthetic Perf Benchmark (${padCount} pads, ${trackCount} tracks)`,
    board: {
      outline: [
        { kind: "line", a: [0, 0], b: [boardW, 0] },
        { kind: "line", a: [boardW, 0], b: [boardW, boardH] },
        { kind: "line", a: [boardW, boardH], b: [0, boardH] },
        { kind: "line", a: [0, boardH], b: [0, 0] },
      ],
      cutouts: [],
      thickness_mm: 1.6,
      stackup: {
        surface_finish: "ENIG",
        layers: [
          { name: "F.Mask", kind: "solder-mask", thickness_mm: 0.015, material: "LPI Solder Mask", epsilon_r: 3.5, loss_tangent: 0.025 },
          { name: "F.Cu", kind: "copper", thickness_mm: 0.035, material: "Cu 1oz", conductivity_s_m: 5.8e7, role: "signal" },
          { name: "Prepreg1", kind: "dielectric", thickness_mm: 0.2, material: "FR-4 2116", epsilon_r: 4.2, loss_tangent: 0.018 },
          { name: "In1.Cu", kind: "copper", thickness_mm: 0.035, material: "Cu 1oz", conductivity_s_m: 5.8e7, role: "plane" },
          { name: "Core", kind: "dielectric", thickness_mm: 1.03, material: "FR-4 Core", epsilon_r: 4.4, loss_tangent: 0.02 },
          { name: "In2.Cu", kind: "copper", thickness_mm: 0.035, material: "Cu 1oz", conductivity_s_m: 5.8e7, role: "plane" },
          { name: "Prepreg2", kind: "dielectric", thickness_mm: 0.2, material: "FR-4 2116", epsilon_r: 4.2, loss_tangent: 0.018 },
          { name: "B.Cu", kind: "copper", thickness_mm: 0.035, material: "Cu 1oz", conductivity_s_m: 5.8e7, role: "signal" },
          { name: "B.Mask", kind: "solder-mask", thickness_mm: 0.015, material: "LPI Solder Mask", epsilon_r: 3.5, loss_tangent: 0.025 },
        ],
      },
    },
    rules: {
      min_trace_width_mm: 0.15,
      default_trace_width_mm: 0.25,
      min_clearance_mm: 0.15,
      default_via_drill_mm: 0.3,
      default_via_dia_mm: 0.6,
    },
    nets,
    parts,
    footprints: {
      SYNTH_BGA100: {
        name: "SYNTH_BGA100",
        description: "Synthetic 100-pad benchmark array",
        pads: fpPads,
        courtyard: { min_x: -6.5, min_y: -6.5, max_x: 6.5, max_y: 6.5 },
        graphics: [],
      },
    },
    tracks,
    vias,
    zones: [],
    texts: [],
    dims: [],
    schematic: { symbols: [], wires: [], labels: [] },
  };
}
