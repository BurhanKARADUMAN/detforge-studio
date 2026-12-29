// Inputs of the detector assembly: how they are kept in the document, how the typed text becomes a
// request of `/api/assembly/check`, and which field a server message is about. No DOM here.
//
// The inputs live in `doc.raw.assembly` (an extra field of `detforge.pcb/v2`) as the text the user
// typed, so they are saved with the board and undone with it. `rep` marks sizes that are only
// illustrative: they are shown as representative everywhere.

import { boardOnly, getAt, parseRange } from "./sim_inputs.js";
import { bodyHeight, bodyOutline } from "./view3d.js";

export const ASSEMBLY_INPUT_SCHEMA = "detforge.pcb-assembly-inputs/v1";

const POSE = { px: "", py: "", pz: "", rx: "", ry: "", rz: "" };
const EMPTY = {
  schema: ASSEMBLY_INPUT_SCHEMA,
  crystal: { on: false, rep: false, kind: "box", x: "", y: "", z: "", d: "", l: "", readout_face: "-z", ...POSE },
  coupling: { rep: false, thickness: "", min: "", max: "" },
  sipm: { on: false, rep: false, attach: "", w: "", d: "", h: "", au: "", av: "", ou: "", ov: "", active_face: "+z", ...POSE },
  board: { ...POSE },
  enclosure: { on: false, rep: false, ix: "", iy: "", iz: "", wall: "", ...POSE, standoffs: [], openings: [] },
};

export const FACES = ["+x", "-x", "+y", "-y", "+z", "-z"];

const isObject = (v) => Boolean(v) && typeof v === "object" && !Array.isArray(v);

/** Inputs of a document, complete even when the file holds only a part of them. */
export function asmInputs(raw) {
  const kept = isObject(raw?.assembly) ? raw.assembly : {};
  const out = { schema: ASSEMBLY_INPUT_SCHEMA };
  for (const k of ["crystal", "coupling", "sipm", "board", "enclosure"]) {
    out[k] = { ...EMPTY[k], ...(isObject(kept[k]) ? kept[k] : {}) };
  }
  for (const k of ["standoffs", "openings"]) {
    out.enclosure[k] = Array.isArray(out.enclosure[k]) ? out.enclosure[k].filter(isObject) : [];
  }
  return out;
}

/** First unused id of the form S1, S2, ... */
export function freeId(list, prefix) {
  let n = 1;
  while (list.some((x) => x.id === `${prefix}${n}`)) n += 1;
  return `${prefix}${n}`;
}

/**
 * Request of the check: `{ body, bad }`. `bad` lists `{ path, text, missing }` of fields that are
 * empty or not a number; there is no silent value for a size.
 */
export function asmRequest(raw) {
  const a = asmInputs(raw);
  const bad = [];
  const num = (path, optional = false) => {
    const text = String(getAt(a, path) ?? "").trim();
    const v = parseRange(text);
    if (typeof v === "number") return v;
    if (v === null && optional) return null;
    bad.push({ path, text, missing: v === null });
    return null;
  };
  const place = (path) => num(path, true) ?? 0; // the form shows this 0 in the empty field
  const pose = (s) => ({
    position_mm: ["px", "py", "pz"].map((k) => place(`${s}.${k}`)),
    rotation_deg: ["rx", "ry", "rz"].map((k) => place(`${s}.${k}`)),
  });
  const body = {
    pcb: { doc: boardOnly(raw), pose: pose("board") },
    options: { include_geometry: true },
  };
  if (a.crystal.on) {
    const n = (k) => num(`crystal.${k}`);
    const shape = a.crystal.kind === "box" ? { kind: "box", x_mm: n("x"), y_mm: n("y"), z_mm: n("z") }
      : a.crystal.kind === "cylinder" ? { kind: "cylinder", radius_mm: 0.5 * n("d"), length_mm: n("l") }
        : { kind: "hex-prism", across_flats_mm: n("d"), length_mm: n("l") };
    body.crystal = { id: "crystal", shape, readout_face: a.crystal.readout_face, pose: pose("crystal") };
  }
  if (a.sipm.on) {
    const n = (k) => num(`sipm.${k}`);
    body.sipm = {
      id: "sipm", package_size_mm: [n("w"), n("d"), n("h")], active_area_mm: [n("au"), n("av")],
      active_offset_mm: [place("sipm.ou"), place("sipm.ov")], active_face: a.sipm.active_face, pose: pose("sipm"),
      ...(a.sipm.attach ? { attach_to_pcb_part: a.sipm.attach } : {}),
    };
  }
  if (a.crystal.on && a.sipm.on) {
    body.coupling = { nominal_thickness_mm: num("coupling.thickness") };
    for (const [k, name] of [["min", "min_thickness_mm"], ["max", "max_thickness_mm"]]) {
      const v = num(`coupling.${k}`, true);
      if (v !== null) body.coupling[name] = v;
    }
  }
  if (a.enclosure.on) body.enclosure = enclosureSpec(a, num, pose);
  return { body, bad };
}

function enclosureSpec(a, num, pose) {
  const e = a.enclosure;
  return {
    kind: "parametric", inner_size_mm: ["ix", "iy", "iz"].map((k) => num(`enclosure.${k}`)),
    wall_thickness_mm: num("enclosure.wall"), pose: pose("enclosure"),
    standoffs: e.standoffs.map((s, i) => {
      const n = (k) => num(`enclosure.standoffs.${i}.${k}`);
      return {
        id: s.id, position_xy_mm: [n("x"), n("y")], height_mm: n("h"), outer_diameter_mm: n("od"), hole_diameter_mm: n("hd"),
        base_face: s.base === "+z" ? "+z" : "-z",
      };
    }),
    openings: e.openings.map((o, i) => {
      const n = (k) => num(`enclosure.openings.${i}.${k}`);
      return {
        id: o.id, wall: o.wall, center_uv_mm: [n("u"), n("v")],
        shape: o.kind === "circle" ? { kind: "circle", diameter_mm: n("w") } : { kind: "rect", width_mm: n("w"), height_mm: n("h") },
        ...(o.connector ? { connector_refdes: o.connector } : {}),
      };
    }),
  };
}

const POSE_KEYS = { "position_mm.0": "px", "position_mm.1": "py", "position_mm.2": "pz", "rotation_deg.0": "rx", "rotation_deg.1": "ry", "rotation_deg.2": "rz" };
const SERVER_KEYS = {
  crystal: { "shape.x_mm": "x", "shape.y_mm": "y", "shape.z_mm": "z", "shape.radius_mm": "d", "shape.across_flats_mm": "d", "shape.length_mm": "l", readout_face: "readout_face" },
  coupling: { nominal_thickness_mm: "thickness", min_thickness_mm: "min", max_thickness_mm: "max" },
  sipm: {
    "package_size_mm.0": "w", "package_size_mm.1": "d", "package_size_mm.2": "h", "active_area_mm.0": "au", "active_area_mm.1": "av",
    active_area_mm: "au", active_offset_mm: "ou", attach_to_pcb_part: "attach",
  },
  enclosure: { "inner_size_mm.0": "ix", "inner_size_mm.1": "iy", "inner_size_mm.2": "iz", wall_thickness_mm: "wall" },
  standoffs: { height_mm: "h", outer_diameter_mm: "od", hole_diameter_mm: "hd", position_xy_mm: "x" },
  openings: { width_mm: "w", height_mm: "h", diameter_mm: "w", center_uv_mm: "u", "": "u" },
};

/** Path of the input a server path is about, or null: "sipm.package_size_mm[1]" -> "sipm.d". */
export function inputPath(raw, path) {
  const p = String(path || "").replace(/^config\./, "");
  const item = /^enclosure\.(standoffs|openings)\[([^\]]+)\]\.?(?:shape\.)?(.*)$/.exec(p);
  if (item) {
    const [, list, id, field] = item;
    const rows = asmInputs(raw).enclosure[list];
    const i = rows.findIndex((x) => x.id === id) >= 0 ? rows.findIndex((x) => x.id === id) : Number(id);
    return rows[i] ? `enclosure.${list}.${i}.${SERVER_KEYS[list][field] || (list === "openings" ? "u" : "x")}` : null;
  }
  const [head, ...rest] = p.replace(/\[(\d+)\]/g, ".$1").split(".");
  const field = rest.join(".");
  const section = head === "pcb" ? "board" : head;
  const pose = /^pose\.(.*)$/.exec(field);
  const key = pose ? POSE_KEYS[pose[1]] : SERVER_KEYS[section]?.[field];
  return key ? `${section}.${key}` : null;
}

/** Text of a server message in one language; messages come as "EN: ... TR: ...". */
export function serverText(message, lang) {
  const m = /EN: ([\s\S]*?) TR: ([\s\S]*)$/.exec(message || "");
  return m ? m[lang === "en" ? 1 : 2] : String(message || "");
}

/**
 * Illustrative assembly around the open board: box, standoffs under the mounting holes, an opening
 * for a connector at the +x edge, and a crystal on the SiPM. Sizes that the document states (board,
 * holes, footprints) come from it; the others are chosen here, and every section is marked so.
 */
export function exampleAssembly(doc) {
  const t = (v) => String(Number(v.toFixed(3)));
  const [xs, ys] = [doc.outlinePoly.map((p) => p[0]), doc.outlinePoly.map((p) => p[1])];
  const [x0, x1, y0, y1] = [Math.min(...xs), Math.max(...xs), Math.min(...ys), Math.max(...ys)];
  const [cx, cy] = [0.5 * (x0 + x1), 0.5 * (y0 + y1)];
  const [inner, post] = [[x1 - x0 + 1, y1 - y0 + 1, 24], 6];
  const bottom = -0.5 * inner[2] + post;
  const top = bottom + (Number(doc.raw.board?.thickness_mm) || 1.6);
  const box = (part) => bodyOutline(doc.raw.footprints?.[part.footprint_ref])?.box;
  const out = asmInputs({});
  out.board = { ...out.board, px: t(-cx), py: t(-cy), pz: t(bottom) };
  const holes = (doc.raw.board?.cutouts || []).filter((c) => c.kind === "hole" && c.dia >= 2 && c.dia <= 4.5
    && Math.abs(c.center[0] - cx) + 0.5 * c.dia + 1.3 < 0.5 * inner[0] && Math.abs(c.center[1] - cy) + 0.5 * c.dia + 1.3 < 0.5 * inner[1]);
  out.enclosure = {
    ...out.enclosure, on: true, rep: true, ix: t(inner[0]), iy: t(inner[1]), iz: t(inner[2]), wall: "2",
    standoffs: holes.map((c, i) => ({
      id: `S${i + 1}`, x: t(c.center[0] - cx), y: t(c.center[1] - cy), h: t(post), od: t(c.dia + 2.3), hd: t(c.dia - 0.2), base: "-z",
    })),
  };
  const plug = doc.raw.parts.find((p) => /^J/i.test(p.refdes) && p.side !== "bottom" && !p.rot && box(p)
    && x1 - (p.x + box(p)[2]) >= -0.1 && x1 - (p.x + box(p)[2]) < 3);
  if (plug) {
    const b = box(plug);
    const h = Number(plug.height_mm) > 0 ? Number(plug.height_mm) : bodyHeight(b);
    out.enclosure.openings = [{
      id: "A1", wall: "+x", kind: "rect", u: t(plug.y + 0.5 * (b[1] + b[3]) - cy), v: t(top + 0.5 * h), w: t(b[3] - b[1] + 0.6), h: t(h + 0.6),
      connector: plug.refdes,
    }];
  }
  const sipm = doc.raw.parts.find((p) => /sipm/i.test(p.refdes) && p.side !== "bottom" && box(p));
  if (sipm) {
    const b = box(sipm);
    const [w, d, h, gap, length] = [b[2] - b[0], b[3] - b[1], 1, 0.1, 10];
    out.sipm = { ...out.sipm, on: true, rep: true, attach: sipm.refdes, w: t(w), d: t(d), h: t(h), au: t(w), av: t(d) };
    out.coupling = { ...out.coupling, rep: true, thickness: t(gap) };
    out.crystal = {
      ...out.crystal, on: true, rep: true, x: t(w), y: t(d), z: t(length), px: t(sipm.x - cx), py: t(sipm.y - cy),
      pz: t(top + h + gap + 0.5 * length), rz: sipm.rot % 180 ? t(sipm.rot) : "",
    };
  }
  return out;
}

/** Crystal position that puts its readout face on the active area with the stated coupling gap. */
export function seatedCrystal(raw, optical) {
  const a = asmInputs(raw);
  const [face, sensor] = [optical.crystal_face_center_mm, optical.sipm_active_center_mm];
  const gap = optical.nominal_coupling_thickness_mm;
  const rot = ["rx", "ry", "rz"].map((k) => ((parseRange(a.crystal[k]) || 0) * Math.PI) / 180);
  let n = [0, 0, 0];
  n["xyz".indexOf(a.crystal.readout_face[1])] = a.crystal.readout_face[0] === "-" ? -1 : 1;
  for (const [axis, i, j] of [[0, 1, 2], [1, 2, 0], [2, 0, 1]]) { // extrinsic X, Y, Z
    const [c, s] = [Math.cos(rot[axis]), Math.sin(rot[axis])];
    const m = [...n];
    m[i] = n[i] * c - n[j] * s;
    m[j] = n[i] * s + n[j] * c;
    n = m;
  }
  const at = ["px", "py", "pz"].map((k, i) => (parseRange(a.crystal[k]) || 0) + sensor[i] - n[i] * gap - face[i]);
  return Object.fromEntries(["px", "py", "pz"].map((k, i) => [k, String(Number(at[i].toFixed(4)))]));
}
