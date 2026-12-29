// Wizard inside the component panel: a part entered by hand from its datasheet.
//
// Steps: identity, pin table, package dimensions, check and save. The server (provider `elle`)
// builds symbol and footprint; the land pattern is an approximate IPC-7351 calculation and is
// always shown with the "verify by hand" label. Nothing is filled in for the user: an empty
// dimension is an error. The form survives closing the panel until it is saved or cleared.

import { api, consistencyBox, drawBox, drawFootprint, drawSymbol, errorText, fmt, h, tr } from "./parts.js";

const PIN_TYPES = ["unspecified", "input", "output", "bidirectional", "tri_state", "passive", "free", "power_in", "power_out", "open_collector", "open_emitter", "no_connect"];
const KINDS = { gull_wing: "partsManualGull", no_lead: "partsManualNoLead", chip: "partsManualChip", through_hole: "partsManualHole" };
const STEPS = ["partsManualStep1", "partsManualStep2", "partsManualStep3", "partsManualStep4"];
const IDENTITY = [
  ["name", "partsManualName", 80], ["mpn", "partsMpn", 80], ["manufacturer", "partsManufacturer", 80], ["category", "partsCategory", 80],
  ["refdes", "partsManualRefdes", 4], ["package_name", "partsManualPkgName", 80], ["datasheet_url", "partsManualSheetUrl", 1000], ["datasheet_ref", "partsManualSheetRef", 200],
  ["description", "partsDescription", 500],
];

let form = emptyForm();
let opts = null; // { host, onClose, onSaved } while the wizard is open
let step = 0;
let result = null; // preview answer of the current form
let problem = null; // { key, detail }
let working = ""; // "preview" or "install" while a request runs
let pasteNote = "";
let runToken = 0;

function emptyForm() {
  return { id: {}, pins: [{ number: "1", name: "", type: "unspecified" }], pkg: { kind: "gull_wing", density: "B", columns: "2" }, overwrite: false, accept: false };
}

export const manualOpen = () => opts !== null;

export function openManual({ host, prefill, onClose, onSaved }) {
  if (prefill) {
    form = emptyForm();
    for (const [k, , max] of IDENTITY) if (prefill[k]) form.id[k] = String(prefill[k]).slice(0, max);
  }
  opts = { host, onClose, onSaved };
  step = 0;
  result = problem = null;
  renderManual();
  host.querySelector("input")?.focus();
}

export function closeManual() {
  if (!opts) return;
  const { host, onClose } = opts;
  opts = null;
  runToken++;
  working = "";
  host.replaceChildren();
  onClose();
}

/** Label shown wherever a hand-made part appears, with the numbers of the calculation. */
export function verifyBox(meta) {
  const box = h("div", { class: "parts-consent parts-verify", "data-verify": "manual" }, h("b", { text: tr("partsManualVerify") }), h("div", { text: tr("partsManualVerifyText") }));
  const land = meta.land_pattern || {};
  const lines = [];
  const xyz = (d) => ({ z: fmt(d.z_mm), g: fmt(d.g_mm), x: fmt(d.x_mm) });
  if (land.sides) lines.push(tr("partsManualLandSides", xyz(land.sides)));
  else lines.push(tr("partsManualUserPads"));
  if (land.ends) lines.push(tr("partsManualLandEnds", xyz(land.ends)));
  const j = land.goals_mm;
  if (j) lines.push(tr("partsManualGoals", { toe: fmt(j.toe), heel: fmt(j.heel), side: fmt(j.side), cy: fmt(j.courtyard), f: fmt(land.fabrication_tol_mm), p: fmt(land.placement_tol_mm) }));
  if (Number.isFinite(land.min_gap_mm)) lines.push(tr("partsManualGap", { n: fmt(land.min_gap_mm) }));
  box.append(h("details", { open: true }, h("summary", { text: tr("partsManualLand") }), lines.map((t) => h("div", { text: t }))));
  if (meta.warnings?.length) box.append(h("ul", { lang: "tr" }, meta.warnings.map((w) => h("li", { text: w }))));
  return box;
}

/* ---------- form -> request ---------- */

/** Number typed with point or comma; null when empty; throws with the field name otherwise. */
function num(value, labelKey) {
  const t = String(value ?? "").trim().replace(",", ".");
  if (!t) return null;
  if (!/^\d*\.?\d+$|^\d+\.$/.test(t)) throw Object.assign(new Error(tr("partsManualBadNumber", { field: tr(labelKey) })), { key: "partsErrInput" });
  return Number(t);
}

const whole = (value, labelKey) => {
  const n = num(value, labelKey);
  if (n !== null && !Number.isInteger(n)) throw Object.assign(new Error(tr("partsManualBadNumber", { field: tr(labelKey) })), { key: "partsErrInput" });
  return n;
};

function buildSpec() {
  const p = form.pkg;
  const range = (k, label) => ({ min: num(p[`${k}Min`], label), max: num(p[`${k}Max`], label) });
  const pkg = { kind: p.kind, density: p.density };
  const smd = p.kind !== "through_hole";
  if (smd) {
    pkg.span = range("span", "partsManualSpan");
    pkg.lead_length = range("len", "partsManualLeadLen");
    pkg.lead_width = range("wid", "partsManualLeadWid");
  }
  if (p.kind !== "chip") {
    pkg.per_side = whole(p.perSide, smd ? "partsManualPerSide" : "partsManualColumn") ?? 0;
    pkg.pitch_mm = num(p.pitch, "partsManualPitch");
    pkg.body_x_mm = num(p.bodyX, "partsManualBodyX");
    pkg.body_y_mm = num(p.bodyY, "partsManualBodyY");
    pkg.skip = String(p.skip || "").split(/[\s,;]+/).filter(Boolean).map((x) => whole(x, "partsManualSkip"));
  }
  if (p.kind === "gull_wing" || p.kind === "no_lead") {
    pkg.per_end = whole(p.perEnd, "partsManualPerEnd") ?? 0;
    if (pkg.per_end) pkg.span_end = range("spanEnd", "partsManualSpanEnd");
    const [x, y] = [num(p.epX, "partsManualEp"), num(p.epY, "partsManualEp")];
    if (x !== null || y !== null) pkg.thermal = { x_mm: x ?? 0, y_mm: y ?? 0, number: String(p.epNo || "") };
  }
  if (!smd) {
    pkg.columns = Number(p.columns);
    if (pkg.columns === 2) pkg.column_spacing_mm = num(p.colSpacing, "partsManualColSpacing");
    pkg.drill_mm = num(p.drill, "partsManualDrill");
    pkg.pad_diameter_mm = num(p.padDia, "partsManualPadDia");
  }
  const id = {};
  for (const [k] of IDENTITY) id[k] = form.id[k] || (k === "name" ? "" : null);
  return { ...id, pins: form.pins, package: pkg };
}

/** Pin rows from pasted text; a type that is not known is reported, not guessed. */
export function parsePins(text) {
  const pins = [];
  const bad = [];
  text.split(/\r?\n/).forEach((line, i) => {
    if (!line.trim()) return;
    const [number = "", name = "", type = ""] = line.split(/[\t;,]/).map((c) => c.trim());
    const t = type.toLowerCase().replace(/[\s-]+/g, "_") || "unspecified";
    if (!number || /\s/.test(number) || !PIN_TYPES.includes(t)) bad.push(i + 1);
    else pins.push({ number, name, type: t });
  });
  return { pins, bad };
}

async function send(path) {
  if (working === "install") return;
  const token = ++runToken;
  problem = null;
  let body;
  try {
    body = { provider: "elle", spec: buildSpec(), accept_mismatch: form.accept, overwrite: form.overwrite };
  } catch (error) {
    problem = error;
    renderManual();
    return;
  }
  working = path;
  if (path === "preview") result = null;
  renderManual();
  try {
    const answer = await api(path, body);
    if (token !== runToken) return;
    working = "";
    if (path === "install") {
      const { onSaved } = opts;
      form = emptyForm();
      await onSaved(answer.installed.local_id, answer.name);
      return;
    }
    result = answer;
  } catch (error) {
    if (token !== runToken) return;
    working = "";
    problem = error.status === 400 ? Object.assign(error, { key: "partsErrInput" }) : error;
  }
  renderManual();
}

function go(next) {
  if (working === "install") return;
  step = next;
  problem = null;
  if (step === 3) {
    form.accept = form.overwrite = false;
    send("preview");
  } else renderManual();
}

/* ---------- steps ---------- */

function field(labelKey, control) {
  return h("label", { class: "parts-field" }, h("span", { text: tr(labelKey) }), control);
}

function input(store, key, id, props = {}) {
  const e = h("input", { type: "text", id, autocomplete: "off", spellcheck: "false", ...props });
  e.value = store[key] ?? "";
  e.addEventListener("input", () => { store[key] = e.value; });
  return e;
}

function select(store, key, id, options, onchange) {
  const e = h("select", { id }, options.map(([v, text]) => h("option", { value: v, text })));
  e.value = store[key];
  e.addEventListener("change", () => { store[key] = e.value; onchange?.(); });
  return e;
}

function identityStep() {
  return [h("div", { class: "parts-grid" }, IDENTITY.map(([k, label, max]) => field(label, input(form.id, k, `dlgManual_${k}`, { maxlength: max, placeholder: k === "refdes" ? "U" : null }))))];
}

function pinStep() {
  const body = h("tbody");
  form.pins.forEach((p, i) => {
    const del = h("button", { type: "button", class: "btn ghost small-btn", title: tr("partsManualPinDel"), "aria-label": tr("partsManualPinDel"), text: "✕", onclick: () => { form.pins.splice(i, 1); renderManual(); } });
    const label = (key) => ({ "aria-label": `${tr(key)} ${i + 1}` });
    body.append(h("tr", {},
      h("td", {}, input(p, "number", null, { maxlength: 16, "data-pin-no": i, ...label("partsManualPinNo") })),
      h("td", {}, input(p, "name", null, { maxlength: 64, "data-pin-name": i, ...label("partsManualPinName") })),
      h("td", {}, select(p, "type", null, PIN_TYPES.map((t) => [t, t]))),
      h("td", {}, del)));
  });
  const add = h("button", { type: "button", class: "btn ghost small-btn", id: "btnManualPinAdd", text: tr("partsManualPinAdd"), onclick: () => {
    form.pins.push({ number: String(form.pins.length + 1), name: "", type: "unspecified" });
    renderManual();
    opts.host.querySelector(`[data-pin-name="${form.pins.length - 1}"]`)?.focus();
  } });
  const area = h("textarea", { id: "dlgManualPaste", spellcheck: "false", "aria-label": tr("partsManualPaste") });
  const use = h("button", { type: "button", class: "btn ghost small-btn", id: "btnManualPaste", text: tr("partsManualPasteUse"), onclick: () => {
    const { pins, bad } = parsePins(area.value);
    pasteNote = bad.length ? tr("partsManualPasteBad", { list: bad.join(", ") }) : "";
    if (pins.length && !bad.length) form.pins = pins;
    const text = area.value;
    renderManual();
    if (bad.length) {
      const again = opts.host.querySelector("#dlgManualPaste");
      again.value = text;
      again.closest("details").open = true;
    }
  } });
  const note = pasteNote ? h("div", { class: "parts-state bad", role: "alert", text: pasteNote }) : null;
  pasteNote = "";
  return [
    h("details", { class: "parts-notes" }, h("summary", { text: tr("partsManualPaste") }), h("p", { text: tr("partsManualPasteHint") }), area, note, use),
    h("table", { class: "parts-pins" }, h("thead", {}, h("tr", {}, ["partsManualPinNo", "partsManualPinName", "partsManualPinType"].map((k) => h("th", { text: tr(k) })), h("th"))), body),
    add, " ", h("span", { class: "small muted", "data-pin-count": form.pins.length, text: tr("partsManualPins", { n: form.pins.length }) }),
  ];
}

function packageStep() {
  const p = form.pkg;
  const one = (label, key) => field(label, input(p, key, `dlgManual_${key}`, { inputmode: "decimal" }));
  const two = (label, a, b, pa = tr("partsManualMin"), pb = tr("partsManualMax")) => h("div", { class: "parts-field", role: "group", "aria-label": tr(label) }, h("span", { text: tr(label) }), h("div", { class: "parts-pair" },
    input(p, a, `dlgManual_${a}`, { inputmode: "decimal", placeholder: pa, "aria-label": pa }), input(p, b, `dlgManual_${b}`, { inputmode: "decimal", placeholder: pb, "aria-label": pb })));
  const grid = h("div", { class: "parts-grid" });
  grid.append(
    field("partsManualKind", select(p, "kind", "dlgManual_kind", Object.entries(KINDS).map(([v, k]) => [v, tr(k)]), renderManual)),
    field("partsManualDensity", select(p, "density", "dlgManual_density", ["A", "B", "C"].map((d, i) => [d, tr(["partsManualDensityA", "partsManualDensityB", "partsManualDensityC"][i])]))),
  );
  const quad = p.kind === "gull_wing" || p.kind === "no_lead";
  if (p.kind === "through_hole") {
    grid.append(field("partsManualColumns", select(p, "columns", "dlgManual_columns", [["1", "1"], ["2", "2"]], renderManual)), one("partsManualColumn", "perSide"), one("partsManualPitch", "pitch"));
    if (p.columns === "2") grid.append(one("partsManualColSpacing", "colSpacing"));
    grid.append(one("partsManualDrill", "drill"), one("partsManualPadDia", "padDia"));
  }
  if (quad) grid.append(one("partsManualPerSide", "perSide"), one("partsManualPerEnd", "perEnd"), one("partsManualPitch", "pitch"));
  if (p.kind !== "through_hole") {
    grid.append(two("partsManualSpan", "spanMin", "spanMax"));
    if (quad) grid.append(two("partsManualSpanEnd", "spanEndMin", "spanEndMax"));
    grid.append(two("partsManualLeadLen", "lenMin", "lenMax"), two("partsManualLeadWid", "widMin", "widMax"));
  }
  if (p.kind !== "chip") grid.append(one("partsManualBodyX", "bodyX"), one("partsManualBodyY", "bodyY"), one("partsManualSkip", "skip"));
  if (quad) grid.append(two("partsManualEp", "epX", "epY", "X", "Y"), field("partsManualEpNo", input(p, "epNo", "dlgManual_epNo", { maxlength: 16, placeholder: "EP" })));
  return [grid, h("p", { class: "small muted", text: tr("partsManualOrder") })];
}

function checkStep() {
  if (working && !result) return [h("div", { class: "parts-empty", text: tr("partsLoading") })];
  if (!result) return [];
  return [
    verifyBox(result.meta),
    h("div", { class: "parts-draws" }, drawBox("partsSymbol", drawSymbol(result.symbol, 1)), drawBox("partsFootprint", drawFootprint(result.footprint))),
    consistencyBox(result.consistency),
  ];
}

/* ---------- frame ---------- */

export function renderManual() {
  if (!opts) return;
  const { host } = opts;
  const scroll = host.querySelector(".parts-manual-body")?.scrollTop || 0;
  const oldStep = Number(host.dataset.step);
  const body = h("div", { class: "parts-manual-body" }, [identityStep, pinStep, packageStep, checkStep][step]());
  if (problem) {
    body.prepend(h("div", { class: "parts-error", role: "alert", "data-status": problem.status || "" }, h("b", { text: errorText(problem) }), problem.message ? h("div", { class: "small", text: problem.message }) : null));
  }
  const steps = h("div", { class: "parts-steps" }, STEPS.map((k, i) => h("button", { type: "button", class: "btn ghost small-btn", "data-step": i, "aria-current": i === step ? "step" : null, text: tr(k), onclick: () => go(i) })));
  const foot = h("div", { class: "parts-action" });
  const button = (key, id, onclick, primary) => h("button", { type: "button", class: `btn ${primary ? "primary" : "ghost"}`, id, text: tr(key), onclick });
  foot.append(button("partsManualCancel", "btnManualCancel", closeManual), button("partsManualReset", "btnManualReset", () => { form = emptyForm(); result = null; go(0); }));
  if (step > 0) foot.append(button("partsManualBack", "btnManualBack", () => go(step - 1)));
  if (step < 3) foot.append(button("partsManualNext", "btnManualNext", () => go(step + 1), true));
  else if (result) {
    const save = button("partsManualSave", "btnManualSave", () => send("install"), true);
    const sync = () => { save.disabled = Boolean(working) || (!result.consistency.ok && !form.accept); };
    const check = (key, name, id) => {
      const box = h("input", { type: "checkbox", id });
      box.checked = form[name];
      box.addEventListener("change", () => { form[name] = box.checked; sync(); });
      return h("label", { class: "inline-ctrl parts-accept" }, box, h("span", { text: tr(key) }));
    };
    if (!result.consistency.ok) foot.append(check("partsAcceptMismatch", "accept", "chkManualAccept"));
    if (problem?.key === "partsErrExists" || form.overwrite) foot.append(check("partsManualOverwrite", "overwrite", "chkManualOverwrite"));
    sync();
    foot.append(save);
  }
  host.dataset.step = step;
  host.replaceChildren(h("strong", { text: tr("partsManualTitle") }), steps, body, foot);
  if (oldStep === step && !problem) body.scrollTop = scroll;
}
