// Pure edit operations on raw `detforge.pcb/v2` documents. Nothing here changes its input: every
// operation returns a new document that shares all untouched objects, which is what makes undo exact.

import { COPPER_LAYERS, distToPolyline, flipLayerName, padContains, sampleArcPoints } from "./doc.js";

/** Collections an editor item can live in, with the entity type used by the resolved model. */
export const KINDS = { part: "parts", track: "tracks", via: "vias", zone: "zones", text: "texts", dim: "dims" };

const TOUCH_TOL = 0.01;

const r6 = (v) => {
  const n = Math.round(v * 1e6) / 1e6;
  return n === 0 ? 0 : n;
};

export const normDeg = (d) => {
  const n = r6(((d % 360) + 360) % 360);
  return n >= 360 ? 0 : n;
};

export function emptyItems() {
  return { parts: [], tracks: [], vias: [], zones: [], texts: [], dims: [] };
}

export function countItems(items) {
  return Object.values(KINDS).reduce((n, k) => n + items[k].length, 0);
}

/** Raw items behind a selection. A selected pad stands for its part. */
export function pickItems(raw, entities, { skipLocked = true } = {}) {
  const ids = Object.fromEntries(Object.values(KINDS).map((k) => [k, new Set()]));
  for (const e of entities) {
    if (e.entityType === "pad") ids.parts.add(e.partId);
    else if (KINDS[e.entityType]) ids[KINDS[e.entityType]].add(e.id);
  }
  const items = emptyItems();
  let locked = 0;
  for (const k of Object.values(KINDS)) {
    if (!ids[k].size) continue;
    for (const it of raw[k] || []) {
      if (!ids[k].has(it.id)) continue;
      if (skipLocked && it.locked) locked += 1;
      else items[k].push(it);
    }
  }
  return { items, locked };
}

export function itemUids(items) {
  const out = [];
  for (const [type, k] of Object.entries(KINDS)) for (const it of items[k]) out.push(`${type}:${it.id}`);
  return out;
}

export function replaceItems(raw, items) {
  const out = { ...raw };
  for (const k of Object.values(KINDS)) {
    if (!items[k]?.length) continue;
    const byId = new Map(items[k].map((it) => [it.id, it]));
    out[k] = raw[k].map((it) => byId.get(it.id) || it);
  }
  return out;
}

export function appendItems(raw, items, footprints = null) {
  const out = { ...raw };
  for (const k of Object.values(KINDS)) {
    if (items[k]?.length) out[k] = [...(raw[k] || []), ...items[k]];
  }
  if (footprints && Object.keys(footprints).length) out.footprints = { ...raw.footprints, ...footprints };
  return out;
}

export function removeItems(raw, items) {
  const out = { ...raw };
  for (const k of Object.values(KINDS)) {
    if (!items[k]?.length) continue;
    const gone = new Set(items[k].map((it) => it.id));
    out[k] = raw[k].filter((it) => !gone.has(it.id));
  }
  return out;
}

// ---------------------------------------------------------------------------
// Rigid transforms
// ---------------------------------------------------------------------------

/**
 * World transform `p -> pivot + R(theta) * Mx^flip * (p - pivot) + (dx, dy)`, where `Mx` mirrors X.
 * Keeping the whole gesture in one transform means repeated rotation adds no rounding drift.
 */
export function rigid(pivot, { theta = 0, flip = false, dx = 0, dy = 0 } = {}) {
  const quarter = { 0: [1, 0], 90: [0, 1], 180: [-1, 0], 270: [0, -1] }[normDeg(theta)];
  const [c, s] = quarter || [Math.cos((theta * Math.PI) / 180), Math.sin((theta * Math.PI) / 180)];
  const [px, py] = pivot;
  const point = ([x, y]) => {
    const lx = flip ? px - x : x - px;
    const ly = y - py;
    return [r6(px + lx * c - ly * s + dx), r6(py + lx * s + ly * c + dy)];
  };
  return { point, theta, flip, angle: (rot) => normDeg(theta + (flip ? -1 : 1) * (Number(rot) || 0)) };
}

/** Layer after a flip. The inner layers of the board trade places as well. */
export function flipLayer(layer, copperLayers) {
  const i = copperLayers.indexOf(layer);
  return i >= 0 ? copperLayers[copperLayers.length - 1 - i] : flipLayerName(layer, true);
}

export function transformItems(items, t, copperLayers) {
  const lay = (l) => (t.flip ? flipLayer(l, copperLayers) : l);
  const xy = (it) => {
    const [x, y] = t.point([Number(it.x) || 0, Number(it.y) || 0]);
    return { x, y };
  };
  const otherSide = (s) => (String(s || "top").toLowerCase() === "bottom" ? "top" : "bottom");
  return {
    parts: items.parts.map((p) => ({
      ...p, ...xy(p), rot: t.angle(p.rot), side: t.flip ? otherSide(p.side) : p.side || "top",
    })),
    tracks: items.tracks.map((k) => moveTrack(k, t, true, true, lay)),
    vias: items.vias.map((v) => {
      if (!t.flip) return { ...v, ...xy(v) };
      const ends = [lay(v.from), lay(v.to)].sort((a, b) => COPPER_LAYERS.indexOf(a) - COPPER_LAYERS.indexOf(b));
      return { ...v, ...xy(v), from: ends[0], to: ends[1] };
    }),
    zones: items.zones.map((z) => {
      const out = { ...z, layer: lay(z.layer), poly: z.poly.map(t.point) };
      if (z.fill) out.fill = z.fill.map((isl) => isl.map(t.point));
      return out;
    }),
    texts: items.texts.map((x) => ({ ...x, ...xy(x), rot: t.angle(x.rot), layer: lay(x.layer) })),
    dims: items.dims.map((d) => ({
      ...d, a: t.point(d.a), b: t.point(d.b), layer: lay(d.layer), offset: t.flip ? -d.offset : d.offset,
    })),
  };
}

/** Where `p` goes when the chord `a-b` is moved to `a2-b2` (keeps the bulge of an arc). */
function alongChord(p, a, b, a2, b2) {
  const ux = b[0] - a[0];
  const uy = b[1] - a[1];
  const l2 = ux * ux + uy * uy;
  if (l2 < 1e-18) return p;
  const s = ((p[0] - a[0]) * ux + (p[1] - a[1]) * uy) / l2;
  const n = (-(p[0] - a[0]) * uy + (p[1] - a[1]) * ux) / l2;
  const vx = b2[0] - a2[0];
  const vy = b2[1] - a2[1];
  return [r6(a2[0] + s * vx - n * vy), r6(a2[1] + s * vy + n * vx)];
}

/** Track with one or both ends carried along by `t`. */
export function moveTrack(k, t, moveA, moveB, lay = (l) => l) {
  const a = moveA ? t.point(k.a) : k.a;
  const b = moveB ? t.point(k.b) : k.b;
  const out = { ...k, a, b, layer: moveA && moveB ? lay(k.layer) : k.layer };
  if (k.arc_mid) out.arc_mid = moveA && moveB ? t.point(k.arc_mid) : alongChord(k.arc_mid, k.a, k.b, a, b);
  return out;
}

export function trackLength(k) {
  return Math.hypot(k.b[0] - k.a[0], k.b[1] - k.a[1]);
}

// ---------------------------------------------------------------------------
// Copper connectivity helpers
// ---------------------------------------------------------------------------

function viaSpans(via, layer, copperLayers) {
  const i = copperLayers.indexOf(layer);
  const [f, t] = [copperLayers.indexOf(via.from), copperLayers.indexOf(via.to)];
  return i >= Math.min(f, t) && i <= Math.max(f, t);
}

const near = (p, q) => Math.hypot(p[0] - q[0], p[1] - q[1]) <= TOUCH_TOL;

/**
 * Track ends that follow a drag. Tracks ending on a moved pad or via follow with that end. A moved
 * track keeps its end where it sits on a standing pad or via; its other ends move, and take along
 * the neighbours that meet there. A followed track from which something else branches off is split
 * at the branch, so that the branch stays connected.
 * Returns `[{ track, a, b }]` with a flag per moving end; the tracks include the moved ones and the
 * new pieces of split tracks.
 */
export function followingTracks(doc, items) {
  const parts = new Set(items.parts.map((p) => p.id));
  const vias = new Set(items.vias.map((v) => v.id));
  const own = new Set(items.tracks.map((k) => k.id));
  const pads = { moved: [], still: [] };
  const holes = { moved: [], still: [] };
  for (const p of doc.pads) pads[parts.has(p.partId) ? "moved" : "still"].push(p);
  for (const v of doc.vias) holes[vias.has(v.id) ? "moved" : "still"].push(v);

  const touches = (which, k, pt) =>
    pads[which].some((p) => (!p.net || !k.net || p.net === k.net) && p.layers.includes(k.layer)
      && padContains(p, pt[0], pt[1], TOUCH_TOL))
    || holes[which].some((v) => viaSpans(v, k.layer, doc.copperLayers)
      && Math.hypot(pt[0] - v.x, pt[1] - v.y) <= 0.5 * v.dia + TOUCH_TOL);

  const rawById = new Map((doc.raw.tracks || []).map((k) => [k.id, k]));
  const flags = new Map();
  const freeEnds = [];
  const carried = [];
  for (const k of doc.tracks) {
    if (!own.has(k.id)) continue;
    const f = { a: !touches("still", k, k.a), b: !touches("still", k, k.b) };
    flags.set(k.id, f);
    if (f.a) freeEnds.push([k.layer, k.a]);
    if (f.b) freeEnds.push([k.layer, k.b]);
    if (f.a && f.b) carried.push(k);
  }
  const meets = (k, pt) => freeEnds.some(([layer, q]) => layer === k.layer && near(q, pt))
    || carried.some((c) => c.layer === k.layer && c.net === k.net && distToPolyline(...pt, c.pts) <= 0.5 * c.width + TOUCH_TOL);
  if (parts.size || vias.size || freeEnds.length) {
    for (const k of doc.tracks) {
      if (own.has(k.id)) continue;
      const f = {
        a: touches("moved", k, k.a) || meets(k, k.a),
        b: touches("moved", k, k.b) || meets(k, k.b),
      };
      if (f.a || f.b) flags.set(k.id, f);
    }
  }
  // Standing copper by layer and net: points where a followed track may have to be split
  const standing = new Map();
  const wanted = new Set([...flags.keys()].filter((id) => !own.has(id)).map((id) => rawById.get(id).net));
  const stand = (layer, net, pt) => {
    const key = `${layer}|${net}`;
    if (standing.has(key)) standing.get(key).push(pt);
    else standing.set(key, [pt]);
  };
  if (wanted.size) {
    for (const k of doc.tracks) {
      if (!wanted.has(k.net)) continue;
      const f = flags.get(k.id);
      if (!f?.a) stand(k.layer, k.net, { pt: k.a, id: k.id });
      if (!f?.b) stand(k.layer, k.net, { pt: k.b, id: k.id });
    }
    for (const p of pads.still) {
      if (wanted.has(p.net)) for (const l of p.layers) stand(l, p.net, { pt: [p.x, p.y] });
    }
    for (const v of holes.still) {
      if (!wanted.has(v.net)) continue;
      for (const l of doc.copperLayers) if (viaSpans(v, l, doc.copperLayers)) stand(l, v.net, { pt: [v.x, v.y] });
    }
  }

  const newId = idAllocator(doc.raw);
  const out = [];
  for (const [id, f] of flags) {
    const k = rawById.get(id);
    const len2 = (k.b[0] - k.a[0]) ** 2 + (k.b[1] - k.a[1]) ** 2;
    const cuts = own.has(id) || k.arc_mid || len2 < 1e-12 ? [] : (standing.get(`${k.layer}|${k.net}`) || [])
      .filter((s) => s.id !== id && distToPolyline(...s.pt, [k.a, k.b]) <= 0.5 * k.width + TOUCH_TOL)
      .map(({ pt }) => ((pt[0] - k.a[0]) * (k.b[0] - k.a[0]) + (pt[1] - k.a[1]) * (k.b[1] - k.a[1])) / len2)
      .map((t) => Math.max(0, Math.min(1, t)))
      .filter((t) => (f.a || t > 1e-6) && (f.b || t < 1 - 1e-6));
    if (!cuts.length) {
      out.push({ track: k, ...f });
      continue;
    }
    const at = (t) => (t <= 0 ? k.a : t >= 1 ? k.b : [r6(k.a[0] + t * (k.b[0] - k.a[0])), r6(k.a[1] + t * (k.b[1] - k.a[1]))]);
    const first = f.a ? at(Math.min(...cuts)) : k.a;
    const last = f.b ? at(Math.max(...cuts)) : k.b;
    out.push({ track: { ...k, a: first, b: last }, a: false, b: false });
    if (f.a) out.push({ track: { ...k, id: newId("trk"), b: first }, a: true, b: false });
    if (f.b) out.push({ track: { ...k, id: newId("trk"), a: last }, a: false, b: true });
  }
  return out;
}

/**
 * Grow a selection along copper. The first step adds the tracks and vias joined to it up to the
 * next pads; when there is nothing more to add, the next step takes all copper of those nets.
 */
export function expandAlongCopper(doc, entities) {
  const seed = [];
  for (const e of entities) {
    if (e.entityType === "part") seed.push(...e.pads);
    else if (["pad", "track", "via"].includes(e.entityType)) seed.push(e);
  }
  const seen = new Set(seed);
  const spans = (e, layer) =>
    e.entityType === "track" ? e.layer === layer
      : e.entityType === "via" ? viaSpans(e, layer, doc.copperLayers) : e.layers.includes(layer);
  const covers = (e, [x, y]) => {
    if (e.entityType === "track") return distToPolyline(x, y, e.pts) <= 0.5 * e.width + TOUCH_TOL;
    if (e.entityType === "via") return Math.hypot(x - e.x, y - e.y) <= 0.5 * e.dia + TOUCH_TOL;
    return padContains(e, x, y, TOUCH_TOL);
  };
  const joined = (p, q) => {
    if (!doc.copperLayers.some((l) => spans(p, l) && spans(q, l))) return false;
    const ends = (e) => (e.entityType === "track" ? [e.a, e.b] : [[e.x, e.y]]);
    return ends(p).some((pt) => covers(q, pt)) || ends(q).some((pt) => covers(p, pt));
  };
  const nets = new Set(seed.map((e) => e.net).filter(Boolean));
  const copper = [...doc.tracks, ...doc.vias].filter((e) => nets.has(e.net));
  const added = [];
  const queue = [...seed];
  while (queue.length) {
    const cur = queue.pop();
    for (const c of copper) {
      if (seen.has(c) || c.net !== cur.net || !joined(cur, c)) continue;
      seen.add(c);
      added.push(c);
      queue.push(c);
    }
  }
  return added.length ? added : copper.filter((c) => !seen.has(c));
}

// ---------------------------------------------------------------------------
// New ids, reference designators, copies
// ---------------------------------------------------------------------------

/** Allocator of ids that are unique in the whole document (the schema requires that). */
export function idAllocator(raw) {
  const used = new Set();
  const add = (list) => {
    for (const it of list || []) used.add(String(it.id).trim());
  };
  for (const k of ["nets", "drc_waivers", ...Object.values(KINDS)]) add(raw[k]);
  add(raw.board?.cutouts);
  for (const k of ["symbols", "wires", "labels"]) add(raw.schematic?.[k]);
  const next = {};
  return (prefix) => {
    let n = next[prefix] || 1;
    while (used.has(`${prefix}-${n}`)) n += 1;
    next[prefix] = n + 1;
    used.add(`${prefix}-${n}`);
    return `${prefix}-${n}`;
  };
}

/** Allocator of free reference designators: `R1` -> `R2`, `X_TIA` -> `X_TIA_2`. */
export function refdesAllocator(raw) {
  const used = new Set((raw.parts || []).map((p) => p.refdes.trim().toLowerCase()));
  return (like) => {
    const m = /^(.*?)(\d*)$/.exec(like.trim());
    const stem = m[2] ? m[1] : /^[A-Za-z]{1,3}$/.test(m[1]) ? m[1] : `${m[1]}_`;
    let n = m[2] ? Number(m[2]) : stem.endsWith("_") ? 2 : 1;
    while (used.has(`${stem}${n}`.toLowerCase())) n += 1;
    used.add(`${stem}${n}`.toLowerCase());
    return `${stem}${n}`;
  };
}

const ID_PREFIX = { parts: "part", tracks: "trk", vias: "via", zones: "zone", texts: "txt", dims: "dim" };

/** Items plus the footprint bodies they need, detached from their document. */
export function copyItems(raw, items) {
  const footprints = {};
  for (const p of items.parts) {
    if (raw.footprints?.[p.footprint_ref]) footprints[p.footprint_ref] = raw.footprints[p.footprint_ref];
  }
  return { items, footprints };
}

/**
 * Copies of clipboard items that are valid in `raw`: new ids and refdes, footprints added when
 * missing. Nets the document does not have are dropped from pads and copper, and copper on a
 * layer the board does not have is left out (`skipped`).
 */
export function instantiate(raw, clip, copperLayers) {
  const newId = idAllocator(raw);
  const newRef = refdesAllocator(raw);
  const nets = new Set((raw.nets || []).map((n) => n.name));
  const footprints = {};
  const refMap = {};
  for (const [ref, body] of Object.entries(clip.footprints)) {
    const text = JSON.stringify(body);
    let key = ref;
    for (let n = 2; raw.footprints?.[key] && JSON.stringify(raw.footprints[key]) !== text; n++) key = `${ref}_${n}`;
    refMap[ref] = key;
    if (!raw.footprints?.[key]) footprints[key] = body;
  }
  const hasLayer = (l) => !COPPER_LAYERS.includes(l) || copperLayers.includes(l);
  const items = emptyItems();
  let skipped = 0;
  for (const k of Object.values(KINDS)) {
    for (const it of clip.items[k]) {
      if (![it.layer, it.from, it.to].every((l) => l === undefined || hasLayer(l))) {
        skipped += 1;
        continue;
      }
      const copy = { ...it, id: newId(ID_PREFIX[k]) };
      if (copy.net !== undefined && !nets.has(copy.net)) copy.net = "";
      if (k === "parts") {
        copy.refdes = newRef(it.refdes);
        copy.locked = false;
        copy.footprint_ref = refMap[it.footprint_ref] || it.footprint_ref;
        copy.pad_nets = Object.fromEntries(Object.entries(it.pad_nets || {}).filter(([, n]) => nets.has(n)));
      }
      items[k].push(copy);
    }
  }
  return { items, footprints, skipped };
}

// ---------------------------------------------------------------------------
// Alignment
// ---------------------------------------------------------------------------

export const ALIGN_MODES = ["left", "centerX", "right", "top", "centerY", "bottom", "distX", "distY"];

/**
 * Move parts, texts and vias so their extents line up. Locked parts stay and set the reference
 * line; without one the reference is the extent of the selection. Returns null when nothing moves.
 */
export function alignEntities(raw, entities, mode) {
  const list = [];
  const seen = new Set();
  for (const e of entities) {
    if (!["part", "text", "via"].includes(e.entityType) || seen.has(e.uid)) continue;
    seen.add(e.uid);
    const box = e.entityType === "part" ? polyBox(e.hullPoly) : e.bbox;
    list.push({ e, box, locked: Boolean(e.locked) });
  }
  const horizontal = ["left", "centerX", "right", "distX"].includes(mode);
  const [lo, hi] = horizontal ? [0, 2] : [1, 3];
  const mid = (i) => 0.5 * (i.box[lo] + i.box[hi]);
  const shifts = new Map();
  if (mode === "distX" || mode === "distY") {
    if (list.length < 3) return null;
    list.sort((a, b) => mid(a) - mid(b));
    const first = mid(list[0]);
    const step = (mid(list[list.length - 1]) - first) / (list.length - 1);
    list.forEach((i, n) => shifts.set(i, first + n * step - mid(i)));
  } else {
    if (list.length < 2) return null;
    const fixed = list.filter((i) => i.locked);
    const ref = fixed.length ? fixed : list;
    const min = Math.min(...ref.map((i) => i.box[lo]));
    const max = Math.max(...ref.map((i) => i.box[hi]));
    for (const i of list) {
      const d = mode === "left" || mode === "bottom" ? min - i.box[lo]
        : mode === "right" || mode === "top" ? max - i.box[hi] : 0.5 * (min + max) - mid(i);
      shifts.set(i, d);
    }
  }
  const items = emptyItems();
  for (const [i, d] of shifts) {
    if (i.locked || Math.abs(d) < 1e-6) continue;
    const k = KINDS[i.e.entityType];
    const it = raw[k].find((x) => x.id === i.e.id);
    items[k].push(horizontal ? { ...it, x: r6(it.x + d) } : { ...it, y: r6(it.y + d) });
  }
  return countItems(items) ? replaceItems(raw, items) : null;
}

export function polyBox(poly) {
  const xs = poly.map((p) => p[0]);
  const ys = poly.map((p) => p[1]);
  return [Math.min(...xs), Math.min(...ys), Math.max(...xs), Math.max(...ys)];
}

// ---------------------------------------------------------------------------
// Board outline
// ---------------------------------------------------------------------------

const withEnds = (seg, a, b) => {
  const out = { ...seg, a, b };
  if (seg.mid) out.mid = alongChord(seg.mid, seg.a, seg.b, a, b);
  return out;
};

const shifted = (p, dx, dy) => [r6(p[0] + dx), r6(p[1] + dy)];

/** Move corner `i` (the start of segment `i`); arcs keep their bulge. */
export function moveOutlineVertex(outline, i, p) {
  const prev = (i + outline.length - 1) % outline.length;
  const pt = [r6(p[0]), r6(p[1])];
  return outline.map((s, n) => {
    if (n === i && n === prev) return withEnds(s, pt, pt);
    if (n === i) return withEnds(s, pt, s.b);
    return n === prev ? withEnds(s, s.a, pt) : s;
  });
}

/** Shift edge `i`. Rounded corners next to it move along unchanged and the edges beyond adapt. */
export function moveOutlineEdge(outline, i, dx, dy) {
  const n = outline.length;
  const out = outline.slice();
  out[i] = {
    ...outline[i], a: shifted(outline[i].a, dx, dy), b: shifted(outline[i].b, dx, dy),
    ...(outline[i].mid ? { mid: shifted(outline[i].mid, dx, dy) } : {}),
  };
  for (const [step, near_, far] of [[1, "a", "b"], [-1, "b", "a"]]) {
    let j = (i + step + n) % n;
    if (outline[j].kind === "arc" && n > 4) {
      out[j] = {
        ...outline[j], a: shifted(outline[j].a, dx, dy), b: shifted(outline[j].b, dx, dy),
        mid: shifted(outline[j].mid, dx, dy),
      };
      j = (j + step + n) % n;
    }
    const end = shifted(out[j][near_], dx, dy);
    out[j] = near_ === "a" ? withEnds(out[j], end, out[j][far]) : withEnds(out[j], out[j][far], end);
  }
  return out;
}

export function splitOutlineEdge(outline, i, p) {
  const s = outline[i];
  if (s.kind === "arc") return null;
  const pt = [r6(p[0]), r6(p[1])];
  return [...outline.slice(0, i), { ...s, b: pt }, { ...s, a: pt }, ...outline.slice(i + 1)];
}

/** Remove corner `i`; the two segments meeting there become one straight edge. */
export function removeOutlineVertex(outline, i) {
  if (outline.length <= 3) return null;
  const prev = (i + outline.length - 1) % outline.length;
  const joined = { kind: "line", a: outline[prev].a, b: outline[i].b };
  return outline.flatMap((s, n) => (n === prev ? [joined] : n === i ? [] : [s]));
}

export function outlinePoints(outline) {
  return outline.flatMap((s) => (s.kind === "arc" ? sampleArcPoints(s.a, s.mid, s.b, 12).slice(0, -1) : [s.a]));
}

/** True when the outline is a closed polygon with real edges that never crosses itself. */
export function outlineIsValid(outline) {
  if (outline.length < 2 || outline.some((s) => Math.hypot(s.b[0] - s.a[0], s.b[1] - s.a[1]) < 0.01)) return false;
  const p = outlinePoints(outline);
  const n = p.length;
  if (n < 3) return false;
  const side = (o, a, b) => (a[0] - o[0]) * (b[1] - o[1]) - (a[1] - o[1]) * (b[0] - o[0]);
  const within = (a, b, q) => Math.abs(side(a, b, q)) < 1e-9
    && q[0] >= Math.min(a[0], b[0]) - 1e-9 && q[0] <= Math.max(a[0], b[0]) + 1e-9
    && q[1] >= Math.min(a[1], b[1]) - 1e-9 && q[1] <= Math.max(a[1], b[1]) + 1e-9;
  let area = 0;
  for (let i = 0; i < n; i++) {
    const [a, b] = [p[i], p[(i + 1) % n]];
    area += a[0] * b[1] - b[0] * a[1];
    for (let j = i + 1; j < n; j++) {
      const [c, d] = [p[j], p[(j + 1) % n]];
      if (j === i + 1 || (i === 0 && j === n - 1)) {
        // Neighbours share one corner; folding back over each other is still invalid
        const [far1, far2] = j === i + 1 ? [a, d] : [b, c];
        const shared = j === i + 1 ? b : a;
        if (within(shared, far1, far2) || within(shared, far2, far1)) return false;
        continue;
      }
      if (side(a, b, c) * side(a, b, d) < 0 && side(c, d, a) * side(c, d, b) < 0) return false;
      if (within(a, b, c) || within(a, b, d) || within(c, d, a) || within(c, d, b)) return false;
    }
  }
  return Math.abs(area) > 1e-3;
}
