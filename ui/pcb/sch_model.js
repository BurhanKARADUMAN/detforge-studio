// Pure operations on the `schematic` block of a `detforge.pcb/v2` document. Nothing here changes its
// input. Connection rules and net names are the same as in crates/df-pcb/src/sch_sync.rs, which has
// the last word when the board is compared: the sheet is Y-down and symbols turn counter-clockwise.

import { refdesPrefix } from "./place.js";

export const TOUCH_TOL = 0.05;
export const PITCH = 2.54;
/** Sheet grid; every pin of a symbol made here lies on it. */
export const SCH_GRID = 1.27;
const PIN_X = 5.08;
export const PIN_LEN = 2.54;

const r6 = (v) => Math.round(v * 1e6) / 1e6 || 0;
export const snap = (v, step = SCH_GRID) => r6(Math.round(v / step) * step);
const dist = (a, b) => Math.hypot(a[0] - b[0], a[1] - b[1]);
export const samePoint = (a, b) => dist(a, b) <= TOUCH_TOL;

export function emptySchematic() {
  return { symbols: [], wires: [], labels: [] };
}

/** The schematic of a document with all three lists present. */
export function schematicOf(raw) {
  return { ...emptySchematic(), ...(raw?.schematic || {}) };
}

function turn(rot) {
  const d = (((Number(rot) || 0) % 360) + 360) % 360;
  const exact = { 0: [0, 1], 90: [1, 0], 180: [0, -1], 270: [-1, 0] }[d];
  return exact || [Math.sin((d * Math.PI) / 180), Math.cos((d * Math.PI) / 180)];
}

/** Symbol coordinates to sheet coordinates. */
export function toSheet(sym, x, y) {
  const [s, c] = turn(sym.rot);
  return [r6(sym.x + x * c + y * s), r6(sym.y - x * s + y * c)];
}

export const pinPoint = (sym, pin) => toSheet(sym, pin.x, pin.y);

export function distToSegment(p, a, b) {
  const [dx, dy] = [b[0] - a[0], b[1] - a[1]];
  const l2 = dx * dx + dy * dy;
  const t = l2 > 0 ? Math.max(0, Math.min(1, ((p[0] - a[0]) * dx + (p[1] - a[1]) * dy) / l2)) : 0;
  return dist(p, [a[0] + t * dx, a[1] + t * dy]);
}

// ---------------------------------------------------------------------------
// Nets
// ---------------------------------------------------------------------------

/**
 * Net names from what is drawn. Returns `pins` (by symbol, pin), `wires`, the drawn group of each
 * item (`pinGroup`, `wireGroup`, `labelGroup`), `conflicts` and the points that need a dot.
 */
export function resolveNets(sch) {
  const pts = [];
  const pins = [];
  sch.symbols.forEach((s, si) => (s.pins || []).forEach((p, pi) => {
    pts.push(pinPoint(s, p));
    pins.push([si, pi]);
  }));
  const wire0 = pts.length;
  for (const w of sch.wires) pts.push(w.a, w.b);
  const label0 = pts.length;
  for (const l of sch.labels) pts.push([l.x, l.y]);

  const up = pts.map((_, i) => i);
  const find = (i) => {
    while (up[i] !== i) {
      up[i] = up[up[i]];
      i = up[i];
    }
    return i;
  };
  const join = (a, b) => {
    const [x, y] = [find(a), find(b)];
    up[Math.max(x, y)] = Math.min(x, y);
  };
  const byX = pts.map((_, i) => i).sort((a, b) => pts[a][0] - pts[b][0]);
  for (let k = 0; k < byX.length; k++) {
    for (let m = k + 1; m < byX.length && pts[byX[m]][0] - pts[byX[k]][0] <= TOUCH_TOL; m++) {
      if (samePoint(pts[byX[k]], pts[byX[m]])) join(byX[k], byX[m]);
    }
  }
  const dots = [];
  sch.wires.forEach((w, wi) => {
    const own = wire0 + 2 * wi;
    join(own, own + 1);
    const lo = Math.min(w.a[0], w.b[0]) - TOUCH_TOL;
    const hi = Math.max(w.a[0], w.b[0]) + TOUCH_TOL;
    let [from, to] = [0, byX.length];
    while (from < to) {
      const mid = (from + to) >> 1;
      if (pts[byX[mid]][0] < lo) from = mid + 1;
      else to = mid;
    }
    for (let k = from; k < byX.length && pts[byX[k]][0] <= hi; k++) {
      const i = byX[k];
      if (distToSegment(pts[i], w.a, w.b) > TOUCH_TOL) continue;
      join(own, i);
      if (i < label0 && !samePoint(pts[i], w.a) && !samePoint(pts[i], w.b)) dots.push(pts[i]);
    }
  });
  // Three or more wire ends and pins in one point
  const meet = new Map();
  for (let i = 0; i < label0; i++) {
    const key = pts[i].map((v) => Math.round(v / (2 * TOUCH_TOL))).join();
    meet.set(key, [...(meet.get(key) || []), pts[i]]);
  }
  for (const list of meet.values()) if (list.length > 2) dots.push(list[0]);
  const drawn = pts.map((_, i) => find(i));

  const firstLabel = new Map();
  const texts = sch.labels.map((l) => String(l.text || "").trim());
  texts.forEach((t, li) => {
    if (!t) return;
    if (firstLabel.has(t)) join(firstLabel.get(t), label0 + li);
    else firstLabel.set(t, label0 + li);
  });
  const named = new Map(); // root -> [[rank, text]]
  texts.forEach((t, li) => {
    if (!t) return;
    const root = find(label0 + li);
    named.set(root, [...(named.get(root) || []), [sch.labels[li].power === undefined ? 1 : 0, t]]);
  });
  const names = new Map();
  const conflicts = [];
  const less = (a, b) => (a < b ? -1 : a > b ? 1 : 0);
  for (const [root, list] of named) {
    list.sort((a, b) => a[0] - b[0] || less(a[1], b[1]));
    names.set(root, list[0][1]);
    const distinct = [...new Set(list.map((x) => x[1]))].sort(less);
    if (distinct.length > 1) conflicts.push(distinct);
  }
  // Nets without a label are named after their first pin
  const members = new Map();
  pins.forEach((_, i) => members.set(find(i), [...(members.get(find(i)) || []), i]));
  const open = [];
  for (const [root, list] of members) {
    if (names.has(root) || list.length < 2) continue;
    const key = (i) => [sch.symbols[pins[i][0]].refdes, sch.symbols[pins[i][0]].pins[pins[i][1]].num, i, root];
    open.push(list.map(key).sort((a, b) => less(a[0], b[0]) || less(a[1], b[1]) || a[2] - b[2])[0]);
  }
  open.sort((a, b) => less(a[0], b[0]) || less(a[1], b[1]) || a[2] - b[2]);
  const used = new Set(texts.filter(Boolean));
  for (const [refdes, num, , root] of open) {
    const base = `Net-(${refdes}-${num})`;
    let name = base;
    for (let n = 2; used.has(name); n++) name = `${base}_${n}`;
    used.add(name);
    names.set(root, name);
  }

  const out = { pins: sch.symbols.map(() => []), pinGroup: sch.symbols.map(() => []), conflicts, dots };
  pins.forEach(([si, pi], i) => {
    out.pins[si][pi] = names.get(find(i)) || "";
    out.pinGroup[si][pi] = drawn[i];
  });
  out.wires = sch.wires.map((_, w) => names.get(find(wire0 + 2 * w)) || "");
  out.wireGroup = sch.wires.map((_, w) => drawn[wire0 + 2 * w]);
  out.labelGroup = sch.labels.map((_, l) => drawn[label0 + l]);
  out.labels = sch.labels.map((_, l) => names.get(find(label0 + l)) || "");
  return out;
}

/** Copy of a list item with its net, without an empty `net` field; unchanged items are shared. */
function withNet(item, net) {
  if ((item.net || "") === net) return item;
  const { net: _old, ...rest } = item;
  return net ? { ...rest, net } : rest;
}

/** The schematic with the resolved net names written into pins and wires. */
export function writeNets(sch, nets = resolveNets(sch)) {
  return {
    ...sch,
    symbols: sch.symbols.map((s, si) => {
      const pins = (s.pins || []).map((p, pi) => withNet(p, nets.pins[si][pi]));
      return pins.every((p, i) => p === s.pins[i]) ? s : { ...s, pins };
    }),
    wires: sch.wires.map((w, i) => withNet(w, nets.wires[i])),
  };
}

/** Which pins are connected with each other, whatever the net is called. */
export function connectionKey(sch) {
  const nets = resolveNets(sch);
  const groups = new Map();
  sch.symbols.forEach((s, si) => (s.pins || []).forEach((p, pi) => {
    const net = nets.pins[si][pi];
    if (net) groups.set(net, [...(groups.get(net) || []), `${s.id}/${pi}`]);
  }));
  return [...groups.values()].map((g) => g.sort().join()).sort().join("|");
}

// ---------------------------------------------------------------------------
// New symbols
// ---------------------------------------------------------------------------

/** Same arrangement as `symbol_pin_layout` in sch_sync.rs. */
export function pinLayout(n) {
  const left = Math.ceil(n / 2);
  const y = (row) => r6((row - 0.5 * (left - 1)) * PITCH);
  return Array.from({ length: n }, (_, i) => (i < left ? [-PIN_X, y(i)] : [PIN_X, y(n - 1 - i)]));
}

const KIND_BY_PREFIX = { R: "Resistor", C: "Capacitor", L: "Inductor", D: "Diode" };

const PIN_TYPES = new Set([
  "input", "output", "bidirectional", "tri_state", "power_in", "power_out", "open_collector", "no_connect",
]);

/** Every value of `ErcPinType` (erc.rs) that the NC mark can replace. */
const TYPES_UNDER_NC = new Set([...PIN_TYPES, "passive", "unspecified"].filter((t) => t !== "no_connect"));

/**
 * The pin with its NC mark set or taken away. The electrical type under the mark is kept in
 * `pin_type_before_nc` (saved with the document) and comes back with it; a pin that had no type
 * gets none.
 */
export function togglePinNc(pin) {
  const { pin_type: type, pin_type_before_nc: before, ...rest } = pin;
  if (type === "no_connect") return TYPES_UNDER_NC.has(before) ? { ...rest, pin_type: before } : rest;
  return { ...rest, pin_type: "no_connect", ...(type ? { pin_type_before_nc: type } : {}) };
}

/**
 * New symbol for a package. The pins are the numbered pads of the footprint, or the pins of a
 * library symbol (`libPins`) when the part has one; none are made up.
 */
export function symbolForFootprint(footprintRef, body, { prefix, value = "", libPins = null, extra = {} }) {
  const pads = [...new Set((body?.pads || [])
    .filter((p) => p.kind !== "np_thru_hole" && String(p.num || "").trim()).map((p) => p.num))];
  const list = libPins?.length ? libPins.map((p) => ({ num: String(p.number), name: p.name, type: p.electrical }))
    : pads.map((num) => ({ num, name: num }));
  const at = pinLayout(list.length);
  const stem = refdesPrefix(prefix);
  return {
    id: "",
    refdes: `${stem}?`,
    ...(value ? { value } : {}),
    kind: (list.length === 2 && KIND_BY_PREFIX[stem]) || footprintRef,
    footprint_ref: footprintRef,
    x: 0,
    y: 0,
    rot: 0,
    pins: list.map((p, i) => ({
      num: p.num,
      name: p.name && p.name !== "~" ? p.name : p.num,
      x: at[i][0],
      y: at[i][1],
      ...(PIN_TYPES.has(p.type) ? { pin_type: p.type } : {}),
    })),
    ...extra,
  };
}

/** Body rectangle `[x0, y0, x1, y1]` in symbol coordinates: inside the pins, around all rows. */
export function bodyBox(sym) {
  const pins = sym.pins || [];
  const xs = pins.map((p) => p.x);
  const ys = pins.map((p) => p.y);
  if (!pins.length) return [-PITCH, -PITCH, PITCH, PITCH];
  const wide = Math.max(...xs) - Math.min(...xs) > 2 * PIN_LEN + 0.1;
  const [x0, x1] = wide ? [Math.min(...xs) + PIN_LEN, Math.max(...xs) - PIN_LEN] : [Math.min(...xs) - 1.27, Math.max(...xs) + 1.27];
  // Pins on top and bottom only (imported symbols): the body lies between them
  const tall = !wide && Math.max(...ys) - Math.min(...ys) > 2 * PIN_LEN;
  const pad = tall ? -1.27 : pins.length <= 2 ? 1.02 : 1.905;
  return [x0, Math.min(...ys) - pad, x1, Math.max(...ys) + pad];
}

export const symbolsBox = (sym) => {
  const [x0, y0, x1, y1] = bodyBox(sym);
  const p = [[x0, y0], [x1, y0], [x1, y1], [x0, y1]].map(([x, y]) => toSheet(sym, x, y))
    .concat((sym.pins || []).map((q) => pinPoint(sym, q)));
  const [xs, ys] = [p.map((q) => q[0]), p.map((q) => q[1])];
  return [Math.min(...xs), Math.min(...ys), Math.max(...xs), Math.max(...ys)];
};

/** Extent of the drawing, or null when it is empty. */
export function sheetBox(sch) {
  const boxes = sch.symbols.map(symbolsBox)
    .concat(sch.wires.map((w) => [Math.min(w.a[0], w.b[0]), Math.min(w.a[1], w.b[1]), Math.max(w.a[0], w.b[0]), Math.max(w.a[1], w.b[1])]))
    .concat(sch.labels.map((l) => [l.x - 2, l.y - 2, l.x + 2, l.y + 2]));
  if (!boxes.length) return null;
  return [0, 1].map((i) => Math.min(...boxes.map((b) => b[i]))).concat([2, 3].map((i) => Math.max(...boxes.map((b) => b[i]))));
}

// ---------------------------------------------------------------------------
// Edits
// ---------------------------------------------------------------------------

/** Corner points of a right-angled wire from `a` to `b`. */
export function elbow(a, b, vertical = false) {
  if (Math.abs(a[0] - b[0]) < 1e-6 || Math.abs(a[1] - b[1]) < 1e-6) return [a, b];
  return [a, vertical ? [a[0], b[1]] : [b[0], a[1]], b];
}

/** Wires along a chain of points, without pieces of no length. */
export function wiresAlong(points, newId) {
  const out = [];
  for (let i = 1; i < points.length; i++) {
    if (!samePoint(points[i - 1], points[i])) out.push({ id: newId("wire"), a: points[i - 1], b: points[i] });
  }
  return out;
}

export function removeItems(sch, ids) {
  const keep = (list) => list.filter((x) => !ids.has(x.id));
  return { ...sch, symbols: keep(sch.symbols), wires: keep(sch.wires), labels: keep(sch.labels) };
}

/**
 * Move or turn the items `ids`. Wires and labels that hang only on moved symbols go along as a
 * whole; other wires that end on a moved pin follow with that end and get a corner when they would
 * become slanted. `turnBy` is the quarter turn to add, `point` maps sheet coordinates.
 */
export function transformItems(sch, ids, { point, turnBy = 0 }, newId) {
  const nets = resolveNets(sch);
  const moved = new Set();
  const still = new Set();
  const ends = [];
  sch.symbols.forEach((s, si) => (s.pins || []).forEach((p, pi) => {
    (ids.has(s.id) ? moved : still).add(nets.pinGroup[si][pi]);
    if (ids.has(s.id)) ends.push(pinPoint(s, p));
  }));
  const whole = (id, group) => ids.has(id) || (moved.has(group) && !still.has(group));
  const onPin = (p) => ends.some((e) => samePoint(e, p));
  const turned = (rot) => (((Number(rot) || 0) + turnBy) % 360 + 360) % 360;
  const at = (it) => {
    const [x, y] = point([it.x, it.y]);
    return { ...it, x, y, rot: turned(it.rot) };
  };
  const wires = sch.wires.flatMap((w, i) => {
    if (whole(w.id, nets.wireGroup[i])) return [{ ...w, a: point(w.a), b: point(w.b) }];
    const [ma, mb] = [onPin(w.a), onPin(w.b)];
    if (!ma && !mb) return [w];
    const out = { ...w, a: ma ? point(w.a) : w.a, b: mb ? point(w.b) : w.b };
    if (samePoint(out.a, out.b)) return [];
    const flat = Math.abs(w.a[1] - w.b[1]) < 1e-6;
    const straight = flat || Math.abs(w.a[0] - w.b[0]) < 1e-6;
    // The fixed end keeps its direction
    const path = straight ? elbow(out.a, out.b, ma ? flat : !flat) : [out.a, out.b];
    if (path.length === 2) return [out];
    return [{ ...out, b: path[1] }, { ...out, id: newId("wire"), a: path[1] }];
  });
  return {
    ...sch,
    symbols: sch.symbols.map((s) => (ids.has(s.id) ? at(s) : s)),
    wires,
    labels: sch.labels.map((l, i) => (whole(l.id, nets.labelGroup[i]) || onPin([l.x, l.y]) ? at(l) : l)),
  };
}

/** Quarter turn (counter-clockwise on screen) about `c`. */
export const quarterTurn = (c) => ([x, y]) => [r6(c[0] + (y - c[1])), r6(c[1] - (x - c[0]))];
export const shift = (dx, dy) => ([x, y]) => [r6(x + dx), r6(y + dy)];
