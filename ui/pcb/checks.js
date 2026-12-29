// Copper that must not stay unnoticed, found on the document itself, however it got there (routing
// in free mode, moving a part onto a track, an opened file):
// - shorts: copper that joins two different nets, or two unconnected pads (also of the same part)
// - dangling tracks: no net, and no end reaches a pad, a netted track or via, or a netted fill
// Real pad shapes are used. Results are cached per document state (raw documents are never mutated).

import { isCopperLayer, pointInPolygon } from "./doc.js";
import { closestPtOnSeg, distPtPad, distSegPad, distSegSeg } from "./route.js";

const EPS = 1e-6;
const CELL = 2;
const NONE = Object.freeze({ shorts: [], dangling: [] });
const cache = new WeakMap();

const netLabel = (net) => (net === "0" ? "GND" : net);
const padLabel = (p) => `${p.refdes}.${p.num}`;
/** Pads with the same number in one part are one terminal, even without a net. */
const padIdentity = (p) => (p.net ? `net:${p.net}` : `pad:${p.partId}:${p.num}`);

const segments = (c) => (c.pts.length > 1 ? c.pts.slice(1).map((q, i) => [c.pts[i], q]) : [[c.pts[0], c.pts[0]]]);

/** Point of conductor `c` next to the centre of pad `p` when they touch, or null. */
function touchPad(c, p) {
  for (const [a, b] of segments(c)) {
    if (distSegPad(a, b, p).dist - c.hw <= EPS) return closestPtOnSeg([p.x, p.y], a, b).pt;
  }
  return null;
}

/** Where conductors `c` and `d` touch, or null. */
function touchCopper(c, d) {
  for (const [a, b] of segments(c)) {
    for (const [p, q] of segments(d)) {
      const r = distSegSeg(a, b, p, q);
      if (r.dist - c.hw - d.hw <= EPS) return r.pt1;
    }
  }
  return null;
}

class Grid {
  constructor() {
    this.cells = new Map();
  }

  each([x0, y0, x1, y1], fn) {
    for (let ix = Math.floor(x0 / CELL); ix <= Math.floor(x1 / CELL); ix++) {
      for (let iy = Math.floor(y0 / CELL); iy <= Math.floor(y1 / CELL); iy++) fn(`${ix},${iy}`);
    }
  }

  add(bbox, item) {
    this.each(bbox, (k) => {
      if (this.cells.has(k)) this.cells.get(k).push(item);
      else this.cells.set(k, [item]);
    });
  }

  near(bbox) {
    const out = new Set();
    this.each(bbox, (k) => {
      for (const it of this.cells.get(k) || []) {
        const b = it.bbox;
        if (b[0] <= bbox[2] && b[2] >= bbox[0] && b[1] <= bbox[3] && b[3] >= bbox[1]) out.add(it);
      }
    });
    return out;
  }
}

/** Uncached analysis of a resolved `PcbDocument`. */
export function findCopperIssues(doc) {
  const wires = [
    ...doc.tracks.map((t) => ({ ref: t, net: t.net, pts: t.pts, hw: 0.5 * t.width, bbox: t.bbox, layers: [t.layer] })),
    ...doc.vias.map((v) => ({
      ref: v, net: v.net, pts: [[v.x, v.y]], hw: 0.5 * v.dia, bbox: v.bbox,
      layers: doc.copperLayers.filter((l) => doc.viaSpansLayer(v, l)),
    })),
  ];
  const share = (a, b) => a.some((l) => isCopperLayer(l) && b.includes(l));
  const padGrid = new Grid();
  for (const p of doc.pads) padGrid.add(p.bbox, p);
  const wireGrid = new Grid();
  wires.forEach((w, i) => {
    w.i = i;
    wireGrid.add(w.bbox, w);
  });

  const parent = wires.map((_, i) => i);
  const find = (i) => {
    while (parent[i] !== i) {
      parent[i] = parent[parent[i]];
      i = parent[i];
    }
    return i;
  };

  const shorts = [];
  const loose = []; // contacts of copper without a net: [wire, identity, label, point]
  for (const w of wires) {
    for (const p of padGrid.near(w.bbox)) {
      if (!share(w.layers, p.layers) || (w.net && p.net === w.net)) continue;
      const at = touchPad(w, p);
      if (!at) continue;
      const label = p.net ? `${padLabel(p)} (${netLabel(p.net)})` : padLabel(p);
      if (w.net) shorts.push({ uids: [w.ref.uid], labels: [netLabel(w.net), label], at: [at] });
      else loose.push([w, padIdentity(p), label, at]);
    }
    for (const o of wireGrid.near(w.bbox)) {
      if (o.i <= w.i || !share(w.layers, o.layers)) continue;
      const at = touchCopper(w, o);
      if (!at) continue;
      if (w.net === o.net) parent[find(w.i)] = find(o.i);
      else if (w.net && o.net) {
        shorts.push({ uids: [w.ref.uid, o.ref.uid], labels: [netLabel(w.net), netLabel(o.net)], at: [at] });
      } else {
        const [free, netted] = w.net ? [o, w] : [w, o];
        loose.push([free, `net:${netted.net}`, netLabel(netted.net), at]);
      }
    }
  }

  // Copper without a net may continue one terminal; joining a second one is a short
  const groups = new Map();
  for (const w of wires) {
    if (w.net) continue;
    const g = groups.get(find(w.i));
    if (g) g.wires.push(w);
    else groups.set(find(w.i), { wires: [w], ends: new Map() });
  }
  for (const [w, id, label, at] of loose) {
    const { ends } = groups.get(find(w.i));
    if (!ends.has(id)) ends.set(id, { label, at });
  }
  const dangling = [];
  for (const g of groups.values()) {
    const ends = [...g.ends.values()];
    if (ends.length > 1) {
      shorts.push({ uids: g.wires.map((w) => w.ref.uid), labels: ends.map((e) => e.label), at: ends.map((e) => e.at) });
    }
    const tracks = g.wires.filter((w) => w.ref.entityType === "track");
    if (tracks.length && !g.wires.some((w) => isAnchored(w))) dangling.push(...tracks.map((w) => w.ref.uid));
  }

  /** Does an end of `w` (or the via itself) reach a pad or copper that has a net? */
  function isAnchored(w) {
    return [w.pts[0], w.pts[w.pts.length - 1]].some((q) => {
      const box = [q[0] - w.hw, q[1] - w.hw, q[0] + w.hw, q[1] + w.hw];
      for (const p of padGrid.near(box)) if (share(w.layers, p.layers) && distPtPad(q, p) <= w.hw + EPS) return true;
      for (const o of wireGrid.near(box)) {
        if (!o.net || !share(w.layers, o.layers)) continue;
        if (segments(o).some(([a, b]) => closestPtOnSeg(q, a, b).dist <= w.hw + o.hw + EPS)) return true;
      }
      return doc.zones.some((z) => z.net && w.layers.includes(z.layer) && (z.fill || []).some((f) => pointInPolygon(q[0], q[1], f)));
    });
  }

  return { shorts, dangling };
}

/** Shorts and dangling tracks of the current document. The synthetic speed-test board is skipped. */
export function copperIssues(doc) {
  if (!doc?.raw || doc.syntheticPerf) return NONE;
  let r = cache.get(doc.raw);
  if (!r) {
    r = findCopperIssues(doc);
    cache.set(doc.raw, r);
  }
  return r;
}
