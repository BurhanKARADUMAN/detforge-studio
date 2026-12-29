// Shapes of the generated part bodies of the 3D board view: chip resistors and capacitors, packages
// with leads, pin headers, SiPMs and edge connectors, with solder on their pads.
//
// The plan size comes from the footprint (see `bodyOutline` in view3d.js). Heights, lead shapes and
// solder are NOT part of a footprint: they are only representative and are labelled that way.

const clamp = (v, lo, hi) => Math.max(lo, Math.min(hi, v));

/** Surface codes in the alpha of a vertex color: below 0.5 metal, up to 0.98 plastic and glass, 1 plain. */
export const metal = (c, rough) => [...c, 0.48 * clamp(rough, 0, 1)];
export const matte = (c, rough) => [...c, 0.5 + 0.48 * clamp(rough, 0, 1)];

const MOLD = matte([0.075, 0.078, 0.085], 0.62);
const PIN_ONE = matte([0.2, 0.205, 0.215], 0.3);
const TIN = metal([0.8, 0.81, 0.82], 0.3);
const SOLDER = metal([0.78, 0.79, 0.81], 0.2);
const GOLD = metal([0.93, 0.72, 0.36], 0.26);
const CERAMIC = matte([0.6, 0.47, 0.33], 0.5);
const ALUMINA = matte([0.86, 0.86, 0.83], 0.55);
const RESISTOR = matte([0.05, 0.05, 0.058], 0.2);
const PLASTIC = matte([0.09, 0.09, 0.1], 0.45);
const PTFE = matte([0.92, 0.91, 0.87], 0.5);
const SILICON = matte([0.035, 0.075, 0.17], 0.04);

/** Closed ring of a rectangle with rounded corners, three points per corner. */
function rounded([x0, y0, x1, y1], z, r) {
  const q = Math.min(r, 0.49 * (x1 - x0), 0.49 * (y1 - y0));
  const out = [];
  for (const [cx, cy, a] of [[x1 - q, y1 - q, 0], [x0 + q, y1 - q, 90], [x0 + q, y0 + q, 180], [x1 - q, y0 + q, 270]]) {
    for (const k of [0, 45, 90]) {
      const t = ((a + k) * Math.PI) / 180;
      out.push([cx + q * Math.cos(t), cy + q * Math.sin(t), z]);
    }
  }
  return out;
}

const inset = ([x0, y0, x1, y1], d) => [x0 + d, y0 + d, x1 - d, y1 - d];
const put = (ring, at) => ring.map((p) => at(p[0], p[1], p[2]));

/** Block with rounded upright edges and a rounded top edge. */
function slab(mesh, box, z0, z1, color, at, { r = 0.03, bevel = 0.03 } = {}) {
  const b = Math.min(bevel, 0.45 * (z1 - z0), 0.2 * Math.min(box[2] - box[0], box[3] - box[1]));
  const rings = [[z0, 0], [z1 - b, 0], [z1 - 0.3 * b, 0.3 * b], [z1, b]];
  mesh.loft(rings.map(([z, d]) => put(rounded(inset(box, d), z, Math.max(0.005, r - 0.5 * d)), at)), color, { cap: true });
}

/** Solder that wets a terminal: from the pad outline up to the terminal, hollow in between. */
function fillet(mesh, pad, foot, height, at) {
  const rings = [];
  for (let i = 0; i <= 5; i++) {
    const u = i / 5;
    const q = (1 - u) ** 2.3;
    const box = foot.map((v, k) => v + (pad[k] - v) * q * 0.96);
    rings.push(put(rounded(box, 0.012 + u * height, 0.05 + 0.08 * q), at));
  }
  mesh.loft(rings, SOLDER, { smooth: true });
}

/** Two-terminal chip: resistor (white ceramic, black top), capacitor (brown) or another part (dark). */
function chip(mesh, outline, pads, type, h, at) {
  const [x0, y0, x1, y1] = outline;
  const alongX = Math.abs(pads[0].x - pads[1].x) >= Math.abs(pads[0].y - pads[1].y);
  const len = alongX ? x1 - x0 : y1 - y0;
  const cap = 0.2 * len;
  const mid = alongX ? [x0 + 0.03, y0 + 0.01, x1 - 0.03, y1 - 0.01] : [x0 + 0.01, y0 + 0.03, x1 - 0.01, y1 - 0.03];
  const low = 0.025;
  slab(mesh, mid, low, h - 0.02, type === "R" ? ALUMINA : type === "C" ? CERAMIC : MOLD, at, { r: 0.04, bevel: type === "C" ? 0.07 : 0.03 });
  if (type === "R") {
    const top = alongX ? [x0 + cap + 0.01, y0 + 0.03, x1 - cap - 0.01, y1 - 0.03] : [x0 + 0.03, y0 + cap + 0.01, x1 - 0.03, y1 - cap - 0.01];
    slab(mesh, top, h - 0.03, h + 0.006, RESISTOR, at, { r: 0.02, bevel: 0.012 });
  }
  for (const pad of pads) {
    const far = alongX ? pad.x > 0.5 * (x0 + x1) : pad.y > 0.5 * (y0 + y1);
    const end = alongX
      ? (far ? [x1 - cap, y0, x1, y1] : [x0, y0, x0 + cap, y1])
      : (far ? [x0, y1 - cap, x1, y1] : [x0, y0, x1, y0 + cap]);
    slab(mesh, end, low, h, TIN, at, { r: 0.05, bevel: 0.05 });
    fillet(mesh, pad.box, inset(end, -0.012), 0.6 * h, at);
  }
}

/** Package with a chamfered body; pads that reach out of it get formed leads. */
function molded(mesh, outline, smd, one, h, at) {
  const [x0, y0, x1, y1] = outline;
  const size = Math.min(x1 - x0, y1 - y0);
  const t = Math.min(0.12 * size, 0.2 * h, 0.2); // draft of the mold
  const low = Math.min(0.1, 0.1 * h);
  mesh.loft([[low, t], [0.52 * h, 0], [0.58 * h, 0], [h - 0.03, t], [h, t + 0.03]].map(([z, d]) => put(rounded(inset(outline, d), z, 0.06), at)), MOLD, { cap: true });

  for (const { box: b } of smd) {
    const out = [x0 - b[0], b[2] - x1, y0 - b[1], b[3] - y1];
    const k = out.indexOf(Math.max(...out));
    if (out[k] < 0.05) continue;
    const alongX = k < 2;
    const sign = k % 2 ? 1 : -1;
    const wall = [x0, x1, y0, y1][k];
    const side = alongX ? [b[1], b[3]] : [b[0], b[2]];
    const [c, w] = [0.5 * (side[0] + side[1]), 0.34 * (side[1] - side[0])];
    const tip = (alongX ? (sign > 0 ? b[2] : b[0]) : (sign > 0 ? b[3] : b[1])) - sign * 0.14 * out[k];
    const reach = Math.abs(tip - wall);
    const d = Math.min(0.2, 0.18 * h, 0.3 * reach); // sheet thickness
    const top = 0.55 * h;
    // Centre line of the lead: out of the body, down, along the pad
    const line = [[-0.05, top], [0.22 * reach, top], [0.3 * reach, 0.86 * top], [0.42 * reach, 0.26 * top + 0.5 * d], [0.52 * reach, 0.62 * d + 0.03], [reach, 0.5 * d + 0.03]];
    const place = (s, q, z) => (alongX ? at(wall + sign * s, q, z) : at(q, wall + sign * s, z));
    mesh.loft(line.map(([s, z], i) => {
      const [a, e] = [line[Math.max(0, i - 1)], line[Math.min(line.length - 1, i + 1)]];
      const l = Math.hypot(e[0] - a[0], e[1] - a[1]) || 1;
      const [nx, nz] = [(-(e[1] - a[1]) / l) * 0.5 * d, ((e[0] - a[0]) / l) * 0.5 * d];
      return [place(s + nx, c - w, z + nz), place(s + nx, c + w, z + nz), place(s - nx, c + w, z - nz), place(s - nx, c - w, z - nz)];
    }), TIN, { cap: true });
    const from = wall + sign * 0.55 * reach;
    const foot = alongX
      ? [Math.min(from, tip), c - w, Math.max(from, tip), c + w]
      : [c - w, Math.min(from, tip), c + w, Math.max(from, tip)];
    fillet(mesh, b, foot, 0.7 * d + 0.02, at);
  }

  if (one) {
    const r = clamp(0.06 * size, 0.06, 0.45);
    const m = t + 0.03 + 2 * r;
    mesh.disc(clamp(one.x, x0 + m, x1 - m), clamp(one.y, y0 + m, y1 - m), h + 0.004, r, PIN_ONE, at);
  }
}

/** Header: plastic body with square pins through the drilled pads. */
function header(mesh, outline, holes, h, at) {
  const low = 0.45 * h;
  slab(mesh, outline, 0.03, low, PLASTIC, at, { r: 0.25, bevel: 0.08 });
  for (const p of holes) {
    const s = 0.34 * p.drill;
    const pin = [p.x - s, p.y - s, p.x + s, p.y + s];
    slab(mesh, pin, low - 0.05, h, GOLD, at, { r: 0.02, bevel: 0.6 * s });
  }
}

/** SiPM: carrier, gold rim and the dark active area under its window. */
function sensor(mesh, outline, smd, h, at) {
  const size = Math.min(outline[2] - outline[0], outline[3] - outline[1]);
  slab(mesh, outline, 0.03, 0.82 * h, PLASTIC, at, { r: 0.08, bevel: 0.04 });
  slab(mesh, inset(outline, 0.07 * size), 0.8 * h, 0.9 * h, GOLD, at, { r: 0.05, bevel: 0.02 });
  slab(mesh, inset(outline, 0.105 * size), 0.88 * h, h, SILICON, at, { r: 0.02, bevel: 0.01 });
  for (const { box: b } of smd) {
    const foot = [Math.max(b[0], outline[0]), Math.max(b[1], outline[1]), Math.min(b[2], outline[2]), Math.min(b[3], outline[3])];
    if (foot[2] > foot[0] && foot[3] > foot[1]) fillet(mesh, b, foot, 0.25 * h, at);
  }
}

/** Coaxial edge connector: flange and threaded barrel along the longer side, away from the signal pad. */
function coax(mesh, outline, pads, h, at) {
  const [x0, y0, x1, y1] = outline;
  const alongX = x1 - x0 >= y1 - y0;
  const [a0, a1, b0, b1] = alongX ? [x0, x1, y0, y1] : [y0, y1, x0, x1];
  const signal = pads.length ? (alongX ? pads[0].x : pads[0].y) : a0;
  const dir = signal > 0.5 * (a0 + a1) ? -1 : 1;
  const start = dir > 0 ? a0 : a1;
  const len = a1 - a0;
  const mid = 0.5 * (b0 + b1);
  const s = (u) => start + dir * u * len;
  const boxOf = (u, v, p, q) => {
    const [m, n] = [Math.min(s(u), s(v)), Math.max(s(u), s(v))];
    return alongX ? [m, p, n, q] : [p, m, q, n];
  };
  const half = 0.5 * (b1 - b0);
  for (const e of [-1, 1]) slab(mesh, boxOf(0, 0.45, mid + e * 0.72 * half - 0.12 * half, mid + e * 0.72 * half + 0.12 * half), 0.02, 0.3 * h, GOLD, at, { r: 0.05, bevel: 0.05 });
  slab(mesh, boxOf(0.02, 0.45, mid - 0.09 * half, mid + 0.09 * half), 0.06, 0.24 * h, GOLD, at, { r: 0.05, bevel: 0.05 });
  slab(mesh, boxOf(0.4, 0.55, b0, b1), 0.02, h, GOLD, at, { r: 0.1, bevel: 0.08 });
  const zc = 0.5 * h;
  const ring = (u, r) => Array.from({ length: 28 }, (_, i) => {
    const t = (i / 28) * 2 * Math.PI;
    const [q, z] = [mid + r * Math.cos(t), zc + r * Math.sin(t)];
    return alongX ? at(s(u), q, z) : at(q, s(u), z);
  });
  const R = 0.46 * h;
  const rings = [ring(0.55, 0.86 * R)];
  for (let k = 0; k < 9; k++) {
    const u = 0.6 + 0.04 * k;
    rings.push(ring(u, 0.86 * R), ring(u + 0.012, R), ring(u + 0.024, R));
  }
  rings.push(ring(0.985, 0.86 * R), ring(1, 0.8 * R), ring(1, 0.68 * R));
  mesh.loft(rings, GOLD);
  mesh.loft([ring(1, 0.68 * R), ring(0.96, 0.66 * R), ring(0.96, 0.2 * R)], PTFE);
  mesh.loft([ring(0.96, 0.2 * R), ring(0.99, 0.18 * R)], GOLD, { cap: true });
}

/** Kind of a two-terminal chip: "R", "C" or "" from the reference, else from the footprint name. */
function chipType(fp, refdes) {
  const m = /^([RC])[_\d]/.exec(refdes || "") || (/^[A-Z]+[_\d]/.test(refdes || "") ? null : /^([RC])_?\d{4}/.exec(fp.name || ""));
  return m ? m[1] : "";
}

/** Adds the body of one part. `pads` carry `box`, their bounds in footprint coordinates. */
export function addPartBody(mesh, { fp, refdes, outline, pads, height: h, at }) {
  const smd = pads.filter((p) => p.kind === "smd");
  const holes = pads.filter((p) => p.kind === "thru_hole" && p.drill > 0);
  const name = `${fp.name || ""} ${(fp.tags || []).join(" ")}`;
  const box = outline.box;
  if (/(^|[\s_])(sma|smb|mcx|mmcx|bnc)([\s_]|$)/i.test(name)) coax(mesh, box, pads, h, at);
  else if (outline.from === "fab" && pads.length === 2 && smd.length === 2) chip(mesh, box, smd, chipType(fp, refdes), h, at);
  else if (/sipm|mppc/i.test(name)) sensor(mesh, box, smd, h, at);
  else if (holes.length && holes.length === pads.length && /header|connector/i.test(name)) header(mesh, box, holes, h, at);
  else molded(mesh, box, smd, pads.length > 2 && pads.find((p) => String(p.num) === "1"), h, at);
}
