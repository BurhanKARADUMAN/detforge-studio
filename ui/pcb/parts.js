// Component search & add panel. Independent module: `openParts({ onPlace, projectBom })`.
//
// Searches the part engine (POST /api/parts/*), previews symbol, dimensioned footprint, 3D state,
// parameters and the pin/pad consistency check, stores the part in the local library and adds a
// BOM row. With `onPlace(part)` the caller then receives the part to load on its cursor; without
// it the part is only stored (and listed in the BOM). `projectBom()` gives the rows of an open
// document: they are shown instead of the list kept in the browser, which then stays unchanged.
// Nothing is searched until the user asks.
// All text from outside is written with textContent; drawings are built from numbers only.

import { closeManual, manualOpen, openManual, renderManual, verifyBox } from "./parts_manual.js";

export const tr = (key, vars) => (window.dfT ? window.dfT(key, vars) : key);
const SVG = "http://www.w3.org/2000/svg";
const BOM_KEY = "df_parts_bom";
const COLORS = { bg: "#0b0f14", pad: "#c83434", hole: "#0b0f14", silk: "#f2eda1", fab: "#afafaf", crtyd: "#ff26e2", dim: "#8fd3ff", body: "#e8b2a7", pin: "#9ad29a", text: "#f8fafc" };
const SOURCES = { all: "partsSrcAll", local: "partsSrcLocal", kicad: "partsSrcKicad", jlcsearch: "partsSrcJlc", easyeda: "partsSrcEasyeda", ornek: "partsSrcSample",
  nexar: "partsSrcNexar", digikey: "partsSrcDigikey", mouser: "partsSrcMouser", elle: "partsSrcManual" };
const KEYED = ["nexar", "digikey", "mouser"]; // search and parameters only, on while a key is configured
const ISSUES = {
  pin_yok: "partsIssNoPins", pin_numarasi_bos: "partsIssPinNumber", sembol_yok: "partsIssNoSymbol", kilif_yok: "partsIssNoFootprint",
  pad_olcusu: "partsIssPadSize", birim_suphesi: "partsIssUnit", delik_pad: "partsIssDrill", courtyard_yok: "partsIssCourtyard",
  pin_padsiz: "partsIssPinNoPad", pad_pinsiz: "partsIssPadNoPin", isil_pad: "partsIssThermal",
};
const SEVERITY = { hata: "bad", uyari: "warn", bilgi: "info" };

let ui = null; // { root, el: {...}, opener }
let inerted = []; // [{ el, inert, ariaHidden }] restored when the modal closes
let onPlaceCb = null;
let projectBom = null; // () => rows of the open document
let terms = null;
let hits = [];
let states = []; // per source: { source, ok, count, error, index }
let selected = null; // the chosen hit
let part = null; // preview answer of the chosen hit (merged with the search metadata)
let partError = null;
let unit = 1;
let busy = "";
let searched = false;
let message = null; // { kind, key, vars } shown next to the action button
let searchToken = 0;
let previewToken = 0;
let bom = loadBom();

/* ---------- small helpers ---------- */

export function h(tag, props = {}, ...children) {
  const e = document.createElement(tag);
  for (const [k, v] of Object.entries(props)) {
    if (v === undefined || v === null || v === false) continue;
    if (k === "text") e.textContent = v;
    else if (k === "i18n") { e.setAttribute("data-i18n", v); e.textContent = tr(v); }
    else if (k === "i18nTitle") { e.setAttribute("data-i18n-title", v); e.title = tr(v); }
    else if (k === "i18nPlaceholder") { e.setAttribute("data-i18n-placeholder", v); e.placeholder = tr(v); }
    else if (k.startsWith("on")) e.addEventListener(k.slice(2), v);
    else e.setAttribute(k, v === true ? "" : v);
  }
  e.append(...children.flat().filter((c) => c !== null && c !== undefined));
  return e;
}

function s(tag, attrs = {}, text) {
  const e = document.createElementNS(SVG, tag);
  for (const [k, v] of Object.entries(attrs)) e.setAttribute(k, v);
  if (text !== undefined) e.textContent = text;
  return e;
}

export const fmt = (v) => String(Number(Number(v).toFixed(3)));
const filled = (v) => v !== null && v !== undefined && String(v).trim() !== "" && v !== "~";
const webLink = (v) => (typeof v === "string" && /^https?:\/\/[^\s]+$/i.test(v) ? v : null);

export async function api(path, body) {
  let res;
  try {
    res = await fetch(`/api/parts/${path}`, { method: "POST", headers: { "Content-Type": "application/json" }, body: JSON.stringify(body) });
  } catch (_) {
    throw Object.assign(new Error(""), { key: "partsErrServer" });
  }
  const data = await res.json().catch(() => ({}));
  if (res.ok) return data;
  const detail = String(data.error || `HTTP ${res.status}`);
  let key = { 404: "partsErrNotFound", 409: "partsErrMismatch", 413: "partsErrTooLarge", 429: "partsErrRate", 502: "partsErrUpstream", 503: "partsErrOffline" }[res.status] || "partsErrOther";
  if (detail.startsWith("easyeda_onay_gerekli")) key = "partsErrConsent";
  if (detail.startsWith("api_anahtari_gerekli")) key = "partsErrKeyMissing";
  if (detail.startsWith("api_anahtari_reddedildi")) key = "partsErrKeyRejected";
  if (detail.startsWith("elle_zaten_var")) key = "partsErrExists";
  throw Object.assign(new Error(detail), { key, status: res.status });
}

/* ---------- drawings (numbers only) ---------- */

/** Circle through three points as an SVG arc path; a straight line when they are collinear. */
function arcPath(a, m, b) {
  const d = 2 * (a[0] * (m[1] - b[1]) + m[0] * (b[1] - a[1]) + b[0] * (a[1] - m[1]));
  if (Math.abs(d) < 1e-9) return `M${a}L${b}`;
  const q = (p) => p[0] * p[0] + p[1] * p[1];
  const cx = (q(a) * (m[1] - b[1]) + q(m) * (b[1] - a[1]) + q(b) * (a[1] - m[1])) / d;
  const cy = (q(a) * (b[0] - m[0]) + q(m) * (a[0] - b[0]) + q(b) * (m[0] - a[0])) / d;
  const r = Math.hypot(a[0] - cx, a[1] - cy);
  const ang = (p) => Math.atan2(p[1] - cy, p[0] - cx);
  const turn = (x) => ((x % (2 * Math.PI)) + 2 * Math.PI) % (2 * Math.PI);
  const total = turn(ang(b) - ang(a));
  const sweep = turn(ang(m) - ang(a)) <= total;
  const large = (sweep ? total : 2 * Math.PI - total) > Math.PI;
  return `M${a}A${r} ${r} 0 ${large ? 1 : 0} ${sweep ? 1 : 0} ${b}`;
}

function shape(item, flip) {
  const p = ([x, y]) => [x, flip * y];
  if (item.t === "rect") {
    const [a, b] = [p(item.a), p(item.b)];
    return s("rect", { x: Math.min(a[0], b[0]), y: Math.min(a[1], b[1]), width: Math.abs(a[0] - b[0]), height: Math.abs(a[1] - b[1]) });
  }
  if (item.t === "circle") return s("circle", { cx: item.c[0], cy: flip * item.c[1], r: item.r });
  if (item.t === "arc") return s("path", { d: arcPath(p(item.a), p(item.m), p(item.b)) });
  return s("path", { d: `M${item.pts.map((q) => p(q).join(" ")).join("L")}${item.closed ? "Z" : ""}` });
}

function growBy(box, x, y) {
  box[0] = Math.min(box[0], x); box[1] = Math.min(box[1], y);
  box[2] = Math.max(box[2], x); box[3] = Math.max(box[3], y);
}

function itemBounds(box, item, flip) {
  if (item.t === "circle") {
    growBy(box, item.c[0] - item.r, flip * item.c[1] - item.r);
    growBy(box, item.c[0] + item.r, flip * item.c[1] + item.r);
  } else for (const q of item.pts || [item.a, item.m, item.b].filter(Boolean)) growBy(box, q[0], flip * q[1]);
}

/** Half extents of a pad after its rotation. */
function padHalf(p) {
  const a = ((p.rot_deg || 0) * Math.PI) / 180;
  const [c, d] = [Math.abs(Math.cos(a)), Math.abs(Math.sin(a))];
  return [(p.w_mm * c + p.h_mm * d) / 2, (p.w_mm * d + p.h_mm * c) / 2];
}

/** Dimensions read from the pads: outer extents and the smallest pitch between aligned pads. */
export function footprintDims(fp) {
  const pads = fp?.pads || [];
  if (!pads.length) return null;
  const box = [Infinity, Infinity, -Infinity, -Infinity];
  for (const p of pads) {
    const [hx, hy] = padHalf(p);
    growBy(box, p.x_mm - hx, p.y_mm - hy);
    growBy(box, p.x_mm + hx, p.y_mm + hy);
  }
  let pitch = null;
  const el = pads.filter((p) => p.number !== "" && p.kind !== "np_thru_hole");
  if (el.length <= 1500) {
    for (let i = 0; i < el.length; i++) {
      for (let j = i + 1; j < el.length; j++) {
        const dx = Math.abs(el[i].x_mm - el[j].x_mm);
        const dy = Math.abs(el[i].y_mm - el[j].y_mm);
        if (el[i].number === el[j].number || (dx > 1e-3 && dy > 1e-3)) continue;
        const d = Math.max(dx, dy);
        if (d > 1e-3 && (!pitch || d < pitch.d - 1e-6)) pitch = { d, a: el[i], b: el[j], vertical: dy > dx };
      }
    }
  }
  return { box, width: box[2] - box[0], height: box[3] - box[1], pitch };
}

function finishSvg(svg, box, k, pad, label) {
  svg.setAttribute("viewBox", [box[0] - pad[3] * k, box[1] - pad[0] * k, box[2] - box[0] + (pad[1] + pad[3]) * k, box[3] - box[1] + (pad[0] + pad[2]) * k].join(" "));
  svg.setAttribute("role", "img");
  svg.setAttribute("aria-label", label);
  return svg;
}

export function drawFootprint(fp) {
  const dims = footprintDims(fp);
  if (!dims) return null;
  const items = fp.graphics?.items || [];
  const box = [...dims.box];
  items.forEach((i) => itemBounds(box, i, 1));
  // user units per screen pixel for a view of about 330 x 230 px without the margins
  const k = Math.max((box[2] - box[0]) / 235, (box[3] - box[1]) / 165, 1e-4);
  const svg = s("svg", { class: "parts-svg", "data-view": "footprint" });
  const order = ["Fab", "CrtYd", "SilkS"];
  const color = { Fab: COLORS.fab, CrtYd: COLORS.crtyd, SilkS: COLORS.silk };
  const kindOf = (i) => String(i.layer).split(".").pop();
  [...items].sort((a, b) => order.indexOf(kindOf(a)) - order.indexOf(kindOf(b))).forEach((i) => {
    const e = shape(i, 1);
    e.setAttribute("fill", "none");
    e.setAttribute("stroke", color[kindOf(i)]);
    e.setAttribute("stroke-width", 1.2 * k);
    svg.append(e);
  });
  fp.pads.forEach((p) => {
    const g = s("g", { transform: `rotate(${-(p.rot_deg || 0)} ${p.x_mm} ${p.y_mm})`, "data-pad": p.number });
    const round = p.shape === "circle" || p.shape === "oval";
    const rx = round ? Math.min(p.w_mm, p.h_mm) / 2 : p.shape === "roundrect" ? Math.min(p.w_mm, p.h_mm) / 4 : 0;
    g.append(s("rect", { x: p.x_mm - p.w_mm / 2, y: p.y_mm - p.h_mm / 2, width: p.w_mm, height: p.h_mm, rx, fill: COLORS.pad }));
    if (p.drill_mm) g.append(s("circle", { cx: p.x_mm, cy: p.y_mm, r: p.drill_mm / 2, fill: COLORS.hole }));
    svg.append(g);
    const [hx, hy] = padHalf(p);
    const size = Math.min(11 * k, 1.5 * hy, (3 * hx) / Math.max(1, p.number.length));
    if (p.number && size >= 6 * k) svg.append(s("text", { x: p.x_mm, y: p.y_mm + size * 0.35, "font-size": size, "text-anchor": "middle", fill: COLORS.text }, p.number));
  });
  const line = (x1, y1, x2, y2) => svg.append(s("line", { x1, y1, x2, y2, stroke: COLORS.dim, "stroke-width": k }));
  const label = (x, y, text, name, anchor = "middle") => svg.append(s("text", { x, y, "font-size": 11 * k, "text-anchor": anchor, fill: COLORS.dim, "data-dim": name }, text));
  const [x0, y0, x1, y1] = dims.box;
  const yb = box[3] + 12 * k;
  line(x0, y1, x0, yb + 4 * k); line(x1, y1, x1, yb + 4 * k); line(x0, yb, x1, yb);
  label((x0 + x1) / 2, yb + 13 * k, `${fmt(dims.width)} mm`, "width");
  const xr = box[2] + 10 * k;
  line(x1, y0, xr + 4 * k, y0); line(x1, y1, xr + 4 * k, y1); line(xr, y0, xr, y1);
  label(xr + 6 * k, (y0 + y1) / 2 + 4 * k, `${fmt(dims.height)} mm`, "height", "start");
  if (dims.pitch) {
    const { a, b, d, vertical } = dims.pitch;
    if (vertical) {
      const xl = box[0] - 10 * k;
      line(xl - 4 * k, a.y_mm, a.x_mm - padHalf(a)[0], a.y_mm); line(xl - 4 * k, b.y_mm, b.x_mm - padHalf(b)[0], b.y_mm); line(xl, a.y_mm, xl, b.y_mm);
      label(xl - 6 * k, (a.y_mm + b.y_mm) / 2 + 4 * k, `${fmt(d)} mm`, "pitch", "end");
    } else {
      const yt = box[1] - 9 * k;
      line(a.x_mm, yt - 4 * k, a.x_mm, a.y_mm - padHalf(a)[1]); line(b.x_mm, yt - 4 * k, b.x_mm, b.y_mm - padHalf(b)[1]); line(a.x_mm, yt, b.x_mm, yt);
      label((a.x_mm + b.x_mm) / 2, yt - 5 * k, `${fmt(d)} mm`, "pitch");
    }
  }
  return finishSvg(svg, box, k, [28, 64, 32, 64], tr("partsFootprint"));
}

export function drawSymbol(sym, shownUnit) {
  const g = sym?.graphics;
  if (!g) return null;
  const mine = (i) => i.unit === 0 || i.unit === shownUnit;
  const pins = g.pins.filter((p) => mine(p) && !p.hidden);
  const items = g.items.filter(mine);
  if (!pins.length && !items.length) return null;
  const svg = s("svg", { class: "parts-svg", "data-view": "symbol" });
  const box = [Infinity, Infinity, -Infinity, -Infinity];
  items.forEach((i) => {
    itemBounds(box, i, -1);
    const e = shape(i, -1);
    e.setAttribute("fill", "none");
    e.setAttribute("stroke", COLORS.body);
    e.setAttribute("stroke-width", 0.2);
    svg.append(e);
  });
  const F = 1.27;
  pins.forEach((p) => {
    const a = (p.rot * Math.PI) / 180;
    const [dx, dy] = [Math.round(Math.cos(a)), -Math.round(Math.sin(a))];
    const [x, y] = [p.x, -p.y];
    const [ex, ey] = [x + dx * p.len, y + dy * p.len];
    growBy(box, x, y);
    growBy(box, ex, ey);
    svg.append(s("line", { x1: x, y1: y, x2: ex, y2: ey, stroke: COLORS.pin, "stroke-width": 0.18, "data-pin": p.number }));
    svg.append(s("circle", { cx: x, cy: y, r: 0.3, fill: "none", stroke: COLORS.pin, "stroke-width": 0.12 }));
    const put = (tx, ty, text, fill, anchor, vertical) => {
      const e = s("text", { x: tx, y: ty, "font-size": F, "text-anchor": anchor, fill }, text);
      if (vertical) e.setAttribute("transform", `rotate(-90 ${tx} ${ty})`);
      svg.append(e);
    };
    const [mx, my] = [(x + ex) / 2, (y + ey) / 2];
    const named = filled(p.name) && !g.names_hidden;
    const outside = named && !(g.name_offset > 0); // offset 0: name above the pin line, number below it
    const above = (text, fill) => (dx ? put(mx, my - 0.3, text, fill, "middle") : put(mx - 0.3, my, text, fill, "middle", true));
    if (outside) above(p.name, COLORS.text);
    else if (named && dx) put(ex + dx * g.name_offset, ey + F * 0.35, p.name, COLORS.text, dx > 0 ? "start" : "end");
    else if (named) put(ex + F * 0.35, ey + dy * g.name_offset, p.name, COLORS.text, dy > 0 ? "end" : "start", true);
    if (g.numbers_hidden) return;
    if (!outside) above(p.number, COLORS.dim);
    else if (dx) put(mx, my + F, p.number, COLORS.dim, "middle");
    else put(mx + F, my, p.number, COLORS.dim, "middle", true);
  });
  return finishSvg(svg, box, 1, [1.8, 1.8, 1.8, 1.8], tr("partsSymbol"));
}

/* ---------- BOM ---------- */

function loadBom() {
  try {
    const v = JSON.parse(localStorage.getItem(BOM_KEY) || "[]");
    return Array.isArray(v) ? v.filter((r) => r && typeof r.key === "string" && Number.isInteger(r.qty) && r.qty > 0) : [];
  } catch (_) {
    return [];
  }
}

function saveBom() {
  try {
    localStorage.setItem(BOM_KEY, JSON.stringify(bom));
  } catch (_) {
    /* storage blocked: the list lives until the page is closed */
  }
}

/** CSV cell; a leading formula character is neutralised for spreadsheet programs. */
function csvCell(v) {
  let t = v === null || v === undefined ? "" : String(v);
  if (/^[=+\-@\t\r]/.test(t)) t = `'${t}`;
  return /[",;\n\r]/.test(t) ? `"${t.replace(/"/g, '""')}"` : t;
}

const shownBom = () => (projectBom ? projectBom() : bom);

const BOM_FIELDS = ["qty", "value", "mpn", "manufacturer", "package", "lcsc", "source", "library_id", "datasheet"];
export function bomCsv(rows = shownBom()) {
  const fields = rows.some((r) => r.refs) ? [...BOM_FIELDS, "refs"] : BOM_FIELDS;
  const cell = (r, f) => csvCell(f === "refs" ? (r.refs || []).join(" ") : r[f]);
  return [fields.join(","), ...rows.map((r) => fields.map((f) => cell(r, f)).join(","))].join("\r\n") + "\r\n";
}

function downloadBom() {
  const a = h("a", { href: URL.createObjectURL(new Blob([bomCsv()], { type: "text/csv;charset=utf-8" })), download: "detforge_bom.csv" });
  document.body.append(a);
  a.click();
  a.remove();
  setTimeout(() => URL.revokeObjectURL(a.href), 1000);
}

/* ---------- search ---------- */

async function runSearch(sourceOverride) {
  if (busy === "install") return;
  const { el } = ui;
  if (sourceOverride) el.source.value = sourceOverride;
  const source = el.source.value;
  const query = el.query.value.trim();
  if (!query && source !== "local") {
    states = [{ source, ok: false, error: { key: "partsErrEmpty" } }];
    renderStatus();
    el.query.focus();
    return;
  }
  const token = ++searchToken;
  previewToken++;
  busy = "search";
  hits = [];
  states = [];
  selected = part = partError = message = null;
  searched = true;
  renderAll();
  const list = source === "all" ? ["local", ...(terms?.sample_provider ? ["ornek"] : []), "kicad", "jlcsearch"] : [source];
  const found = new Map();
  await Promise.all(
    list.map(async (src) => {
      let st;
      try {
        const r = await api("search", { provider: src, query, kind: src === "jlcsearch" || src === "local" ? "any" : el.kind.value, limit: 50, budget_s: 20 });
        found.set(src, r.hits || []);
        st = { source: src, ok: true, count: (r.hits || []).length, index: r.index };
      } catch (error) {
        st = { source: src, ok: false, error };
      }
      if (token !== searchToken) return;
      states.push(st);
      states.sort((a, b) => list.indexOf(a.source) - list.indexOf(b.source));
      hits = list.flatMap((x) => found.get(x) || []);
      renderFilters();
      renderStatus();
      renderHits();
    }),
  );
  if (token !== searchToken) return;
  busy = "";
  renderAll();
}

const packageOf = (hit) => (hit.footprint ? String(hit.footprint).split(":").pop() : hit.kind === "footprint" ? hit.name : null);

function visibleHits() {
  const pk = ui.el.pkg.value.trim().toLowerCase();
  const cat = ui.el.category.value;
  return hits.filter((x) => (!pk || (packageOf(x) || "").toLowerCase().includes(pk)) && (!cat || (cat === "__none__" ? !x.category : x.category === cat)));
}

async function selectHit(hit) {
  if (busy === "install") return; // the running download belongs to the shown part
  const token = ++previewToken;
  selected = hit;
  part = partError = message = null;
  unit = 1;
  ui.el.accept = null;
  // JLCSearch rows carry catalogue data only; the drawing comes from EasyEDA once its terms are accepted.
  const provider = hit.provider === "jlcsearch" ? "easyeda" : hit.provider;
  if (provider === "easyeda" && !terms?.accepted) {
    busy = "";
    renderAll();
    return;
  }
  if (KEYED.includes(provider)) { // the search row already holds everything this source gives
    busy = "";
    renderAll();
    return;
  }
  busy = "preview";
  renderAll();
  try {
    const p = await api("preview", { provider, id: hit.id });
    if (token !== previewToken) return;
    part = p;
  } catch (error) {
    if (token !== previewToken) return;
    partError = error;
    if (error.key === "partsErrConsent") await loadTerms();
    if (token !== previewToken) return;
  }
  busy = "";
  renderAll();
}

/** Fields of the preview, completed by what the search row said about the same part. */
function facts() {
  const m = part?.meta || {};
  const x = selected?.extra || {};
  const pick = (k) => (filled(m[k]) ? m[k] : filled(x[k]) ? x[k] : null);
  const symSheet = part?.symbol?.datasheet;
  return {
    name: part?.symbol?.name && selected?.kind === "symbol" ? part.symbol.name : part?.name || selected?.name,
    mpn: pick("mpn"),
    manufacturer: pick("manufacturer"),
    package: pick("package") || part?.footprint?.name || (selected ? packageOf(selected) : null),
    category: selected?.category || pick("category"),
    lcsc: pick("lcsc"),
    stock: pick("stock"),
    price: pick("price"),
    currency: pick("currency"),
    priceQty: pick("price_quantity"),
    lifecycle: pick("lifecycle"),
    productUrl: pick("product_url"),
    description: part?.description || selected?.description || null,
    datasheet: part?.datasheet_url || (filled(symSheet) ? symSheet : pick("datasheet")),
  };
}

function model3dState() {
  const m = part?.model3d;
  const refs = part?.footprint?.graphics?.model_refs || [];
  if (m?.downloaded_bytes) return { state: "ready", text: tr("parts3dReady", { kb: fmt(m.downloaded_bytes / 1024), fmt: String(m.format).toUpperCase() }) };
  if (m?.url) return { state: "available", text: tr("parts3dAvailable") };
  if (refs.length) return { state: "referenced", text: tr("parts3dReferenced", { file: refs[0] }) };
  return { state: "missing", text: tr("partsNotInSource") };
}

/* ---------- install / place ---------- */

/** Errors and warnings of the consistency check: such a part is added only after a clear yes. */
const needsAccept = (p) => p.consistency?.ok === false || (p.consistency?.issues || []).some((i) => i.severity === "uyari");
/** A part goes on the board only with a footprint from its source. */
const placing = (p) => Boolean(onPlaceCb && p.footprint);

async function addPart() {
  if (!part || busy) return;
  const mine = part;
  const hit = selected;
  const token = previewToken;
  const ok = part.consistency?.ok !== false;
  const accept = needsAccept(part);
  if (accept && !ui.el.accept?.checked) return;
  let libraryId = hit.provider === "local" ? hit.id : null;
  const f = facts();
  busy = "install";
  message = null;
  renderAction();
  let stored = mine;
  if (!libraryId) {
    try {
      stored = await api("install", { provider: mine.provider, id: mine.id, accept_mismatch: !ok });
      libraryId = stored.installed.local_id;
    } catch (error) {
      busy = "";
      if (token === previewToken) {
        message = { bad: true, key: error.key, detail: error.message };
        renderAction();
      }
      return;
    }
  }
  busy = "";
  const row = {
    key: libraryId, qty: 1, value: f.name, mpn: f.mpn, manufacturer: f.manufacturer, package: f.package,
    lcsc: f.lcsc, source: stored.provider, library_id: libraryId, datasheet: f.datasheet,
  };
  if (!projectBom) {
    const old = bom.find((r) => r.key === row.key);
    if (old) Object.assign(old, row, { qty: old.qty + 1 });
    else bom.push(row);
    saveBom();
  }
  if (token === previewToken) {
    part = stored;
    const key = projectBom ? "partsMsgLibrary" : hit.provider === "local" ? "partsMsgBom" : "partsMsgStored";
    message = { key, vars: { id: libraryId } };
  }
  renderBom();
  renderPreview();
  if (!placing(stored) || !ui || ui.root.hidden) return;
  const place = onPlaceCb;
  closeParts();
  place({
    local_id: libraryId,
    provider: stored.provider,
    source_id: stored.id,
    name: f.name,
    value: f.name,
    mpn: f.mpn,
    manufacturer: f.manufacturer,
    package: f.package,
    description: f.description,
    datasheet: f.datasheet,
    license: stored.license,
    symbol: stored.symbol,
    footprint: stored.footprint,
    model3d: stored.model3d,
    mismatch_accepted: accept,
    bom: { ...row },
  });
}

/* ---------- rendering ---------- */

export function errorText(e) {
  return tr(e.key || "partsErrOther");
}

function renderStatus() {
  const box = ui.el.status;
  box.replaceChildren();
  if (busy === "search") box.append(h("span", { class: "parts-state", text: tr("partsSearching") }));
  for (const st of states) {
    const name = tr(SOURCES[st.source]);
    const row = h("span", { class: `parts-state ${st.ok ? "" : "bad"}`, "data-source": st.source, "data-state": st.ok ? (st.count ? "ok" : "empty") : st.error.status || "error" });
    row.append(h("b", { text: name }), ` ${st.ok ? (st.count ? tr("partsFound", { n: st.count }) : tr("partsNone")) : errorText(st.error)}`);
    if (st.ok && st.index && !st.index.complete) row.append(` · ${tr("partsIndexPartial", { n: st.index.libraries_indexed, total: st.index.libraries_total })}`);
    if (!st.ok && st.error.message) row.title = st.error.message;
    box.append(row);
  }
  const net = states.find((x) => !x.ok && (x.error.status === 503 || x.error.status === 429));
  if (net && !busy) {
    box.append(h("button", { type: "button", class: "btn ghost small-btn", "data-act": "retry", text: tr("partsRetry"), onclick: () => runSearch() }));
    if (ui.el.source.value !== "local" && ui.el.source.value !== "all") {
      box.append(h("button", { type: "button", class: "btn ghost small-btn", "data-act": "local", text: tr("partsSearchLocal"), onclick: () => runSearch("local") }));
    }
  }
}

function renderFilters() {
  const { category, pkgList } = ui.el;
  const keep = category.value;
  const cats = [...new Set(hits.map((x) => x.category).filter(Boolean))].sort();
  const opts = [h("option", { value: "", text: tr("partsCatAll") }), ...cats.map((c) => h("option", { value: c, text: c }))];
  if (hits.some((x) => !x.category)) opts.push(h("option", { value: "__none__", text: tr("partsCatNone") }));
  category.replaceChildren(...opts);
  category.value = keep;
  if (category.selectedIndex < 0) category.value = "";
  pkgList.replaceChildren(...[...new Set(hits.map(packageOf).filter(Boolean))].sort().slice(0, 200).map((p) => h("option", { value: p })));
}

function badge(provider, origin) {
  const text = provider === "local" && origin ? `${tr("partsSrcLocal")} · ${tr(SOURCES[origin] || "partsSrcLocal")}` : tr(SOURCES[provider] || "partsSrcLocal");
  return h("span", { class: `parts-badge src-${provider}`, "data-badge": provider, text });
}

function renderHits() {
  const list = ui.el.list;
  const shown = visibleHits();
  list.replaceChildren(
    ...shown.map((x) => {
      const sub = [packageOf(x), x.category, x.extra?.manufacturer, Number.isFinite(x.extra?.stock) ? tr("partsStockShort", { n: x.extra.stock }) : null];
      const on = x === selected;
      return h(
        "button",
        { type: "button", role: "option", class: `parts-hit${on ? " on" : ""}`, "aria-selected": String(on), "data-id": x.id, onclick: () => selectHit(x) },
        h("span", { class: "parts-hit-top" }, h("b", { text: x.name }), badge(x.provider, x.provider === "local" ? x.library : null)),
        h("span", { class: "parts-hit-sub", text: sub.filter((v) => filled(v) && v !== x.name).join(" · ") }),
        x.description ? h("span", { class: "parts-hit-sub", text: x.description }) : null,
      );
    }),
  );
  let empty = "";
  if (!shown.length && busy !== "search") {
    if (hits.length) empty = tr("partsFilteredOut", { n: hits.length });
    else if (!searched) empty = tr("partsHintStart");
    else if (states.some((x) => x.ok)) empty = tr("partsNotFound");
    else empty = tr("partsNoResultErr");
  }
  ui.el.count.textContent = hits.length ? tr("partsShown", { n: shown.length, total: hits.length }) : "";
  if (empty) list.append(h("div", { class: "parts-empty", text: empty }));
}

export function drawBox(titleKey, svg, extra) {
  return h("figure", { class: "parts-draw" }, h("figcaption", {}, h("b", { text: tr(titleKey) }), extra || null), svg || h("div", { class: "parts-nodraw", text: tr("partsNotInSource") }));
}

function factRows(f) {
  const sheet = webLink(f.datasheet);
  const m3 = part ? model3dState() : null;
  const rows = [
    ["partsMpn", f.mpn], ["partsManufacturer", f.manufacturer], ["partsPackage", f.package], ["partsCategory", f.category],
    ["partsDescription", f.description], ["partsLcsc", f.lcsc], ["partsStock", f.stock],
    ["partsPrice", filled(f.price) ? [f.price, f.currency, filled(f.priceQty) ? `(≥ ${f.priceQty})` : null].filter(filled).join(" ") : null],
  ];
  if (filled(f.lifecycle)) rows.push(["partsLifecycle", f.lifecycle]);
  const dl = h("dl", { class: "parts-facts" });
  const add = (key, node, name) => dl.append(h("dt", { text: tr(key) }), h("dd", { "data-fact": name || key }, node));
  const none = () => h("i", { text: tr("partsNotInSource") });
  rows.forEach(([key, v]) => add(key, filled(v) ? String(v) : none()));
  add("partsDatasheet", sheet ? h("a", { href: sheet, target: "_blank", rel: "noopener noreferrer", text: sheet }) : filled(f.datasheet) ? String(f.datasheet) : none());
  const shop = webLink(f.productUrl);
  if (shop) add("partsProductPage", h("a", { href: shop, target: "_blank", rel: "noopener noreferrer", text: shop }));
  if (m3) add("parts3d", h("span", { "data-model3d": m3.state, text: m3.text }));
  if (part) {
    const c = part.footprint;
    const cy = c?.courtyard_mm;
    const text = !c ? null : c.courtyard_in_source ? `${fmt(cy.max_x - cy.min_x)} × ${fmt(cy.max_y - cy.min_y)} mm` : null;
    add("partsCourtyard", text || none());
    add("partsLicense", part.license ? String(part.license) : none());
  }
  return dl;
}

export function consistencyBox(c) {
  const box = h("div", { class: `parts-check ${c.ok ? "ok" : "bad"}`, "data-consistency": c.ok ? "ok" : "bad" });
  const both = c.symbol_present && c.footprint_present;
  box.append(h("b", { text: c.ok ? (both ? tr("partsCheckOk", { pins: c.pin_count, pads: c.pad_count }) : tr("partsCheckPartial")) : tr("partsCheckBad") }));
  const groups = new Map();
  for (const i of c.issues) {
    const g = groups.get(i.code) || { severity: i.severity, refs: [], message: i.message };
    const m = /^pad\[\d+\] \(([^)]*)\)/.exec(i.message);
    if (m) g.refs.push(m[1] || "-");
    groups.set(i.code, g);
  }
  const lists = { pin_padsiz: c.missing_pads, pad_pinsiz: c.extra_pads, isil_pad: c.thermal_pads };
  const ul = h("ul");
  for (const [code, g] of groups) {
    const refs = lists[code] || g.refs;
    ul.append(h("li", { class: SEVERITY[g.severity] || "info", "data-issue": code, text: (ISSUES[code] ? tr(ISSUES[code]) : g.message) + (refs.length ? `: ${refs.join(", ")}` : "") }));
  }
  if (groups.size) box.append(ul);
  return box;
}

function consentBox() {
  if (!terms?.available) return h("div", { class: "parts-consent", text: tr("partsConsentUnavailable") });
  const lang = document.documentElement.lang === "tr" ? "tr" : "en";
  const chk = h("input", { type: "checkbox", id: "dlgPartsConsentCheck" });
  const btn = h("button", { type: "button", class: "btn primary", "data-act": "consent", disabled: true, text: tr("partsConsentAccept") });
  chk.addEventListener("change", () => { btn.disabled = !chk.checked; });
  btn.addEventListener("click", async () => {
    btn.disabled = true;
    try {
      terms = { ...terms, ...(await api("terms", { action: "accept" })) };
      if (selected) selectHit(selected);
    } catch (error) {
      partError = error;
      renderPreview();
    }
  });
  return h(
    "div",
    { class: "parts-consent" },
    h("b", { text: tr("partsConsentTitle") }),
    h("p", { text: lang === "tr" ? terms.terms_tr : terms.terms_en }),
    h("label", { class: "inline-ctrl" }, chk, h("span", { text: tr("partsConsentCheck") })),
    btn,
  );
}

function renderPreview() {
  const box = ui.el.preview;
  box.replaceChildren();
  if (!selected) {
    box.append(h("div", { class: "parts-empty", text: tr("partsPickHint") }));
    renderAction();
    return;
  }
  const f = facts();
  const origin = part && selected.provider === "local" ? part.provider : null;
  box.append(h("div", { class: "parts-title" }, h("h3", { text: f.name }), badge(selected.provider === "jlcsearch" && part ? "easyeda" : selected.provider, origin)));
  if (busy === "preview") box.append(h("div", { class: "parts-empty", text: tr("partsLoading") }));
  if (partError) {
    const err = h("div", { class: "parts-error", role: "alert", "data-status": partError.status || "" }, h("b", { text: errorText(partError) }));
    if (partError.message) err.append(h("div", { class: "small", text: partError.message }));
    err.append(h("button", { type: "button", class: "btn ghost small-btn", "data-act": "retry-preview", text: tr("partsRetry"), onclick: () => selectHit(selected) }));
    box.append(err);
  }
  const needsTerms = !terms?.accepted && (selected.provider === "jlcsearch" || selected.provider === "easyeda");
  if (needsTerms) box.append(consentBox());
  if (KEYED.includes(selected.provider)) box.append(h("div", { class: "parts-check", "data-search-only": selected.provider, text: tr("partsSearchOnly") }));
  if (part?.meta?.manual) box.append(verifyBox(part.meta));
  if (part) {
    const units = part.symbol?.graphics?.units || 1;
    let pick = null;
    if (units > 1) {
      pick = h("select", { "aria-label": tr("partsUnit"), onchange: (e) => { unit = Number(e.target.value); renderPreview(); } });
      for (let i = 1; i <= units; i++) pick.append(h("option", { value: i, text: `${tr("partsUnit")} ${i}` }));
      pick.value = String(unit);
    }
    box.append(h("div", { class: "parts-draws" }, drawBox("partsSymbol", drawSymbol(part.symbol, unit), pick), drawBox("partsFootprint", drawFootprint(part.footprint))));
    const lost = (part.symbol?.graphics?.skipped || 0) + (part.footprint?.graphics?.skipped || 0);
    if (lost) box.append(h("div", { class: "small muted", text: tr("partsSkipped", { n: lost }) }));
    if (part.footprint?.custom_pads_as_bbox) box.append(h("div", { class: "small muted", text: tr("partsCustomPads", { n: part.footprint.custom_pads_as_bbox }) }));
    box.append(consistencyBox(part.consistency));
  }
  box.append(factRows(f));
  const params = selected.extra?.parameters;
  if (Array.isArray(params) && params.length) {
    const dl = h("dl", { class: "parts-facts", "data-params": params.length });
    params.forEach((p) => dl.append(h("dt", { text: p.name }), h("dd", { text: p.value })));
    box.append(h("details", { class: "parts-notes", open: true }, h("summary", { text: tr("partsParams", { n: params.length }) }), dl));
  }
  if (part?.notes?.length) {
    box.append(h("details", { class: "parts-notes" }, h("summary", { text: tr("partsNotes", { n: part.notes.length }) }), h("ul", { lang: "tr" }, part.notes.map((n) => h("li", { text: n })))));
  }
  renderAction();
}

function renderAction() {
  const box = ui.el.action;
  const keep = Boolean(ui.el.accept?.checked);
  box.replaceChildren();
  ui.el.accept = null;
  if (message) {
    box.append(h("span", { class: `parts-msg ${message.bad ? "bad" : "ok"}`, role: "status", title: message.detail || null, text: tr(message.key, message.vars) }));
  }
  if (selected && KEYED.includes(selected.provider)) {
    const f = facts();
    const prefill = { name: f.name, mpn: f.mpn, manufacturer: f.manufacturer, category: f.category, description: f.description, datasheet_url: webLink(f.datasheet), package_name: f.package };
    box.append(h("button", { type: "button", class: "btn primary", id: "btnPartsManualFrom", text: tr("partsManualFrom"), onclick: () => showManual(prefill) }));
  }
  if (!part) return;
  const ok = !needsAccept(part);
  const local = selected.provider === "local";
  const place = placing(part);
  if (projectBom && !place && !message) box.append(h("span", { class: "parts-msg bad", "data-state": "no-footprint", text: tr("partsNoPlace") }));
  if (projectBom && !place && local) return; // already stored, and nothing to put on the board
  const key = busy === "install" ? "partsAdding" : local ? (place ? "partsPlace" : "partsAddBom") : place ? "partsInstallPlace" : "partsInstall";
  const btn = h("button", { type: "button", class: "btn primary", id: "btnPartsAdd", text: tr(key), onclick: addPart });
  const sync = () => { btn.disabled = Boolean(busy) || (!ok && !ui.el.accept.checked); };
  if (!ok) {
    const chk = h("input", { type: "checkbox", id: "chkPartsAccept", onchange: sync });
    chk.checked = keep;
    ui.el.accept = chk;
    box.append(h("label", { class: "inline-ctrl parts-accept" }, chk, h("span", { text: tr("partsAcceptMismatch") })));
  }
  sync();
  box.append(btn);
}

function renderBom() {
  const box = ui.el.bom;
  const none = tr("partsNotInSource");
  const list = shownBom();
  const total = list.reduce((n, r) => n + r.qty, 0);
  ui.el.bomTitle.textContent = tr(projectBom ? "partsBomDocTitle" : "partsBomTitle", { rows: list.length, n: total });
  ui.el.bomNote.textContent = tr(projectBom ? "partsBomDocNote" : "partsBomNote");
  ui.el.bomCsv.disabled = !list.length;
  if (!list.length) {
    box.replaceChildren(h("div", { class: "parts-empty", text: tr("partsBomEmpty") }));
    return;
  }
  const cell = (v) => h("td", {}, filled(v) ? String(v) : h("i", { text: none }));
  const factCells = (r) => [r.value, r.mpn, r.manufacturer, r.package].map(cell);
  if (projectBom) {
    // Quantities come from the placed parts; they change on the board, not here
    const keys = ["partsQty", "partsRefs", "partsValue", "partsMpn", "partsManufacturer", "partsPackage", "partsSource"];
    const rows = list.map((r) => h("tr", { "data-key": r.library_id || "", "data-refs": r.refs.join(" ") },
      cell(r.qty), cell(r.refs.join(", ")), factCells(r), cell(SOURCES[r.source] ? tr(SOURCES[r.source]) : r.source)));
    box.replaceChildren(h("table", {}, h("thead", {}, h("tr", {}, keys.map((k) => h("th", { text: tr(k) })))), h("tbody", {}, rows)));
    return;
  }
  const head = ["partsQty", "partsValue", "partsMpn", "partsManufacturer", "partsPackage", "partsSource"].map((k) => h("th", { text: tr(k) }));
  const rows = bom.map((r) => {
    const qty = h("input", { type: "number", min: 1, max: 100000, step: 1, value: r.qty, "aria-label": tr("partsQty") });
    qty.addEventListener("change", () => {
      const v = Number(qty.value);
      if (Number.isInteger(v) && v >= 1 && v <= 100000) r.qty = v;
      saveBom();
      renderBom();
    });
    const del = h("button", { type: "button", class: "btn ghost small-btn", title: tr("partsBomRemove"), "aria-label": tr("partsBomRemove"), text: "✕", onclick: () => { bom = bom.filter((x) => x !== r); saveBom(); renderBom(); } });
    return h("tr", { "data-key": r.key }, h("td", {}, qty), factCells(r), h("td", { text: tr(SOURCES[r.source] || "partsSrcLocal") }), h("td", {}, del));
  });
  box.replaceChildren(h("table", {}, h("thead", {}, h("tr", {}, head, h("th"))), h("tbody", {}, rows)));
}

function renderAll() {
  if (!ui) return;
  ui.el.go.disabled = busy === "search";
  renderFilters();
  renderStatus();
  renderHits();
  renderPreview();
  renderBom();
  renderExtra();
  renderManual();
}

/* ---------- other ways: SnapMagic link, hand-made part ---------- */

// No official open SnapMagic endpoint is known to this project: only a link to its search page.
function snapMagicUrl() {
  return `https://www.snapeda.com/search/?q=${encodeURIComponent(ui.el.query.value.trim())}`;
}

function renderExtra() {
  const off = (terms?.keyed_providers || []).filter((p) => !p.enabled);
  const on = (terms?.keyed_providers || []).some((p) => p.enabled);
  const { extra } = ui.el;
  extra.replaceChildren(
    h("button", { type: "button", class: "btn ghost small-btn", id: "btnPartsManual", text: tr("partsManualOpen"), onclick: () => showManual() }),
    (ui.el.snap = h("a", { id: "lnkPartsSnapMagic", href: snapMagicUrl(), target: "_blank", rel: "noopener noreferrer", title: tr("partsSnapMagicTip"), text: tr("partsSnapMagic") })),
  );
  if (on) extra.append(h("span", { class: "small muted", text: tr("partsSrcKeyNote") }));
  if (off.length) extra.append(h("span", { class: "small muted", id: "dlgPartsKeyOff", title: off.map((p) => p.env.join(" + ")).join("\n"), text: tr("partsKeyOff", { list: off.map((p) => tr(SOURCES[p.id])).join(", ") }) }));
}

function showManual(prefill) {
  openManual({ host: ui.el.manual, prefill, onClose: hideManual, onSaved: manualSaved });
  ui.card.classList.add("manual");
}

function hideManual() {
  ui.card.classList.remove("manual");
  ui.el.query.focus();
}

/** The stored part becomes the selected local row; adding it then works like any other part. */
async function manualSaved(localId, name) {
  closeManual();
  ui.el.query.value = name;
  await runSearch("local");
  const hit = hits.find((x) => x.id === localId);
  if (hit) await selectHit(hit);
}

/* ---------- dialog ---------- */

let termsToken = 0;
let termsApplied = 0;

async function loadTerms() {
  const token = ++termsToken;
  try {
    const next = await api("terms", {});
    if (token >= termsApplied) {
      terms = next;
      termsApplied = token;
    }
  } catch (_) {
    if (token === termsToken) terms = null;
  }
}

function build() {
  const el = {};
  const field = (key, control) => h("label", { class: "parts-field" }, h("span", { i18n: key }), control);
  el.query = h("input", { type: "text", id: "dlgPartsQuery", maxlength: 200, autocomplete: "off", spellcheck: "false", i18nPlaceholder: "partsQueryPh", oninput: () => { ui.el.snap.href = snapMagicUrl(); } });
  el.source = h("select", { id: "dlgPartsSource" });
  el.kind = h("select", { id: "dlgPartsKind" }, ["any", "symbol", "footprint"].map((k, i) => h("option", { value: k, i18n: ["partsKindAny", "partsSymbol", "partsFootprint"][i] })));
  el.pkg = h("input", { type: "text", id: "dlgPartsPackageFilter", list: "dlgPartsPackageList", autocomplete: "off", i18nPlaceholder: "partsPkgPh", oninput: renderHits });
  el.pkgList = h("datalist", { id: "dlgPartsPackageList" });
  el.category = h("select", { id: "dlgPartsCategoryFilter", onchange: renderHits });
  el.go = h("button", { type: "submit", class: "btn primary", id: "btnPartsSearch", i18n: "partsSearch" });
  el.status = h("div", { class: "parts-status", id: "dlgPartsStatus", role: "status" });
  el.extra = h("div", { class: "parts-extra", id: "dlgPartsExtra" });
  el.manual = h("div", { class: "parts-manual", id: "dlgPartsManual" });
  el.count = h("span", { class: "small muted", id: "dlgPartsCount" });
  el.list = h("div", { class: "parts-list", id: "dlgPartsList", role: "listbox", i18nTitle: "partsResults" });
  el.preview = h("div", { class: "parts-preview", id: "dlgPartsPreview" });
  el.action = h("div", { class: "parts-action", id: "dlgPartsAction" });
  el.bomTitle = h("summary");
  el.bom = h("div", { class: "parts-bom-table", id: "dlgPartsBom" });
  el.bomCsv = h("button", { type: "button", class: "btn ghost small-btn", id: "btnPartsBomCsv", i18n: "partsBomCsv", onclick: downloadBom });
  el.bomNote = h("span", { class: "small muted" });
  const close = h("button", { type: "button", class: "btn ghost small-btn", id: "btnPartsClose", i18nTitle: "partsClose", text: "✕", onclick: () => closeParts() });
  const form = h(
    "form",
    { class: "parts-form", onsubmit: (e) => { e.preventDefault(); if (busy !== "search") runSearch(); } },
    field("partsQueryLbl", el.query), field("partsSource", el.source), field("partsKind", el.kind), field("partsPackage", el.pkg), field("partsCategory", el.category), el.pkgList, el.go,
  );
  const card = h(
    "div",
    { class: "parts-card", role: "dialog", "aria-modal": "true", "aria-labelledby": "dlgPartsTitle" },
    h("div", { class: "modal-head" }, h("strong", { id: "dlgPartsTitle", i18n: "partsTitle" }), close),
    el.manual,
    form,
    el.extra,
    el.status,
    h("div", { class: "parts-main" }, h("div", { class: "parts-left" }, el.count, el.list), h("div", { class: "parts-right" }, el.preview, el.action)),
    h("details", { class: "parts-bom" }, el.bomTitle, h("div", { class: "parts-bom-body" }, el.bom, h("div", { class: "parts-bom-foot" }, el.bomNote, el.bomCsv))),
  );
  const root = h("div", { class: "modal-backdrop parts-backdrop hidden", id: "dlgPartsDialog" }, card);
  root.hidden = true;
  let downInsideCard = false;
  root.addEventListener("pointerdown", (e) => { downInsideCard = card.contains(e.target); });
  root.addEventListener("click", (e) => {
    const inside = downInsideCard;
    downInsideCard = false;
    if (!inside && e.target === root) closeParts();
  });
  el.list.addEventListener("keydown", (e) => {
    const step = { ArrowDown: 1, ArrowUp: -1 }[e.key];
    if (!step) return;
    e.preventDefault();
    const rows = [...el.list.querySelectorAll(".parts-hit")];
    rows[Math.max(0, Math.min(rows.length - 1, rows.indexOf(document.activeElement) + step))]?.focus();
  });
  root.addEventListener("keydown", onDialogKey);
  document.body.append(root);
  ui = { root, card, el, opener: null };
}

/** Keys stay inside the dialog: Esc closes it, Tab cycles, project shortcuts do not see them. */
function onDialogKey(e) {
  e.stopPropagation();
  if (e.key === "Escape") {
    e.preventDefault();
    if (manualOpen()) closeManual();
    else closeParts();
  } else if (e.key === "Tab") {
    const all = [...ui.root.querySelectorAll("button, input, select, textarea, a[href], summary")].filter((x) => !x.disabled && x.offsetParent !== null);
    const edge = e.shiftKey ? all[0] : all[all.length - 1];
    if (document.activeElement !== edge && ui.root.contains(document.activeElement)) return;
    e.preventDefault();
    (e.shiftKey ? all[all.length - 1] : all[0]).focus();
  }
}

function fillSources() {
  const sel = ui.el.source;
  const keep = sel.value || (terms?.sample_provider ? "ornek" : "all");
  const keyed = (terms?.keyed_providers || []).filter((p) => p.enabled && KEYED.includes(p.id)).map((p) => p.id);
  const list = ["all", "local", "kicad", "jlcsearch", ...keyed, ...(terms?.sample_provider ? ["ornek"] : [])];
  sel.replaceChildren(...list.map((x) => h("option", { value: x, i18n: SOURCES[x] })));
  sel.value = list.includes(keep) ? keep : "all";
}

/** Keep background landmarks inert & hidden from assistive tech while the modal is open. */
function setPageInert(on) {
  if (on) {
    if (inerted.length) return;
    for (const el of document.body.children) {
      if (el === ui?.root || el.tagName === "SCRIPT" || el.tagName === "STYLE") continue;
      inerted.push({ el, inert: Boolean(el.inert), ariaHidden: el.getAttribute("aria-hidden") });
      el.inert = true;
      el.setAttribute("aria-hidden", "true");
    }
    return;
  }
  for (const { el, inert, ariaHidden } of inerted) {
    el.inert = inert;
    if (ariaHidden === null) el.removeAttribute("aria-hidden");
    else el.setAttribute("aria-hidden", ariaHidden);
  }
  inerted = [];
}

export function closeParts(opts) {
  if (!ui || ui.root.hidden) return;
  const restoreFocus = !(opts && opts.restoreFocus === false);
  ui.root.hidden = true;
  ui.root.classList.add("hidden");
  setPageInert(false);
  onPlaceCb = null;
  projectBom = null;
  const opener = ui.opener;
  ui.opener = null;
  if (restoreFocus && opener?.isConnected && opener.offsetParent !== null) {
    opener.focus?.({ preventScroll: true });
  }
}

/**
 * Opens the panel. `onPlace(part)` receives a stored part to load on the caller's cursor;
 * `projectBom()` returns the BOM rows of the caller's document.
 */
export async function openParts({ onPlace, projectBom: rows } = {}) {
  if (!ui) build();
  projectBom = typeof rows === "function" ? rows : null;
  onPlaceCb = typeof onPlace === "function" ? onPlace : null;
  if (ui.root.hidden) ui.opener = document.activeElement;
  message = null;
  ui.root.hidden = false;
  ui.root.classList.remove("hidden");
  setPageInert(true);
  fillSources();
  renderAll();
  ui.el.query.focus();
  await loadTerms();
  if (!ui || ui.root.hidden) return;
  fillSources();
  renderExtra();
  renderPreview();
}

function init() {
  document.getElementById("btnPcbParts")?.addEventListener("click", () => openParts());
  document.getElementById("pcbBoardView")?.addEventListener("keydown", (e) => {
    if (e.key.toLowerCase() !== "a" || e.ctrlKey || e.metaKey || e.altKey) return;
    e.preventDefault();
    e.stopPropagation();
    openParts();
  });
  // A re-rendered button takes the focus with it: keys that then land outside still belong to the dialog.
  document.addEventListener("keydown", (e) => { if (ui && !ui.root.hidden && !ui.root.contains(e.target)) onDialogKey(e); }, true);
  document.addEventListener("detforge:lang", renderAll);
  document.addEventListener("detforge:tab-changed", () => closeParts({ restoreFocus: false }));
}

if (document.readyState === "loading") document.addEventListener("DOMContentLoaded", init);
else init();
