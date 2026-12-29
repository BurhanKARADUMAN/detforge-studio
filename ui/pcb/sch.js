// Schematic editor inside the PCB editor: view switch (board, schematic, both), drawing tools,
// numbering, the approved update between schematic and board, and cross highlighting.
// The sheet is the `schematic` block of the same document, so every edit is one undoable command.

import { idAllocator } from "./edit.js";
import { pcbT } from "./i18n.js";
import { clipFromLibraryPart } from "./place.js";
import {
  connectionKey, elbow, pinPoint, quarterTurn, removeItems, resolveNets, samePoint, schematicOf, shift, snap,
  symbolForFootprint, symbolsBox, togglePinNc, transformItems, wiresAlong, writeNets,
} from "./sch_model.js";
import { SchView } from "./sch_view.js";

// [button id, icon on a 20 x 20 grid, title key, tool or action name]
const TOOLS = [
  ["pcbSchToolSelect", '<path d="M4 2l11 8.2-5 .9 3 5.6-2.2 1.1-2.9-5.7L4 15.5z" fill="currentColor"/>', "schToolSelect", "select"],
  ["pcbSchToolWire", '<path d="M2 15.5h7v-11h7"/><circle cx="17" cy="4.5" r="1.2"/>', "schToolWire", "wire"],
  ["pcbSchToolLabel", '<path d="M2 6h10l5 4-5 4H2zM5 10h5"/>', "schToolLabel", "label"],
  ["pcbSchToolPower", '<path d="M10 3v7M4 10h12M6.5 13h7M9 16h2"/>', "schToolPower", "power"],
];
const ACTIONS = [
  ["pcbSchActParts", '<circle cx="8.5" cy="8.5" r="5.5"/><path d="M12.7 12.7L17.5 17.5M8.5 6v5M6 8.5h5"/>', "schActParts", "parts"],
  ["pcbSchActPackage", '<path d="M6 4h8v12H6zM2.5 7H6M2.5 13H6M14 7h3.5M14 13h3.5"/>', "schActPackage", "library"],
  ["pcbSchActEdit", '<path d="M3 17l1-4L13.5 3.5l3 3L7 16z"/>', "schActEdit", "edit"],
  ["pcbSchActRotate", '<path d="M4 11a6 6 0 1 0 2-5.5M6 2v4h4"/>', "schActRotate", "rotate"],
  ["pcbSchActDelete", '<path d="M3.5 5.5h13M8 5V3h4v2M5 5.5l1 12h8l1-12M8.5 8.5v6M11.5 8.5v6"/>', "schActDelete", "remove"],
];
// Dialogs of the board editor that are shown over the schematic while it is open alone
const SHARED = ["pcbEdToast", "pcbEdLibForm", "pcbEdHelpModal", "pcbEdExportModal", "pcbEdIoReportModal"];
const POWER_NAMES = ["GND", "+3V3", "+5V", "-5V", "+12V", "VCC", "VBIAS"];
const HELP = [
  ["S", "schHkSelect"], ["W", "schHkWire"], ["L", "schHkLabel"], ["P", "schHkPower"], ["N", "schHkPackage"],
  ["A", "schHkParts"], ["E", "schHkEdit"], ["R", "schHkRotate"], ["Del", "schHkDelete"], ["/", "schHkCorner"],
  ["Enter", "schHkFinish"], ["Backspace", "schHkBack"], ["Ctrl+A", "schHkAll"], ["Ctrl+Click", "schHkMulti"],
  ["Ctrl+Z / Y", "hkUndo"], ["Ctrl+S / O", "hkFile"], ["Home", "schHkFit"], ["Esc", "schHkEsc"], ["?", "hkHelp"],
];

const lower = (s) => String(s || "").trim().toLowerCase();

function el(tag, props = {}, ...children) {
  const e = document.createElement(tag);
  for (const [k, v] of Object.entries(props)) {
    if (k in e && k !== "list") e[k] = v;
    else e.setAttribute(k, v);
  }
  e.append(...children);
  return e;
}

const button = ([id, paths, , name], attr) => `<button id="${id}" class="pcb-ed-tool" type="button" ${attr}="${name}">`
  + `<svg viewBox="0 0 20 20" aria-hidden="true">${paths}</svg></button>`;

const MAIN_HTML = `
  <div class="pcb-ed-leftbar" role="toolbar">
    ${TOOLS.map((t) => button(t, "data-sch-tool")).join("")}
    <div class="pcb-ed-tool-sep"></div>
    ${ACTIONS.map((t) => button(t, "data-sch-do")).join("")}
  </div>
  <div class="pcb-ed-info">
    <div class="pcb-ed-routebar" role="toolbar">
      <button id="pcbSchAnnotate" class="pcb-ed-btn pcb-ed-btn-xs" type="button"></button>
      <button id="pcbSchToPcb" class="pcb-ed-btn pcb-ed-btn-xs" type="button"></button>
      <button id="pcbSchToSch" class="pcb-ed-btn pcb-ed-btn-xs" type="button"></button>
    </div>
    <div id="pcbSchHud" class="pcb-ed-hud"></div>
  </div>
  <div class="pcb-ed-stage" id="pcbSchStage">
    <canvas id="pcbSchCanvas" tabindex="0"></canvas>
    <div id="pcbSchEmpty" class="pcb-sch-empty hidden">
      <strong></strong><span></span><button class="pcb-ed-btn active" type="button"></button>
    </div>
    <form id="pcbSchNameForm" class="pcb-ed-form hidden">
      <strong></strong>
      <label><span id="pcbSchNameLbl"></span><input id="pcbSchName" type="text" maxlength="80" list="pcbSchNames" autocomplete="off" pattern=".*[^ ].*" required /></label>
      <datalist id="pcbSchNames"></datalist>
      <label id="pcbSchStyleRow"><span id="pcbSchStyleLbl"></span><select id="pcbSchStyle"><option value="gnd"></option><option value="supply"></option></select></label>
      <div class="pcb-ed-form-row">
        <button id="pcbSchNameCancel" class="pcb-ed-btn" type="button"></button>
        <button id="pcbSchNameOk" class="pcb-ed-btn active" type="submit"></button>
      </div>
    </form>
    <div id="pcbSchSyncModal" class="pcb-ed-help hidden" role="dialog" aria-modal="false">
      <div class="pcb-ed-help-card pcb-sch-sync">
        <div class="pcb-ed-help-head"><strong id="pcbSchSyncTitle"></strong>
          <button id="pcbSchSyncClose" class="pcb-ed-btn pcb-ed-btn-xs" type="button"></button></div>
        <div id="pcbSchSyncBody" class="pcb-sch-sync-body"></div>
        <div class="pcb-sch-sync-foot">
          <label id="pcbSchSyncAllRow"><input id="pcbSchSyncAll" type="checkbox" /><span></span></label>
          <button id="pcbSchSyncApply" class="pcb-ed-btn active" type="button"></button>
        </div>
      </div>
    </div>
  </div>
  <aside class="pcb-ed-right"><section class="pcb-ed-pane">
    <div class="pcb-ed-pane-head"><span id="pcbSchInspTitle"></span></div>
    <div id="pcbSchInspBody" class="pcb-ed-pane-body"></div>
  </section></aside>`;

export class SchematicEditor {
  /** `env`: `panels`, `tools`, `resizeBoard()`, `openLibrary()`, `findParts()`, `save()`, `open()`. */
  constructor(host, doc, boardView, env) {
    Object.assign(this, { host, doc, board: boardView, env });
    this.mode = "board";
    this.tool = "select";
    this.selected = new Set();
    this.net = null;
    this.vertical = false;
    this.cursor = [0, 0];
    this._build();
    this.view = new SchView(this.$("pcbSchCanvas"), () => this._scene());
    this._bind();
    this.onLoaded();
    this.refreshTexts();
  }

  $(id) {
    return this.host.querySelector(`#${id}`);
  }

  get canvas() {
    return this.view.canvas;
  }

  /** The schematic takes keys, placed parts and dialogs when it is shown alone or was used last. */
  get active() {
    return this.mode === "sch" || (this.mode === "split" && this._usedLast);
  }

  _build() {
    const bar = el("span", { className: "pcb-sch-switch", role: "group" });
    for (const m of ["board", "sch", "split"]) {
      const b = el("button", { type: "button", id: `pcbSchView_${m}`, className: "pcb-ed-btn pcb-ed-btn-xs" });
      b.addEventListener("click", () => this.setMode(m));
      bar.append(b);
    }
    this.$("pcbEdTitle").after(bar);
    this.main = el("div", { id: "pcbSchMain", className: "pcb-ed-main pcb-sch-main hidden", innerHTML: MAIN_HTML });
    this.boardMain = this.host.querySelector(".pcb-ed-main");
    this.boardMain.before(this.main);
  }

  _bind() {
    const { canvas } = this;
    this.main.addEventListener("click", (e) => {
      const b = e.target.closest("[data-sch-tool],[data-sch-do]");
      if (!b) return;
      canvas.focus({ preventScroll: true });
      if (b.dataset.schTool) this.setTool(b.dataset.schTool);
      else this._do(b.dataset.schDo);
    });
    this.$("pcbSchAnnotate").addEventListener("click", () => this.annotate());
    this.$("pcbSchToPcb").addEventListener("click", () => this.openSync("to_pcb"));
    this.$("pcbSchToSch").addEventListener("click", () => this.openSync("to_sch"));
    this.$("pcbSchEmpty").querySelector("button").addEventListener("click", () => this.openSync("to_sch"));
    this.$("pcbSchSyncClose").addEventListener("click", () => this.closeSync());
    this.$("pcbSchSyncApply").addEventListener("click", () => this.applySync());
    this.$("pcbSchSyncAll").addEventListener("change", (e) => {
      this._boxes().forEach((b) => (b.checked = e.target.checked));
      this._countSync();
    });
    this.$("pcbSchSyncBody").addEventListener("change", () => this._countSync());

    const form = this.$("pcbSchNameForm");
    form.addEventListener("submit", (e) => {
      e.preventDefault();
      this._submitName();
    });
    this.$("pcbSchNameCancel").addEventListener("click", () => this._closeName());
    this.$("pcbSchName").addEventListener("input", (e) => {
      if (!this._styleSet) this.$("pcbSchStyle").value = /gnd|vss|^0$/i.test(e.target.value) ? "gnd" : "supply";
    });
    this.$("pcbSchStyle").addEventListener("change", () => (this._styleSet = true));
    for (const box of [form, this.$("pcbSchSyncModal"), this.$("pcbSchInspBody")]) {
      box.addEventListener("keydown", (e) => {
        e.stopPropagation(); // typing never triggers application shortcuts
        if (e.key !== "Escape") return;
        if (box === form) this._closeName();
        else if (box.id === "pcbSchSyncModal") this.closeSync();
        else canvas.focus({ preventScroll: true });
      });
    }

    canvas.addEventListener("pointerdown", (e) => this._down(e));
    canvas.addEventListener("pointermove", (e) => this._move(e));
    canvas.addEventListener("pointerup", (e) => this._up(e));
    canvas.addEventListener("pointercancel", () => this._cancelDrag());
    canvas.addEventListener("dblclick", (e) => this._double(e));
    canvas.addEventListener("contextmenu", (e) => e.preventDefault());
    canvas.addEventListener("wheel", (e) => {
      e.preventDefault();
      this.view.zoom(Math.exp(-e.deltaY * 0.0015), ...this._at(e));
    }, { passive: false });
    canvas.addEventListener("keydown", (e) => {
      if (!this._key(e)) return;
      e.preventDefault();
      e.stopPropagation();
    });
    canvas.addEventListener("focus", () => (this._usedLast = true));
    this.board.canvas.addEventListener("focus", () => (this._usedLast = false));
    new ResizeObserver(() => this.view.resize()).observe(canvas);

    // The view buttons of the top bar act on the schematic while it is the active view
    const zoom = {
      pcbEdZoomInBtn: () => this.view.zoom(1.28), pcbEdZoomOutBtn: () => this.view.zoom(1 / 1.28), pcbEdFitBtn: () => this.view.fit(),
    };
    this.host.addEventListener("click", (e) => {
      const run = this.active && zoom[e.target.closest("button")?.id];
      if (!run) return;
      e.stopPropagation();
      run();
    }, true);
  }

  // -------------------------------------------------------------------------
  // View and document
  // -------------------------------------------------------------------------

  setMode(mode) {
    if (mode === this.mode) return;
    this.env.onMode?.(mode);
    for (let i = 0; i < 5 && this.env.tools.escape(); i++); // unfinished board gestures
    this._reset();
    this.env.panels.closeForms();
    this.mode = mode;
    this._usedLast = mode !== "board";
    this.host.classList.toggle("sch-only", mode === "sch");
    this.host.classList.toggle("sch-split", mode === "split");
    this.main.classList.toggle("hidden", mode === "board");
    const stage = mode === "board" ? this.$("pcbEdStage") : this.$("pcbSchStage");
    for (const id of SHARED) stage.append(this.$(id));
    this.env.panels.setHelp(mode === "board" ? null : { title: "schHelpTitle", rows: HELP });
    this.env.panels.focusTarget = () => (this.active ? this.canvas : null);
    this._syncButtons();
    if (mode !== "sch") {
      this.env.resizeBoard();
      if (this._newParts) this.board.fitToBoard();
      this._newParts = false;
      const part = this.board.selection[0];
      if (part?.entityType === "part") this._revealPart(part);
    }
    if (mode !== "board") {
      this.view.resize();
      this._prepare();
      this.canvas.focus({ preventScroll: true });
    } else {
      this.board.canvas.focus({ preventScroll: true });
    }
  }

  onLoaded() {
    this._reset();
    this.selected.clear();
    this.net = null;
    this._prepared = false;
    this.closeSync();
    this._refresh();
    if (this.view?.w) this.view.fit();
    if (this.mode !== "board") this._prepare();
  }

  /** After every edit, undo and redo of the document, also of the board. */
  onEdited() {
    if (this.doc.raw?.schematic !== this._raw) {
      this._cancelDrag();
      this._refresh();
    } else {
      this._inspector();
    }
  }

  _refresh() {
    this._raw = this.doc.raw?.schematic;
    this.sch = schematicOf(this.doc.raw);
    this.nets = resolveNets(this.sch);
    const ids = new Set([...this.sch.symbols, ...this.sch.wires, ...this.sch.labels].map((x) => x.id));
    for (const id of this.selected) if (!ids.has(id)) this.selected.delete(id);
    if (this.net && !this._schNets().some((n) => n === this.net)) this.net = null;
    this._changed();
  }

  _changed() {
    if (!this.view) return;
    this._syncButtons();
    this._hud();
    this._inspector();
    this.view.render();
  }

  _schNets() {
    return [...new Set([...this.nets.pins.flat(), ...this.nets.labels, ...this.nets.wires].filter(Boolean))].sort();
  }

  _commit(label, sch, footprints = null) {
    const raw = { ...this.doc.raw, schematic: writeNets(sch) };
    if (footprints) raw.footprints = { ...raw.footprints, ...footprints };
    this._probing = true; // the board selection has not changed
    const done = this.doc.commit(pcbT(label), raw);
    this._probing = false;
    return done;
  }

  async _post(mode, more = {}) {
    const res = await fetch("/api/pcb-doc/convert", {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({ mode, doc: this.doc.raw, ...more }),
    });
    const data = await res.json().catch(() => null);
    if (!res.ok) throw new Error(data?.error || `HTTP ${res.status}`);
    return data;
  }

  /** Documents from older versions keep nets the drawing does not show: complete them once. */
  async _prepare() {
    if (this._prepared || !this.sch.symbols.length) return;
    this._prepared = true;
    const raw = this.doc.raw;
    try {
      const data = await this._post("sch_prepare");
      if (!data.redrawn || this.doc.raw !== raw) return;
      this._commit("schCmdRedraw", schematicOf(data));
      this.env.panels.toast(pcbT("schMsgRedrawn"));
    } catch (err) {
      this.env.panels.toast(pcbT("schMsgErr", { err: err.message }));
    }
  }

  // -------------------------------------------------------------------------
  // Tools
  // -------------------------------------------------------------------------

  setTool(tool) {
    this._reset();
    this.tool = tool;
    this._changed();
  }

  _reset() {
    this.path = null;
    this.ghost = null;
    this.placing = null;
    this.tool = "select";
    this._cancelDrag();
    this._closeName();
  }

  _cancelDrag() {
    this.view.hold = false;
    this.drag = null;
    this.moving = null;
    this.view?.render();
  }

  _do(name) {
    const run = {
      parts: () => this.env.findParts(),
      library: () => this.env.openLibrary(),
      edit: () => this._editName(),
      rotate: () => this.rotate(),
      remove: () => this.remove(),
    };
    run[name]();
  }

  /** Place symbols of a package, one per click. */
  placePackage(ref, body, { prefix, value }) {
    this._startPlacing(symbolForFootprint(ref, body, { prefix, value }), { [ref]: body });
  }

  placeLibraryPart(part) {
    const clip = clipFromLibraryPart(part);
    const p = clip.items.parts[0];
    const extra = { library: p.library };
    for (const k of ["mpn", "datasheet", "model3d"]) if (p[k]) extra[k] = p[k];
    this._startPlacing(symbolForFootprint(p.footprint_ref, clip.footprints[p.footprint_ref], {
      prefix: p.refdes, value: p.value, libPins: part.symbol?.pins, extra,
    }), clip.footprints);
  }

  _startPlacing(symbol, footprints) {
    if (!symbol.pins.length) {
      this.env.panels.toast(pcbT("schMsgNoPins"));
      return;
    }
    this._reset();
    // A different body under the same name must not replace the one in use
    const have = this.doc.raw.footprints || {};
    const [ref, body] = Object.entries(footprints)[0];
    let key = ref;
    for (let n = 2; have[key] && JSON.stringify(have[key]) !== JSON.stringify(body); n++) key = `${ref}_${n}`;
    this.placing = { symbol: { ...symbol, footprint_ref: key }, footprints: { [key]: body } };
    this.selected.clear();
    this.canvas.focus({ preventScroll: true });
    this._updateGhost();
    this._changed();
  }

  _updateGhost() {
    if (!this.placing) return;
    const [x, y] = this.cursor;
    this.ghost = { symbols: [{ ...this.placing.symbol, x, y }], wires: [], labels: [] };
    this.view.render();
  }

  rotate() {
    if (this.placing) {
      this.placing.symbol = { ...this.placing.symbol, rot: (this.placing.symbol.rot + 90) % 360 };
      this._updateGhost();
      return;
    }
    if (!this.selected.size) return;
    const symbols = this.sch.symbols.filter((s) => this.selected.has(s.id));
    const pts = symbols.length ? symbols.map((s) => [s.x, s.y])
      : this.sch.labels.filter((l) => this.selected.has(l.id)).map((l) => [l.x, l.y]);
    if (!pts.length) return;
    const mid = (i) => snap((Math.min(...pts.map((p) => p[i])) + Math.max(...pts.map((p) => p[i]))) / 2);
    const c = pts.length === 1 ? pts[0] : [mid(0), mid(1)];
    this._transform("schCmdRotate", { point: quarterTurn(c), turnBy: 90 });
  }

  _transform(label, t) {
    const before = connectionKey(this.sch);
    const next = transformItems(this.sch, this.selected, t, idAllocator(this.doc.raw));
    this._commit(label, next);
    if (connectionKey(next) !== before) this.env.panels.toast(pcbT("schMsgNetsChanged"));
  }

  remove() {
    if (this.selected.size) this._commit("schCmdDelete", removeItems(this.sch, this.selected));
  }

  /** Pin, wire end, label or wire near a point, else the grid. */
  _snap(p) {
    const tol = Math.max(0.6, 9 / this.view.cam.s);
    let best = null;
    const take = (q, bias = 0) => {
      const d = Math.hypot(q[0] - p[0], q[1] - p[1]) + bias;
      if (d <= tol && (!best || d < best.d)) best = { d, at: q };
    };
    for (const s of this.sch.symbols) for (const pin of s.pins || []) take(pinPoint(s, pin));
    for (const w of this.sch.wires) {
      take(w.a);
      take(w.b);
    }
    for (const l of this.sch.labels) take([l.x, l.y]);
    if (best) return { at: best.at, hit: true };
    const grid = [snap(p[0]), snap(p[1])];
    for (const w of this.sch.wires) {
      if (w.a[1] === w.b[1] && Math.abs(p[1] - w.a[1]) < tol && within(p[0], w.a[0], w.b[0])) return { at: [grid[0], w.a[1]], hit: true };
      if (w.a[0] === w.b[0] && Math.abs(p[0] - w.a[0]) < tol && within(p[1], w.a[1], w.b[1])) return { at: [w.a[0], grid[1]], hit: true };
    }
    return { at: grid, hit: false };
  }

  _at(e) {
    const r = this.canvas.getBoundingClientRect();
    return [e.clientX - r.left, e.clientY - r.top];
  }

  _down(e) {
    this.canvas.focus({ preventScroll: true });
    const s = this._at(e);
    if (e.button === 1 || e.button === 2) {
      e.preventDefault();
      this.canvas.setPointerCapture(e.pointerId);
      this.drag = { pan: s };
      return;
    }
    if (e.button !== 0) return;
    const p = this.view.toWorld(...s);
    if (this.placing) {
      this._setCursor(p);
      const newId = idAllocator(this.doc.raw);
      const sym = { ...this.placing.symbol, id: newId("sym"), x: this.cursor[0], y: this.cursor[1] };
      this.selected = new Set([sym.id]);
      this._commit("schCmdPlace", { ...this.sch, symbols: [...this.sch.symbols, sym] }, this.placing.footprints);
      this._updateGhost();
      return;
    }
    if (this.tool === "wire") {
      const { at, hit } = this._snap(p);
      if (!this.path) this.path = [at];
      else {
        const leg = elbow(this.path[this.path.length - 1], at, this.vertical).slice(1);
        if (samePoint(this.path[this.path.length - 1], at)) return;
        this.path.push(...leg);
        this._legs = [...(this._legs || []), leg.length];
        if (hit) this._finishWire();
      }
      this._changed();
      return;
    }
    if (this.tool === "label" || this.tool === "power") {
      this._openName({ at: this._snap(p).at, power: this.tool === "power" });
      return;
    }
    const hit = this.view.hit(p);
    this.canvas.setPointerCapture(e.pointerId);
    const add = e.ctrlKey || e.shiftKey || e.metaKey;
    if (!hit) {
      this.drag = { box: p, add };
      return;
    }
    if (add) {
      if (!this.selected.delete(hit.id)) this.selected.add(hit.id);
    } else if (!this.selected.has(hit.id)) {
      this.selected = new Set([hit.id]);
    }
    if (!add) {
      this.drag = { from: p, s, hit };
      this.view.hold = true;
    }
    this._probe();
    this._setNet(hit.net || null);
    this._changed();
  }

  _setCursor(p) {
    this.cursor = [snap(p[0]), snap(p[1])];
  }

  _move(e) {
    const s = this._at(e);
    const p = this.view.toWorld(...s);
    this._setCursor(p);
    if (this.drag?.pan) {
      this.view.pan(s[0] - this.drag.pan[0], s[1] - this.drag.pan[1]);
      this.drag.pan = s;
    } else if (this.drag?.box) {
      this.drag.to = p;
      this.view.render();
    } else if (this.drag?.from) {
      if (!this.moving && Math.hypot(s[0] - this.drag.s[0], s[1] - this.drag.s[1]) < 4) return;
      const [dx, dy] = [snap(p[0] - this.drag.from[0]), snap(p[1] - this.drag.from[1])];
      if (this.moving?.dx === dx && this.moving?.dy === dy) return;
      let n = 0;
      const sch = transformItems(this.sch, this.selected, { point: shift(dx, dy) }, () => `new-${(n += 1)}`);
      this.moving = { dx, dy, sch, nets: resolveNets(sch) };
      this.view.render();
    } else if (this.placing) {
      this._updateGhost();
    } else if (this.tool !== "select") {
      this.hover = this._snap(p);
      this.view.render();
    }
  }

  _up() {
    const { drag, moving } = this;
    this._cancelDrag();
    if (drag?.box) {
      const ids = drag.to ? this.view.inside(drag.box, drag.to) : [];
      this.selected = new Set(drag.add ? [...this.selected, ...ids] : ids);
      this._probe();
      if (!drag.to && !drag.add) this._setNet(null);
      this._changed();
    } else if (moving && (moving.dx || moving.dy)) {
      this._transform("schCmdMove", { point: shift(moving.dx, moving.dy) });
    }
  }

  _double(e) {
    if (this.tool === "wire") this._finishWire();
    else if (this.tool === "select" && !this.placing) {
      const hit = this.view.hit(this.view.toWorld(...this._at(e)));
      if (hit?.type === "label") this._editName();
      else if (hit?.type === "symbol") this.$("pcbSchInspBody").querySelector("input")?.focus();
    }
  }

  _finishWire() {
    const { path } = this;
    this.path = null;
    this._legs = null;
    if (path?.length > 1) {
      const wires = wiresAlong(path, idAllocator(this.doc.raw));
      if (wires.length) this._commit("schCmdWire", { ...this.sch, wires: [...this.sch.wires, ...wires] });
    }
    this._changed();
  }

  _key(e) {
    const key = e.key;
    const low = key.toLowerCase();
    if (e.altKey) return false;
    if (e.ctrlKey || e.metaKey) {
      const run = {
        z: () => (e.shiftKey ? this.doc.commands.redo() : this.doc.commands.undo()),
        y: () => this.doc.commands.redo(),
        s: () => this.env.save(),
        o: () => this.env.open(),
        a: () => {
          this.selected = new Set([...this.sch.symbols, ...this.sch.wires, ...this.sch.labels].map((x) => x.id));
          this._probe();
          this._changed();
        },
      }[low];
      if (!run) return false;
      if (low === "z" || low === "y") this._cancelDrag();
      run();
      return true;
    }
    if (key === "Escape") return this.escape();
    const run = {
      s: () => this.setTool("select"),
      w: () => this.setTool("wire"),
      l: () => this.setTool("label"),
      p: () => this.setTool("power"),
      n: () => this._do("library"),
      a: () => this._do("parts"),
      e: () => this._editName(),
      r: () => this.rotate(),
      home: () => this.view.fit(),
      "+": () => this.view.zoom(1.28),
      "-": () => this.view.zoom(1 / 1.28),
      "?": () => this.env.panels.toggleHelp(),
      "/": () => {
        this.vertical = !this.vertical;
        this.view.render();
      },
      enter: () => this._finishWire(),
      delete: () => this.remove(),
      backspace: () => {
        if (!this.path) return this.remove();
        const n = this._legs?.pop();
        if (n) this.path.length -= n;
        else this.path = null;
        return this._changed();
      },
    }[low];
    if (!run) return false;
    run();
    return true;
  }

  /** One step back: dialog, gesture, tool, selection, highlight. False when nothing was left. */
  escape() {
    const help = this.$("pcbEdHelpModal");
    if (!help.classList.contains("hidden")) this.env.panels.toggleHelp(false);
    else if (this.env.closeDialogs()) return true;
    else if (this.closeSync()) return true;
    else if (this.drag) this._cancelDrag();
    else if (this.path) this.path = null;
    else if (this.placing || this.tool !== "select") this._reset();
    else if (this.selected.size || this.net) {
      this.selected.clear();
      this._probe();
      this._setNet(null);
    } else return false;
    this._changed();
    return true;
  }

  // -------------------------------------------------------------------------
  // Labels and power symbols
  // -------------------------------------------------------------------------

  _editName() {
    const l = this.sch.labels.find((x) => this.selected.has(x.id));
    if (l) this._openName({ label: l, power: l.power !== undefined });
  }

  _openName(target) {
    this._closeName();
    this._naming = target;
    this._styleSet = Boolean(target.label);
    const form = this.$("pcbSchNameForm");
    form.querySelector("strong").textContent = pcbT(target.power ? "schFormPower" : "schFormLabel");
    const board = this.doc.nets.map((n) => n.name);
    const names = [...new Set([...(target.power ? POWER_NAMES : []), ...this._schNets(), ...board])];
    this.$("pcbSchNames").replaceChildren(...names.map((n) => el("option", { value: n })));
    this.$("pcbSchName").value = target.label?.text || (target.power ? "GND" : "");
    this.$("pcbSchStyle").value = target.label?.power || "gnd";
    this.$("pcbSchStyleRow").classList.toggle("hidden", !target.power);
    form.classList.remove("hidden");
    this.$("pcbSchName").select();
    this.$("pcbSchName").focus();
  }

  _closeName() {
    const form = this.$("pcbSchNameForm");
    if (!form || form.classList.contains("hidden")) return false;
    form.classList.add("hidden");
    this._naming = null;
    this.canvas.focus({ preventScroll: true });
    return true;
  }

  _submitName() {
    const { label, at, power } = this._naming;
    const text = this.$("pcbSchName").value.trim();
    const style = power ? { power: this.$("pcbSchStyle").value } : {};
    this._closeName();
    if (label) {
      const labels = this.sch.labels.map((l) => (l.id === label.id ? { ...l, text, ...style } : l));
      this._commit("schCmdEdit", { ...this.sch, labels });
      return;
    }
    // The text runs away from the symbol or wire it stands on
    const pin = this.sch.symbols.find((s) => (s.pins || []).some((p) => samePoint(pinPoint(s, p), at)));
    const wire = this.sch.wires.find((w) => samePoint(w.a, at) || samePoint(w.b, at));
    const from = pin ? pin.x : wire ? (samePoint(wire.a, at) ? wire.b : wire.a)[0] : at[0];
    const id = idAllocator(this.doc.raw)("lbl");
    const made = { id, text, x: at[0], y: at[1], rot: !power && from > at[0] + 0.1 ? 180 : 0, ...style };
    this._commit(power ? "schCmdPower" : "schCmdLabel", { ...this.sch, labels: [...this.sch.labels, made] });
  }

  // -------------------------------------------------------------------------
  // Numbering and update
  // -------------------------------------------------------------------------

  async annotate() {
    const raw = this.doc.raw;
    if (!this.sch.symbols.length) return;
    try {
      const data = await this._post("sch_annotate");
      if (this.doc.raw !== raw) return;
      if (data.renamed) this._commit("schCmdAnnotate", schematicOf(data));
      this.env.panels.toast(pcbT(data.renamed ? "schMsgNumbered" : "schMsgNumberedNone", { n: data.renamed }));
      if (this._sync) this.openSync(this._sync.dir);
    } catch (err) {
      this.env.panels.toast(pcbT("schMsgErr", { err: err.message }));
    }
  }

  /** Compare and show the list; nothing changes before "apply". */
  async openSync(dir) {
    if (!this.doc.raw) return;
    this._reset();
    const raw = this.doc.raw;
    const sync = { dir, raw, report: null };
    this._sync = sync;
    this.$("pcbSchSyncModal").classList.remove("hidden");
    this._renderSync();
    try {
      sync.report = (await this._post("sch_diff", { direction: dir })).report;
    } catch (err) {
      sync.error = err.message;
    }
    if (this._sync === sync) {
      this._renderSync();
      this.$("pcbSchSyncClose").focus();
    }
  }

  closeSync() {
    const modal = this.$("pcbSchSyncModal");
    this._sync = null;
    if (!modal || modal.classList.contains("hidden")) return false;
    modal.classList.add("hidden");
    this.canvas.focus({ preventScroll: true });
    return true;
  }

  _boxes() {
    return [...this.$("pcbSchSyncBody").querySelectorAll("input[data-change]:not(:disabled)")];
  }

  _countSync() {
    const boxes = this._boxes();
    const n = boxes.filter((b) => b.checked).length;
    const apply = this.$("pcbSchSyncApply");
    apply.textContent = pcbT("schSyncApply", { n });
    apply.disabled = !n;
    this.$("pcbSchSyncAll").checked = n > 0 && n === boxes.length;
    this.$("pcbSchSyncAll").indeterminate = n > 0 && n < boxes.length;
    this.$("pcbSchSyncAllRow").classList.toggle("hidden", !boxes.length);
    apply.classList.toggle("hidden", !boxes.length);
  }

  _renderSync(keep = null) {
    const { dir, report, error } = this._sync;
    this.$("pcbSchSyncTitle").textContent = pcbT(dir === "to_pcb" ? "schSyncToPcb" : "schSyncToSch");
    const body = this.$("pcbSchSyncBody");
    const line = (cls, text) => el("div", { className: `pcb-sch-note ${cls}` }, text);
    const out = [];
    if (error) out.push(line("err", pcbT("schSyncErr", { err: error })));
    else if (!report) out.push(line("", pcbT("schSyncLoading")));
    else {
      const list = (n) => n.items.join(", ");
      for (const b of report.blockers) {
        const key = b.code === "empty" ? `schBlock_empty_${dir}` : `schBlock_${b.code}`;
        out.push(line("err", pcbT(key, { list: list(b) })));
      }
      for (const w of report.warnings) out.push(line("warn", pcbT(`schWarn_${w.code}`, { list: list(w) })));
      if (report.changes.length) {
        out.push(line("", pcbT("schSyncIntro")));
        out.push(el("div", { className: "pcb-sch-changes" }, ...report.changes.map((c) => this._changeRow(c, keep))));
      } else if (!report.blockers.length) out.push(line("ok", pcbT("schSyncNone")));
    }
    body.replaceChildren(...out);
    this._countSync();
  }

  _changeRow(c, keep) {
    const net = c.kind === "pin_net" || c.kind === "rename_net";
    const shown = (v) => v || (net ? pcbT("inspNetNone") : "—");
    // Removing is never proposed with a tick already set
    const checked = keep ? keep.has(c.id) : !c.blocked && c.kind !== "remove";
    const box = el("input", { type: "checkbox", checked, disabled: Boolean(c.blocked) });
    box.dataset.change = c.id;
    const name = c.kind === "rename_net" ? "" : c.pin ? `${c.refdes}.${c.pin}` : c.refdes;
    const what = c.kind === "add" ? c.to : c.kind === "remove" ? c.from : `${shown(c.from)} → ${shown(c.to)}`;
    const row = el("label", { className: `pcb-sch-change ${c.kind}` }, box,
      el("em", {}, pcbT(`schKind_${c.kind}`)), el("b", { translate: false }, name), el("span", { translate: false }, what));
    if (c.blocked) row.append(el("i", {}, pcbT(`schWhy_${c.blocked}`)));
    return row;
  }

  async applySync() {
    const sync = this._sync;
    if (!sync?.report) return;
    const { toast } = this.env.panels;
    const say = toast.bind(this.env.panels);
    if (sync.raw !== this.doc.raw) {
      await this.openSync(sync.dir);
      say(pcbT("schSyncStale"));
      return;
    }
    const approved = this._boxes().filter((b) => b.checked).map((b) => b.dataset.change);
    if (!approved.length) return;
    this.$("pcbSchSyncApply").disabled = true;
    try {
      const data = await this._post("sch_apply", { direction: sync.dir, approved });
      if (this._sync !== sync || this.doc.raw !== sync.raw) return;
      const done = sync.report.changes.filter((c) => approved.includes(c.id));
      this.closeSync();
      const toPcb = sync.dir === "to_pcb";
      const had = this.sch.symbols.length;
      this.doc.commit(pcbT(toPcb ? "schCmdToPcb" : "schCmdToSch"), data.doc);
      if (!toPcb && !had) this.view.fit();
      const newParts = toPcb && done.some((c) => c.kind === "add");
      if (newParts) this._newParts = true;
      if (newParts && this.mode === "split") this.board.fitToBoard();
      const stale = toPcb && done.some((c) => c.kind === "pin_net") && this.doc.raw.zones?.some((z) => z.fill?.length);
      say([pcbT(newParts ? "schSyncDoneParts" : "schSyncDone", { n: done.length }), stale ? pcbT("schSyncZones") : ""].join(" ").trim());
    } catch (err) {
      if (this._sync !== sync) return;
      sync.error = err.message;
      this._renderSync();
    }
  }

  // -------------------------------------------------------------------------
  // Cross highlighting
  // -------------------------------------------------------------------------

  _partOf(sym) {
    const { parts } = this.doc.raw;
    return parts.find((p) => p.sch_id === sym.id) || parts.find((p) => !this._symbolById(p.sch_id) && lower(p.refdes) === lower(sym.refdes));
  }

  _symbolById(id) {
    return id ? this.sch.symbols.find((s) => s.id === id) : undefined;
  }

  _symbolOf(part) {
    return this._symbolById(part.sch_id) || this.sch.symbols.find((s) => lower(s.refdes) === lower(part.refdes));
  }

  _revealPart(part) {
    const v = this.board;
    const [sx, sy] = v.worldToScreen(part.x, part.y);
    if (sx < 0 || sy < 0 || sx > v.cssW || sy > v.cssH) v.focusPoint(part.x, part.y, 0);
  }

  /** Selected symbols select their parts on the board. */
  _probe() {
    const ids = new Set(this.sch.symbols.filter((s) => this.selected.has(s.id)).map((s) => this._partOf(s)?.id));
    const parts = this.doc.parts.filter((p) => ids.has(p.id));
    this._probing = true;
    this.board.setSelection(parts);
    this._probing = false;
    if (parts.length && this.mode === "split") this._revealPart(parts[0]);
  }

  _setNet(net) {
    this.net = net;
    this._probing = true;
    this.board.setHighlightedNet(this.doc.nets.find((n) => lower(n.name) === lower(net))?.name || null);
    this._probing = false;
  }

  onBoardSelection() {
    if (this._probing || !this.sch) return;
    const partIds = new Set(this.board.selection.map((e) => (e.entityType === "pad" ? e.partId : e.entityType === "part" ? e.id : null)));
    const symbols = this.doc.raw.parts.filter((p) => partIds.has(p.id)).map((p) => this._symbolOf(p)).filter(Boolean);
    this.selected = new Set(symbols.map((s) => s.id));
    if (symbols.length && this.mode !== "board") this.view.reveal(symbols[0]);
    this._changed();
  }

  onBoardHighlight() {
    if (this._probing || !this.sch) return;
    const net = this.board.highlightedNet;
    this.net = net ? this._schNets().find((n) => lower(n) === lower(net)) || null : null;
    this._changed();
  }

  // -------------------------------------------------------------------------
  // Panels
  // -------------------------------------------------------------------------

  _scene() {
    const live = this.moving || this;
    let path = this.path;
    if (path && this.hover) path = [...path, ...elbow(path[path.length - 1], this.hover.at, this.vertical).slice(1)];
    return {
      sch: live.sch, nets: live.nets, selected: this.selected, net: this.net, ghost: this.ghost, path,
      box: this.drag?.box && this.drag.to ? [this.drag.box, this.drag.to] : null,
    };
  }

  _syncButtons() {
    for (const m of ["board", "sch", "split"]) {
      const b = this.$(`pcbSchView_${m}`);
      b.classList.toggle("active", m === this.mode);
      b.setAttribute("aria-pressed", String(m === this.mode));
    }
    for (const [id, , , name] of TOOLS) {
      const on = this.tool === name && !this.placing;
      this.$(id).classList.toggle("active", on);
      this.$(id).setAttribute("aria-pressed", String(on));
    }
    const some = this.selected.size > 0;
    this.$("pcbSchActRotate").disabled = !some && !this.placing;
    this.$("pcbSchActDelete").disabled = !some;
    this.$("pcbSchActEdit").disabled = !this.sch?.labels.some((l) => this.selected.has(l.id));
    this.$("pcbSchAnnotate").disabled = !this.sch?.symbols.length;
    const empty = this.sch && !this.sch.symbols.length && !this.sch.wires.length && !this.sch.labels.length && !this.placing && this.tool === "select";
    this.$("pcbSchEmpty").classList.toggle("hidden", !empty);
    this.$("pcbSchEmpty").querySelector("button").classList.toggle("hidden", !this.doc.raw?.parts?.length);
  }

  _hud() {
    const hud = this.$("pcbSchHud");
    const one = this.selected.size === 1 && this._symbolById([...this.selected][0]);
    const count = (net) => this.nets.pins.flat().filter((n) => n === net).length;
    let text = "";
    if (this.placing) text = pcbT("schHudPlace", { ref: this.placing.symbol.refdes });
    else if (this.tool === "wire") text = pcbT(this.path ? "schHudWireOn" : "schHudWire");
    else if (this.tool === "label") text = pcbT("schHudLabel");
    else if (this.tool === "power") text = pcbT("schHudPower");
    else if (this.net) text = pcbT("schHudNet", { net: this.net, n: count(this.net) });
    else if (one) text = pcbT("schHudSymbol", { ref: one.refdes, value: one.value || "—", pins: one.footprint_ref || pcbT("schInspNoFp") });
    else if (this.selected.size) text = pcbT("schHudMany", { n: this.selected.size });
    hud.classList.toggle("idle", !text);
    hud.textContent = text || pcbT("schHudSelect");
    hud.title = hud.textContent;
  }

  _inspector() {
    const body = this.$("pcbSchInspBody");
    if (!body || !this.sch) return;
    const row = (label, ...v) => el("label", { className: "pcb-ed-insp-row" }, el("span", {}, pcbT(label)), ...v);
    const text = (v) => el("span", { translate: false }, v);
    const items = [...this.sch.symbols, ...this.sch.labels, ...this.sch.wires].filter((x) => this.selected.has(x.id));
    const it = items[0];
    if (items.length !== 1) {
      const msg = items.length ? pcbT("schHudMany", { n: items.length }) : pcbT("schInspEmpty");
      body.replaceChildren(el("div", { className: "pcb-ed-insp-hint" }, msg));
      return;
    }
    const symbol = this._symbolById(it.id);
    if (!symbol) {
      const li = this.sch.labels.indexOf(it);
      const net = li >= 0 ? this.nets.labels[li] : this.nets.wires[this.sch.wires.indexOf(it)];
      const edit = el("button", { type: "button", className: "pcb-ed-btn pcb-ed-btn-xs" }, pcbT("schActEdit").replace(/ \(.*/, ""));
      edit.addEventListener("click", () => this._editName());
      body.replaceChildren(row("inspNet", text(net || pcbT("inspNetNone"))), ...(li >= 0 ? [edit] : []));
      return;
    }
    const field = (key, max) => {
      const input = el("input", { type: "text", className: "pcb-ed-insp-in", value: symbol[key] || "", maxLength: max });
      input.dataset.field = key;
      input.addEventListener("change", () => this._setField(symbol.id, key, input.value.trim()));
      return input;
    };
    const fps = Object.keys(this.doc.raw.footprints || {});
    if (symbol.footprint_ref && !fps.includes(symbol.footprint_ref)) fps.push(symbol.footprint_ref);
    const fp = el("select", { className: "pcb-ed-insp-in", translate: false },
      el("option", { value: "" }, pcbT("schInspNoFp")), ...fps.sort().map((n) => el("option", { value: n }, n)));
    fp.value = symbol.footprint_ref || "";
    fp.dataset.field = "footprint_ref";
    fp.addEventListener("change", () => this._setField(symbol.id, "footprint_ref", fp.value));
    const part = this._partOf(symbol);
    const si = this.sch.symbols.indexOf(symbol);
    const pins = symbol.pins.map((p, pi) => {
      const net = this.nets.pins[si][pi];
      const isNc = !net && p.pin_type === "no_connect";
      const b = el("button", {
        type: "button",
        className: `pcb-sch-pin${net ? "" : isNc ? " nc" : " open"}`,
        translate: false,
      }, el("b", {}, p.name && p.name !== p.num ? `${p.num} ${p.name}` : p.num),
      el("span", {}, net || (isNc ? pcbT("schPinNc") : pcbT("inspNetNone"))));
      b.dataset.pinNum = p.num;
      if (!net) b.title = pcbT(isNc ? "schTtlUnmarkNc" : "schTtlMarkNc");
      b.addEventListener("click", () => {
        if (net) {
          this._setNet(net);
          this._hud();
          this.view.render();
        } else {
          this._togglePinNc(symbol.id, pi);
        }
      });
      return b;
    });
    body.replaceChildren(
      row("inspRefdes", field("refdes", 24)), row("inspValue", field("value", 80)), row("inspFootprint", fp),
      el("div", { className: "pcb-ed-insp-hint" }, part ? pcbT("schOnBoard", { ref: part.refdes }) : pcbT("schNotOnBoard")),
      el("div", { className: "pcb-sch-pins-head" }, pcbT("schInspPins")), el("div", { className: "pcb-sch-pins" }, ...pins),
    );
  }

  _setField(id, key, value) {
    const s = this._symbolById(id);
    if (!s || (s[key] || "") === value) return;
    let refuse = "";
    if (key === "refdes" && !/^[A-Za-z][^\s?]*\??$/.test(value)) refuse = pcbT("schMsgBadRef");
    if (key === "footprint_ref" && value) {
      const pads = new Set(this.doc.raw.footprints[value]?.pads.map((p) => p.num));
      const si = this.sch.symbols.indexOf(s);
      const lost = s.pins.find((p, pi) => this.nets.pins[si][pi] && !pads.has(p.num));
      if (lost) refuse = pcbT("schMsgFpPins", { fp: value, pin: lost.num });
    }
    if (refuse) {
      this.env.panels.toast(refuse);
      this._inspector();
      return;
    }
    const next = { ...s, [key]: value };
    this._commit("schCmdEdit", { ...this.sch, symbols: this.sch.symbols.map((x) => (x === s ? next : x)) });
  }

  _togglePinNc(id, pinIndex) {
    const s = this._symbolById(id);
    const pin = s?.pins?.[pinIndex];
    if (!pin) return;
    const nextSym = { ...s, pins: s.pins.map((p, i) => (i === pinIndex ? togglePinNc(p) : p)) };
    this._commit("schCmdEdit", { ...this.sch, symbols: this.sch.symbols.map((x) => (x === s ? nextSym : x)) });
  }

  refreshTexts() {
    const set = (id, key) => (this.$(id).textContent = pcbT(key));
    const title = (id, key) => (this.$(id).title = pcbT(key));
    for (const [m, name] of [["board", "Board"], ["sch", "Sch"], ["split", "Split"]]) {
      set(`pcbSchView_${m}`, `schView${name}`);
      title(`pcbSchView_${m}`, `schTtlView${name}`);
    }
    for (const [id, , key] of [...TOOLS, ...ACTIONS]) {
      title(id, key);
      this.$(id).setAttribute("aria-label", pcbT(key));
    }
    for (const name of ["Annotate", "ToPcb", "ToSch"]) {
      set(`pcbSch${name}`, `schBtn${name}`);
      title(`pcbSch${name}`, `schTtl${name}`);
    }
    const empty = this.$("pcbSchEmpty").children;
    ["schEmpty", "schEmptyHint", "schEmptyBtn"].forEach((k, i) => (empty[i].textContent = pcbT(k)));
    set("pcbSchNameLbl", "schFormName");
    set("pcbSchStyleLbl", "schFormStyle");
    set("pcbSchNameCancel", "btnCancel");
    set("pcbSchNameOk", "btnOk");
    this.$("pcbSchStyle").options[0].textContent = pcbT("schStyleGnd");
    this.$("pcbSchStyle").options[1].textContent = pcbT("schStyleSupply");
    if (this._naming) this.$("pcbSchNameForm").querySelector("strong").textContent = pcbT(this._naming.power ? "schFormPower" : "schFormLabel");
    set("pcbSchSyncClose", "helpClose");
    this.$("pcbSchSyncAllRow").querySelector("span").textContent = pcbT("schSyncAll");
    set("pcbSchInspTitle", "schInspTitle");
    if (this._sync) this._renderSync(new Set(this._boxes().filter((b) => b.checked).map((b) => b.dataset.change)));
    this._changed();
  }

  /** Sheet position in window coordinates (for tests). */
  clientPoint(x, y) {
    const r = this.canvas.getBoundingClientRect();
    const [sx, sy] = this.view.toScreen(x, y);
    return [r.left + sx, r.top + sy];
  }

  /** Extent of a symbol on the sheet (for tests). */
  boxOf(id) {
    return symbolsBox(this._symbolById(id));
  }
}

function within(v, a, b) {
  return v >= Math.min(a, b) && v <= Math.max(a, b);
}
