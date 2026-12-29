// How the finished board looks: solder mask, exposed pads in the surface finish, silkscreen, holes.
// One painter draws a board side with Canvas2D; the realistic 2D view (preview.js) shows it directly
// and the 3D view (view3d.js) uses the same picture on the board faces.

import { appendPadToPath, appendPolyToPath } from "./view.js";

const TAU = Math.PI * 2;

/** Solder mask colors: over bare laminate, over copper, and the silkscreen that goes with it. */
export const MASKS = {
  green: { base: "#0d5a34", copper: "#1c8350", silk: "#f3f5f1" },
  red: { base: "#8d1518", copper: "#c0282a", silk: "#f3f5f1" },
  blue: { base: "#123a7d", copper: "#2259ae", silk: "#f3f5f1" },
  black: { base: "#15171a", copper: "#2b2f35", silk: "#f3f5f1" },
  white: { base: "#dfe2e0", copper: "#f6f7f5", silk: "#16181b" },
  yellow: { base: "#b98d0a", copper: "#dcb229", silk: "#16181b" },
  purple: { base: "#3d1a5c", copper: "#5f2f89", silk: "#f3f5f1" },
};

/** Color of exposed copper per surface finish. */
export const FINISHES = { gold: "#dcb65c", hasl: "#cbd0d4", copper: "#c47a4a" };

export const LAMINATE = "#a8975c";

/**
 * Finish of the pads. `choice` is "gold", "hasl" or "doc"; the document names its finish as free
 * text, and a name that is not recognised gives plain copper with `known: false`.
 */
export function resolveFinish(raw, choice = "doc") {
  if (choice === "gold" || choice === "hasl") return { key: choice, known: true };
  const text = String(raw?.board?.stackup?.surface_finish || "");
  if (/enig|enepig|gold|\balt.n\b/i.test(text)) return { key: "gold", known: true };
  if (/hasl|tin|silver|kalay/i.test(text)) return { key: "hasl", known: true };
  return { key: "copper", known: /osp|bare|copper|\bbak.r\b/i.test(text) };
}

const circle = (path, x, y, r) => {
  path.moveTo(x + r, y);
  path.arc(x, y, r, 0, TAU);
};

const byWidth = (map, width) => {
  const key = width.toFixed(3);
  if (!map.has(key)) map.set(key, { width, path: new Path2D() });
  return map.get(key).path;
};

/**
 * Drilled holes and cutouts of the board: round ones as `{x, y, r, plated}`, others as polygons.
 * Vias that do not go through the whole board have `side`, the face on which they open (or null).
 */
export function boardHoles(doc) {
  const round = [];
  const polys = [];
  for (const p of doc.pads) {
    if (p.drill > 0) round.push({ x: p.x, y: p.y, r: 0.5 * p.drill, plated: p.kind !== "np_thru_hole" });
  }
  const last = doc.copperLayers.length - 1;
  for (const v of doc.vias) {
    const ends = [doc.copperLayers.indexOf(v.from), doc.copperLayers.indexOf(v.to)];
    const [i, j] = [Math.min(...ends), Math.max(...ends)];
    const hole = { x: v.x, y: v.y, r: 0.5 * v.drill, plated: true };
    if (i > 0 || (j >= 0 && j < last)) hole.side = i === 0 ? "top" : j === last ? "bottom" : null;
    round.push(hole);
  }
  for (const c of doc.cutouts) {
    if (c.kind === "hole" && c.center && c.dia > 0) {
      round.push({ x: c.center[0], y: c.center[1], r: 0.5 * c.dia, plated: Boolean(c.plated) });
    } else if (c.kind === "slot" && c.origin && c.width > 0 && c.height > 0) {
      const [x, y] = c.origin;
      polys.push({ pts: [[x, y], [x + c.width, y], [x + c.width, y + c.height], [x, y + c.height]], plated: Boolean(c.plated) });
    } else if (c.kind === "polygon" && c.poly?.length >= 3) {
      polys.push({ pts: c.poly, plated: Boolean(c.plated) });
    }
  }
  return { round, polys };
}

/** Paths of one board side, in board millimetres. Rebuilt only when the document changes. */
export function buildSide(doc, side) {
  const front = side === "top" ? "F" : "B";
  const [cu, mask, silk] = [`${front}.Cu`, `${front}.Mask`, `${front}.SilkS`];
  const geo = {
    side,
    outline: new Path2D(),
    copper: new Path2D(), // filled copper that is not opened by the mask itself
    tracks: new Map(),
    exposed: new Path2D(), // copper under a mask opening
    opened: new Path2D(), // mask opening without copper
    silk: new Map(),
    texts: doc.texts.filter((t) => t.layer === silk || t.layer === cu).map((t) => ({ ...t, silk: t.layer === silk })),
    holes: new Path2D(),
    blind: new Path2D(),
  };
  appendPolyToPath(geo.outline, doc.outlinePoly, true);

  for (const z of doc.zones) {
    if (z.layer === cu) for (const island of z.fill || []) appendPolyToPath(geo.copper, island, true);
  }
  for (const t of doc.tracks) if (t.layer === cu) appendPolyToPath(byWidth(geo.tracks, t.width), t.pts, false);
  for (const p of doc.pads) {
    const target = !p.layers.includes(mask) ? "copper" : p.layers.includes(cu) ? "exposed" : "opened";
    if (target !== "copper" || p.layers.includes(cu)) appendPadToPath(geo[target], p, 0);
  }
  for (const v of doc.vias) if (doc.viaSpansLayer(v, cu)) circle(geo.copper, v.x, v.y, 0.5 * v.dia);

  for (const part of doc.parts) {
    for (const g of part.graphics) {
      if (g.layer !== silk) continue;
      const path = byWidth(geo.silk, g.width);
      if (g.kind === "line") appendPolyToPath(path, [g.a, g.b], false);
      else if (g.kind === "circle") circle(path, g.center[0], g.center[1], g.radius);
      else appendPolyToPath(path, g.poly, g.closed);
    }
  }

  const { round, polys } = boardHoles(doc);
  for (const h of round) {
    if (h.side === undefined) circle(geo.holes, h.x, h.y, h.r);
    else if (h.side === side) circle(geo.blind, h.x, h.y, h.r);
  }
  for (const h of polys) appendPolyToPath(geo.holes, h.pts, true);
  return geo;
}

/**
 * Draw one side. `ctx` maps board millimetres (y up) to pixels and starts out transparent; holes and
 * everything outside the board stay transparent. The document has no via tenting data: via rings are
 * drawn under the mask, as KiCad does by default.
 */
export function paintSide(ctx, geo, look) {
  const mask = MASKS[look.mask] || MASKS.green;
  ctx.save();
  ctx.lineCap = "round";
  ctx.lineJoin = "round";
  ctx.fillStyle = mask.base;
  ctx.fill(geo.outline);

  ctx.fillStyle = mask.copper;
  ctx.strokeStyle = mask.copper;
  ctx.fill(geo.copper);
  for (const { width, path } of geo.tracks.values()) {
    ctx.lineWidth = width;
    ctx.stroke(path);
  }

  ctx.strokeStyle = mask.silk;
  for (const { width, path } of geo.silk.values()) {
    ctx.lineWidth = width;
    ctx.stroke(path);
  }
  ctx.textAlign = "center";
  ctx.textBaseline = "middle";
  ctx.font = "600 100px ui-monospace, Consolas, monospace";
  for (const t of geo.texts) {
    ctx.save();
    ctx.translate(t.x, t.y);
    ctx.rotate((t.rot * Math.PI) / 180);
    ctx.scale((geo.side === "bottom" ? -1 : 1) * t.size * 0.01, -t.size * 0.01);
    ctx.fillStyle = t.silk ? mask.silk : mask.copper;
    ctx.fillText(t.text, 0, 0);
    ctx.restore();
  }

  // Openings last: a board house keeps the silkscreen off the pads
  ctx.fillStyle = LAMINATE;
  ctx.fill(geo.opened);
  ctx.fillStyle = FINISHES[look.finish] || FINISHES.copper;
  ctx.fill(geo.exposed);
  ctx.fillStyle = "#17130c";
  ctx.fill(geo.blind);

  // Cut to the board outline, then drill
  ctx.globalCompositeOperation = "destination-in";
  ctx.fill(geo.outline);
  ctx.globalCompositeOperation = "destination-out";
  ctx.fillStyle = "#000";
  ctx.fill(geo.holes);
  ctx.restore();
}
