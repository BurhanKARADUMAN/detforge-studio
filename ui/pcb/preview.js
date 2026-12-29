// Board preview over the editor: realistic 2D (one side at a time), interactive 3D, and the board in
// its detector assembly (assembly.js).
// The first two are read-only: they show the open document and follow its changes. Mask color and pad finish are
// display choices kept in the browser; the document is not touched.

import { PcbAssembly } from "./assembly.js";
import { pointInPolygon } from "./doc.js";
import { pcbT } from "./i18n.js";
import { FINISHES, MASKS, buildSide, paintSide, resolveFinish } from "./realistic.js";
import { SimLegend, sampleMap, valueText } from "./sim_map.js";
import { Board3D, parseObj, placeModel } from "./view3d.js";

const LOOK_KEY = "df_pcb_look";
const MODEL_PATH = /^library\/user_parts\/([a-z0-9_]+\/[A-Za-z0-9_~-][A-Za-z0-9._~-]*)\/model\.obj$/;

const el = (tag, props = {}, ...children) => {
  const e = document.createElement(tag);
  for (const [k, v] of Object.entries(props)) {
    if (k in e && k !== "translate") e[k] = v;
    else e.setAttribute(k, v);
  }
  e.append(...children);
  return e;
};

function loadLook() {
  const look = { mask: "green", finish: "doc" };
  try {
    const saved = JSON.parse(localStorage.getItem(LOOK_KEY) || "{}");
    if (MASKS[saved.mask]) look.mask = saved.mask;
    if (["doc", "gold", "hasl"].includes(saved.finish)) look.finish = saved.finish;
  } catch (_) { /* storage is blocked or damaged: defaults */ }
  return look;
}

export class PcbPreview {
  /** `main` is the editor area the preview covers; `onToggle(open)` reports open and close. */
  constructor(main, getDoc, onToggle) {
    this.getDoc = getDoc;
    this.onToggle = onToggle;
    this.look = loadLook();
    this.mode = "3d";
    this.side = "top";
    this.isOpen = false;
    this.sim = null; // board simulation panel (sim.js): its colour map is shown here too
    this.tools = null; // editor tools: undo, redo and part fields from the assembly
    this.cam2 = { cx: 0, cy: 0, s: 10 };
    this.sides = null;
    this.models = new Map(); // library id -> { state: "loading" | "ready" | "error", raw, placement, notes, error }
    this._raf = 0;
    this._drag = null;
    this._build(main);
    this.refreshTexts();
  }

  _build(main) {
    const button = (id, run) => {
      const b = el("button", { id, type: "button", className: "pcb-ed-btn pcb-ed-btn-xs" });
      b.addEventListener("click", run);
      return b;
    };
    const canvas = (id) => el("canvas", { id, tabIndex: 0, className: "pcb-pv-canvas" });
    this.b2d = button("pcbPv2d", () => this.setMode("2d"));
    this.b3d = button("pcbPv3d", () => this.setMode("3d"));
    this.bAsm = button("pcbPvAsm", () => this.setMode("asm"));
    this.bTop = button("pcbPvTop", () => this.showSide("top"));
    this.bBottom = button("pcbPvBottom", () => this.showSide("bottom"));
    this.bOut = button("pcbPvZoomOut", () => this.zoom(1 / 1.28));
    this.bIn = button("pcbPvZoomIn", () => this.zoom(1.28));
    this.bFit = button("pcbPvFit", () => this.fit());
    this.bClose = button("pcbPvClose", () => this.close());
    for (const [b, text] of [[this.bOut, "−"], [this.bIn, "+"]]) {
      b.setAttribute("translate", "no");
      b.textContent = text;
    }
    this.selMask = el("select", { id: "pcbPvMask" });
    this.selFinish = el("select", { id: "pcbPvFinish" });
    this.selMask.addEventListener("change", () => this.setLook({ mask: this.selMask.value }));
    this.selFinish.addEventListener("change", () => this.setLook({ finish: this.selFinish.value }));
    this.selMap = el("select", { id: "pcbPvMap" });
    this.selMap.addEventListener("change", () => this.sim?.setMapKind(this.selMap.value));
    this.selMapCase = el("select", { id: "pcbPvMapCase", className: "hidden" });
    this.selMapCase.addEventListener("change", () => this.sim?.setMapCase(this.selMapCase.value));
    this.lblMapOpacity = el("span");
    this.rngMapOpacity = el("input", { id: "pcbPvMapOpacity", type: "range", min: "15", max: "100", step: "5", value: "65" });
    this.rngMapOpacity.addEventListener("input", () => this.sim?.setMapOpacity(Number(this.rngMapOpacity.value) / 100));
    this.valMapOpacity = el("span", { id: "pcbPvMapOpacityVal", className: "pcb-sim-opval", translate: "no" });
    this.ctrlMapOpacity = el("label", { className: "pcb-pv-ctrl hidden" }, this.lblMapOpacity, this.rngMapOpacity, this.valMapOpacity);
    this.lblMap = el("span");
    this.ctrlMap = el("label", { className: "pcb-pv-ctrl hidden" }, this.lblMap, this.selMap, this.selMapCase);
    this.lblMask = el("span");
    this.lblFinish = el("span");
    this.c2 = canvas("pcbPvCanvas2d");
    this.c3 = canvas("pcbPvCanvas3d");
    this.message = el("div", { id: "pcbPvMessage", className: "pcb-pv-message hidden" });
    this.message.setAttribute("role", "status");
    this.tip = el("div", { id: "pcbPvTip", className: "pcb-pv-tip hidden" });
    this.stage = el("div", { className: "pcb-pv-stage" }, this.c2, this.c3, this.message, this.tip);
    this.listTitle = el("div", { className: "pcb-ed-pane-head" });
    this.note = el("div", { id: "pcbPvNote", className: "pcb-pv-note" });
    this.list = el("div", { id: "pcbPvList", className: "pcb-ed-pane-body" });
    this.aside = el("aside", { className: "pcb-pv-bodies" }, this.listTitle, this.note, this.list);
    this.root = el(
      "div", { id: "pcbEdPreview", className: "pcb-pv hidden" },
      el(
        "div", { className: "pcb-pv-bar" },
        this.b2d, this.b3d, this.bAsm, el("span", { className: "pcb-ed-st-sep" }), this.bTop, this.bBottom,
        this.ctrlMap, this.ctrlMapOpacity,
        el("label", { className: "pcb-pv-ctrl" }, this.lblMask, this.selMask),
        el("label", { className: "pcb-pv-ctrl" }, this.lblFinish, this.selFinish),
        el("span", { className: "pcb-ed-top-spacer" }), this.bOut, this.bIn, this.bFit, this.bClose,
      ),
      el("div", { className: "pcb-pv-main" }, this.stage, this.aside),
    );
    this.legend = new SimLegend(this.root, "pcbPvLegend");
    this.root.insertBefore(this.legend.root, this.root.lastElementChild.previousElementSibling); // between bar and board
    main.append(this.root);
    this.asm = new PcbAssembly({
      stage: this.stage,
      main: this.root.lastElementChild,
      getDoc: this.getDoc,
      getTools: () => this.tools,
      getMap: () => this.sim?.map || null,
      hasMaps: () => Boolean(this.sim?.mapKinds().length),
      toast: (text) => this.tools?.ui.message(text),
      refresh: () => this.refresh(),
      requestRender: () => this.requestRender(),
      moved: () => { this._fitted = null; this._syncSide(); },
      refit: (keep = false) => {
        if (this._fitted) this.fit(this._fitted);
        else if (!keep) this.fit();
        this.requestRender();
      },
    });
    for (const c of [this.c2, this.c3, this.asm.canvas]) this._bindCanvas(c);
    this.root.addEventListener("keydown", (e) => this._key(e));
    new ResizeObserver(() => {
      if (!this.isOpen || !this.stage.clientWidth) return;
      if (this._fitted) this.fit(this._fitted);
      else this.requestRender();
    }).observe(this.stage);
  }

  _bindCanvas(c) {
    c.addEventListener("contextmenu", (e) => e.preventDefault());
    c.addEventListener("wheel", (e) => {
      e.preventDefault();
      this.zoom(e.deltaY < 0 ? 1.18 : 1 / 1.18, e.offsetX, e.offsetY);
    }, { passive: false });
    c.addEventListener("pointerdown", (e) => {
      c.focus({ preventScroll: true });
      this._drag = { x: e.clientX, y: e.clientY, pan: e.button !== 0 || e.shiftKey };
      this.tip.classList.add("hidden");
      try { c.setPointerCapture(e.pointerId); } catch (_) { /* pointer is already gone */ }
    });
    c.addEventListener("pointermove", (e) => {
      if (!this._drag) {
        this._hover(e);
        return;
      }
      const [dx, dy] = [e.clientX - this._drag.x, e.clientY - this._drag.y];
      this._drag.x = e.clientX;
      this._drag.y = e.clientY;
      if (!dx && !dy) return;
      this._fitted = null;
      if (c === this.c2) {
        this.cam2.cx -= ((this.side === "bottom" ? -1 : 1) * dx) / this.cam2.s;
        this.cam2.cy += dy / this.cam2.s;
      } else if (this._drag.pan) this.gl.pan(dx, dy);
      else {
        this.gl.orbit(dx, dy);
        this._syncSide();
      }
      this.requestRender();
    });
    for (const t of ["pointerup", "pointercancel"]) c.addEventListener(t, () => { this._drag = null; });
    c.addEventListener("pointerleave", () => {
      this.tip.classList.add("hidden");
      this.legend.setValue(null);
    });
  }

  _key(e) {
    if (e.altKey && !e.ctrlKey && e.code === "Digit3") {
      this.close();
      e.preventDefault();
      e.stopPropagation();
      return;
    }
    const typing = e.target.tagName === "INPUT" && e.target.type === "text";
    if ((e.ctrlKey || e.metaKey) && !e.altKey && !typing && /^[zy]$/i.test(e.key)) {
      if (e.key.toLowerCase() === "y" || e.shiftKey) this.tools?.redo();
      else this.tools?.undo();
      e.preventDefault();
      e.stopPropagation();
      return;
    }
    if (e.ctrlKey || e.metaKey || e.altKey || /^(SELECT|INPUT)$/.test(e.target.tagName)) return;
    const run = {
      Escape: () => this.close(),
      Home: () => this.fit(),
      "+": () => this.zoom(1.28),
      "=": () => this.zoom(1.28),
      "-": () => this.zoom(1 / 1.28),
      2: () => this.setMode("2d"),
      3: () => this.setMode("3d"),
      4: () => this.setMode("asm"),
      f: () => this.showSide(this.side === "top" ? "bottom" : "top"),
    }[e.key.length === 1 ? e.key.toLowerCase() : e.key];
    if (!run) return;
    run();
    e.preventDefault();
    e.stopPropagation();
  }

  get _canvas() {
    return { "2d": this.c2, "3d": this.c3, asm: this.asm.canvas }[this.mode];
  }

  /** 3D view of the current mode. */
  get gl() {
    return this.mode === "asm" ? this.asm.view : this.board;
  }

  open(mode = this.mode) {
    // A model that could not be read before may have been downloaded since
    for (const [id, m] of this.models) if (m.state === "error") this.models.delete(id);
    this.isOpen = true;
    this.root.classList.remove("hidden");
    this.onToggle(true);
    this.setMode(mode);
  }

  close() {
    if (!this.isOpen) return;
    this.isOpen = false;
    this.root.classList.add("hidden");
    this.onToggle(false);
  }

  toggle() {
    if (this.isOpen) this.close();
    else this.open();
  }

  setMode(mode) {
    this.mode = mode;
    const is3d = mode === "3d";
    const paint = (ctx, side, px) => Boolean(this.sim?.paintFace(ctx, side, px));
    // The WebGL context is created on first use only
    if (is3d && !this.board) {
      this.board = new Board3D(this.c3, () => this.refresh());
      this.board.overlay = paint;
    }
    this.asm.open(mode === "asm");
    if (this.asm.view) this.asm.view.overlay = paint;
    this.c2.classList.toggle("hidden", mode !== "2d");
    this.c3.classList.toggle("hidden", !is3d);
    this.aside.classList.toggle("hidden", !is3d);
    this.tip.classList.add("hidden");
    this.refresh();
    this.fit(mode === "2d" ? this.side : "free");
    this._canvas.focus({ preventScroll: true });
  }

  showSide(side) {
    this.side = side;
    this.fit(side);
  }

  setLook(patch) {
    Object.assign(this.look, patch);
    try { localStorage.setItem(LOOK_KEY, JSON.stringify(this.look)); } catch (_) { /* not kept */ }
    this.refresh();
  }

  /** Fit the view: `how` is "top", "bottom" or (3D only) "free". */
  fit(how = this.mode === "2d" ? this.side : "free") {
    this._fitted = how;
    if (this.mode !== "2d") {
      this.gl.fit(how);
      this._syncSide();
    } else {
      const poly = this.getDoc().outlinePoly;
      const [xs, ys] = [poly.map((p) => p[0]), poly.map((p) => p[1])];
      const box = [Math.min(...xs), Math.min(...ys), Math.max(...xs), Math.max(...ys)];
      if (box.every(Number.isFinite)) {
        const [w, h] = [Math.max(1, box[2] - box[0]), Math.max(1, box[3] - box[1])];
        this.cam2 = {
          cx: 0.5 * (box[0] + box[2]), cy: 0.5 * (box[1] + box[3]),
          s: Math.min(Math.max(60, this.stage.clientWidth - 48) / w, Math.max(60, this.stage.clientHeight - 48) / h),
        };
      }
      this._syncSide();
    }
    this.requestRender();
  }

  zoom(factor, px = null, py = null) {
    this._fitted = null;
    if (this.mode !== "2d") this.gl.zoom(factor);
    else {
      const c = this.cam2;
      const s = Math.max(0.25, Math.min(400, c.s * factor));
      const k = 1 / c.s - 1 / s;
      if (px !== null) {
        c.cx += (this.side === "bottom" ? -1 : 1) * (px - 0.5 * this.c2.clientWidth) * k;
        c.cy -= (py - 0.5 * this.c2.clientHeight) * k;
      }
      c.s = s;
    }
    this.requestRender();
  }

  /** The side buttons follow the 3D camera. */
  _syncSide() {
    if (this.mode !== "2d") this.side = this.gl.viewSide();
    for (const [b, on] of [
      [this.b2d, this.mode === "2d"], [this.b3d, this.mode === "3d"], [this.bAsm, this.mode === "asm"],
      [this.bTop, this.side === "top"], [this.bBottom, this.side === "bottom"],
    ]) {
      b.classList.toggle("active", on);
      b.setAttribute("aria-pressed", String(on));
    }
    this._syncMap();
  }

  /** Choice of maps and colour scale; the scale names the layer of the face in view. */
  _syncMap() {
    const kinds = this.sim?.mapKinds() || [];
    this.ctrlMap.classList.toggle("hidden", !kinds.length);
    this.selMap.replaceChildren(...["", ...kinds].map((k) => el("option", {
      value: k, textContent: pcbT(k ? `simQ_${k}` : "simMapOff"),
    })));
    const map = this.sim?.map || null;
    this.selMap.value = map?.kind || "";
    this.selMapCase.replaceChildren(...[["hottest", "simMapHot"], ["coldest", "simMapCold"]].map(([v, k]) => el("option", {
      value: v, textContent: pcbT(k),
    })));
    this.selMapCase.value = this.sim?.mapCase || "hottest";
    this.selMapCase.classList.toggle("hidden", !map || !this.sim?.hasThermalCaseChoice());
    const pct = Math.round(100 * (this.sim?.getMapOpacity() ?? 1));
    this.rngMapOpacity.value = String(pct);
    this.valMapOpacity.textContent = `${pct} %`;
    this.ctrlMapOpacity.classList.toggle("hidden", !map);
    const layer = this.side === "top" ? "F.Cu" : "B.Cu";
    this.legend.show(map, layer, map && !map.layers.has(layer) ? pcbT("simNoLayer") : pcbT(this.mode === "2d" ? "simFaceNote" : "simFacesNote"));
  }

  /** The map of the simulation panel changed: only the faces are painted again. */
  refreshMap() {
    if (!this.isOpen) return;
    this._syncMap();
    if (this.mode !== "2d" && this.sides && this.gl.ready) this.gl.setLook(this.sides, this._paintLook());
    this.requestRender();
  }

  /** Another document was loaded: show all of it. */
  showDocument() {
    this.asm.reset();
    if (!this.isOpen) return;
    this.refresh();
    this.fit();
  }

  /** Rebuild from the document; called after every edit while the preview is open. */
  refresh() {
    if (!this.isOpen) return;
    const doc = this.getDoc();
    const hasBoard = doc.outlinePoly.length >= 3;
    const noGl = this.mode !== "2d" && !this.gl.ready;
    const text = !hasBoard ? pcbT("pvNoOutline") : noGl ? pcbT(this.mode === "asm" ? "asmNoWebgl" : "pvNoWebgl") : "";
    this.message.textContent = text;
    this.message.classList.toggle("hidden", !text);
    this.sides = hasBoard ? { top: buildSide(doc, "top"), bottom: buildSide(doc, "bottom") } : null;
    this.finish = resolveFinish(doc.raw, this.look.finish);
    this._fillSelects();
    this._syncMap();
    if (this.mode === "3d") {
      if (!text) {
        this._scene(doc);
        this._renderList(doc);
      }
      this.aside.classList.toggle("hidden", Boolean(text));
    }
    if (this.mode === "asm") {
      this.asm.refresh(this.sides, this._paintLook(), hasBoard);
      this.asm.aside.classList.toggle("hidden", !hasBoard);
    }
    this.requestRender();
  }

  _paintLook() {
    return { mask: this.look.mask, finish: this.finish.key };
  }

  _scene(doc) {
    const use = new Map();
    for (const part of doc.parts) {
      const id = MODEL_PATH.exec(part.model3d || "")?.[1];
      if (!id) continue;
      const m = this.models.get(id);
      if (!m) this._loadModel(id);
      else if (m.state === "ready") {
        // The seat of a model depends on the middle of the pads, so that is part of the key
        const center = padCenter(doc.raw.footprints?.[part.footprintRef]);
        const key = `${id}|${center}`;
        if (!this.board.models.has(key)) {
          this.board.models.set(key, placeModel(m.raw, m.placement, center));
        }
        use.set(part.id, key);
      }
    }
    this.board.setScene(doc, this.sides, this._paintLook(), use);
  }

  async _loadModel(id) {
    const m = { state: "loading" };
    this.models.set(id, m);
    try {
      const res = await fetch("/api/parts/model", {
        method: "POST", headers: { "Content-Type": "application/json" }, body: JSON.stringify({ id }),
      });
      const data = await res.json().catch(() => ({}));
      m.missing = res.status === 404;
      if (!res.ok) throw new Error(data.error || `HTTP ${res.status}`);
      Object.assign(m, { raw: parseObj(data.obj), placement: data.placement, notes: data.notes || [], state: "ready" });
    } catch (err) {
      Object.assign(m, { state: "error", error: err?.message || String(err) });
    }
    if (this.isOpen && this.mode === "3d") this.refresh();
  }

  /** What the body of a part is and where it comes from, for the list and the pointer label. */
  _describe(entry, part) {
    const id = MODEL_PATH.exec(part.model3d || "")?.[1];
    const m = this.models.get(id);
    const size = entry.size?.map((v) => String(Number(v.toFixed(2))));
    const lines = [];
    if (entry.kind === "obj") {
      lines.push(pcbT("pvObjSize", { x: size[0], y: size[1], z: size[2] }));
      if (entry.offsetIgnored !== null) lines.push(pcbT("pvOffset", { mm: entry.offsetIgnored.toFixed(2) }));
      if (m.notes.length) lines.push(pcbT("pvChanged"));
      if (id.startsWith("easyeda")) lines.push(pcbT("pvPersonal"));
    } else {
      if (entry.kind === "generated") {
        lines.push(pcbT(entry.from === "fab" ? "pvFromFab" : "pvFromCourtyard", { x: size[0], y: size[1] }));
        lines.push(pcbT("pvHeight", { z: size[2] }));
      } else lines.push(pcbT("pvNoSize"));
      if (m?.state === "loading") lines.push(pcbT("pvObjLoading"));
      else if (m?.state === "error") lines.push(m.missing ? pcbT("pvObjMissing") : pcbT("pvObjError", { err: m.error }));
      else if (part.model3d && !id) lines.push(pcbT("pvObjOther", { file: part.model3d }));
    }
    return { tag: pcbT({ obj: "pvTagObj", generated: "pvTagGenerated", none: "pvTagNone" }[entry.kind]), lines };
  }

  _renderList(doc) {
    this.list.replaceChildren();
    const count = { obj: 0, generated: 0, none: 0 };
    const parts = new Map(doc.parts.map((p) => [p.id, p]));
    this.info = new Map();
    for (const entry of this.board.parts) {
      count[entry.kind] += 1;
      const info = this._describe(entry, parts.get(entry.id));
      this.info.set(entry.id, info);
      const row = el(
        "div", { className: `pcb-pv-row ${entry.kind}` },
        el("b", { textContent: entry.refdes, translate: "no" }), el("i", { textContent: info.tag }),
        ...info.lines.map((t) => el("span", { textContent: t })),
      );
      row.dataset.part = entry.refdes;
      row.dataset.kind = entry.kind;
      this.list.append(row);
    }
    this.note.textContent = [
      pcbT("pvCount", { gen: count.generated, obj: count.obj, none: count.none }),
      count.generated ? pcbT("pvGeneratedNote") : "",
    ].join(" ").trim();
  }

  /** Board point under the pointer in the current mode, with its side. */
  _facePoint(e) {
    if (this.mode !== "2d") return this.gl?.ready ? this.gl.facePoint(e.offsetX, e.offsetY) : null;
    const { cx, cy, s } = this.cam2;
    const k = this.side === "bottom" ? -1 : 1;
    const x = cx + (k * (e.offsetX - 0.5 * this.c2.clientWidth)) / s;
    const y = cy - (e.offsetY - 0.5 * this.c2.clientHeight) / s;
    return pointInPolygon(x, y, this.getDoc().outlinePoly) ? { x, y, side: this.side } : null;
  }

  _hover(e) {
    if (this.mode === "asm") {
      const seen = this.asm.hover(e.offsetX, e.offsetY);
      this.legend.setValue(seen?.face || null);
      this._showTip(e, seen?.text || "");
      return;
    }
    const hit = this.mode === "3d" && this.board?.ready ? this.board.pick(e.offsetX, e.offsetY) : null;
    const face = hit || !this.sim?.map ? null : this._facePoint(e);
    const point = face && { x: face.x, y: face.y, layer: face.side === "top" ? "F.Cu" : "B.Cu" };
    this.legend.setValue(point);
    const info = hit && this.info.get(hit.id);
    this._showTip(e, hit
      ? `${hit.refdes} · ${info.tag} · ${info.lines.join(" · ")}`
      : point ? valueText(this.sim.map, sampleMap(this.sim.map, point.layer, point.x, point.y)) : "");
  }

  _showTip(e, text) {
    this.tip.classList.toggle("hidden", !text);
    if (!text) return;
    this.tip.textContent = text;
    const [w, h] = [this.tip.offsetWidth, this.tip.offsetHeight];
    this.tip.style.left = `${Math.max(4, Math.min(this.stage.clientWidth - w - 4, e.offsetX + 14))}px`;
    this.tip.style.top = `${e.offsetY + h + 20 > this.stage.clientHeight ? e.offsetY - h - 8 : e.offsetY + 16}px`;
  }

  requestRender() {
    if (this._raf || !this.isOpen) return;
    this._raf = requestAnimationFrame(() => {
      this._raf = 0;
      this.renderNow();
    });
  }

  renderNow() {
    if (!this.isOpen || !this.sides) {
      this.c2.width = this.c2.width; // a document without a board edge has nothing to show
      return;
    }
    if (this.mode === "3d") {
      this.board.render();
      return;
    }
    if (this.mode === "asm") {
      this.asm.renderNow();
      return;
    }
    const dpr = Math.min(window.devicePixelRatio || 1, 2);
    const [w, h] = [this.c2.clientWidth, this.c2.clientHeight];
    const [pw, ph] = [Math.round(w * dpr), Math.round(h * dpr)];
    if (this.c2.width !== pw || this.c2.height !== ph) [this.c2.width, this.c2.height] = [pw, ph];
    const ctx = this.c2.getContext("2d");
    ctx.setTransform(1, 0, 0, 1, 0, 0);
    ctx.clearRect(0, 0, pw, ph);
    const { cx, cy, s } = this.cam2;
    const k = this.side === "bottom" ? -1 : 1; // the bottom is shown as seen from below
    ctx.setTransform(k * dpr * s, 0, 0, -dpr * s, dpr * (0.5 * w - k * cx * s), dpr * (0.5 * h + cy * s));
    paintSide(ctx, this.sides[this.side], this._paintLook());
    ctx.globalCompositeOperation = "source-atop"; // holes stay open
    this.sim?.paintFace(ctx, this.side, 1 / s);
    ctx.globalCompositeOperation = "source-over";
  }

  _fillSelects() {
    const fill = (sel, options, value) => {
      sel.replaceChildren(...options.map(([v, text]) => el("option", { value: v, textContent: text })));
      sel.value = value;
    };
    fill(this.selMask, Object.keys(MASKS).map((m) => [m, pcbT(`pvMask_${m}`)]), this.look.mask);
    const own = this.getDoc()?.raw?.board?.stackup?.surface_finish;
    const auto = resolveFinish(this.getDoc()?.raw);
    const label = !own ? pcbT("pvFinishMissing") : pcbT(auto.known ? "pvFinishDoc" : "pvFinishUnknown", { name: own });
    fill(this.selFinish, [["doc", label], ["gold", pcbT("pvFinishGold")], ["hasl", pcbT("pvFinishHasl")]], this.look.finish);
    this.selFinish.title = label;
  }

  refreshTexts() {
    const set = (node, key, title) => {
      if (key) node.textContent = pcbT(key);
      if (title) {
        node.title = pcbT(title);
        node.setAttribute("aria-label", pcbT(title));
      }
    };
    set(this.b2d, "pvBtn2d", "pvTtl2d");
    set(this.b3d, "pvBtn3d", "pvTtl3d");
    set(this.bAsm, "asmBtn", "asmTtl");
    set(this.bTop, "pvTop", "pvTtlTop");
    set(this.bBottom, "pvBottom", "pvTtlBottom");
    set(this.bOut, null, "btnZoomOut");
    set(this.bIn, null, "btnZoomIn");
    set(this.bFit, "btnFit", "pvTtlFit");
    set(this.bClose, "pvClose", "pvTtlClose");
    set(this.lblMask, "pvMask");
    set(this.lblFinish, "pvFinish");
    set(this.lblMap, "simMap");
    set(this.lblMapOpacity, "simMapOpacity");
    this.selMapCase.setAttribute("aria-label", pcbT("simMapCase"));
    this.rngMapOpacity.setAttribute("aria-label", pcbT("simMapOpacity"));
    set(this.listTitle, "pvBodies");
    this.c2.setAttribute("aria-label", pcbT("pvTtl2d"));
    this.c3.setAttribute("aria-label", pcbT("pvTtl3d"));
    this.asm.canvas.setAttribute("aria-label", pcbT("asmTtl"));
    this._fillSelects();
    this.refresh();
  }

  /** Colors in use and what the 3D scene is made of (tests). */
  stats() {
    return {
      mode: this.mode, side: this.side, look: { ...this.look }, webgl: Boolean(this.board?.ready),
      mask: MASKS[this.look.mask], pad: FINISHES[this.finish?.key],
      cam: this.board && { ...this.board.cam, target: [...this.board.cam.target] },
      parts: (this.board?.parts || []).map(({ refdes, kind, from, size, box, offsetIgnored }) => ({ refdes, kind, from, size, box, offsetIgnored })),
      thickness: this.board?.scene?.thick,
    };
  }
}

/** Middle of the pads of a footprint, where its part sits. */
function padCenter(fp) {
  const pads = fp?.pads || [];
  if (!pads.length) return [0, 0];
  return ["x", "y"].map((k) => 0.5 * (Math.min(...pads.map((p) => p[k])) + Math.max(...pads.map((p) => p[k]))));
}
