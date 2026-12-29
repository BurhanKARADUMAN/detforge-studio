// Board simulation panel: inputs, results, colour maps, effect on the SiPM, power tree, advice.
//
// Every number comes from the user (kept in the document, see sim_inputs.js) or from the solvers of
// the server (`/api/pcb/sim/*`). A result remembers the inputs it was solved with; when they differ
// from the present ones it is marked out of date, and an undo that restores them makes it valid again.

import { EDA_THEME } from "./doc.js";
import { pcbT, currentPcbLang } from "./i18n.js";
import {
  applyPatch, emptyRail, fieldName, getAt, sameStamp, setAt, simInputs, simRequests,
} from "./sim_inputs.js";
import { buildSimMap, digitsFor, paintMap, sampleMap, SimLegend, valueText } from "./sim_map.js";

const TABS = ["dc", "thermal", "power", "sipm", "advice"];
const netLabel = (n) => (n === "0" ? "GND (0)" : n);

const el = (tag, props = {}, ...children) => {
  const e = document.createElement(tag);
  for (const [k, v] of Object.entries(props)) {
    if (k in e && k !== "translate") e[k] = v;
    else e.setAttribute(k, v);
  }
  e.append(...children.filter((c) => c !== null && c !== undefined));
  return e;
};

const say = (text) => text?.[currentPcbLang()] ?? "";

/** Four significant digits, without an exponent for everyday sizes. */
function num(v) {
  if (!Number.isFinite(v)) return "—";
  if (v === 0) return "0";
  const a = Math.abs(v);
  return a >= 1e6 || a < 1e-3 ? v.toExponential(3) : String(Number(v.toPrecision(4)));
}

/** `[min, max]` as one value or an interval; the ends keep the digits that tell them apart. */
function span([a, b], factor = 1) {
  const [x, y] = [a * factor, b * factor];
  if (Math.abs(y - x) <= 1e-9 * Math.max(Math.abs(x), Math.abs(y))) return num(y);
  const [p, q] = [num(x), num(y)];
  if (p !== q) return `${p} … ${q}`;
  const d = digitsFor(Math.abs(y - x));
  return `${x.toFixed(d)} … ${y.toFixed(d)}`;
}

export class PcbSimPanel {
  constructor(host, doc, view, { onToast, undo, onMap, beforeOpen }) {
    Object.assign(this, { host, doc, view, onToast, undo, onMap, beforeOpen });
    this.open = false;
    this.tab = "dc";
    this.results = {}; // tab -> { stamp, data: [answers] }
    this.errors = {}; // tab -> [{ field, text }]
    this.busy = null;
    this.mapKind = "";
    this.mapLayer = "F.Cu";
    this.mapCase = "hottest";
    this.mapOpacity = { temperature: 0.65, voltage: 1, density: 1 };
    this.railShown = 0;
    this.scenario = "all";
    this.map = null;
    this.applied = null; // { id, before, after } of the advice applied last
    this.references = null;
    this._session = 0; // a new document drops answers that are still on their way
    this.btn = host.querySelector("#pcbEdSimBtn");
    this.root = host.querySelector("#pcbEdSim");
    this._build();
    this.btn.addEventListener("click", () => this.toggle());
    this.root.addEventListener("keydown", (e) => {
      e.stopPropagation(); // no board shortcuts while typing
      if (e.key === "Escape") this.toggle(false);
    });
    view.canvas.addEventListener("pointerleave", () => this.onCursor());
    this.refreshTexts();
  }

  get inputs() {
    return simInputs(this.doc.raw);
  }

  // -------------------------------------------------------------------------
  // Frame of the panel
  // -------------------------------------------------------------------------

  _build() {
    this.title = el("strong");
    this.closeBtn = el("button", { id: "pcbSimClose", type: "button", className: "pcb-ed-btn pcb-ed-btn-xs" });
    this.closeBtn.addEventListener("click", () => this.toggle(false));
    this.tabBar = el("div", { className: "pcb-sim-tabs", role: "tablist" }, ...TABS.map((t) => {
      const b = el("button", { type: "button", className: "pcb-ed-btn pcb-ed-btn-xs", role: "tab" });
      b.dataset.simTab = t;
      b.addEventListener("click", () => this.setTab(t));
      return b;
    }));
    const select = (id, run) => {
      const s = el("select", { id });
      s.addEventListener("change", () => run(s.value));
      return s;
    };
    this.selKind = select("pcbSimMapKind", (v) => this.setMapKind(v));
    this.selCase = select("pcbSimMapCase", (v) => this.setMapCase(v));
    this.selRail = select("pcbSimMapRail", (v) => {
      this.railShown = Number(v);
      this._rebuildMap();
    });
    this.selLayer = select("pcbSimMapLayer", (v) => {
      this.mapLayer = v;
      this._showMap();
    });
    this.selRail.setAttribute("translate", "no");
    this.selLayer.setAttribute("translate", "no");
    this.lblMap = el("span");
    this.mapRow = el("div", { className: "pcb-sim-maprow" }, this.lblMap, this.selKind, this.selCase, this.selRail, this.selLayer);
    this.lblOpacity = el("span");
    this.rngOpacity = el("input", { id: "pcbSimMapOpacity", type: "range", min: "15", max: "100", step: "5", value: "65" });
    this.rngOpacity.addEventListener("input", () => this.setMapOpacity(Number(this.rngOpacity.value) / 100));
    this.valOpacity = el("span", { id: "pcbSimMapOpacityVal", className: "pcb-sim-opval", translate: "no" });
    this.opacityRow = el("label", { className: "pcb-sim-opacity hidden" }, this.lblOpacity, this.rngOpacity, this.valOpacity);
    this.mapBox = el("div", { className: "pcb-sim-map hidden" }, this.mapRow, this.opacityRow);
    this.legend = new SimLegend(this.mapBox, "pcbSimLegend");
    this.body = el("div", { id: "pcbSimBody", className: "pcb-sim-body" });
    this.runBtn = el("button", { id: "pcbSimRun", type: "button", className: "pcb-ed-btn active" });
    this.runBtn.addEventListener("click", () => this.run());
    this.status = el("span", { id: "pcbSimStatus", className: "pcb-sim-status", role: "status" });
    this.root.append(
      el("div", { className: "pcb-ed-pane-head" }, this.title, this.closeBtn),
      this.tabBar, this.mapBox,
      el("div", { className: "pcb-sim-runrow" }, this.runBtn, this.status),
      this.body,
    );
    this.tip = el("div", { id: "pcbSimTip", className: "pcb-pv-tip pcb-sim-tip hidden" });
    this.host.querySelector("#pcbEdStage").append(this.tip);
  }

  toggle(force = !this.open) {
    if (force) this.beforeOpen();
    this.open = force;
    this.root.classList.toggle("hidden", !force);
    this.host.classList.toggle("pcb-sim-open", force);
    this.btn.classList.toggle("active", force);
    this.btn.setAttribute("aria-pressed", String(force));
    if (force) {
      this._loadReferences();
      this.render();
    }
    this._showMap();
    this.view.resize();
    if (!force) this.view.canvas.focus({ preventScroll: true });
  }

  setTab(tab) {
    this.tab = tab;
    this.body.scrollTop = 0;
    this.render();
  }

  refreshTexts() {
    this.title.textContent = pcbT("simTitle");
    this.closeBtn.textContent = pcbT("simClose");
    this.lblMap.textContent = pcbT("simMap");
    this.lblOpacity.textContent = pcbT("simMapOpacity");
    this.root.setAttribute("aria-label", pcbT("simTitle"));
    this.selKind.setAttribute("aria-label", pcbT("simMap"));
    this.selCase.setAttribute("aria-label", pcbT("simMapCase"));
    this.selRail.setAttribute("aria-label", pcbT("simNet"));
    this.selLayer.setAttribute("aria-label", pcbT("simMapLayer"));
    this.rngOpacity.setAttribute("aria-label", pcbT("simMapOpacity"));
    for (const b of this.tabBar.children) b.textContent = pcbT(`simTab_${b.dataset.simTab}`);
    this.render();
    this._rebuildMap();
  }

  async _loadReferences() {
    if (this.references) return;
    try {
      const res = await fetch("/api/pcb/sim/references");
      if (!res.ok) return;
      this.references = (await res.json()).convection;
      if (this.open && this.tab === "thermal") this.render();
    } catch (_) { /* the list of sources is a convenience; the fields work without it */ }
  }

  // -------------------------------------------------------------------------
  // Document events
  // -------------------------------------------------------------------------

  onDocumentLoaded() {
    this._session += 1;
    Object.assign(this, {
      results: {}, errors: {}, busy: null, mapKind: "", mapCase: "hottest", railShown: 0, map: null, applied: null,
    });
    this._shown = null;
    this.render();
    this._rebuildMap();
  }

  onDocumentEdited() {
    // The panel's own input changes keep the focused field; anything else may have changed the inputs
    if (!this._own) this.render();
    else this._syncState();
    this._syncStale();
  }

  onLayers() {
    if (!this.map?.layers.has(this.view.activeLayer) || this.view.activeLayer === this.mapLayer) return;
    if (this._activeLayer === this.view.activeLayer) return; // only a change of the active layer counts
    this._activeLayer = this.view.activeLayer;
    this.mapLayer = this.view.activeLayer;
    this._showMap();
  }

  onCursor() {
    const c = this.view.cursorWorld;
    const on = this.open && this.map && c.inside;
    this.legend.setValue(on ? { x: c.rawX, y: c.rawY, layer: this.mapLayer } : null);
    const v = on ? sampleMap(this.map, this.mapLayer, c.rawX, c.rawY) : null;
    this.tip.classList.toggle("hidden", v === null);
    if (v === null) return;
    this.tip.textContent = `${valueText(this.map, v)}${this.map.stale ? ` · ${pcbT("simStale")}` : ""}`;
    const [sx, sy] = this.view.worldToScreen(c.rawX, c.rawY);
    const [w, h] = [this.tip.offsetWidth, this.tip.offsetHeight];
    this.tip.style.left = `${Math.max(4, Math.min(this.view.cssW - w - 4, sx + 14))}px`;
    this.tip.style.top = `${sy + h + 20 > this.view.cssH ? sy - h - 8 : sy + 16}px`;
  }

  // -------------------------------------------------------------------------
  // Running
  // -------------------------------------------------------------------------

  /** Requests for the present inputs, or null when the detector chain has no inputs yet. */
  _requests(tab) {
    if (!this.doc.raw) return null;
    let chain = null;
    if (tab === "sipm") {
      try {
        chain = window.__dfChainFlow.detectorRequest();
      } catch (err) {
        this._chainError = err?.message || String(err);
        return null;
      }
    }
    return simRequests(tab, this.doc.raw, chain);
  }

  isStale(tab) {
    const r = this.results[tab];
    return Boolean(r) && !sameStamp(r.stamp, this._requests(tab)?.stamp);
  }

  async run(tab = this.tab) {
    if (this.busy || !this.doc.raw) return false;
    const req = this._requests(tab);
    if (!req) {
      this.errors[tab] = [{ text: pcbT("simChainMissing", { err: this._chainError }) }];
      this.render();
      return false;
    }
    if (req.bad.length) {
      this.errors[tab] = req.bad.map((b) => ({
        field: b.path,
        text: pcbT(b.missing ? "simMissing" : b.single ? "simSingleOnly" : "simBadNumber", { f: fieldName(b.path), v: b.text }),
      }));
      this.render();
      return false;
    }
    const session = this._session;
    this.busy = tab;
    this.errors[tab] = [];
    this.render();
    const data = [];
    let errors = [];
    try {
      for (const c of req.calls) {
        const res = await fetch(c.path, {
          method: "POST", headers: { "Content-Type": "application/json" }, body: JSON.stringify(c.body),
        });
        const answer = await res.json().catch(() => null);
        if (session !== this._session) return false;
        if (res.ok && answer) data.push(answer);
        else errors.push(...this._explain(c, answer, res.status));
      }
    } catch (err) {
      errors = [{ text: pcbT("simErr", { err: err?.message || String(err) }) }];
    }
    if (session !== this._session) return false;
    this.busy = null;
    this.errors[tab] = errors;
    if (!errors.length) {
      this.results[tab] = { stamp: req.stamp, data, inputs: this.inputs };
      if (tab === "dc") {
        this.railShown = Math.min(this.railShown, data.length - 1);
        this.setMapKind(this.mapKind === "density" ? "density" : "voltage");
      } else if (tab === "thermal") this.setMapKind("temperature");
    }
    if (tab === this.tab) this.body.scrollTop = 0; // the answer is at the top
    this.render();
    this._syncStale();
    return !errors.length;
  }

  _explain(call, answer, status) {
    const issues = answer?.issues?.length ? answer.issues : [{ message: answer?.error || `HTTP ${status}` }];
    const seen = new Set();
    return issues.map((i) => {
      const field = i.path ? call.field(i.path) : null;
      const missing = /^eksik girdi/.test(i.message);
      const name = field ? fieldName(field) : (i.path || "");
      const text = missing ? pcbT("simMissing", { f: name }) : name ? `${name}: ${i.message}` : pcbT("simErr", { err: i.message });
      return { field, text };
    }).filter((e) => !seen.has(e.text) && seen.add(e.text));
  }

  // -------------------------------------------------------------------------
  // Colour map
  // -------------------------------------------------------------------------

  mapKinds() {
    return [
      ...(this.results.dc ? ["voltage", "density"] : []), ...(this.results.thermal ? ["temperature"] : []),
    ];
  }

  setMapKind(kind) {
    this.mapKind = kind;
    this._rebuildMap();
  }

  hasThermalCaseChoice() {
    return this.mapKind === "temperature" && Boolean(this.results.thermal?.data[0]?.coldest_maps?.length);
  }

  setMapCase(which) {
    this.mapCase = which === "coldest" ? "coldest" : "hottest";
    this._rebuildMap();
  }

  getMapOpacity(kind = this.map?.kind || this.mapKind) {
    return this.mapOpacity[kind] ?? 1;
  }

  setMapOpacity(value) {
    const kind = this.map?.kind || this.mapKind;
    if (!kind) return;
    const clamped = Math.max(0.15, Math.min(1, Number(value) || 0.65));
    this.mapOpacity[kind] = clamped;
    this._syncOpacityControls();
    this._showMap();
  }

  _syncOpacityControls() {
    const pct = Math.round(100 * this.getMapOpacity());
    this.rngOpacity.value = String(pct);
    this.valOpacity.textContent = `${pct} %`;
    this.opacityRow.classList.toggle("hidden", !this.map);
  }

  _thermalCaseMeta(r, which) {
    const cases = r.cases || [];
    if (cases.length <= 1 || !r.coldest_maps?.length) {
      return { caseLabel: pcbT("simMapSingle"), caseDetail: "" };
    }
    const isCold = which === "coldest";
    const idx = isCold ? (r.coldest_case_index ?? 0) : (r.hottest_case_index ?? cases.length - 1);
    const c = cases[idx] || cases[isCold ? 0 : cases.length - 1];
    const bounds = (fn) => [Math.min(...cases.map(fn)), Math.max(...cases.map(fn))];
    const [htLo, htHi] = bounds((x) => x.convection_top_w_m2k);
    const [hbLo, hbHi] = bounds((x) => x.convection_bottom_w_m2k);
    const [ambLo, ambHi] = bounds((x) => x.ambient_c);
    const [pLo, pHi] = bounds((x) => x.energy?.total_gen_w ?? 0);
    const [etLo, etHi] = bounds((x) => x.emissivity_top);
    const [ebLo, ebHi] = bounds((x) => x.emissivity_bottom);
    const [kLo, kHi] = bounds((x) => x.copper_k_w_mk);
    const hVaries = htHi > htLo || hbHi > hbLo;
    const pVaries = pHi > pLo + 1e-12 * Math.max(1, pHi);
    const ambVaries = ambHi > ambLo;
    const epsVaries = etHi > etLo || ebHi > ebLo;
    const kVaries = kHi > kLo;
    let bound = "";
    if (hVaries) {
      if (c.convection_top_w_m2k <= htLo + 1e-12 && c.convection_bottom_w_m2k <= hbLo + 1e-12) bound = pcbT("simBoundHLo");
      else if (c.convection_top_w_m2k >= htHi - 1e-12 && c.convection_bottom_w_m2k >= hbHi - 1e-12) bound = pcbT("simBoundHHi");
    } else if (pVaries) {
      bound = pcbT(c.energy.total_gen_w >= pHi - 1e-12 * Math.max(1, pHi) ? "simBoundPHi" : "simBoundPLo");
    } else if (ambVaries) {
      bound = pcbT(c.ambient_c >= ambHi - 1e-12 ? "simBoundAmbHi" : "simBoundAmbLo");
    } else if (epsVaries) {
      if (c.emissivity_top <= etLo + 1e-12 && c.emissivity_bottom <= ebLo + 1e-12) bound = pcbT("simBoundEpsLo");
      else if (c.emissivity_top >= etHi - 1e-12 && c.emissivity_bottom >= ebHi - 1e-12) bound = pcbT("simBoundEpsHi");
    } else if (kVaries) {
      bound = pcbT(c.copper_k_w_mk <= kLo + 1e-12 ? "simBoundKLo" : "simBoundKHi");
    }
    const endLabel = pcbT(isCold ? "simMapColdLabel" : "simMapHotLabel");
    const details = [];
    if (hVaries) {
      const hTxt = Math.abs(c.convection_top_w_m2k - c.convection_bottom_w_m2k) <= 1e-9
        ? num(c.convection_top_w_m2k)
        : `${num(c.convection_top_w_m2k)}/${num(c.convection_bottom_w_m2k)}`;
      details.push(`h = ${hTxt} W/m²K`);
    }
    if (ambVaries) details.push(`${pcbT("simCaseAmb")} = ${num(c.ambient_c)} °C`);
    if (pVaries) details.push(`P = ${num(c.energy.total_gen_w)} W`);
    return {
      caseLabel: bound ? `${endLabel}, ${bound}` : endLabel,
      caseDetail: details.join(" · "),
    };
  }

  _rebuildMap() {
    this.map = null;
    const kinds = this.mapKinds();
    if (this.mapKind === "temperature" && this.results.thermal) {
      const r = this.results.thermal.data[0];
      const hasChoice = Boolean(r.coldest_maps?.length);
      if (!hasChoice) this.mapCase = "hottest";
      const rawMaps = this.mapCase === "coldest" && hasChoice ? r.coldest_maps : (r.maps || []);
      this.map = buildSimMap("temperature", rawMaps, this._thermalCaseMeta(r, this.mapCase));
    } else if (this.mapKind && this.results.dc) {
      const r = this.results.dc.data[this.railShown];
      const worst = r.cases[r.cases.length - 1];
      this.map = buildSimMap(this.mapKind, r.maps || [], {
        cap: this.mapKind === "density" ? Math.max(...worst.layers.map((l) => l.p99_density_a_mm2)) : null,
        reference: r.sources[0].voltage_v,
        subject: netLabel(r.net),
        caseLabel: r.cases.length > 1 ? pcbT("simMapDcWorst") : "",
      });
    }
    if (this.map) {
      const layers = [...this.map.layers.keys()];
      if (!layers.includes(this.mapLayer)) this.mapLayer = layers.includes(this.view.activeLayer) ? this.view.activeLayer : layers[0];
      this.selLayer.replaceChildren(...layers.map((l) => el("option", { value: l, textContent: l })));
    }
    this.selKind.replaceChildren(...["", ...kinds].map((k) => el("option", {
      value: k, textContent: pcbT(k ? `simQ_${k}` : "simMapOff"),
    })));
    this.selKind.value = this.map ? this.mapKind : "";
    this.selCase.replaceChildren(...[["hottest", "simMapHot"], ["coldest", "simMapCold"]].map(([v, k]) => el("option", {
      value: v, textContent: pcbT(k),
    })));
    this.selCase.value = this.mapCase;
    this.selCase.classList.toggle("hidden", !this.map || !this.hasThermalCaseChoice());
    this.selRail.replaceChildren(...(this.results.dc?.data || []).map((r, i) => el("option", { value: String(i), textContent: netLabel(r.net) })));
    this.selRail.value = String(this.railShown);
    this.selRail.classList.toggle("hidden", !this.map || this.mapKind === "temperature" || (this.results.dc?.data.length || 0) < 2);
    this.selLayer.classList.toggle("hidden", !this.map);
    this._syncOpacityControls();
    this.mapBox.classList.toggle("hidden", !kinds.length);
    this._syncStale(true);
  }

  /** Mark the map when its result no longer belongs to the inputs. */
  _syncStale(force = false) {
    if (this.map) {
      const stale = this.isStale(this.map.kind === "temperature" ? "thermal" : "dc");
      if (stale === this.map.stale && !force) return;
      this.map.stale = stale;
    } else if (!force) return;
    this._showMap();
  }

  _showMap() {
    if (this.map) this.selLayer.value = this.mapLayer;
    this.legend.show(this.map, this.mapLayer);
    const opacity = this.getMapOpacity();
    this.view.overlayBoardAlpha = this.map?.kind === "temperature" ? 1 : 0.35;
    this.view.overlay = this.open && this.map
      ? (ctx) => {
        const alpha = (this.map.stale ? 0.45 : 1) * opacity;
        const showTracks = this.map.kind === "temperature" && opacity < 0.99;
        paintMap(ctx, this.map, this.doc, this.mapLayer, 1 / this.view.cam.pxPerMm, { alpha, showTracks });
      }
      : null;
    this.view.requestRender();
    this.onCursor();
    this.onMap();
  }

  /** The map on a face of the preview; `ctx` maps board millimetres to pixels. */
  paintFace(ctx, side, px) {
    if (!this.map) return false;
    if (!this.map.layers.has(side === "top" ? "F.Cu" : "B.Cu")) return false;
    const opacity = this.getMapOpacity();
    ctx.save();
    if (this.map.kind !== "temperature") {
      // The map covers one net only: the rest of the board steps back
      const b = this.doc.bounds;
      ctx.fillStyle = EDA_THEME.sim.backdrop;
      ctx.fillRect(b.minX - 5, b.minY - 5, b.maxX - b.minX + 10, b.maxY - b.minY + 10);
    }
    const alpha = (this.map.stale ? 0.45 : 1) * opacity;
    const showTracks = this.map.kind === "temperature" && opacity < 0.99;
    const done = paintMap(ctx, this.map, this.doc, side === "top" ? "F.Cu" : "B.Cu", px, { alpha, showTracks });
    ctx.restore();
    return done && !this.map.stale;
  }

  // -------------------------------------------------------------------------
  // Form pieces
  // -------------------------------------------------------------------------

  /** Store a changed input as one undoable step of the document. */
  _set(path, value, redraw = false) {
    if (getAt(this.inputs, path) === value) return;
    this._own = !redraw;
    try {
      this.doc.commit(pcbT("cmdSimInput"), { ...this.doc.raw, simulation: setAt(this.inputs, path, value) });
    } finally {
      this._own = false;
    }
  }

  _mark(input, path) {
    input.dataset.f = path;
    const bad = (this.errors[this.tab] || []).some((e) => e.field === path);
    input.classList.toggle("bad", bad);
    if (bad) input.setAttribute("aria-invalid", "true");
    return input;
  }

  _field(labelKey, path, unit = "", { type = "num" } = {}) {
    const input = this._mark(el("input", {
      type: "text", value: String(getAt(this.inputs, path) ?? ""), autocomplete: "off", spellcheck: false,
      maxLength: type === "num" ? 60 : 200, className: type === "num" ? "num" : "",
    }), path);
    if (type === "num") {
      input.inputMode = "text";
      input.title = pcbT("simRangeHint");
    }
    input.addEventListener("change", () => this._set(path, input.value.trim()));
    return el("label", { className: "pcb-sim-field" }, el("span", { textContent: pcbT(labelKey) }), input, el("i", { textContent: unit, translate: "no" }));
  }

  /** `options` are `[value, text]`; `redraw` when other fields depend on the choice. */
  _select(labelKey, path, options, { redraw = false, pick = true } = {}) {
    const value = String(getAt(this.inputs, path) ?? "");
    const all = [...(pick ? [["", pcbT("simPick")]] : []), ...options];
    if (value && !all.some(([v]) => v === value)) all.push([value, value]); // the board no longer has it
    const s = this._mark(el("select", {}, ...all.map(([v, t]) => el("option", { value: v, textContent: t }))), path);
    s.value = value;
    s.addEventListener("change", () => this._set(path, s.value, redraw));
    return el("label", { className: "pcb-sim-field wide" }, el("span", { textContent: pcbT(labelKey) }), s);
  }

  _check(labelKey, path) {
    const box = el("input", { type: "checkbox", checked: Boolean(getAt(this.inputs, path)) });
    box.dataset.f = path;
    box.addEventListener("change", () => this._set(path, box.checked, true));
    return el("label", { className: "pcb-sim-check" }, box, el("span", { textContent: pcbT(labelKey) }));
  }

  _button(labelKey, run, props = {}) {
    const b = el("button", { type: "button", className: "pcb-ed-btn pcb-ed-btn-xs", textContent: pcbT(labelKey), ...props });
    b.addEventListener("click", run);
    return b;
  }

  _addButton(labelKey, path, item) {
    const b = this._button(labelKey, () => this._set(path, [...(getAt(this.inputs, path) || []), item], true));
    b.dataset.simAdd = path;
    return b;
  }

  /** Framed entry of a list with a remove button. */
  _entry(title, path, index, ...fields) {
    const rm = this._button("simRemove", () => this._set(path, getAt(this.inputs, path).filter((_, i) => i !== index), true));
    rm.setAttribute("aria-label", `${pcbT("simRemove")}: ${title}`);
    return el("div", { className: "pcb-sim-entry" }, el("div", { className: "pcb-sim-entry-head" }, el("b", { textContent: title }), rm), ...fields);
  }

  _head(key) {
    return el("h4", { textContent: pcbT(key) });
  }

  _hint(text) {
    return el("p", { className: "pcb-sim-hint", textContent: text });
  }

  _nets() {
    return this.doc.nets.map((n) => [n.name, netLabel(n.name)]);
  }

  _pads(net = null) {
    const names = this.doc.pads.filter((p) => p.num && (net === null || p.net === net)).map((p) => `${p.refdes}.${p.num}`);
    return [...new Set(names)].sort((a, b) => a.localeCompare(b, "en", { numeric: true })).map((n) => [n, n]);
  }

  _partNames() {
    return this.doc.parts.map((p) => p.refdes).sort((a, b) => a.localeCompare(b, "en", { numeric: true })).map((n) => [n, n]);
  }

  _railNames() {
    return this.inputs.rails.map((r, i) => [String(i), `${pcbT("simRail", { n: i + 1 })}${r.net ? `: ${netLabel(r.net)}` : ""}`]);
  }

  // -------------------------------------------------------------------------
  // Rendering
  // -------------------------------------------------------------------------

  _syncState() {
    const stale = this.isStale(this.tab);
    const has = Boolean(this.results[this.tab]);
    this.runBtn.disabled = Boolean(this.busy) || !this.doc.raw;
    this.runBtn.textContent = pcbT(this.busy ? "simBusy" : has ? "simRerun" : "simRun");
    const errors = this.errors[this.tab] || [];
    this.status.textContent = this.busy ? "" : errors.length ? "" : has ? pcbT(stale ? "simStale" : "simFresh") : "";
    this.status.classList.toggle("stale", stale);
    for (const b of this.tabBar.children) {
      const t = b.dataset.simTab;
      b.classList.toggle("active", t === this.tab);
      b.setAttribute("aria-selected", String(t === this.tab));
      b.classList.toggle("stale", this.isStale(t));
    }
    const banner = this.body.querySelector(".pcb-sim-stale");
    banner?.classList.toggle("hidden", !stale);
    this.body.querySelector(".pcb-sim-result")?.classList.toggle("old", stale);
    for (const b of this.body.querySelectorAll("[data-sim-apply]")) {
      b.disabled = stale;
      b.title = stale ? pcbT("simAdvStale") : "";
    }
  }

  render() {
    if (!this.open) return;
    const top = this.body.scrollTop;
    const parts = [];
    const errors = this.errors[this.tab] || [];
    if (errors.length) {
      parts.push(el("ul", { className: "pcb-sim-errors", role: "alert" }, ...errors.map((e) => el("li", { textContent: e.text }))));
    }
    const result = this.results[this.tab];
    if (result) {
      parts.push(el(
        "section", { className: "pcb-sim-result" },
        el("div", { className: "pcb-sim-stale hidden", textContent: pcbT("simStaleText") }),
        ...this[`_result_${this.tab}`](result),
      ));
    } else if (!errors.length) parts.push(this._hint(pcbT("simNoResult")));
    parts.push(el("section", { className: "pcb-sim-inputs" }, ...(this.doc.raw ? this[`_inputs_${this.tab}`](this.inputs) : [])));
    this.body.replaceChildren(...parts);
    this.body.scrollTop = top;
    this._syncState();
  }

  _table(rows) {
    return el("table", { className: "pcb-sim-table" }, el("tbody", {}, ...rows.filter(Boolean).map(([k, v, unit = ""]) => el(
      "tr", {}, el("th", { textContent: k, scope: "row" }), el("td", { translate: "no", textContent: unit ? `${v} ${unit}` : v }),
    ))));
  }

  /** Validation state, warnings and assumptions: part of every result. */
  _notes(r) {
    const warnings = r.warnings || [];
    const value = (v) => (v === undefined || v === null ? "" : Array.isArray(v) ? span(v) : num(v));
    return [
      el("p", { className: "pcb-sim-valid", textContent: pcbT("simValidation", { v: say(r.validation) }) }),
      warnings.length ? el("ul", { className: "pcb-sim-warnings" }, ...warnings.map((w) => el("li", { textContent: say(w) }))) : null,
      el(
        "details", { className: "pcb-sim-assume" },
        el("summary", { textContent: pcbT("simAssumptions", { n: r.assumptions.length }) }),
        ...r.assumptions.map((a) => {
          const unit = a.unit === "degC" ? "°C" : (a.unit || "");
          return el(
            "p", {}, el("code", { textContent: `${a.key}${a.value === undefined || a.value === null ? "" : ` = ${value(a.value)}${unit ? ` ${unit}` : ""}`}` }),
            el("span", { textContent: say(a.note) }),
          );
        }),
      ),
    ];
  }

  _mesh(mesh, pitch, nodes) {
    const c = mesh.coarse_grid_change_rel;
    return el("p", {
      className: "pcb-sim-hint",
      textContent: `${pcbT("simMesh", { p: num(pitch), n: nodes })}; ${c === undefined ? pcbT("simMeshNoChange") : pcbT("simMeshChange", { c: num(100 * c) })}.`,
    });
  }

  // --- voltage drop --------------------------------------------------------

  _result_dc({ data }) {
    return data.flatMap((r) => {
      const worst = r.cases[r.cases.length - 1];
      const jMax = Math.max(...worst.layers.map((l) => l.max_density_a_mm2));
      const j99 = Math.max(...worst.layers.map((l) => l.p99_density_a_mm2));
      return [
        el("h4", { textContent: netLabel(r.net), translate: "no" }),
        this._table([
          ...r.loads.flatMap((l) => [
            [`${pcbT("simDrop")}, ${l.pad}`, span(l.drop_mv), "mV"],
            [`${pcbT("simLoadV")}, ${l.pad}`, span(l.voltage_v), "V"],
          ]),
          [pcbT("simCopperLoss"), span(r.copper_power_w, 1e3), "mW"],
          [pcbT("simMaxJ"), num(jMax), "A/mm²"],
          [pcbT("simP99J"), num(j99), "A/mm²"],
          ...worst.vias.slice(0, 8).map((v) => [pcbT("simVia", { id: v.id }), num(1e3 * v.current_a), "mA"]),
        ]),
        this._mesh(r.mesh, r.mesh.pitch_mm, r.mesh.nodes),
        ...this._notes(r),
      ];
    });
  }

  _railInputs(inputs) {
    return [
      this._head("simRails"),
      this._hint(pcbT("simCurrentHint")),
      ...inputs.rails.map((rail, i) => {
        const at = `rails.${i}`;
        const pads = this._pads(rail.net || null);
        const list = (key, k, item, unit) => (rail[key] || []).map((_, n) => {
          const path = `${at}.${key}.${n}`;
          const row = el(
            "div", { className: "pcb-sim-pair" },
            this._select(key === "sources" ? "simSource" : "simLoad", `${path}.pad`, pads),
            this._field(key === "sources" ? "simVoltage" : "simCurrent", `${path}.${k}`, unit),
          );
          if (rail[key].length > 1) {
            row.append(this._button("simRemove", () => this._set(`${at}.${key}`, rail[key].filter((__, m) => m !== n), true)));
          }
          return row;
        });
        return this._entry(
          pcbT("simRail", { n: i + 1 }), "rails", i,
          this._select("simNet", `${at}.net`, this._nets(), { redraw: true }),
          ...list("sources", "voltage_v", null, "V"),
          ...list("loads", "current_a", null, "A"),
          el(
            "div", { className: "pcb-sim-row" },
            this._addButton("simAddSource", `${at}.sources`, emptyRail().sources[0]),
            this._addButton("simAddLoad", `${at}.loads`, emptyRail().loads[0]),
          ),
        );
      }),
      this._addButton("simAddRail", "rails", emptyRail()),
    ];
  }

  _inputs_dc(inputs) {
    return [
      this._hint(pcbT("simRangeHint")),
      ...this._railInputs(inputs),
      this._field("simCopperT", "copper.temperature_c", "°C"),
      this._field("simPlating", "copper.via_plating_mm", "mm"),
    ];
  }

  // --- heat ----------------------------------------------------------------

  _result_thermal({ data: [r] }) {
    return [
      this._table([
        [pcbT("simTmax"), span(r.max_temp_c), "°C"],
        [pcbT("simTmean"), span(r.mean_temp_c), "°C"],
        [pcbT("simTotalP"), span(r.total_power_w), "W"],
        r.dc_nets?.length ? [pcbT("simCopperLoss"), span(r.copper_power_w, 1e3), "mW"] : null,
        ...r.parts.flatMap((p) => [
          [pcbT("simPartT", { ref: p.refdes }), span(p.board_temp_c), "°C"],
          p.junction_temp_c ? [pcbT("simPartTj", { ref: p.refdes }), span(p.junction_temp_c), "°C"] : null,
        ]),
        ...(r.dc_nets || []).flatMap((n) => n.load_drop_mv.map((d) => [`${pcbT("simDrop")}, ${netLabel(n.net)}`, span(d), "mV"])),
        [pcbT("simEnergyBal"), num(100 * Math.max(...r.cases.map((c) => c.energy.balance_rel))), "%"],
      ]),
      this._mesh(r.mesh, r.mesh.pitch_x_mm, r.mesh.active_nodes),
      ...this._notes(r),
    ];
  }

  _inputs_thermal(inputs) {
    const f = (label, key, unit) => this._field(label, `thermal.${key}`, unit);
    const out = [
      this._hint(pcbT("simRangeHint")),
      f("simAmbient", "ambient_c", "°C"), f("simHTop", "convection_top_w_m2k", "W/m²K"), f("simHBottom", "convection_bottom_w_m2k", "W/m²K"),
    ];
    if (this.references?.length) {
      const pick = el("select", { id: "pcbSimHRef" }, ...this.references.map((r, i) => el("option", {
        value: String(i), textContent: `${say(r.label)}: ${r.h_w_m2k.join("..")} W/m²K`,
      })));
      const source = this._hint(this.references[0].source);
      pick.addEventListener("change", () => { source.textContent = this.references[pick.value].source; });
      const use = this._button("simHRefUse", () => {
        const text = this.references[pick.value].h_w_m2k.join("..");
        const next = { ...inputs.thermal, convection_top_w_m2k: text, convection_bottom_w_m2k: text };
        this._set("thermal", next, true);
      }, { id: "pcbSimHRefUse" });
      out.push(el(
        "div", { className: "pcb-sim-entry" },
        el("label", { className: "pcb-sim-field wide" }, el("span", { textContent: pcbT("simHRef") }), pick),
        source, use,
      ));
    }
    return [
      ...out,
      f("simEpsTop", "emissivity_top", ""), f("simEpsBottom", "emissivity_bottom", ""), f("simKCu", "copper_k_w_mk", "W/mK"),
      f("simKIn", "dielectric_k_in_plane_w_mk", "W/mK"), f("simKThrough", "dielectric_k_through_w_mk", "W/mK"),
      this._field("simPlating", "copper.via_plating_mm", "mm"),
      this._head("simParts"),
      ...inputs.thermal.parts.map((_, i) => this._entry(
        `${pcbT("simPart")} ${i + 1}`, "thermal.parts", i,
        this._select("simPart", `thermal.parts.${i}.refdes`, this._partNames()),
        this._field("simPower", `thermal.parts.${i}.power_w`, "W"), this._field("simTheta", `thermal.parts.${i}.theta_jb_k_w`, "K/W"),
      )),
      this._addButton("simAddPart", "thermal.parts", { refdes: "", power_w: "", theta_jb_k_w: "" }),
      this._check("simUseRails", "thermal.use_rails"),
      ...(inputs.thermal.use_rails ? this._railInputs(inputs) : []),
    ];
  }

  // --- power tree ----------------------------------------------------------

  _result_power({ data: [r] }) {
    const limits = new Map();
    for (const v of r.violations) limits.set(v.node_id, [...(limits.get(v.node_id) || []), say(v.message)]);
    const io = (v, i, p) => pcbT("simTreeIo", { v: span(v), i: span(i), p: span(p) });
    const node = (n, kind, lines, children = []) => {
      const over = limits.get(n.id) || [];
      const li = el(
        "li", { className: over.length ? "over" : "" },
        el(
          "div", { className: "pcb-sim-node" },
          el("b", { textContent: n.id, translate: "no" }), el("i", { textContent: kind }),
          ...lines.filter(Boolean).map((t) => el("span", { textContent: t })),
          ...over.map((t) => el("em", { textContent: `⚠ ${t}` })),
        ),
      );
      li.dataset.node = n.id;
      if (children.length) li.append(el("ul", {}, ...children));
      return li;
    };
    const under = (id) => [
      ...r.regulators.filter((n) => n.upstream === id).map((n) => node(n, pcbT(`simKind_${n.kind}`), [
        io(n.vout_v, n.output_current_a, n.output_power_w), pcbT("simTreeLoss", { p: span(n.loss_w) }),
        pcbT("simTreeMargin", { m: span(n.current_margin_a) }),
        n.junction_temp_c ? pcbT("simTreeTj", { t: span(n.junction_temp_c) }) : null,
      ], under(n.id))),
      ...r.loads.filter((n) => n.upstream === id).map((n) => node(n, pcbT("simTreeLoad"), [io(n.voltage_v, n.current_a, n.power_w)])),
    ];
    const t = r.totals;
    return [
      el("ul", { className: "pcb-sim-tree", id: "pcbSimTree" }, ...r.sources.map((s) => node(s, pcbT("simTreeSource"), [
        io(s.voltage_v, s.current_a, s.power_w), pcbT("simTreeMargin", { m: span(s.current_margin_a) }),
      ], under(s.id)))),
      el("p", { className: "pcb-sim-hint", textContent: pcbT("simTotals", { s: span(t.source_power_w), l: span(t.load_power_w), x: span(t.total_loss_w) }) }),
      t.system_efficiency ? this._table([[pcbT("simEffTotal"), span(t.system_efficiency, 100), "%"]]) : null,
      ...(r.batteries || []).flatMap((bat) => [
        el("h4", { textContent: pcbT("simBatResult", { id: bat.source_id }) }),
        this._table([
          [pcbT("simBatUsableOut"), span(bat.usable_capacity_mah), "mAh"],
          [pcbT("simBatAvgI"), span(bat.avg_current_a), "A"],
          [pcbT("simBatAvgP"), span(bat.avg_power_w), "W"],
          [pcbT("simBatRuntimeQ"), bat.charge_runtime_h ? span(bat.charge_runtime_h) : pcbT("simNotComputed"), bat.charge_runtime_h ? "h" : ""],
          bat.energy_runtime_h ? [pcbT("simBatRuntimeE"), span(bat.energy_runtime_h), "h"] : null,
          ...(bat.states || []).map((st) => [
            pcbT("simBatStateRow", { name: st.name, pct: num(100 * st.duty_fraction) }),
            `${span(st.current_a)} A · ${span(st.power_w)} W`,
            "",
          ]),
        ]),
      ]),
      el("p", {
        className: r.violations.length ? "pcb-sim-bad" : "pcb-sim-ok",
        textContent: r.violations.length ? `${pcbT("simViolations")}: ${r.violations.length}` : pcbT("simNoViolation"),
      }),
      ...this._notes(r),
    ].filter(Boolean);
  }

  _inputs_power(inputs) {
    const p = inputs.power;
    const names = [...p.sources, ...p.regulators].map((n) => String(n.id || "").trim()).filter(Boolean).map((n) => [n, n]);
    const kinds = ["ldo", "buck", "boost", "buck_boost"].map((k) => [k, pcbT(`simKind_${k}`)]);
    const text = { type: "text" };
    const id = (path) => {
      const f = this._field("simId", `${path}.id`, "", text);
      f.querySelector("input").addEventListener("change", () => this.render()); // the feed lists offer it
      return f;
    };
    return [
      this._hint(pcbT("simRangeHint")),
      this._head("simSources"),
      ...p.sources.map((src, i) => {
        const at = `power.sources.${i}`;
        const bAt = `${at}.battery`;
        const states = Array.isArray(src.battery?.profile) ? src.battery.profile : [];
        const batFields = src.is_battery ? [
          this._field("simBatCap", `${bAt}.capacity_mah`, "mAh"),
          this._field("simBatUsable", `${bAt}.usable_fraction`, ""),
          this._field("simBatEnergy", `${bAt}.energy_wh`, "Wh"),
          this._field("simBatSelfDis", `${bAt}.self_discharge_a`, "A"),
          this._head("simBatProfile"),
          this._hint(pcbT("simBatProfileHint")),
          ...states.map((_, k) => {
            const sp = `${bAt}.profile.${k}`;
            return el(
              "div", { className: "pcb-sim-subentry" },
              this._entry(
                `${pcbT("simBatState")} ${k + 1}`, `${bAt}.profile`, k,
                this._field("simBatStateName", `${sp}.name`, "", text),
                this._field("simBatDuty", `${sp}.duty_fraction`, ""),
                this._field("simBatScale", `${sp}.default_scale`, ""),
                this._field("simBatDisRegs", `${sp}.disabled_regulators`, "", text),
              ),
            );
          }),
          this._addButton("simAddDutyState", `${bAt}.profile`, { name: "", duty_fraction: "", default_scale: "", disabled_regulators: "" }),
        ] : [];
        return this._entry(`${pcbT("simTreeSource")} ${i + 1}`, "power.sources", i,
          id(at), this._field("simVoltage", `${at}.voltage_v`, "V"), this._field("simImax", `${at}.max_current_a`, "A"),
          this._check("simIsBattery", `${at}.is_battery`), ...batFields);
      }),
      this._addButton("simAddSource", "power.sources", { id: "" }),
      this._head("simRegs"),
      ...p.regulators.map((reg, i) => {
        const at = `power.regulators.${i}`;
        const ldoLike = reg.kind === "ldo" || reg.kind === "buck";
        return this._entry(`${pcbT("simTreeReg")} ${i + 1}`, "power.regulators", i,
          id(at), this._select("simUpstream", `${at}.upstream`, names),
          this._select("simKind", `${at}.kind`, kinds, { redraw: true }),
          this._field("simVout", `${at}.vout_v`, "V"), this._field("simImax", `${at}.max_current_a`, "A"),
          this._field("simIq", `${at}.quiescent_current_a`, "A"),
          ldoLike ? this._field("simDropout", `${at}.dropout_v`, "V") : null,
          reg.kind && reg.kind !== "ldo" ? this._field("simEff", `${at}.efficiency`, "") : null,
          this._field("simThetaJa", `${at}.theta_ja_k_w`, "K/W"));
      }),
      this._addButton("simAddReg", "power.regulators", { id: "", upstream: "", kind: "" }),
      this._head("simLoads"),
      ...p.loads.map((_, i) => {
        const at = `power.loads.${i}`;
        return this._entry(`${pcbT("simTreeLoad")} ${i + 1}`, "power.loads", i,
          id(at), this._select("simUpstream", `${at}.upstream`, names),
          this._field("simCurrent", `${at}.current_a`, "A"), this._field("simLoadP", `${at}.power_w`, "W"),
          this._field("simLineDrop", `${at}.upstream_drop_mv`, "mV"), this._field("simVmin", `${at}.min_voltage_v`, "V"));
      }),
      this._addButton("simAddLoad", "power.loads", { id: "", upstream: "" }),
      this._field("simPtAmbient", "power.ambient_c", "°C"),
    ];
  }

  // --- effect on the SiPM --------------------------------------------------

  _origin(textObj, raw) {
    if (textObj) return say(textObj);
    const s = String(raw || "").trim();
    if (!s) return "";
    if (/^thermal:\s*/i.test(s)) return pcbT("simOrigThermal", { v: s.replace(/^thermal:\s*/i, "") });
    if (/^dc:\s*/i.test(s)) return pcbT("simOrigDc", { v: s.replace(/^dc:\s*/i, "") });
    const tag = {
      illustrative: "illustrative", example: "illustrative", datasheet: "datasheet", user: "user",
      measurement: "measurement", measured: "measurement", catalog: "catalog", assumption: "assumption",
    }[s.toLowerCase()];
    return tag ? pcbT(`simOrig_${tag}`) : s;
  }

  _result_sipm({ data: [r] }) {
    const nominal = r.scenarios.find((s) => s.id === "nominal");
    const ids = r.scenarios.map((s) => s.id).filter((id) => id !== "nominal");
    if (!ids.includes(this.scenario)) this.scenario = ids.includes("all") ? "all" : ids[0];
    const shown = r.scenarios.find((s) => s.id === this.scenario);
    const pick = el("select", { id: "pcbSimScenario" }, ...ids.map((id) => el("option", { value: id, textContent: pcbT(`simC_${id}`) })));
    pick.value = this.scenario;
    pick.addEventListener("change", () => {
      this.scenario = pick.value;
      this.render();
    });
    const b = r.board;
    const cell = (v) => (v ? span(v) : pcbT("simNotComputed"));
    // Relative to the value without the board; absolute where that is zero or an interval
    const change = (m, n) => {
      if (!m.change) return "—";
      const [a, z] = n?.range || [0, 0];
      if (!a || a !== z) return span(m.change);
      const real = m.change.map((v) => (Math.abs(v) < 1e-9 * Math.abs(a) ? 0 : v)); // below: rounding of the sums
      return `${real.map((v) => `${v > 0 ? "+" : ""}${Number(((100 * v) / Math.abs(a)).toPrecision(3))}`).filter((t, i, all) => !i || t !== all[0]).join(" … ")}\u00a0%`;
    };
    const warning = r.timing_warning;
    return [
      warning?.message ? el("p", { className: "pcb-sim-bad", id: "pcbSimTiming", textContent: say(warning.message) }) : null,
      this._table([
        b.sipm_temp_c ? [`${pcbT("simSipmT")} (${this._origin(b.sipm_temp_origin_text, b.sipm_temp_origin)})`, span(b.sipm_temp_c), "°C"] : null,
        ...(b.supply_loss_terms || []).map((t) => [`${pcbT("simSipmLoss")} (${this._origin(t.origin_text, t.origin)})`, span(t.loss_mv), "mV"]),
      ]),
      el("label", { className: "pcb-sim-field wide" }, el("span", { textContent: pcbT("simShow") }), pick),
      el(
        "table", { className: "pcb-sim-table metrics", id: "pcbSimMetrics" },
        el("thead", {}, el("tr", {}, ...["simMetric", "simC_nominal", `simC_${this.scenario}`, "simChange"].map((k) => el("th", { textContent: pcbT(k), scope: "col" })))),
        el("tbody", {}, ...shown.metrics.map((m) => {
          const n = nominal.metrics.find((x) => x.key === m.key);
          const unit = m.unit === "1" ? "" : m.unit;
          const row = el(
            "tr", {},
            el("th", { scope: "row", textContent: `${pcbT(`simM_${m.key}`)}${unit ? ` [${unit}]` : ""}` }),
            el("td", { textContent: cell(n?.range), translate: "no" }), el("td", { textContent: cell(m.range), translate: "no" }),
            el("td", { textContent: change(m, n), title: m.change ? `${span(m.change)} ${unit}` : "", translate: "no" }),
          );
          row.dataset.metric = m.key;
          return row;
        })),
      ),
      r.missing.length ? el("p", { className: "pcb-sim-bad", textContent: pcbT("simMissingFor", { list: r.missing.map((k) => (k === "dark_rate_doubling_k" ? pcbT("simDcrDouble") : k)).join(", ") }) }) : null,
      ...this._notes(r),
    ].filter(Boolean);
  }

  _inputs_sipm(inputs) {
    const s = inputs.sipm;
    const text = { type: "text" };
    const out = [this._head("simChain"), this._hint(pcbT("simChainFrom"))];
    try {
      const c = window.__dfChainFlow.detectorRequest();
      out.push(this._hint([
        `${c.crystal.component_id} ${c.crystal.size_mm.join("×")} mm`, `${c.sensor.component_id} ${c.sensor.bias_v} V, ${c.sensor.temperature_k} K`,
        `LCE ${c.coupling.optical_collection_eff}`, `Rf ${c.preamp.rf_ohm} Ω, ${c.preamp.bw_mhz} MHz`, `${c.source.energy_kev} keV, N=${c.source.events}`,
      ].join(" · ")));
      for (const n of window.__dfChainFlow.inputNotes()) out.push(el("p", { className: "pcb-sim-warn", textContent: n }));
    } catch (err) {
      out.push(el("p", { className: "pcb-sim-bad", textContent: pcbT("simChainMissing", { err: err?.message || String(err) }) }));
    }
    out.push(
      this._button("simChainOpen", () => window.__dfChainFlow?.openStep("detector"), { id: "pcbSimChainOpen" }),
      this._head("simContribs"),
      this._check("simC_heat", "sipm.heat"), this._check("simC_drop", "sipm.drop"), this._check("simC_parasitics", "sipm.parasitics"),
    );
    if (s.parasitics) out.push(this._select("simInputNet", "sipm.input_net", this._nets()));
    if (s.heat) {
      const kind = s.temp.kind;
      out.push(
        this._head("simTempFrom"),
        this._select("simTempFrom", "sipm.temp.kind", ["pad", "junction", "given"].map((k) => [k, pcbT(`simTf_${k}`)]), { redraw: true }),
        kind === "pad" ? this._select("simPad", "sipm.temp.pad", this._pads()) : null,
        kind === "junction" ? this._select("simPart", "sipm.temp.refdes", this._partNames()) : null,
        kind === "given" ? this._field("simValueC", "sipm.temp.value_c", "°C") : null,
        kind === "given" ? this._field("simOrigin", "sipm.temp.source", "", text) : null,
        this._field("simVbrCoeff", "sipm.vbr", "mV/K"), this._field("simOrigin", "sipm.vbr_source", "", text),
        this._field("simDcrDouble", "sipm.dcr", "K"), this._field("simOrigin", "sipm.dcr_source", "", text),
      );
    }
    if (s.drop) {
      out.push(this._head("simDrops"), ...s.drops.map((d, i) => {
        const at = `sipm.drops.${i}`;
        const kinds = this._select("simDropKind", `${at}.kind`, ["dc", "thermal_net", "given"].map((k) => [k, pcbT(`simDk_${k}`)]), { redraw: true, pick: false });
        const loads = (inputs.rails[Number(d.rail) || 0]?.loads || []).map((l) => l.pad).filter(Boolean).map((p) => [p, p]);
        return this._entry(`${pcbT("simLoss")} ${i + 1}`, "sipm.drops", i, kinds, ...(d.kind === "given"
          ? [this._field("simLoss", `${at}.loss_mv`, "mV"), this._field("simOrigin", `${at}.source`, "", text)]
          : [
            this._select("simNet", `${at}.rail`, this._railNames(), { redraw: true, pick: false }),
            this._select("simLoad", `${at}.load`, loads),
            this._select("simRole", `${at}.role`, ["supply", "return"].map((k) => [k, pcbT(`simRole_${k}`)]), { pick: false }),
          ]));
      }), this._addButton("simAddDrop", "sipm.drops", { kind: "dc", rail: "0", load: "", role: "supply" }));
    }
    return out.filter(Boolean);
  }

  // --- advice --------------------------------------------------------------

  _result_advice({ data: [r] }) {
    const count = { n: r.candidates_tested, r: r.candidates_rejected };
    return [
      this._hint(r.recommendations.length ? pcbT("simAdvCount", count) : pcbT("simAdvNone", count)),
      ...r.recommendations.map((a) => {
        const on = this.applied?.id === a.id && this.doc.raw !== this.applied.before;
        const metric = (m) => {
          const top = Math.max(...m.before, ...m.after);
          const [k, unit] = m.unit !== "W" || top >= 0.1 ? [1, m.unit] : top >= 1e-4 ? [1e3, "mW"] : [1e6, "µW"];
          return [pcbT(`simX_${m.key}`), `${span(m.before, k)} → ${span(m.after, k)}`, unit === "degC" ? "°C" : unit];
        };
        const card = el(
          "div", { className: `pcb-sim-advice${on ? " applied" : ""}` },
          el("b", { textContent: say(a.summary) }),
          a.scope_note ? el("p", { className: "pcb-sim-scope", textContent: say(a.scope_note) }) : null,
          a.warnings?.length ? el("ul", { className: "pcb-sim-warnings pcb-sim-adv-warnings" }, ...a.warnings.map((w) => el("li", { textContent: say(w) }))) : null,
          this._table([a.primary_metric, ...(a.secondary_metrics || [])].map(metric)),
          a.drc_errors_after === undefined ? null : this._hint(pcbT("simAdvDrc", { a: a.drc_errors_before, b: a.drc_errors_after })),
        );
        card.dataset.advice = a.id;
        if (on) {
          const undo = this._button("simAdvUndo", () => this.undoAdvice());
          undo.dataset.simUndo = a.id;
          undo.disabled = this.doc.raw !== this.applied.after;
          card.append(el("div", { className: "pcb-sim-row" }, el("span", { className: "pcb-sim-ok", textContent: pcbT("simAdvApplied") }), undo));
          if (undo.disabled) card.append(this._hint(pcbT("simAdvUndoLater")));
        } else {
          const apply = this._button("simAdvApply", () => this.applyAdvice(a.id));
          apply.classList.add("active");
          apply.dataset.simApply = a.id;
          card.append(el("div", { className: "pcb-sim-row" }, apply));
        }
        return card;
      }),
      ...this._notes(r),
    ];
  }

  _inputs_advice(inputs) {
    const a = inputs.advice;
    const buck = (label, key, unit) => this._field(label, `advice.buck.${key}`, unit);
    return [
      this._hint(pcbT("simAdvIntro")),
      this._head("simAdvFor"),
      this._check("simAdv_dc", "advice.dc"),
      a.dc ? this._select("simNet", "advice.rail", this._railNames(), { pick: false }) : null,
      this._check("simAdv_thermal", "advice.thermal"),
      this._check("simAdv_power", "advice.power"),
      ...(a.power ? [
        this._head("simBuck"), buck("simEff", "efficiency", ""), buck("simDropout", "dropout_v", "V"),
        buck("simIq", "quiescent_current_a", "A"), this._field("simOrigin", "advice.buck.source", "", { type: "text" }),
      ] : []),
    ].filter(Boolean);
  }

  /** Put a recommendation into the document as one undoable step. */
  applyAdvice(id) {
    const item = this.results.advice?.data[0].recommendations.find((x) => x.id === id);
    if (!item || this.isStale("advice")) return false;
    const before = this.doc.raw;
    let after = before;
    if (item.patch) after = applyPatch(before, item.patch);
    else {
      const inputs = this.inputs;
      const { efficiency, dropout_v, quiescent_current_a } = inputs.advice.buck;
      const i = inputs.power.regulators.findIndex((n) => String(n.id).trim() === item.action.regulator_id);
      const next = { ...inputs.power.regulators[i], kind: "buck", efficiency, dropout_v, quiescent_current_a };
      after = { ...before, simulation: setAt(inputs, `power.regulators.${i}`, next) };
    }
    this.applied = { id, before, after };
    this.doc.commit(pcbT("cmdSimAdvice"), after);
    this.onToast(pcbT("simAdvDone"));
    return true;
  }

  undoAdvice() {
    if (!this.applied || this.doc.raw !== this.applied.after) return false;
    this.undo();
    return this.doc.raw === this.applied.before;
  }
}
