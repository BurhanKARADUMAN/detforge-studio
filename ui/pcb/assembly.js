// Detector assembly mode of the board preview: crystal, coupling, SiPM, board and box in one frame.
//
// The panel edits the inputs of assembly_model.js (kept in the document, so undo works), asks the
// server for the check after every change, and shows its findings. The 3D view draws the meshes of
// that same answer. A click on a finding brings the view there.

import { ASM_SIZES } from "./assembly_i18n.js";
import { FACES, asmInputs, asmRequest, exampleAssembly, freeId, inputPath, seatedCrystal, serverText } from "./assembly_model.js";
import { Assembly3D, GROUPS } from "./assembly3d.js";
import { EDA_THEME } from "./doc.js";
import { currentPcbLang, pcbT } from "./i18n.js";
import { getAt, parseRange, setAt } from "./sim_inputs.js";
import { sampleMap, valueText } from "./sim_map.js";

const C = EDA_THEME.asm;
const TABS = ["result", "sizes", "view"];
const AXES = ["x", "y", "z"];
const PAIRS = ["part_enclosure", "part_crystal", "board_enclosure", "board_standoff", "board_crystal", "crystal_enclosure", "sipm_enclosure"];
const CHECK_DELAY_MS = 200;
const SNAP_PX = 10;
const MIN_CLEARANCE_MM = 0.2; // default limit of the server check

const el = (tag, props = {}, ...children) => {
  const e = document.createElement(tag);
  for (const [k, v] of Object.entries(props)) {
    if (k === "data") Object.assign(e.dataset, v);
    else if (k in e && k !== "translate") e[k] = v;
    else e.setAttribute(k, v);
  }
  e.append(...children);
  return e;
};
const mm = (v, digits = 2) => {
  const s = Number(v).toFixed(digits);
  return Number(s) === 0 ? (0).toFixed(digits) : s;
};
const sub = (a, b) => a.map((v, k) => v - b[k]);

export class PcbAssembly {
  /** `host` gives `stage`, `main`, `getDoc()`, `getTools()`, `getMap()`, `requestRender()`, `refit()`. */
  constructor(host) {
    this.host = host;
    this.view = null; // the WebGL context is created on first use only
    this.answer = null;
    this.stamp = ""; // request of the shown answer
    this.asked = ""; // request on its way
    this.errors = [];
    this.tab = "result";
    this.partId = "";
    this.measure = { on: false, a: null, b: null };
    this.mark = null; // shown finding: { key, point, id, rays }
    this.stl = null; // outcome of the last export: { ok, text }
    this.piece = "body";
    this._seq = 0;
    this._timer = 0;
    this._build();
  }

  get raw() {
    return this.host.getDoc().raw;
  }

  get stale() {
    return Boolean(this.answer) && (this.stamp !== this.asked || this.errors.length > 0);
  }

  _build() {
    this.canvas = el("canvas", { id: "pcbPvCanvasAsm", tabIndex: 0, className: "pcb-pv-canvas hidden" });
    this.overlay = el("canvas", { id: "pcbAsmOverlay", className: "pcb-asm-overlay hidden" });
    this.badge = el("div", { id: "pcbAsmBadge", className: "pcb-asm-badge hidden" });
    // After the canvases of the other modes: the message and the pointer label have to stay on top
    this.host.stage.querySelector("#pcbPvCanvas3d").after(this.canvas, this.overlay, this.badge);
    this.status = el("div", { id: "pcbAsmStatus", className: "pcb-asm-status" });
    this.status.setAttribute("role", "status");
    this.tabs = el("div", { className: "pcb-asm-tabs" }, ...TABS.map((t) => {
      const b = el("button", { type: "button", className: "pcb-ed-btn pcb-ed-btn-xs", data: { asmTab: t } });
      b.addEventListener("click", () => this.showTab(t));
      return b;
    }));
    this.panes = Object.fromEntries(TABS.map((t) => [t, el("div", { className: "pcb-asm-pane", data: { pane: t } })]));
    this.aside = el("aside", { id: "pcbAsm", className: "pcb-asm hidden" }, this.tabs, this.status, ...Object.values(this.panes));
    this.host.main.append(this.aside);

    let down = null;
    this.canvas.addEventListener("pointerdown", (e) => { down = e.button === 0 ? [e.clientX, e.clientY] : null; });
    this.canvas.addEventListener("pointerup", (e) => {
      if (down && Math.hypot(e.clientX - down[0], e.clientY - down[1]) < 4) this._click(e.offsetX, e.offsetY);
      down = null;
    });
    for (const pane of Object.values(this.panes)) {
      pane.addEventListener("change", (e) => this._changed(e.target));
      pane.addEventListener("keydown", (e) => {
        if (e.key === "Enter" && e.target.tagName === "INPUT") this._changed(e.target);
      });
    }
  }

  open(on) {
    if (on && !this.view) this.view = new Assembly3D(this.canvas, () => this.host.refresh());
    for (const e of [this.canvas, this.overlay, this.aside]) e.classList.toggle("hidden", !on);
    if (!on) this.badge.classList.add("hidden");
  }

  /** Another document: nothing of the old one may stay on screen. */
  reset() {
    clearTimeout(this._timer);
    this._seq += 1;
    Object.assign(this, { answer: null, stamp: "", asked: "", errors: [], partId: "", mark: null, stl: null });
    this.measure = { on: this.measure.on, a: null, b: null };
    if (this.view) this.view.bodies = [];
  }

  // -------------------------------------------------------------------------
  // Check
  // -------------------------------------------------------------------------

  /** Called after every edit, on a language change and on opening. */
  refresh(sides, look, hasBoard) {
    this.paintInput = { sides, look };
    if (hasBoard) this._request();
    else this.reset();
    this._scene();
    this.render();
  }

  _request() {
    const { body, bad } = asmRequest(this.raw);
    if (bad.length) {
      this._seq += 1; // an answer on its way belongs to older inputs
      clearTimeout(this._timer);
      this.asked = "";
      this.errors = bad.map((b) => ({ field: b.path, text: pcbT(b.missing ? "asmMissing" : "asmNotNumber", { f: this.fieldName(b.path), v: b.text }) }));
      return;
    }
    const text = JSON.stringify(body);
    if (text === this.asked) return;
    this.asked = text;
    this.errors = [];
    if (text === this.stamp) { // undone back to the shown answer
      this._seq += 1;
      clearTimeout(this._timer);
      return;
    }
    const seq = ++this._seq;
    clearTimeout(this._timer);
    this._timer = setTimeout(() => this._check(text, seq), this.answer ? CHECK_DELAY_MS : 0);
  }

  async _check(text, seq) {
    let [data, errors] = [null, []];
    try {
      const res = await fetch("/api/assembly/check", { method: "POST", headers: { "Content-Type": "application/json" }, body: text });
      data = await res.json();
      if (!res.ok) {
        errors = this._explain(data, res.status);
        data = null;
      }
    } catch (err) {
      data = null;
      errors = [{ field: null, text: pcbT("asmFailed", { err: err?.message || String(err) }) }];
    }
    if (seq !== this._seq) return;
    this.errors = errors;
    if (data) {
      const kinds = (r) => [...new Set((r?.geometry.bodies || []).map((b) => b.category))].sort().join();
      const [first, grown] = [!this.answer, kinds(this.answer) !== kinds(data)];
      this.answer = data;
      this.stamp = text;
      const place = (p) => p && data.geometry.bodies.some((b) => b.id === p.id);
      this.measure = { ...this.measure, ...(this.measure.a && place(this.measure.a) && place(this.measure.b || this.measure.a) ? {} : { a: null, b: null }) };
      if (this.mark && !this.findings().some((f) => f.key === this.mark.key)) this.mark = null;
      this._scene();
      this._renderBadge();
      if (grown) this.host.refit(!first); // a box around the board needs more room; a view the user chose stays
    }
    this.render();
    this.host.requestRender();
  }

  _explain(data, status) {
    const lang = currentPcbLang();
    const issues = data?.issues?.length ? data.issues : [{ message: data?.error || `HTTP ${status}` }];
    return issues.map((i) => {
      const field = inputPath(this.raw, i.path);
      const name = field ? this.fieldName(field) : i.path || "";
      const text = serverText(i.message, lang);
      return { field, text: name ? `${name}: ${text}` : text };
    });
  }

  _scene() {
    if (!this.view?.ready || !this.answer || !this.paintInput?.sides) return;
    const a = asmInputs(this.raw);
    const rep = { crystal: a.crystal.rep, coupling: true, sipm: a.sipm.rep, enclosure: a.enclosure.rep };
    this.view.colliding = this.collidingIds();
    this.view.setScene(this.host.getDoc(), this.paintInput.sides, this.paintInput.look, this.answer.geometry, (g) => rep[g]);
  }

  // -------------------------------------------------------------------------
  // Findings
  // -------------------------------------------------------------------------

  pairs() {
    return PAIRS.flatMap((k) => this.answer?.clearances[k] || []);
  }

  _facesCollide() {
    const o = this.answer?.optical_coupling;
    return Boolean(o) && o.status === "collision_or_inverted" && o.gap_min_mm < 0;
  }

  collidingIds() {
    const ids = this.pairs().filter((p) => p.colliding).flatMap((p) => [p.item_a, p.item_b]);
    return new Set(this._facesCollide() ? [...ids, "crystal", "sipm"] : ids);
  }

  bodyName(id) {
    if (id.startsWith("part:")) return id.slice(5);
    if (id.startsWith("pcb:")) return pcbT("asmG_board");
    const wall = /^enclosure:wall_(..)$/.exec(id);
    if (wall) return pcbT("asmWall", { w: wall[1] });
    const post = /^enclosure:standoff_(.*)$/.exec(id);
    if (post) return pcbT("asmStandoff", { id: post[1] });
    return pcbT(`asmG_${id}`);
  }

  /** Is a size of this body only illustrative (server estimate, or the user marked the section)? */
  isRep(id) {
    const a = asmInputs(this.raw);
    const body = this.answer?.geometry.bodies.find((b) => b.id === id);
    return Boolean(body?.is_representative) || (id === "crystal" && a.crystal.rep) || (id === "sipm" && a.sipm.rep)
      || (id.startsWith("enclosure") && a.enclosure.rep);
  }

  /** Everything the check says, as rows `{ key, group, level, title, text, rep, point, ids }`. */
  findings() {
    const r = this.answer;
    if (!r) return [];
    const say = (t) => t?.[currentPcbLang()] || "";
    const out = [];
    const pair = (p, group, level) => out.push({
      key: `${group}:${p.item_a}|${p.item_b}`, group, level, title: `${this.bodyName(p.item_a)} ↔ ${this.bodyName(p.item_b)}`,
      text: p.colliding ? pcbT("asmDepth", { d: mm(p.penetration_mm) }) : `${mm(p.clearance_mm)} mm`,
      rep: this.isRep(p.item_a) || this.isRep(p.item_b), point: p.location_mm, ids: [p.item_a, p.item_b],
    });
    for (const p of this.pairs().filter((q) => q.colliding).sort((a, b) => b.penetration_mm - a.penetration_mm)) pair(p, "collision", "bad");
    const o = r.optical_coupling;
    if (this._facesCollide()) {
      out.push({
        key: "collision:crystal|sipm", group: "collision", level: "bad", title: `${pcbT("asmG_crystal")} ↔ ${pcbT("asmG_sipm")}`,
        text: pcbT("asmDepth", { d: mm(-o.gap_min_mm) }), rep: this.isRep("crystal") || this.isRep("sipm"),
        point: o.sipm_active_center_mm, ids: ["crystal", "sipm"],
      });
    }
    // A board that rests on its standoffs is the intended contact, not a small clearance
    for (const p of this.pairs().filter((q) => !q.colliding && q.category !== "board_standoff").sort((a, b) => a.clearance_mm - b.clearance_mm).slice(0, 4)) {
      pair(p, "clearance", p.clearance_mm < MIN_CLEARANCE_MM - 1e-6 ? "warn" : "ok");
    }
    if (o) {
      out.push({
        key: "optics", group: "optics", level: o.status === "ok" ? "ok" : "bad", title: pcbT(o.status === "ok" ? "asmOpticsOk" : "asmOpticsBad"),
        text: [
          pcbT("asmOptics", { off: mm(o.lateral_offset_mm), tilt: mm(o.tilt_deg), gap: mm(o.gap_center_mm, 3), want: mm(o.nominal_coupling_thickness_mm, 3) }),
          pcbT("asmOverlap", { c: mm(o.overlap_pct_of_crystal, 1), s: mm(o.overlap_pct_of_sipm, 1) }), ...o.notes.map(say),
        ].join(" "),
        rep: this.isRep("crystal") || this.isRep("sipm"), point: o.crystal_face_center_mm, ids: ["crystal", "sipm"],
      });
    }
    for (const c of r.connector_alignment) {
      out.push({
        key: `connector:${c.part_refdes}`, group: "connector", level: c.status === "ok" ? "ok" : "bad", title: c.part_refdes, text: say(c.message),
        rep: c.is_representative || this.isRep("enclosure"), point: c.status === "missing_part" ? null : c.location_mm, ids: [`part:${c.part_refdes}`],
      });
    }
    const m = r.mounting_hole_alignment;
    for (const h of m.items) {
      out.push({
        key: `hole:${h.standoff_id}`, group: "hole", level: h.status === "ok" ? "ok" : "bad", title: pcbT("asmStandoff", { id: h.standoff_id }), text: say(h.message),
        rep: this.isRep("enclosure"), point: h.standoff_top_mm, ids: [`enclosure:standoff_${h.standoff_id}`],
      });
    }
    const light = r.light_path;
    if (light) {
      out.push({
        key: "light", group: "light", level: light.direct_paths_found ? "warn" : "ok", title: say(light.verdict_text),
        text: `${pcbT("asmRays", { n: light.direct_paths_found, all: light.rays_tested })} ${say(light.limitation_note)}`,
        rep: false, point: light.direct_paths[0]?.entry_point_mm || null, ids: [], rays: light.direct_paths.slice(0, 16),
      });
    }
    return out;
  }

  /** Bring the view to a finding: hidden groups come back, the camera goes to the point. */
  goTo(finding) {
    if (!finding.point || !this.view) return;
    this.mark = { key: finding.key, point: finding.point, id: finding.ids[0], rays: finding.rays || [] };
    for (const b of this.view.bodies) if (finding.ids.includes(b.id)) this.view.groups[b.group].show = true;
    const at = this.view.section;
    if (at.on && (at.flip ? -1 : 1) * (finding.point[at.axis] - at.pos) > 0) at.on = false; // the point was cut away
    this.view.focus(finding.point, this.mark.id);
    this.host.moved();
    this.render();
    this.host.requestRender();
  }

  // -------------------------------------------------------------------------
  // Pointer
  // -------------------------------------------------------------------------

  _click(px, py) {
    if (!this.view?.ready) return;
    if (this.measure.on) {
      const hit = this.view.hit(px, py, SNAP_PX);
      if (!hit) return;
      const p = { id: hit.body.id, point: hit.point, snapped: hit.snapped };
      this.measure = this.measure.a && !this.measure.b ? { ...this.measure, b: p } : { on: true, a: p, b: null };
      this._renderView();
      this.host.requestRender();
      return;
    }
    const hit = this.view.hit(px, py);
    if (hit?.body.group !== "parts") return;
    this.partId = this.raw.parts.find((p) => `part:${p.refdes}` === hit.body.id)?.id || "";
    this.showTab("sizes");
  }

  /** Text for the pointer label: `{ text, face }`, `face` is a board point for the colour scale. */
  hover(px, py) {
    if (!this.view?.ready) return null;
    const hit = this.view.hit(px, py, this.measure.on ? SNAP_PX : 0);
    if (!hit) return null;
    const map = this.host.getMap();
    if (map && hit.body.group === "board") {
      const face = this.view.facePoint(px, py);
      if (face) {
        const p = { x: face.x, y: face.y, layer: face.side === "top" ? "F.Cu" : "B.Cu" };
        return { text: valueText(map, sampleMap(map, p.layer, p.x, p.y)), face: p };
      }
    }
    const { body, point } = hit;
    const size = sub(body.hi, body.lo).map((v) => mm(v)).join(" × ");
    const lines = [this.bodyName(body.id), pcbT("asmExtent", { s: size })];
    if (body.rep) lines.push(pcbT("asmRepSize"));
    if (this.measure.on) lines.push(`${hit.snapped ? pcbT("asmCorner") : pcbT("asmFace")} ${point.map((v) => mm(v)).join(", ")}`);
    return { text: lines.join(" · "), face: null };
  }

  // -------------------------------------------------------------------------
  // Overlay: measured line, collision marks, light paths
  // -------------------------------------------------------------------------

  renderNow() {
    const drawn = this.view?.render();
    const o = this.overlay;
    const dpr = Math.min(window.devicePixelRatio || 1, 2);
    [o.width, o.height] = [Math.round(o.clientWidth * dpr), Math.round(o.clientHeight * dpr)];
    if (!drawn) return;
    const ctx = o.getContext("2d");
    ctx.setTransform(dpr, 0, 0, dpr, 0, 0);
    const at = (p, id) => this.view.project(p.map((v, k) => v + this.view.offsetOf(id)[k]));
    const ring = (q, r, color, width) => {
      if (!q) return;
      ctx.beginPath();
      ctx.arc(q[0], q[1], r, 0, 2 * Math.PI);
      ctx.lineWidth = width;
      ctx.strokeStyle = color;
      ctx.stroke();
    };
    const line = (a, b, color, dash = []) => {
      if (!a || !b) return;
      ctx.beginPath();
      ctx.moveTo(...a);
      ctx.lineTo(...b);
      ctx.lineWidth = 1.6;
      ctx.setLineDash(dash);
      ctx.strokeStyle = color;
      ctx.stroke();
      ctx.setLineDash([]);
    };
    for (const p of this.pairs()) if (p.colliding) ring(at(p.location_mm, p.item_a), 7, C.collision, 2);
    if (this.mark) {
      if (!this.view.step) for (const r of this.mark.rays) line(at(r.entry_point_mm), at(r.target_point_mm), C.measure, [5, 4]);
      const q = at(this.mark.point, this.mark.id);
      ring(q, 11, C.mark, 1.5);
      ring(q, 15, C.mark, 1.5);
    }
    const { a, b } = this.measure;
    if (!a) return;
    const [qa, qb] = [at(a.point, a.id), b && at(b.point, b.id)];
    if (b) line(qa, qb, C.measure);
    for (const q of [qa, qb]) if (q) ring(q, 4, C.measure, 2);
    if (qa && qb) {
      const text = `${mm(Math.hypot(...sub(b.point, a.point)), 3)} mm`;
      ctx.font = "600 12px system-ui, sans-serif";
      const w = ctx.measureText(text).width + 10;
      const [x, y] = [
        Math.max(2, Math.min(o.clientWidth - w - 2, 0.5 * (qa[0] + qb[0]) - 0.5 * w)), Math.max(2, Math.min(o.clientHeight - 20, 0.5 * (qa[1] + qb[1]) - 24)),
      ];
      ctx.fillStyle = C.label;
      ctx.fillRect(x, y, w, 18);
      ctx.fillStyle = C.measure;
      ctx.textBaseline = "middle";
      ctx.fillText(text, x + 5, y + 9);
    }
  }

  // -------------------------------------------------------------------------
  // Panel
  // -------------------------------------------------------------------------

  showTab(tab) {
    this.tab = tab;
    this.render();
  }

  render() {
    for (const b of this.tabs.children) {
      const on = b.dataset.asmTab === this.tab;
      b.textContent = pcbT(`asmTab_${b.dataset.asmTab}`);
      b.classList.toggle("active", on);
      b.setAttribute("aria-pressed", String(on));
    }
    this.aside.setAttribute("aria-label", pcbT("asmTitle"));
    for (const t of TABS) this.panes[t].classList.toggle("hidden", t !== this.tab);
    this._renderStatus();
    this._renderBadge();
    if (this.tab === "result") this._renderResult();
    else if (this.tab === "sizes") this._renderSizes();
    else this._renderView();
  }

  _renderStatus() {
    const s = this.answer?.summary;
    const hits = this.findings().filter((f) => f.group === "collision").length;
    let [level, text] = ["", pcbT("asmChecking")];
    if (this.errors.length) [level, text] = ["bad", pcbT("asmNotChecked")];
    else if (s && !this.stale) {
      const open = [
        [!s.optical_ok, "asmH_optics"], [!s.connectors_ok, "asmH_connector"], [!s.mounting_holes_ok, "asmH_hole"],
        [s.has_direct_light_path, "asmH_light"], [s.omitted_board_cutouts.length > 0, "asmCutouts"],
      ].filter(([bad]) => bad).map(([, k]) => pcbT(k));
      const a = asmInputs(this.raw);
      const absent = ["crystal", "sipm", "enclosure"].filter((k) => !a[k].on).map((k) => pcbT(`asmG_${k}`));
      if (hits) [level, text] = ["bad", pcbT("asmHits", { n: hits })];
      else if (open.length) [level, text] = ["warn", pcbT("asmCleanBut", { list: open.join(", ") })];
      else if (!s.passed) [level, text] = ["warn", pcbT("asmTight")];
      else if (absent.length) [level, text] = ["", pcbT("asmPartly", { list: absent.join(", ") })]; // nothing passes that was not there
      else [level, text] = ["ok", pcbT("asmPassed")];
    }
    this.status.className = `pcb-asm-status ${level}`;
    this.status.textContent = text + (this.stale ? ` ${pcbT("asmStale")}` : "");
  }

  _renderBadge() {
    const ids = (this.answer?.geometry.bodies || []).map((b) => b.id).filter((id) => this.isRep(id));
    ids.sort((a, b) => a.startsWith("part:") - b.startsWith("part:")); // the box before the parts of the board
    const names = [...new Set(ids.map((id) => (id.startsWith("enclosure") ? pcbT("asmG_enclosure") : this.bodyName(id))))];
    const more = names.length - 7;
    this.badge.classList.toggle("hidden", !names.length || !this.view?.ready || this.canvas.classList.contains("hidden"));
    this.badge.textContent = pcbT("asmBadge", { list: names.slice(0, 7).join(", ") + (more > 0 ? pcbT("asmMore", { n: more }) : "") });
    if (this.view) this.view.footerPx = this.badge.offsetHeight ? this.badge.offsetHeight + 8 : 0;
  }

  _errorList() {
    if (!this.errors.length) return [];
    return [el("ul", { id: "pcbAsmErrors", className: "pcb-asm-errors" }, ...this.errors.map((e) => el("li", { textContent: e.text })))];
  }

  _renderResult() {
    const rows = this.findings();
    const out = [...this._errorList()];
    const a = asmInputs(this.raw);
    if (!a.crystal.on && !a.sipm.on && !a.enclosure.on) {
      out.push(el("p", { className: "pcb-asm-hint", textContent: pcbT("asmEmpty") }), this._button("pcbAsmExample2", "asmExample", () => this.loadExample()));
    }
    const lone = this.answer && this.answer.geometry.bodies.every((b) => b.category.startsWith("pcb_")); // nothing to collide with
    for (const group of ["collision", "clearance", "optics", "connector", "hole", "light"]) {
      const own = rows.filter((f) => f.group === group);
      if (!own.length && group !== "collision") continue;
      if (!this.answer || (lone && !own.length)) continue;
      out.push(el("h4", { textContent: pcbT(`asmH_${group}`) + (group === "collision" ? ` (${own.length})` : "") }));
      if (!own.length) out.push(el("p", { id: "pcbAsmNoHits", className: "pcb-asm-ok", textContent: pcbT("asmNoHits") }));
      for (const f of own) {
        const row = el(
          "button", { type: "button", className: `pcb-asm-row ${f.level}`, disabled: !f.point, data: { finding: f.key, group } },
          el("b", { textContent: f.title }), ...(f.rep ? [el("i", { textContent: pcbT("asmRep") })] : []), el("span", { textContent: f.text }),
        );
        row.setAttribute("aria-current", String(this.mark?.key === f.key));
        if (f.point) row.title = pcbT("asmGo");
        row.addEventListener("click", () => this.goTo(f));
        out.push(row);
      }
    }
    const notes = this.answer?.notes || [];
    if (notes.length) {
      out.push(el("h4", { textContent: pcbT("asmNotes") }), ...notes.map((n) => el("p", { className: "pcb-asm-hint", textContent: n[currentPcbLang()] })));
    }
    const pane = this.panes.result;
    const [scroll, focus] = [pane.scrollTop, document.activeElement?.dataset?.finding];
    pane.replaceChildren(...out);
    pane.classList.toggle("old", this.stale);
    pane.scrollTop = scroll;
    if (focus) pane.querySelector(`[data-finding="${CSS.escape(focus)}"]`)?.focus({ preventScroll: true });
  }

  _button(id, key, run, title = null) {
    const b = el("button", { id, type: "button", className: "pcb-ed-btn pcb-ed-btn-xs", textContent: pcbT(key) });
    if (title) b.title = pcbT(title);
    b.addEventListener("click", run);
    return b;
  }

  // --- Sizes -----------------------------------------------------------------------------------

  /** "enclosure.openings.0.w" -> "Box › Opening A1 › Width" */
  fieldName(path) {
    const [section, list, i] = path.split(".");
    const last = path.split(".").pop();
    const out = [pcbT(`asmG_${section}`)];
    if (i !== undefined) out.push(pcbT(list === "standoffs" ? "asmStandoff" : "asmOpening", { id: getAt(asmInputs(this.raw), `${section}.${list}.${i}.id`) }));
    const key = (ASM_SIZES[list] || ASM_SIZES[section] || {})[last] || ASM_SIZES.pose[last];
    out.push(key ? pcbT(key) : last);
    return out.join(" › ");
  }

  _commit(assembly, label = "asmCmd") {
    this.host.getDoc().commit(pcbT(label), { ...this.raw, assembly });
  }

  _changed(input) {
    if (input.type === "range" || input.type === "file") return;
    const { f, part } = input.dataset;
    if (part) this._changePart(input, part);
    else if (f) {
      const value = input.type === "checkbox" ? input.checked : input.value.trim();
      const inputs = asmInputs(this.raw);
      if (getAt(inputs, f) !== value) this._commit(setAt(inputs, f, value));
    }
  }

  _changePart(input, field) {
    const part = this.raw.parts.find((p) => p.id === this.partId);
    if (!part) return;
    const v = parseRange(input.value);
    const clear = field === "height_mm" && v === null;
    const ok = clear || (typeof v === "number" && (field !== "height_mm" || v > 0));
    input.classList.toggle("bad", !ok);
    if (!ok) {
      this.host.toast(pcbT("asmNotNumber", { f: `${part.refdes} › ${pcbT(ASM_SIZES.part[field])}`, v: input.value }));
      return;
    }
    if (clear ? part.height_mm === undefined : v === Number(part[field] ?? NaN)) return;
    if (clear) {
      const { height_mm: _, ...rest } = part;
      this.host.getDoc().commit(pcbT("asmCmd"), { ...this.raw, parts: this.raw.parts.map((p) => (p === part ? rest : p)) });
    } else this.host.getTools().setFields("part", part.id, { [field]: v });
  }

  loadExample() {
    this._commit(exampleAssembly(this.host.getDoc()), "asmCmdExample");
  }

  _shape(a) {
    const part = this.raw.parts.find((p) => p.id === this.partId);
    return JSON.stringify([
      currentPcbLang(), a.crystal.on, a.crystal.kind, a.sipm.on, a.sipm.attach, a.enclosure.on, a.enclosure.standoffs.map((s) => s.id),
      a.enclosure.openings.map((o) => [o.id, o.kind]), this.raw.parts.map((p) => p.refdes), this.partId, part?.locked,
    ]);
  }

  _renderSizes() {
    const a = asmInputs(this.raw);
    const pane = this.panes.sizes;
    const shape = this._shape(a);
    if (pane.dataset.shape !== shape) {
      const active = document.activeElement;
      const [scroll, f] = [pane.scrollTop, pane.contains(active) ? active.dataset.f || active.dataset.part : null];
      pane.replaceChildren(...this._sizesForm(a));
      pane.dataset.shape = shape;
      pane.scrollTop = scroll;
      if (f) pane.querySelector(`[data-f="${CSS.escape(f)}"], [data-part="${CSS.escape(f)}"]`)?.focus({ preventScroll: true });
    }
    const wrong = new Set(this.errors.map((e) => e.field));
    for (const input of pane.querySelectorAll("[data-f]")) {
      const v = getAt(a, input.dataset.f);
      if (input.type === "checkbox") input.checked = Boolean(v);
      else input.value = v ?? "";
      input.classList.toggle("bad", wrong.has(input.dataset.f));
    }
    const part = this.raw.parts.find((p) => p.id === this.partId);
    for (const input of pane.querySelectorAll("[data-part]")) {
      input.value = part?.[input.dataset.part] ?? "";
      input.classList.remove("bad");
    }
    pane.querySelector("#pcbAsmErrors")?.remove();
    pane.prepend(...this._errorList());
    const seat = pane.querySelector("#pcbAsmSeat");
    if (seat) seat.disabled = this.stale || !this.answer?.optical_coupling;
    const stl = pane.querySelector("#pcbAsmStlInfo");
    if (stl) {
      stl.textContent = this.stl?.text || "";
      stl.className = this.stl ? (this.stl.ok ? "pcb-asm-ok" : "pcb-asm-bad") : "";
    }
  }

  /** One line of the form: a name and up to three inputs, each `[path, short name]`. */
  _line(labelKey, fields, { unit = "mm", data = "f", placeholder = "", off = false } = {}) {
    const boxes = fields.map(([path, short]) => {
      const input = el("input", { type: "text", inputMode: "decimal", placeholder, disabled: off, data: { [data]: path } });
      input.setAttribute("aria-label", data === "part" ? pcbT(ASM_SIZES.part[path]) : this.fieldName(path));
      return el("label", {}, el("span", { textContent: short }), input);
    });
    return el("div", { className: "pcb-asm-line" }, el("span", { textContent: `${pcbT(labelKey)} (${unit})` }), ...boxes);
  }

  _select(labelKey, path, options) {
    const s = el("select", { data: { f: path } }, ...options.map(([v, text]) => el("option", { value: v, textContent: text })));
    return el("label", { className: "pcb-asm-choice" }, el("span", { textContent: pcbT(labelKey) }), s);
  }

  _check1(labelKey, path) {
    return el("label", { className: "pcb-asm-check" }, el("input", { type: "checkbox", data: { f: path } }), el("span", { textContent: pcbT(labelKey) }));
  }

  _pose(section) {
    const f = (keys) => keys.map((k) => [`${section}.${k}`, k[1].toUpperCase()]);
    return [this._line("asmPos", f(["px", "py", "pz"]), { placeholder: "0" }), this._line("asmRot", f(["rx", "ry", "rz"]), { unit: "°", placeholder: "0" })];
  }

  _group(name, children, on = null) {
    const head = el("div", { className: "pcb-asm-head" }, el("h4", { textContent: pcbT(`asmG_${name}`) }));
    if (on !== null) head.append(this._check1("asmInUse", `${name}.on`));
    return el("section", { data: { section: name } }, head, ...(on === false ? [] : children));
  }

  _sizesForm(a) {
    const faces = FACES.map((f) => [f, f]);
    const parts = this.raw.parts.map((p) => [p.refdes, p.refdes]);
    const xyz = (section, keys) => keys.map(([k, s]) => [`${section}.${k}`, s]);
    const top = el(
      "div", { className: "pcb-asm-tools" }, this._button("pcbAsmExample", "asmExample", () => this.loadExample()),
      el("span", { className: "pcb-asm-hint", textContent: pcbT("asmExampleHint") }),
    );
    const crystal = [
      this._check1("asmRepBox", "crystal.rep"),
      this._select("asmShape", "crystal.kind", [["box", pcbT("asmK_box")], ["cylinder", pcbT("asmK_cylinder")], ["hex-prism", pcbT("asmK_hex")]]),
      a.crystal.kind === "box" ? this._line("asmSize", xyz("crystal", [["x", "X"], ["y", "Y"], ["z", "Z"]]))
        : this._line("asmSize", xyz("crystal", [["d", a.crystal.kind === "cylinder" ? "Ø" : "⬡"], ["l", "L"]])),
      this._select("asmReadout", "crystal.readout_face", faces), ...this._pose("crystal"),
      ...(a.sipm.on ? [this._button("pcbAsmSeat", "asmSeat", () => this._seat(), "asmSeatTitle")] : []),
    ];
    const coupling = [this._line("asmThickness", xyz("coupling", [["thickness", pcbT("asmNominal")], ["min", "min"], ["max", "max"]]))];
    const sipm = [
      this._check1("asmRepBox", "sipm.rep"), this._select("asmAttach", "sipm.attach", [["", pcbT("asmFree")], ...parts]),
      this._line("asmPackage", xyz("sipm", [["w", "X"], ["d", "Y"], ["h", "Z"]])), this._line("asmActive", xyz("sipm", [["au", "X"], ["av", "Y"]])),
      this._line("asmActiveOff", xyz("sipm", [["ou", "X"], ["ov", "Y"]]), { placeholder: "0" }), this._select("asmActiveFace", "sipm.active_face", faces),
      ...(a.sipm.attach ? [el("p", { className: "pcb-asm-hint", textContent: pcbT("asmAttachHint", { ref: a.sipm.attach }) })] : []), ...this._pose("sipm"),
    ];
    const e = a.enclosure;
    const remove = (list, i) => {
      const b = el("button", { type: "button", className: "pcb-ed-btn pcb-ed-btn-xs", textContent: "✕", data: { asmRemove: `${list}.${i}` } });
      b.setAttribute("aria-label", pcbT("asmRemove", { id: e[list][i].id }));
      b.addEventListener("click", () => {
        const now = asmInputs(this.raw);
        this._commit(setAt(now, `enclosure.${list}`, now.enclosure[list].filter((_, k) => k !== i)));
      });
      return b;
    };
    const item = (list, i, key, ...rows) => el("div", { className: "pcb-asm-item" }, el("div", { className: "pcb-asm-head" }, el("b", { textContent: pcbT(key, { id: e[list][i].id }) }), remove(list, i)), ...rows);
    const add = (list, prefix, blank) => this._button(`pcbAsmAdd_${list}`, `asmAdd_${list}`, () => {
      const now = asmInputs(this.raw);
      this._commit(setAt(now, `enclosure.${list}`, [...now.enclosure[list], { id: freeId(now.enclosure[list], prefix), ...blank }]));
    });
    const piece = el("select", { id: "pcbAsmPiece" }, ...["body", "lid", "whole"].map((p) => el("option", { value: p, textContent: pcbT(`asmPiece_${p}`) })));
    piece.value = this.piece;
    piece.setAttribute("aria-label", pcbT("asmPiece"));
    piece.addEventListener("change", () => { this.piece = piece.value; });
    const enclosure = [
      this._check1("asmRepBox", "enclosure.rep"), this._line("asmInner", xyz("enclosure", [["ix", "X"], ["iy", "Y"], ["iz", "Z"]])),
      this._line("asmWallT", xyz("enclosure", [["wall", ""]])), ...this._pose("enclosure"),
      ...e.standoffs.map((_, i) => {
        const f = (keys) => keys.map(([k, s]) => [`enclosure.standoffs.${i}.${k}`, s]);
        return item("standoffs", i, "asmStandoff", this._line("asmCenter", f([["x", "X"], ["y", "Y"]])), this._line("asmPost", f([["h", "↕"], ["od", "Ø"], ["hd", "⌀"]])),
          this._select("asmBase", `enclosure.standoffs.${i}.base`, [["-z", pcbT("asmFloor")], ["+z", pcbT("asmLid")]]));
      }),
      add("standoffs", "S", { x: "", y: "", h: "", od: "", hd: "", base: "-z" }),
      ...e.openings.map((o, i) => {
        const f = (keys) => keys.map(([k, s]) => [`enclosure.openings.${i}.${k}`, s]);
        const [u, v] = { x: ["Y", "Z"], y: ["X", "Z"], z: ["X", "Y"] }[String(o.wall)[1]] || ["U", "V"];
        return item("openings", i, "asmOpening", this._select("asmWallSel", `enclosure.openings.${i}.wall`, faces),
          this._select("asmShape", `enclosure.openings.${i}.kind`, [["rect", pcbT("asmK_rect")], ["circle", pcbT("asmK_circle")]]), this._line("asmCenter", f([["u", u], ["v", v]])),
          this._line("asmSize", f(o.kind === "circle" ? [["w", "Ø"]] : [["w", u], ["h", v]])), this._select("asmConnector", `enclosure.openings.${i}.connector`, [["", pcbT("asmNone")], ...parts]));
      }),
      add("openings", "A", { wall: "+x", kind: "rect", u: "", v: "", w: "", h: "", connector: "" }),
      el("div", { className: "pcb-asm-tools" }, piece, this._button("pcbAsmStl", "asmStl", () => this.exportStl(), "asmStlTitle")),
      el("p", { id: "pcbAsmStlInfo" }),
    ];
    return [
      top, this._partForm(), this._group("crystal", crystal, a.crystal.on), ...(a.crystal.on && a.sipm.on ? [this._group("coupling", coupling)] : []),
      this._group("sipm", sipm, a.sipm.on), this._group("board", this._pose("board")), this._group("enclosure", enclosure, e.on),
    ];
  }

  _partForm() {
    const part = this.raw.parts.find((p) => p.id === this.partId);
    const s = el("select", { id: "pcbAsmPart" }, el("option", { value: "", textContent: pcbT("asmPickPart") }), ...this.raw.parts.map((p) => el("option", { value: p.id, textContent: p.refdes })));
    s.value = part ? part.id : "";
    s.setAttribute("aria-label", pcbT("asmPickPart"));
    s.addEventListener("change", () => {
      this.partId = s.value;
      this._renderSizes();
    });
    const out = [el("div", { className: "pcb-asm-head" }, el("h4", { textContent: pcbT("asmG_parts") }), s)];
    if (part) {
      if (part.locked) {
        out.push(el(
          "div", { className: "pcb-asm-tools" }, el("span", { className: "pcb-asm-hint", textContent: pcbT("asmLocked", { ref: part.refdes }) }),
          this._button("pcbAsmUnlock", "asmUnlock", () => this.host.getTools().setFields("part", part.id, { locked: false })),
        ));
      }
      const off = Boolean(part.locked);
      out.push(
        this._line("asmBoardPos", [["x", "X"], ["y", "Y"]], { data: "part", off }), this._line("asmTurn", [["rot", ""]], { unit: "°", data: "part", off }),
        this._line("asmHeight", [["height_mm", ""]], { data: "part", placeholder: pcbT("asmEstimated") }),
      );
    }
    return el("section", { data: { section: "parts" } }, ...out);
  }

  _seat() {
    const o = this.answer?.optical_coupling;
    if (!o || this.stale) return;
    const a = asmInputs(this.raw);
    this._commit({ ...a, crystal: { ...a.crystal, ...seatedCrystal(this.raw, o) } });
  }

  async exportStl() {
    const { body, bad } = asmRequest(this.raw);
    const own = bad.filter((b) => b.path.startsWith("enclosure"));
    this.stl = own.length ? { ok: false, text: own.map((b) => pcbT(b.missing ? "asmMissing" : "asmNotNumber", { f: this.fieldName(b.path), v: b.text })).join(" ") } : null;
    if (!own.length) {
      try {
        const res = await fetch("/api/assembly/enclosure-stl", {
          method: "POST", headers: { "Content-Type": "application/json" }, body: JSON.stringify({ enclosure: body.enclosure, piece: this.piece }),
        });
        const data = await res.json();
        if (!res.ok) this.stl = { ok: false, text: this._explain(data, res.status).map((e) => e.text).join(" ") };
        else {
          const bytes = Uint8Array.from(atob(data.stl_base64), (c) => c.charCodeAt(0));
          const link = el("a", { href: URL.createObjectURL(new Blob([bytes], { type: "model/stl" })), download: data.file_name });
          link.click();
          setTimeout(() => URL.revokeObjectURL(link.href), 10000);
          const v = data.validation;
          this.stl = {
            ok: true,
            text: `${pcbT("asmStlOk", { file: data.file_name, tri: v.triangle_count, open: v.boundary_edges, vol: mm(v.volume_mm3, 1) })} ${data.frame[currentPcbLang()]}`
              + (asmInputs(this.raw).enclosure.rep ? ` ${pcbT("asmStlRep")}` : ""),
          };
        }
      } catch (err) {
        this.stl = { ok: false, text: pcbT("asmFailed", { err: err?.message || String(err) }) };
      }
    }
    this.render();
  }

  // --- View ------------------------------------------------------------------------------------

  _renderView() {
    const pane = this.panes.view;
    const v = this.view;
    if (!v) return;
    const has = new Set((this.answer?.geometry.bodies || []).map((b) => (GROUPS.includes(b.category) ? b.category : { pcb_board: "board", pcb_part: "parts" }[b.category] || "enclosure")));
    const update = () => {
      this._renderStatus();
      this._renderView();
      this.host.requestRender();
    };
    const range = (id, props, value, run) => {
      const r = el("input", { id, type: "range", ...props });
      r.value = String(value);
      r.addEventListener("input", () => run(Number(r.value)));
      return r;
    };
    const groups = GROUPS.map((g) => {
      const state = v.groups[g];
      const box = el("input", { type: "checkbox", checked: state.show, disabled: !has.has(g), data: { show: g } });
      box.addEventListener("change", () => { state.show = box.checked; update(); });
      const swatch = el("span", { className: "pcb-asm-swatch" });
      swatch.style.background = C[g];
      const value = el("span", { className: "pcb-asm-num", textContent: `${Math.round(100 * state.alpha)} %`, translate: "no" });
      const slide = range("", { min: "10", max: "100", step: "5", disabled: !has.has(g) }, Math.round(100 * state.alpha), (n) => {
        state.alpha = n / 100;
        value.textContent = `${n} %`;
        this.host.requestRender();
      });
      slide.removeAttribute("id");
      slide.dataset.alpha = g;
      slide.setAttribute("aria-label", pcbT("asmOpacityOf", { g: pcbT(`asmG_${g}`) }));
      return el("div", { className: "pcb-asm-layer" }, el("label", {}, box, swatch, el("span", { textContent: pcbT(`asmG_${g}`) })), slide, value);
    });
    const step = el("span", { className: "pcb-asm-num", textContent: `${mm(v.step, 1)} mm`, translate: "no" });
    const explode = range("pcbAsmExplode", { min: "0", max: "20", step: "0.5" }, v.step, (n) => {
      v.step = n;
      step.textContent = `${mm(n, 1)} mm`;
      this.host.refit(true);
    });
    explode.setAttribute("aria-label", pcbT("asmExplode"));

    const s = v.section;
    const { lo, hi } = v.bodies.length ? v.bounds() : { lo: [0, 0, 0], hi: [0, 0, 0] };
    const axis = el("select", { id: "pcbAsmSection" }, el("option", { value: "", textContent: pcbT("asmOff") }), ...AXES.map((x) => el("option", { value: x, textContent: pcbT("asmAcross", { a: x.toUpperCase() }) })));
    axis.value = s.on ? AXES[s.axis] : "";
    axis.setAttribute("aria-label", pcbT("asmSection"));
    axis.addEventListener("change", () => {
      const k = AXES.indexOf(axis.value);
      if (k >= 0) Object.assign(s, { on: true, axis: k, pos: Number((0.5 * (lo[k] + hi[k])).toFixed(2)) });
      else s.on = false;
      update();
    });
    const pos = el("input", { id: "pcbAsmSectionPos", type: "text", inputMode: "decimal", value: s.on ? String(s.pos) : "" });
    pos.setAttribute("aria-label", pcbT("asmSectionPos"));
    pos.addEventListener("change", () => {
      const n = parseRange(pos.value);
      if (typeof n === "number") s.pos = n;
      update();
    });
    const slide = range("pcbAsmSectionRange", { min: String(Math.floor(lo[s.axis])), max: String(Math.ceil(hi[s.axis])), step: "0.1" }, s.pos, (n) => {
      s.pos = n;
      pos.value = String(n);
      this.host.requestRender();
    });
    slide.setAttribute("aria-label", pcbT("asmSectionPos"));
    const m = this.measure;
    const toggle = this._button("pcbAsmMeasure", m.on ? "asmMeasureOn" : "asmMeasure", () => {
      this.measure = { on: !m.on, a: null, b: null };
      update();
    });
    toggle.classList.toggle("active", m.on);
    toggle.setAttribute("aria-pressed", String(m.on));
    const report = [];
    if (m.a && m.b) {
      const d = sub(m.b.point, m.a.point);
      report.push(
        el("p", { id: "pcbAsmDistance", className: "pcb-asm-distance", textContent: `${mm(Math.hypot(...d), 3)} mm` }),
        el("p", { textContent: `ΔX ${mm(d[0], 3)} · ΔY ${mm(d[1], 3)} · ΔZ ${mm(d[2], 3)} mm` }),
        el("p", { className: "pcb-asm-hint", textContent: [m.a, m.b].map((p) => `${this.bodyName(p.id)} (${pcbT(p.snapped ? "asmCorner" : "asmFace")})`).join(" → ") }),
        ...([m.a, m.b].some((p) => this.isRep(p.id)) ? [el("p", { className: "pcb-asm-warn", textContent: pcbT("asmMeasureRep") })] : []),
      );
    } else if (m.on) report.push(el("p", { className: "pcb-asm-hint", textContent: pcbT(m.a ? "asmMeasure2" : "asmMeasure1") }));

    const focus = document.activeElement;
    const key = pane.contains(focus) ? (focus.id ? `#${focus.id}` : focus.dataset.show ? `[data-show="${focus.dataset.show}"]` : null) : null;
    const all = this._button("pcbAsmAll", "asmShowAll", () => {
      for (const g of GROUPS) v.groups[g].show = true;
      update();
    });
    pane.replaceChildren(
      el("div", { className: "pcb-asm-head" }, el("h4", { textContent: pcbT("asmLayers") }), all), ...groups,
      el("h4", { textContent: pcbT("asmExplode") }), el("div", { className: "pcb-asm-slide" }, explode, step),
      el("h4", { textContent: pcbT("asmSection") }), el("div", { className: "pcb-asm-tools" }, axis, ...(s.on ? [pos, el("span", { textContent: "mm" }), this._button("pcbAsmFlip", "asmFlip", () => { s.flip = !s.flip; update(); })] : [])),
      ...(s.on ? [el("div", { className: "pcb-asm-slide" }, slide)] : []),
      el("h4", { textContent: pcbT("asmDistance") }), el("div", { className: "pcb-asm-tools" }, toggle), ...report,
      el("h4", { textContent: pcbT("asmHeat") }), el("p", { id: "pcbAsmHeatHint", className: "pcb-asm-hint", textContent: pcbT(this.host.hasMaps() ? "asmHeatPick" : "asmHeatNone") }),
    );
    if (key) pane.querySelector(key)?.focus({ preventScroll: true });
  }

  /** What the view shows (tests). */
  stats() {
    const v = this.view;
    return {
      webgl: Boolean(v?.ready), stale: this.stale, checking: Boolean(this.asked) && this.asked !== this.stamp && !this.errors.length,
      errors: this.errors, colliding: [...(v?.colliding || [])], mark: this.mark, measure: this.measure, step: v?.step, section: { ...v?.section },
      groups: JSON.parse(JSON.stringify(v?.groups || {})), cam: v && { ...v.cam, target: [...v.cam.target] },
      bodies: (v?.bodies || []).map((b) => ({ id: b.id, group: b.group, rep: b.rep, lo: b.lo, hi: b.hi, alpha: v.alphaOf(b) })),
      summary: this.answer?.summary,
    };
  }
}
