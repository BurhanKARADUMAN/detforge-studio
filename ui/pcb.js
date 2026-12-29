// PCB design view (experimental engine df-pcb): POST /api/pcb runs placement → rat's nest →
// grid routing → DRC → parasitic extraction → TIA pulse impact → Gerber export on a built-in
// board, and this module animates the result: airwires first, then the routed copper drawing
// itself, vias, DRC markers, the pulse comparison and the fabrication files.

const $ = (id) => document.getElementById(id);
const tr = (key, vars) => (typeof window !== "undefined" && window.dfT ? window.dfT(key, vars) : key);
const esc = (s) =>
  String(s ?? "").replace(/[&<>"']/g, (c) => ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;", "'": "&#39;" })[c]);
const fmt = (v, d = 2) => (v === null || v === undefined || !Number.isFinite(Number(v)) ? "—" : Number(v).toFixed(d));
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));

let last = null;
let runToken = 0;
let overridesMap = new Map();
/** Placement history for undo / redo (snapshots of overridesMap). */
let undoStack = [];
let redoStack = [];
/** Visible part of the board ([x, y, w, h] in SVG units); null = whole board. */
let viewBox = null;
let baseBox = null;

const STEPS = ["pcbStepPlace", "pcbStepAir", "pcbStepRoute", "pcbStepDrc", "pcbStepPar", "pcbStepPulse", "pcbStepGerber"];
const VALID_ROTATIONS = [0, 90, 180, 270];

function normalizeCardinal(deg) {
  const n = (((Math.round(Number(deg) / 90) * 90) % 360) + 360) % 360;
  return VALID_ROTATIONS.includes(n) ? n : 0;
}

function requestFromUi() {
  const num = (id, fb) => {
    const v = Number($(id)?.value);
    return Number.isFinite(v) ? v : fb;
  };
  const board = $("selPcbBoard")?.value || "carrier";
  const overrides =
    board === "carrier"
      ? [...overridesMap.entries()].map(([refdes, pos]) => {
          const ov = { refdes, x_mm: pos.x_mm, y_mm: pos.y_mm };
          if (Number.isFinite(pos.rotation_deg)) ov.rotation_deg = pos.rotation_deg;
          return ov;
        })
      : [];
  return {
    board,
    stackup: $("selPcbStackup")?.value || "2layer",
    router: $("selPcbRouter")?.value || "astar",
    charge_pc: num("numPcbQ", 10),
    feedback_r_ohm: num("numPcbRf", 1000),
    bandwidth_mhz: num("numPcbBw", 150),
    show_top: $("chkPcbTop")?.checked ?? true,
    show_bottom: $("chkPcbBottom")?.checked ?? true,
    show_silk: $("chkPcbSilk")?.checked ?? true,
    show_labels: true,
    overrides,
  };
}

function syncHistoryButtons() {
  if ($("btnPcbUndo")) $("btnPcbUndo").disabled = undoStack.length === 0;
  if ($("btnPcbRedo")) $("btnPcbRedo").disabled = redoStack.length === 0;
}

/** Switch to a new placement; a placement the server rejects is rolled back, never kept. */
async function applyOverrides(next) {
  if (historyBusy) return false; // one placement request at a time; key repeat must not stack stale moves
  historyBusy = true;
  const prev = overridesMap;
  overridesMap = next;
  try {
    if ((await runPcb({ quick: true })) === false) {
      overridesMap = prev;
      syncCompCoordsFromSelect();
      return false;
    }
    undoStack.push(prev);
    if (undoStack.length > 100) undoStack.shift();
    redoStack = [];
    return true;
  } finally {
    historyBusy = false;
    syncHistoryButtons();
  }
}

function setComponentPose(refdes, x_mm, y_mm, rotation_deg) {
  const next = new Map(overridesMap);
  const cur = overridesMap.get(refdes);
  const entry = { x_mm, y_mm };
  const rot = Number.isFinite(rotation_deg) ? rotation_deg : cur?.rotation_deg;
  if (Number.isFinite(rot)) entry.rotation_deg = rot;
  next.set(refdes, entry);
  return applyOverrides(next);
}

function moveComponent(refdes, x_mm, y_mm) {
  return setComponentPose(refdes, x_mm, y_mm, undefined);
}

function rotateSelected(deltaDeg = 90) {
  const comp = (last?.components || []).find((c) => c.refdes === $("selPcbComp")?.value);
  if (!comp || last.mode !== "carrier") return;
  const nextRot = normalizeCardinal((Number(comp.rotation_deg) || 0) + deltaDeg);
  return setComponentPose(comp.refdes, comp.x_mm, comp.y_mm, nextRot);
}

function compEffectiveHalfSize(c) {
  const rad = ((Number(c.rotation_deg) || 0) * Math.PI) / 180;
  const ca = Math.abs(Math.cos(rad));
  const sa = Math.abs(Math.sin(rad));
  const w = Number(c.width_mm) || 2;
  const h = Number(c.height_mm) || 2;
  return { hx: 0.5 * (w * ca + h * sa), hy: 0.5 * (w * sa + h * ca) };
}

function findCollisions(refdes, x_mm, y_mm, rotation_deg) {
  const comps = last?.components || [];
  const me = comps.find((c) => c.refdes === refdes);
  if (!me || last.mode !== "carrier") return { overlaps: [], edge: false };
  const probe = {
    ...me,
    x_mm,
    y_mm,
    rotation_deg: Number.isFinite(rotation_deg) ? rotation_deg : me.rotation_deg,
  };
  const h1 = compEffectiveHalfSize(probe);
  const overlaps = [];
  for (const other of comps) {
    if (other.refdes === refdes || other.side !== me.side) continue;
    const h2 = compEffectiveHalfSize(other);
    const dx = Math.abs(x_mm - other.x_mm) - (h1.hx + h2.hx);
    const dy = Math.abs(y_mm - other.y_mm) - (h1.hy + h2.hy);
    if (dx < 0 && dy < 0) overlaps.push(other.refdes);
  }
  const bw = Number(last.board?.width_mm) || 35;
  const bh = Number(last.board?.height_mm) || 25;
  const edgeMargin = 0.5;
  const edge =
    x_mm - h1.hx < edgeMargin ||
    x_mm + h1.hx > bw - edgeMargin ||
    y_mm - h1.hy < edgeMargin ||
    y_mm + h1.hy > bh - edgeMargin;
  return { overlaps, edge };
}

function clearCollisionUi() {
  const banner = $("pcbCollisionBanner");
  if (banner) {
    banner.textContent = "";
    banner.classList.add("hidden");
  }
  $("pcbBoardView")?.querySelectorAll("polygon.pcb-collide").forEach((p) => p.classList.remove("pcb-collide"));
}

function setCollisionUi(refdes, col) {
  const banner = $("pcbCollisionBanner");
  const hitSet = new Set(col?.overlaps || []);
  $("pcbBoardView")?.querySelectorAll("polygon[data-refdes]").forEach((p) => {
    p.classList.toggle("pcb-collide", hitSet.has(p.dataset.refdes));
  });
  if (!banner) return;
  const parts = [];
  if (col?.overlaps?.length) {
    parts.push(tr("pcbCollisionComp", { comp: refdes, others: col.overlaps.join(", ") }));
  }
  if (col?.edge) {
    parts.push(tr("pcbCollisionEdge", { comp: refdes }));
  }
  if (parts.length) {
    banner.textContent = parts.join(" · ");
    banner.classList.remove("hidden");
  } else {
    banner.textContent = "";
    banner.classList.add("hidden");
  }
}

let historyBusy = false;

/** Undo / redo: move one snapshot between the stacks; a placement the server rejects leaves both stacks untouched. */
async function stepHistory(from, to) {
  if (!from.length || historyBusy) return;
  historyBusy = true;
  try {
    const prev = overridesMap;
    overridesMap = from[from.length - 1];
    if ((await runPcb({ quick: true })) === false) {
      overridesMap = prev;
      syncCompCoordsFromSelect();
    } else {
      from.pop();
      to.push(prev);
    }
  } finally {
    historyBusy = false;
    syncHistoryButtons();
  }
}

function nudgeSelected(dx, dy) {
  const comp = (last?.components || []).find((c) => c.refdes === $("selPcbComp")?.value);
  if (!comp || last.mode !== "carrier") return;
  const lim = (v, hi) => Math.max(2, Math.min(Math.max(2, hi - 2), v));
  const x = lim(comp.x_mm + dx, Number(last.board?.width_mm) || 35);
  const y = lim(comp.y_mm + dy, Number(last.board?.height_mm) || 25);
  if (x !== comp.x_mm || y !== comp.y_mm) moveComponent(comp.refdes, x, y);
}

function markSelected() {
  const id = last?.mode === "carrier" ? $("selPcbComp")?.value : null;
  $("pcbBoardView")?.querySelectorAll("polygon[data-refdes]").forEach((p) => p.classList.toggle("pcb-sel", p.dataset.refdes === id));
}

const boardSvg = () => $("pcbBoardView")?.querySelector("svg");

function applyViewBox() {
  const svg = boardSvg();
  if (svg && baseBox) svg.setAttribute("viewBox", (viewBox || baseBox).join(" "));
}

/** Zoom by factor f (>1 = closer) keeping the SVG point (cx, cy) in place. */
function zoomBoard(f, cx, cy) {
  if (!baseBox) return;
  const [x, y, w, h] = viewBox || baseBox;
  const nw = Math.max(baseBox[2] / 40, w / f);
  if (nw >= baseBox[2]) {
    viewBox = null;
    applyViewBox();
    return;
  }
  const k = nw / w;
  const px = cx ?? x + w / 2;
  const py = cy ?? y + h / 2;
  viewBox = [px - (px - x) * k, py - (py - y) * k, nw, h * k];
  applyViewBox();
}

function showAt(x, y) {
  if (!baseBox) return;
  const w = baseBox[2] / 4;
  const h = baseBox[3] / 4;
  viewBox = [x - w / 2, y - h / 2, w, h];
  applyViewBox();
}

function svgPoint(svg, e) {
  const ctm = svg.getScreenCTM();
  if (!ctm) return { x: 0, y: 0 };
  const pt = svg.createSVGPoint();
  pt.x = e.clientX;
  pt.y = e.clientY;
  return pt.matrixTransform(ctm.inverse());
}

/** 1 mm grid (5 mm lines stronger) over the board outline, aligned to board coordinates. */
function drawGrid(svg) {
  svg.querySelector("#EditGrid")?.remove();
  const c = (last?.components || [])[0];
  const W = Number(last?.board?.width_mm);
  const H = Number(last?.board?.height_mm);
  if (!$("chkPcbGrid")?.checked || !c || !(W > 0 && H > 0 && W * H < 1e5)) return;
  const ox = c.x_svg - c.x_mm;
  const oy = c.y_svg + c.y_mm;
  const g = document.createElementNS("http://www.w3.org/2000/svg", "g");
  g.setAttribute("id", "EditGrid");
  g.setAttribute("pointer-events", "none");
  let minor = "";
  let major = "";
  for (let i = 0; i <= W; i++) (i % 5 ? (minor += `M${ox + i} ${oy}V${oy - H}`) : (major += `M${ox + i} ${oy}V${oy - H}`));
  for (let j = 0; j <= H; j++) (j % 5 ? (minor += `M${ox} ${oy - j}H${ox + W}`) : (major += `M${ox} ${oy - j}H${ox + W}`));
  g.innerHTML = `<path d="${minor}" stroke="#fff" stroke-opacity="0.07" stroke-width="0.05" fill="none"/><path d="${major}" stroke="#fff" stroke-opacity="0.18" stroke-width="0.06" fill="none"/>`;
  svg.appendChild(g);
}

/** Wheel zoom, background pan and the cursor read-out in board millimetres. */
function attachNavigation(view, svg) {
  const vb = svg.viewBox.baseVal;
  const nb = [vb.x, vb.y, vb.width, vb.height];
  if (!baseBox || nb.some((v, i) => Math.abs(v - baseBox[i]) > 1e-6)) viewBox = null;
  baseBox = nb;
  applyViewBox();
  drawGrid(svg);
  const coord = document.createElement("div");
  coord.className = "pcb-coord";
  coord.setAttribute("translate", "no");
  view.appendChild(coord);
  const c = (last.components || [])[0];
  svg.addEventListener("wheel", (e) => {
    e.preventDefault();
    const p = svgPoint(svg, e);
    zoomBoard(e.deltaY < 0 ? 1.2 : 1 / 1.2, p.x, p.y);
  }, { passive: false });
  let pan = null;
  svg.addEventListener("pointerdown", (e) => {
    if (e.button === 0 || e.button === 1) pan = { x: e.clientX, y: e.clientY, box: [...(viewBox || baseBox)], moved: false };
  });
  svg.addEventListener("pointermove", (e) => {
    const p = svgPoint(svg, e);
    coord.textContent = c
      ? `X ${(p.x - c.x_svg + c.x_mm).toFixed(2)} · Y ${(c.y_svg + c.y_mm - p.y).toFixed(2)} mm · ${(baseBox[2] / (viewBox || baseBox)[2]).toFixed(1)}×`
      : `${(baseBox[2] / (viewBox || baseBox)[2]).toFixed(1)}×`;
    if (!pan || e.buttons === 0) { pan = null; return; }
    if (!pan.moved && Math.hypot(e.clientX - pan.x, e.clientY - pan.y) < 4) return;
    if (!pan.moved) {
      pan.moved = true;
      try { svg.setPointerCapture(e.pointerId); } catch (_) {}
    }
    const k = svg.getScreenCTM()?.a || 1;
    const lim = (v, lo, hi) => Math.max(lo, Math.min(hi, v));
    viewBox = [
      lim(pan.box[0] - (e.clientX - pan.x) / k, baseBox[0] - pan.box[2] / 2, baseBox[0] + baseBox[2] - pan.box[2] / 2),
      lim(pan.box[1] - (e.clientY - pan.y) / k, baseBox[1] - pan.box[3] / 2, baseBox[1] + baseBox[3] - pan.box[3] / 2),
      pan.box[2],
      pan.box[3],
    ];
    applyViewBox();
  });
  ["pointerup", "pointercancel"].forEach((n) => svg.addEventListener(n, () => { pan = null; }));
}

function onBoardKey(e) {
  if (!last) return;
  const k = e.key.toLowerCase();
  const arrows = { arrowleft: [-0.5, 0], arrowright: [0.5, 0], arrowup: [0, 0.5], arrowdown: [0, -0.5] };
  if (e.ctrlKey || e.metaKey) {
    if (k === "z" && !e.shiftKey) stepHistory(undoStack, redoStack);
    else if (k === "y" || (k === "z" && e.shiftKey)) stepHistory(redoStack, undoStack);
    else return;
  } else if (arrows[k]) nudgeSelected(...arrows[k]);
  else if (k === "r") rotateSelected(e.shiftKey ? -90 : 90);
  else if (k === "+" || k === "=") zoomBoard(1.25);
  else if (k === "-") zoomBoard(0.8);
  else if (k === "0" || k === "f") { viewBox = null; applyViewBox(); }
  else return;
  e.preventDefault();
  e.stopPropagation(); // the board has its own undo; do not touch the project history
}

function populateComponentEditor() {
  const sel = $("selPcbComp");
  const bar = $("pcbMoveBar");
  if (!sel || !last) return;
  const isCarrier = last.mode === "carrier";
  if (bar) bar.style.display = isCarrier ? "" : "none";
  if (!isCarrier) {
    clearCollisionUi();
    return;
  }
  const comps = last.components || [];
  const prev = sel.value;
  sel.innerHTML = comps
    .map((c) => `<option value="${esc(c.refdes)}" translate="no">${esc(c.refdes)} (${esc(c.package)})</option>`)
    .join("");
  if (prev && comps.some((c) => c.refdes === prev)) sel.value = prev;
  else if (comps.some((c) => c.refdes === "X_TIA")) sel.value = "X_TIA";
  syncCompCoordsFromSelect();
}

function syncCompCoordsFromSelect() {
  const sel = $("selPcbComp");
  const nx = $("numPcbX");
  const ny = $("numPcbY");
  if (!sel || !nx || !ny || !last) return;
  const comp = (last.components || []).find((c) => c.refdes === sel.value);
  if (!comp) return;
  nx.value = String(comp.x_mm);
  ny.value = String(comp.y_mm);
  if ($("pcbCompAngle")) $("pcbCompAngle").textContent = `${normalizeCardinal(comp.rotation_deg)}°`;
  clearCollisionUi();
  markSelected();
}

function saveLayoutJson() {
  const status = $("pcbStatus");
  if (!last || last.mode !== "carrier") {
    if (status) status.textContent = tr("pcbMsgRunFirst");
    return;
  }
  const stackup = last.stackup || $("selPcbStackup")?.value || "2layer";
  const payload = {
    schema_version: "detforge.pcb-layout/v1",
    board: "carrier",
    stackup,
    router: $("selPcbRouter")?.value || "astar",
    components: (last.components || []).map((c) => ({
      refdes: c.refdes,
      x_mm: Number(c.x_mm),
      y_mm: Number(c.y_mm),
      rotation_deg: normalizeCardinal(c.rotation_deg),
    })),
  };
  const blob = new Blob([`${JSON.stringify(payload, null, 2)}\n`], { type: "application/json;charset=utf-8" });
  triggerDownload(blob, `detforge-pcb-${stackup}-layout.json`);
  if (status) status.textContent = tr("pcbMsgLayoutSaved");
}

async function loadLayoutJson(file) {
  const status = $("pcbStatus");
  if (!file) return;
  try {
    const raw = await file.text();
    const doc = JSON.parse(raw);
    if (!doc || typeof doc !== "object") throw new Error("root");
    if (doc.board && doc.board !== "carrier") throw new Error(`board=${doc.board}`);
    const list = Array.isArray(doc.components)
      ? doc.components
      : Array.isArray(doc.overrides)
        ? doc.overrides
        : null;
    if (!list || list.length === 0) throw new Error("components[]");
    const next = new Map();
    for (const item of list) {
      if (!item || typeof item !== "object") throw new Error("entry");
      const refdes = typeof item.refdes === "string" ? item.refdes.trim() : "";
      const x_mm = Number(item.x_mm);
      const y_mm = Number(item.y_mm);
      if (!refdes || !Number.isFinite(x_mm) || !Number.isFinite(y_mm)) {
        throw new Error(refdes || "xy");
      }
      const entry = { x_mm, y_mm };
      if (item.rotation_deg !== undefined && item.rotation_deg !== null) {
        const rot = Number(item.rotation_deg);
        const match = VALID_ROTATIONS.find((a) => Math.abs(rot - a) < 1e-9);
        if (!Number.isFinite(rot) || match === undefined) {
          throw new Error(`${refdes}: rotation_deg=${item.rotation_deg}`);
        }
        entry.rotation_deg = match;
      }
      next.set(refdes, entry);
    }
    const prevBoard = $("selPcbBoard")?.value;
    const prevStackup = $("selPcbStackup")?.value;
    const prevRouter = $("selPcbRouter")?.value;
    if ($("selPcbBoard")) $("selPcbBoard").value = "carrier";
    if (doc.stackup && ["2layer", "4layer"].includes(doc.stackup) && $("selPcbStackup")) {
      $("selPcbStackup").value = doc.stackup;
    }
    if (doc.router && ["astar", "lee"].includes(doc.router) && $("selPcbRouter")) {
      $("selPcbRouter").value = doc.router;
    }
    const ok = await applyOverrides(next);
    if (!ok) {
      if ($("selPcbBoard") && prevBoard) $("selPcbBoard").value = prevBoard;
      if ($("selPcbStackup") && prevStackup) $("selPcbStackup").value = prevStackup;
      if ($("selPcbRouter") && prevRouter) $("selPcbRouter").value = prevRouter;
    } else if (status) {
      status.textContent = tr("pcbMsgLayoutLoaded", { n: next.size });
    }
  } catch (err) {
    if (status) status.textContent = tr("pcbErrLayoutJson", { detail: err.message });
  }
}

function triggerDownload(blob, filename) {
  const url = URL.createObjectURL(blob);
  const a = document.createElement("a");
  a.href = url;
  a.download = filename;
  document.body.appendChild(a);
  a.click();
  a.remove();
  setTimeout(() => URL.revokeObjectURL(url), 1000);
}

async function downloadGerberZip() {
  const status = $("pcbStatus");
  if (!last || last.mode !== "carrier") {
    if (status) status.textContent = tr("pcbMsgRunFirst");
    return;
  }
  try {
    const req = requestFromUi();
    const res = await fetch("/api/pcb/export-gerber-zip", {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify(req),
    });
    if (!res.ok) {
      let msg = `HTTP ${res.status}`;
      try {
        const d = await res.json();
        msg = d?.error || d?.message || msg;
      } catch (_) {}
      throw new Error(msg);
    }
    const blob = await res.blob();
    triggerDownload(blob, `detforge-pcb-${req.stackup}-gerber.zip`);
    if (status) status.textContent = tr("pcbMsgZipDone");
  } catch (err) {
    if (status) status.textContent = `PCB: ${err.message}`;
  }
}

function downloadBoardSvg() {
  const status = $("pcbStatus");
  if (!last?.svg) {
    if (status) status.textContent = tr("pcbMsgRunFirst");
    return;
  }
  const stackup = last.stackup || $("selPcbStackup")?.value || "2layer";
  const blob = new Blob([last.svg], { type: "image/svg+xml;charset=utf-8" });
  triggerDownload(blob, `detforge-pcb-${stackup}.svg`);
  if (status) status.textContent = tr("pcbMsgSvgDone");
}

async function downloadKicadPcb() {
  const status = $("pcbStatus");
  if (!last || last.mode !== "carrier") {
    if (status) status.textContent = tr("pcbMsgRunFirst");
    return;
  }
  try {
    const req = requestFromUi();
    const res = await fetch("/api/pcb/export-kicad", {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify(req),
    });
    if (!res.ok) {
      let msg = `HTTP ${res.status}`;
      try {
        const d = await res.json();
        msg = d?.error || d?.message || msg;
      } catch (_) {}
      throw new Error(msg);
    }
    const text = await res.text();
    const blob = new Blob([text], { type: "text/plain;charset=utf-8" });
    triggerDownload(blob, `detforge-pcb-${req.stackup}.kicad_pcb`);
    if (status) status.textContent = tr("pcbMsgKicadDone");
  } catch (err) {
    if (status) status.textContent = `PCB: ${err.message}`;
  }
}

function syncFromActiveProject() {
  const status = $("pcbStatus");
  const fn = typeof window !== "undefined" ? window.dfGetActivePcbParams : null;
  const p = typeof fn === "function" ? fn() : null;
  if (!p || (p.feedback_r_ohm === null && p.bandwidth_mhz === null && p.charge_pc === null)) {
    if (status) status.textContent = tr("pcbMsgNoProj");
    return;
  }
  if (p.feedback_r_ohm !== null && $("numPcbRf")) $("numPcbRf").value = String(p.feedback_r_ohm);
  if (p.bandwidth_mhz !== null && $("numPcbBw")) $("numPcbBw").value = String(p.bandwidth_mhz);
  if (p.charge_pc !== null && $("numPcbQ")) $("numPcbQ").value = String(p.charge_pc);
  if (status) status.textContent = tr("pcbMsgSynced");
  if (last) runPcb({ quick: true });
}

function renderSteps(active) {
  const box = $("pcbSteps");
  if (!box) return;
  const steps = last?.mode === "faulty" ? STEPS.slice(0, 4) : STEPS;
  box.innerHTML = steps
    .map((k, i) => {
      const cls = i < active ? "done" : i === active ? "active" : "";
      return `<span class="pcb-step ${cls}"><b>${i + 1}</b>${esc(tr(k))}</span>`;
    })
    .join('<span class="pcb-step-arrow">→</span>');
}

function metric(label, value, small) {
  return `<div class="metric-card"><span>${esc(label)}</span><strong>${value}</strong>${small ? `<small>${small}</small>` : ""}</div>`;
}

function renderMetrics() {
  const box = $("pcbMetrics");
  if (!box || !last) return;
  const b = last.board || {};
  const r = last.routing || {};
  const rep = r.report || {};
  const d = last.drc?.summary || {};
  let html = metric(tr("pcbMBoard"), `${fmt(b.width_mm, 0)} × ${fmt(b.height_mm, 0)} mm`, `${b.copper_layers ?? "—"} Cu · ${fmt(b.total_thickness_mm, 2)} mm · ${esc(b.surface_finish || "")}`);
  html += metric(
    tr("pcbMRouting"),
    `${r.traces ?? 0} seg · ${r.vias ?? 0} via`,
    `${esc(String(rep.algorithm || "").toUpperCase())} · ${fmt(rep.total_trace_length_mm, 1)} mm · ${fmt((rep.completion_ratio ?? 0) * 100, 0)}%`,
  );
  const pass = d.passed;
  html += metric(
    tr("pcbMDrc"),
    `<span class="${pass ? "ok" : "bad"}">${esc(tr(pass ? "pcbDrcPass" : "pcbDrcFail"))}</span>`,
    `${d.error_count ?? 0} ${esc(tr("pcbErrors"))} · ${d.warning_count ?? 0} ${esc(tr("pcbWarnings"))} · ${d.connected_nets ?? 0}/${d.total_nets ?? 0} net`,
  );
  if (last.mode === "carrier") {
    const din = (last.parasitics?.nets || []).find((n) => n.net === "det_in");
    if (din) html += metric(tr("pcbMDetIn"), `${fmt(din.c_pf, 2)} pF · ${fmt(din.l_nh, 1)} nH`, `${fmt(din.length_mm, 1)} mm · Z₀ ${fmt(din.z0_ohm, 0)} Ω · ${fmt(din.delay_ps, 0)} ps`);
    const iAct = last.impact || {};
    const i2 = last.impact_2layer || iAct;
    const i4 = last.impact_4layer || {};
    const sgn = (v) => (Number(v) > 0 ? "+" : "") + fmt(v, 0);
    html += metric(
      tr("pcbMTiming"),
      `LE ${sgn(i2.timing_shift_ps)} · CFD ${sgn(i2.cfd_shift_ps)} ps`,
      `${esc(tr("pcbMTiming4"))}: LE ${sgn(i4.timing_shift_ps)} · CFD ${sgn(i4.cfd_shift_ps)} ps`,
    );
    html += metric(
      tr("pcbMCoupling"),
      `+${fmt(iAct.feedback_coupling_c_pf, 3)} pF`,
      `C<sub>f</sub> ${fmt(iAct.nominal_cf_pf, 2)} → ${fmt(iAct.effective_cf_pf, 2)} pF · BW ${fmt(iAct.effective_bw_mhz, 0)} MHz (${fmt(iAct.delta_bw_pct, 1)}%)`,
    );
  }
  box.innerHTML = html;
}

/** Attach direct mouse drag-and-drop handles over every component courtyard on the carrier board. */
function attachDragHandles(svg) {
  if (!svg || !last || last.mode !== "carrier" || !last.svg_frame) return;
  const NS = "http://www.w3.org/2000/svg";
  const frame = last.svg_frame;
  const bw = Number(last.board?.width_mm) || 35;
  const bh = Number(last.board?.height_mm) || 25;
  const g = document.createElementNS(NS, "g");
  g.setAttribute("id", "DragHandles");

  const clientToSvg = (e) => {
    const pt = svg.createSVGPoint();
    pt.x = e.clientX;
    pt.y = e.clientY;
    const ctm = svg.getScreenCTM();
    return ctm ? pt.matrixTransform(ctm.inverse()) : { x: 0, y: 0 };
  };
  const clampSnap = (v, lo, hi) => Math.max(lo, Math.min(hi, Math.round(v * 2) / 2));

  (last.components || []).forEach((comp) => {
    const pts = Array.isArray(comp.corners_svg) && comp.corners_svg.length >= 3
      ? comp.corners_svg
      : [
          [comp.x_svg - 1.5, comp.y_svg - 1.5],
          [comp.x_svg + 1.5, comp.y_svg - 1.5],
          [comp.x_svg + 1.5, comp.y_svg + 1.5],
          [comp.x_svg - 1.5, comp.y_svg + 1.5],
        ];
    const poly = document.createElementNS(NS, "polygon");
    poly.setAttribute("points", pts.map(([x, y]) => `${x},${y}`).join(" "));
    poly.setAttribute("fill", "rgba(250,204,21,0.01)");
    poly.setAttribute("stroke", "transparent");
    poly.setAttribute("stroke-width", "0.2");
    poly.setAttribute("data-refdes", comp.refdes);
    poly.style.cursor = "grab";
    const tt = document.createElementNS(NS, "title");
    tt.textContent = `${comp.refdes} (${comp.x_mm}, ${comp.y_mm} mm) — ${tr("pcbDragTip")}`;
    poly.appendChild(tt);

    poly.addEventListener("pointerenter", () => {
      poly.setAttribute("fill", "rgba(250,204,21,0.14)");
      poly.setAttribute("stroke", "#facc15");
    });
    poly.addEventListener("pointerleave", () => {
      if (!poly.dataset.dragging) {
        poly.setAttribute("fill", "rgba(250,204,21,0.01)");
        poly.setAttribute("stroke", "transparent");
      }
    });

    poly.addEventListener("pointerdown", (e) => {
      if (e.button !== 0) return;
      e.preventDefault();
      e.stopPropagation();
      poly.dataset.dragging = "1";
      poly.style.cursor = "grabbing";
      try { poly.setPointerCapture(e.pointerId); } catch (_) {}
      if ($("selPcbComp")) $("selPcbComp").value = comp.refdes;
      if ($("numPcbX")) $("numPcbX").value = String(comp.x_mm);
      if ($("numPcbY")) $("numPcbY").value = String(comp.y_mm);
      if ($("pcbCompAngle")) $("pcbCompAngle").textContent = `${normalizeCardinal(comp.rotation_deg)}°`;
      clearCollisionUi();
      markSelected();
      $("pcbBoardView")?.focus({ preventScroll: true });

      const startSvg = clientToSvg(e);
      const effHalf = compEffectiveHalfSize(comp);
      const ghost = document.createElementNS(NS, "polygon");
      ghost.setAttribute("points", poly.getAttribute("points"));
      ghost.setAttribute("fill", "rgba(250,204,21,0.22)");
      ghost.setAttribute("stroke", "#facc15");
      ghost.setAttribute("stroke-width", "0.24");
      ghost.setAttribute("stroke-dasharray", "0.45,0.25");
      ghost.setAttribute("pointer-events", "none");

      const badge = document.createElementNS(NS, "text");
      badge.setAttribute("fill", "#facc15");
      badge.setAttribute("font-family", "monospace");
      badge.setAttribute("font-size", "1.25");
      badge.setAttribute("text-anchor", "middle");
      badge.setAttribute("pointer-events", "none");
      badge.setAttribute("x", String(comp.x_svg));
      badge.setAttribute("y", String(comp.y_svg - effHalf.hy - 0.9));
      badge.textContent = `${comp.refdes} (${comp.x_mm.toFixed(1)}, ${comp.y_mm.toFixed(1)})`;

      g.appendChild(ghost);
      g.appendChild(badge);

      let curX = comp.x_mm;
      let curY = comp.y_mm;

      const onMove = (ev) => {
        const curSvg = clientToSvg(ev);
        const dxSvg = curSvg.x - startSvg.x;
        const dySvg = curSvg.y - startSvg.y;
        const rawX = comp.x_mm + dxSvg;
        const rawY = comp.y_mm - dySvg;
        curX = clampSnap(rawX, 2.0, Math.max(2.0, bw - 2.0));
        curY = clampSnap(rawY, 2.0, Math.max(2.0, bh - 2.0));
        const shiftX = curX - comp.x_mm;
        const shiftY = -(curY - comp.y_mm);
        const col = findCollisions(comp.refdes, curX, curY, comp.rotation_deg);
        const bad = col.overlaps.length > 0 || col.edge;
        ghost.setAttribute("transform", `translate(${shiftX.toFixed(3)}, ${shiftY.toFixed(3)})`);
        ghost.setAttribute("fill", bad ? "rgba(244,63,94,0.34)" : "rgba(250,204,21,0.22)");
        ghost.setAttribute("stroke", bad ? "#f43f5e" : "#facc15");
        badge.setAttribute("fill", bad ? "#fda4af" : "#facc15");
        badge.setAttribute("x", String((comp.x_svg + shiftX).toFixed(3)));
        badge.setAttribute("y", String((comp.y_svg + shiftY - effHalf.hy - 0.9).toFixed(3)));
        badge.textContent = col.overlaps.length
          ? `⚠ ${comp.refdes} ↔ ${col.overlaps.join(", ")}`
          : col.edge
            ? `⚠ ${comp.refdes} (${curX.toFixed(1)}, ${curY.toFixed(1)} mm)`
            : `${comp.refdes} (${curX.toFixed(1)}, ${curY.toFixed(1)} mm)`;
        setCollisionUi(comp.refdes, col);
        if ($("numPcbX")) $("numPcbX").value = String(curX);
        if ($("numPcbY")) $("numPcbY").value = String(curY);
      };

      const finish = (ev, commit) => {
        delete poly.dataset.dragging;
        poly.style.cursor = "grab";
        poly.setAttribute("fill", "rgba(250,204,21,0.01)");
        poly.setAttribute("stroke", "transparent");
        try { poly.releasePointerCapture(ev.pointerId); } catch (_) {}
        poly.removeEventListener("pointermove", onMove);
        poly.removeEventListener("pointerup", onUp);
        poly.removeEventListener("pointercancel", onCancel);
        ghost.remove();
        badge.remove();
        clearCollisionUi();
        if (commit && Math.hypot(curX - comp.x_mm, curY - comp.y_mm) >= 0.25) {
          moveComponent(comp.refdes, curX, curY);
        }
      };
      const onUp = (ev) => finish(ev, true);
      const onCancel = (ev) => finish(ev, false);
      poly.addEventListener("pointermove", onMove);
      poly.addEventListener("pointerup", onUp);
      poly.addEventListener("pointercancel", onCancel);
    });

    g.appendChild(poly);
  });

  // Expose frame bounds cleanly for automated coordinate tests if needed
  g.dataset.frameMinX = String(frame.min_x);
  g.dataset.frameMaxY = String(frame.max_y);
  svg.appendChild(g);
}

/** Inject the board SVG with an airwire layer, then animate copper drawing. */
async function animateBoard(token, quick = false) {
  const view = $("pcbBoardView");
  if (!view || !last) return;
  view.innerHTML = last.svg || "";
  const svg = view.querySelector("svg");
  if (!svg) return;
  svg.removeAttribute("width");
  svg.removeAttribute("height");
  svg.setAttribute("preserveAspectRatio", "xMidYMid meet");
  attachNavigation(view, svg);
  const NS = "http://www.w3.org/2000/svg";
  const copper = [...svg.querySelectorAll("#F_Cu line, #B_Cu line")];
  const vias = [...svg.querySelectorAll("#Vias circle")];
  if (!quick) {
    copper.forEach((l) => {
      const len = Math.hypot(l.x2.baseVal.value - l.x1.baseVal.value, l.y2.baseVal.value - l.y1.baseVal.value) || 0.01;
      l.style.strokeDasharray = `${len}`;
      l.style.strokeDashoffset = `${len}`;
      l.style.transition = "stroke-dashoffset 0.35s ease-out";
    });
    vias.forEach((c) => {
      c.style.opacity = "0";
      c.style.transition = "opacity 0.3s";
    });
  }
  // net name on hover for every copper segment / via (data-net comes from df-pcb)
  [...copper, ...vias].forEach((el) => {
    const net = el.getAttribute("data-net");
    if (!net) return;
    const tt = document.createElementNS(NS, "title");
    tt.textContent = net === "0" ? "GND" : net;
    el.appendChild(tt);
    el.style.cursor = "pointer";
    el.addEventListener("click", () => highlightNet(net));
  });
  const counter = document.createElement("div");
  counter.className = "pcb-route-counter";
  counter.setAttribute("translate", "no");
  view.appendChild(counter);
  const segLen = copper.map((l) => Math.hypot(l.x2.baseVal.value - l.x1.baseVal.value, l.y2.baseVal.value - l.y1.baseVal.value));
  const totalLen = segLen.reduce((a, b) => a + b, 0);
  const algo = String(last.routing?.report?.algorithm || "").toUpperCase();
  if (!quick) {
    // airwires (rat's nest) overlay
    const air = document.createElementNS(NS, "g");
    air.setAttribute("id", "Airwires");
    (last.airwires || []).forEach((a) => {
      const l = document.createElementNS(NS, "line");
      l.setAttribute("x1", a.x1);
      l.setAttribute("y1", a.y1);
      l.setAttribute("x2", a.x2);
      l.setAttribute("y2", a.y2);
      l.setAttribute("stroke", "#e2e8f0");
      l.setAttribute("stroke-width", "0.12");
      l.setAttribute("stroke-dasharray", "0.5,0.35");
      l.style.opacity = "0";
      l.style.transition = "opacity 0.4s";
      air.appendChild(l);
    });
    svg.appendChild(air);
    renderSteps(0);
    await sleep(450);
    if (token !== runToken) return;
    renderSteps(1);
    air.querySelectorAll("line").forEach((l) => (l.style.opacity = "0.85"));
    const rn = last.ratsnest || {};
    counter.textContent = `${tr("pcbCntAir")}: ${rn.edges ?? 0} · MST ${fmt(rn.mst_length_mm, 1)} mm · ${rn.crossings ?? 0} ${tr("pcbCntCross")}`;
    await sleep(900);
    if (token !== runToken) return;
    renderSteps(2);
    const stagger = Math.max(8, Math.min(40, 1600 / Math.max(1, copper.length)));
    let acc = 0;
    copper.forEach((l, i) =>
      setTimeout(() => {
        if (token !== runToken) return;
        l.style.strokeDashoffset = "0";
        acc += segLen[i];
        counter.textContent = `${algo} · ${i + 1}/${copper.length} seg · ${fmt(acc, 1)}/${fmt(totalLen, 1)} mm`;
      }, i * stagger),
    );
    await sleep(copper.length * stagger + 300);
    if (token !== runToken) return;
    vias.forEach((c) => (c.style.opacity = "1"));
    const comp = (last.routing?.report?.completion_ratio ?? 0) * 100;
    counter.textContent = `${algo} · ${copper.length} seg · ${vias.length} via · ${fmt(totalLen, 1)} mm · ${fmt(comp, 0)}%`;
    air.querySelectorAll("line").forEach((l) => (l.style.opacity = "0"));
    await sleep(350);
    if (token !== runToken) return;
    renderSteps(3);
  }
  // DRC markers
  const mk = document.createElementNS(NS, "g");
  mk.setAttribute("id", "DrcMarkers");
  const seen = new Set();
  (last.drc?.violations || []).forEach((v) => {
    const key = `${v.x_svg.toFixed(1)},${v.y_svg.toFixed(1)}`;
    if (seen.has(key)) return;
    seen.add(key);
    const c = document.createElementNS(NS, "circle");
    c.setAttribute("cx", v.x_svg);
    c.setAttribute("cy", v.y_svg);
    c.setAttribute("r", "0.9");
    c.setAttribute("fill", "none");
    c.setAttribute("stroke", v.severity === "Error" ? "#f43f5e" : "#fbbf24");
    c.setAttribute("stroke-width", "0.22");
    c.setAttribute("class", "pcb-drc-marker");
    const tt = document.createElementNS(NS, "title");
    tt.textContent = `${v.code}: ${v.message}`;
    c.appendChild(tt);
    mk.appendChild(c);
  });
  svg.appendChild(mk);
  attachDragHandles(svg);
  markSelected();
  const ds = last.drc?.summary || {};
  counter.innerHTML = `DRC · <span class="${ds.passed ? "ok" : "bad"}">${ds.error_count ?? 0} ${esc(tr("pcbErrors"))} · ${ds.warning_count ?? 0} ${esc(tr("pcbWarnings"))}</span>`;
  if (!quick) {
    await sleep(500);
    if (token !== runToken) return;
  }
  if (last.mode === "carrier") {
    if (quick) {
      renderTable();
      drawPulse(1);
      renderGerber();
      renderAdvice();
      renderSteps(7);
      return;
    }
    renderSteps(4);
    renderTable();
    await sleep(450);
    if (token !== runToken) return;
    renderSteps(5);
    await animatePulse(token);
    if (token !== runToken) return;
    renderSteps(6);
    renderGerber();
    renderAdvice();
    await sleep(300);
    renderSteps(7);
  } else {
    renderTable();
    renderGerber();
    renderAdvice();
    drawViolationChart();
    renderSteps(4);
  }
}

/** Dim every copper segment except the chosen net; the same net again clears the filter. */
let focusedNet = null;
function highlightNet(net) {
  const view = $("pcbBoardView");
  if (!view) return;
  focusedNet = focusedNet === net ? null : net;
  view.querySelectorAll("#F_Cu line, #B_Cu line, #Vias circle[data-net]").forEach((el) => {
    const mine = el.getAttribute("data-net") === focusedNet;
    if (el.dataset.w0 === undefined) el.dataset.w0 = el.getAttribute("stroke-width") || "";
    el.style.opacity = !focusedNet || mine ? "1" : "0.1";
    if (el.tagName.toLowerCase() === "line") {
      el.style.stroke = focusedNet && mine ? "#facc15" : "";
      if (el.dataset.w0) el.setAttribute("stroke-width", focusedNet && mine ? String(Number(el.dataset.w0) * 1.8) : el.dataset.w0);
    }
  });
  const counter = view.querySelector(".pcb-route-counter");
  if (counter && last?.mode === "carrier") {
    const n = (last.parasitics?.nets || []).find((x) => x.net === focusedNet);
    counter.innerHTML = n
      ? `<span style="color:#facc15">${esc(n.net === "0" ? "GND" : n.net)}</span> · ${fmt(n.length_mm, 1)} mm · ${fmt(n.l_nh, 2)} nH · ${fmt(n.c_pf, 3)} pF · Z₀ ${fmt(n.z0_ohm, 0)} Ω`
      : `DRC · <span class="ok">${last.drc?.summary?.error_count ?? 0} ${esc(tr("pcbErrors"))} · ${last.drc?.summary?.warning_count ?? 0} ${esc(tr("pcbWarnings"))}</span>`;
  }
  $("pcbTable")?.querySelectorAll("tr[data-net]").forEach((row) =>
    row.classList.toggle("sel", row.getAttribute("data-net") === focusedNet),
  );
}

function renderAdvice() {
  const box = $("pcbAdvice");
  if (!box || !last) return;
  if (last.mode === "faulty") {
    const byCode = new Map();
    (last.drc?.violations || []).forEach((v) => byCode.set(v.code, v.message));
    box.innerHTML = `<div class="small muted">${esc(tr("pcbAdviceFaulty"))}</div><ul>${[...byCode.entries()]
      .map(([code, msg]) => `<li><code class="bad">${esc(code)}</code> ${esc(msg)}</li>`)
      .join("")}</ul>`;
    return;
  }
  const lang = document.documentElement.lang === "tr" ? "tr" : "en";
  const pick = (imp) => (lang === "tr" ? imp?.recommendations_tr : imp?.recommendations_en) || [];
  const i2 = last.impact_2layer || last.impact || {};
  const i4 = last.impact_4layer || {};
  const sev = String(i2.severity || "");
  const sevCls = /negligible/i.test(sev) ? "ok" : /moderate/i.test(sev) ? "warn" : "bad";
  const tick = (s) => esc(s).replace(/`([^`]+)`/g, "<code>$1</code>");
  // A small input inductance rings and shortens the rise time; that is not a timing gain
  const ringing = (imp) => {
    const [bare, board] = [imp.baseline?.rise_time_10_90_ns, imp.parasitic?.rise_time_10_90_ns];
    if (!(bare > 0 && board > 0 && board < bare)) return "";
    return `<div class="pcb-sev warn pcb-ringing">${esc(tr("pcbRinging", { bare: fmt(bare, 3), board: fmt(board, 3) }))}</div>`;
  };
  box.innerHTML = `<div class="pcb-advice-head"><span>${esc(tr("pcbAdvice2"))}</span><span class="pcb-sev ${sevCls}">${esc(sev)}</span></div>${ringing(i2)}
    <ul>${pick(i2).map((r) => `<li>${tick(r)}</li>`).join("")}</ul>
    <div class="pcb-advice-head"><span>${esc(tr("pcbAdvice4"))}</span><span class="pcb-sev">${esc(String(i4.severity || ""))}</span></div>${ringing(i4)}
    <ul>${pick(i4).map((r) => `<li>${tick(r)}</li>`).join("") || `<li>—</li>`}</ul>`;
}

function prepCanvas(canvas) {
  const dpr = window.devicePixelRatio || 1;
  const rect = canvas.getBoundingClientRect();
  const w = Math.max(200, rect.width);
  const h = Math.max(150, rect.height);
  canvas.width = Math.round(w * dpr);
  canvas.height = Math.round(h * dpr);
  const ctx = canvas.getContext("2d");
  ctx.setTransform(dpr, 0, 0, dpr, 0, 0);
  return { ctx, w, h };
}

function drawPulse(frac) {
  const canvas = $("canvasPcbPulse");
  if (!canvas || !last?.impact) return;
  const { ctx, w, h } = prepCanvas(canvas);
  ctx.fillStyle = "#0b1220";
  ctx.fillRect(0, 0, w, h);
  const pad = { left: 56, right: 16, top: 40, bottom: 34 };
  const pw = w - pad.left - pad.right;
  const ph = h - pad.top - pad.bottom;
  const i2 = last.impact_2layer || last.impact;
  const i4 = last.impact_4layer || {};
  const t = i2.t_ns || [];
  const t4 = i4.t_ns || t;
  if (!t.length) return;
  // zoom on the leading edge and peak, where timing is decided
  const peakT = i2.baseline?.t_peak_ns ?? t[Math.floor(t.length / 4)];
  const tMax = Math.min(t[t.length - 1], Math.max(4 * peakT, peakT + 15));
  const series = [
    { t, y: i2.baseline_mv, c: "#94a3b8", label: tr("pcbCurveIdeal"), dash: [5, 4] },
    { t, y: i2.parasitic_mv, c: "#f43f5e", label: tr("pcbCurve2") },
    { t: t4, y: i4.parasitic_mv, c: "#22d3ee", label: tr("pcbCurve4") },
  ].filter((s) => Array.isArray(s.t) && Array.isArray(s.y) && s.y.length === s.t.length && s.t.length > 0);
  let vMax = 1;
  series.forEach((s) => s.y.forEach((v, k) => { if (s.t[k] <= tMax && v > vMax) vMax = v; }));
  vMax *= 1.08;
  const X = (x) => pad.left + (x / tMax) * pw;
  const Y = (v) => pad.top + ph - (v / vMax) * ph;
  ctx.strokeStyle = "rgba(148,163,184,0.15)";
  ctx.lineWidth = 1;
  for (let k = 0; k <= 5; k++) {
    const y = pad.top + (k / 5) * ph;
    ctx.beginPath(); ctx.moveTo(pad.left, y); ctx.lineTo(pad.left + pw, y); ctx.stroke();
    const x = pad.left + (k / 5) * pw;
    ctx.beginPath(); ctx.moveTo(x, pad.top); ctx.lineTo(x, pad.top + ph); ctx.stroke();
  }
  ctx.font = "11px monospace";
  ctx.fillStyle = "#94a3b8";
  for (let k = 0; k <= 5; k++) {
    const lbl = `${((k / 5) * tMax).toFixed(1)}${k === 5 ? " ns" : ""}`;
    const lw = ctx.measureText(lbl).width;
    ctx.fillText(lbl, k === 5 ? pad.left + pw - lw : pad.left + (k / 5) * pw - lw / 2, h - 14);
    ctx.fillText(`${((1 - k / 5) * vMax).toFixed(0)}`, 8, pad.top + (k / 5) * ph + 4);
  }
  ctx.fillText("mV", 8, pad.top - 12);
  const tLimit = frac >= 1 ? tMax : Math.max(tMax * frac, t[1] || tMax);
  series.forEach((s) => {
    ctx.strokeStyle = s.c;
    ctx.lineWidth = 2;
    ctx.setLineDash(s.dash || []);
    ctx.beginPath();
    let started = false;
    for (let k = 0; k < s.t.length; k++) {
      if (s.t[k] > tLimit) break;
      const x = X(s.t[k]);
      const y = Y(s.y[k]);
      if (!started) { ctx.moveTo(x, y); started = true; } else ctx.lineTo(x, y);
    }
    ctx.stroke();
  });
  ctx.setLineDash([]);
  // legend
  let lx = pad.left + 8;
  let ly = 12;
  series.forEach((s) => {
    const lw = ctx.measureText(s.label).width + 40;
    if (lx + lw > w - 8 && lx > pad.left + 8) {
      lx = pad.left + 8;
      ly += 15;
    }
    ctx.fillStyle = s.c;
    ctx.fillRect(lx, ly, 14, 3);
    ctx.fillStyle = "#e2e8f0";
    ctx.fillText(s.label, lx + 18, ly + 5);
    lx += lw;
  });
  // CFD 50% markers once fully drawn
  if (frac >= 1) {
    [[i2.baseline?.t_cfd_50_ns, "#94a3b8"], [i2.parasitic?.t_cfd_50_ns, "#f43f5e"], [i4.parasitic?.t_cfd_50_ns, "#22d3ee"]].forEach(([tc, c]) => {
      if (!Number.isFinite(tc) || tc > tMax) return;
      ctx.strokeStyle = c;
      ctx.setLineDash([2, 3]);
      ctx.beginPath(); ctx.moveTo(X(tc), pad.top); ctx.lineTo(X(tc), pad.top + ph); ctx.stroke();
    });
    ctx.setLineDash([]);
    ctx.fillStyle = "#fbbf24";
    ctx.fillText(`CFD 50% shift: 2-layer ${fmt(i2.cfd_shift_ps, 0)} ps · 4-layer ${fmt(i4.cfd_shift_ps, 0)} ps`, pad.left + 8, pad.top + 16);
    drawEdgeInset(ctx, series, i2, w, h, pad);
  }
}

/** Zoomed inset of the rising edge around the 50 % CFD crossing, where the
 * picosecond-level timing shift caused by the parasitics becomes visible. */
function drawEdgeInset(ctx, series, i2, w, h, pad) {
  const tc = i2.baseline?.t_cfd_50_ns;
  if (!Number.isFinite(tc)) return;
  const half = 0.6; // ns either side of the crossing
  const t0 = tc - half, t1 = tc + half;
  const iw = Math.min(250, w * 0.42), ih = Math.min(150, h * 0.45);
  const ix = w - pad.right - iw - 6, iy = h - pad.bottom - ih - 6;
  let vLo = Infinity, vHi = -Infinity;
  series.forEach((s) => s.y.forEach((v, k) => { if (s.t[k] >= t0 && s.t[k] <= t1) { vLo = Math.min(vLo, v); vHi = Math.max(vHi, v); } }));
  if (!Number.isFinite(vLo) || vHi <= vLo) return;
  ctx.fillStyle = "rgba(15,23,42,0.94)";
  ctx.strokeStyle = "#fbbf24";
  ctx.lineWidth = 1;
  ctx.fillRect(ix, iy, iw, ih);
  ctx.strokeRect(ix, iy, iw, ih);
  const X = (x) => ix + 6 + ((x - t0) / (t1 - t0)) * (iw - 12);
  const Y = (v) => iy + ih - 18 - ((v - vLo) / (vHi - vLo)) * (ih - 34);
  series.forEach((s) => {
    ctx.strokeStyle = s.c;
    ctx.lineWidth = 2;
    ctx.setLineDash(s.dash || []);
    ctx.beginPath();
    let started = false;
    for (let k = 0; k < s.t.length; k++) {
      if (s.t[k] < t0 || s.t[k] > t1) continue;
      if (!started) { ctx.moveTo(X(s.t[k]), Y(s.y[k])); started = true; } else ctx.lineTo(X(s.t[k]), Y(s.y[k]));
    }
    ctx.stroke();
  });
  ctx.setLineDash([]);
  ctx.font = "10px monospace";
  ctx.fillStyle = "#fbbf24";
  ctx.fillText(`CFD 50% ± ${half} ns`, ix + 6, iy + 12);
  ctx.fillStyle = "#94a3b8";
  ctx.fillText(`${t0.toFixed(1)} ns`, ix + 4, iy + ih - 4);
  ctx.fillText(`${t1.toFixed(1)} ns`, ix + iw - 46, iy + ih - 4);
}

async function animatePulse(token) {
  const title = $("pcbPulseTitle");
  if (title) title.textContent = tr("pcbPulseTitle");
  const n = 24;
  for (let k = 1; k <= n; k++) {
    if (token !== runToken) return;
    drawPulse(k / n);
    await sleep(40);
  }
}

function drawViolationChart() {
  const title = $("pcbPulseTitle");
  if (title) title.textContent = tr("pcbPulseTitleFaulty");
  const canvas = $("canvasPcbPulse");
  if (!canvas || !last) return;
  const { ctx, w, h } = prepCanvas(canvas);
  ctx.fillStyle = "#0b1220";
  ctx.fillRect(0, 0, w, h);
  const counts = new Map();
  (last.drc?.violations || []).forEach((v) => counts.set(v.code, (counts.get(v.code) || 0) + 1));
  const rows = [...counts.entries()].sort((a, b) => b[1] - a[1]);
  const max = Math.max(1, ...rows.map((r) => r[1]));
  const barH = Math.min(26, (h - 30) / Math.max(1, rows.length) - 6);
  ctx.font = "12px monospace";
  rows.forEach(([code, c], i) => {
    const y = 20 + i * (barH + 6);
    ctx.fillStyle = "#e2e8f0";
    ctx.fillText(code, 10, y + barH * 0.7);
    const bw = ((w - 160) * c) / max;
    ctx.fillStyle = "#f43f5e";
    ctx.fillRect(120, y, bw, barH);
    ctx.fillStyle = "#f8fafc";
    ctx.fillText(String(c), 126 + bw, y + barH * 0.7);
  });
}

function renderTable() {
  const box = $("pcbTable");
  const title = $("pcbTableTitle");
  if (!box || !last) return;
  if (last.mode === "faulty") {
    if (title) title.textContent = tr("pcbViolTitle");
    const rows = (last.drc?.violations || []).slice(0, 18);
    box.innerHTML = `<table><thead><tr><th>${esc(tr("pcbColRule"))}</th><th>${esc(tr("pcbColNet"))}</th><th>${esc(tr("pcbColMsg"))}</th></tr></thead><tbody>${rows
      .map((v, i) => `<tr data-viol="${i}"><td><code class="${v.severity === "Error" ? "bad" : "warn"}">${esc(v.code)}</code></td><td>${esc(v.net || v.refdes || "")}</td><td>${esc(v.message)}</td></tr>`)
      .join("")}</tbody></table>`;
    box.querySelectorAll("tr[data-viol]").forEach((row) =>
      row.addEventListener("click", () => {
        const v = last?.drc?.violations?.[Number(row.dataset.viol)];
        if (!v || !Number.isFinite(v.x_svg) || !Number.isFinite(v.y_svg)) return;
        showAt(v.x_svg, v.y_svg);
        box.querySelectorAll("tr").forEach((r) => r.classList.toggle("sel", r === row));
        $("pcbBoardView")?.scrollIntoView({ block: "nearest" });
      }),
    );
    return;
  }
  if (title) title.textContent = tr("pcbNetsTitle");
  const nets = last.parasitics?.nets || [];
  box.innerHTML = `<table><thead><tr><th>${esc(tr("pcbColNet"))}</th><th>${esc(tr("pcbColLen"))}</th><th>${esc(tr("pcbColSeg"))}</th><th>${esc(tr("pcbColVia"))}</th><th>R (mΩ)</th><th>L (nH)</th><th>C (pF)</th><th>Z₀ (Ω)</th><th>t<sub>d</sub> (ps)</th></tr></thead><tbody>${nets
    .map(
      (n) =>
        `<tr data-net="${esc(n.net)}"${n.net === "det_in" || n.net === "v_out" ? ' class="hl"' : ""}><td><code>${esc(n.net === "0" ? "GND" : n.net)}</code></td><td>${fmt(n.length_mm, 1)}</td><td>${n.segments}</td><td>${n.vias}</td><td>${fmt(n.r_dc_mohm, 1)}</td><td>${fmt(n.l_nh, 2)}</td><td>${fmt(n.c_pf, 3)}</td><td>${fmt(n.z0_ohm, 0)}</td><td>${fmt(n.delay_ps, 0)}</td></tr>`,
    )
    .join("")}</tbody></table><div class="small muted" style="margin-top:4px;">${esc(tr("pcbNetHint"))}</div>`;
  box.querySelectorAll("tr[data-net]").forEach((row) => row.addEventListener("click", () => highlightNet(row.getAttribute("data-net"))));
  if (focusedNet) box.querySelector(`tr[data-net="${CSS.escape(focusedNet)}"]`)?.classList.add("sel");
}

function renderGerber() {
  const box = $("pcbGerber");
  if (!box || !last) return;
  const g = last.gerber;
  if (!g) {
    const inj = last.injected_faults || [];
    box.innerHTML = `<div class="pcb-files">${inj.map((f) => `<span class="pcb-file bad">${esc(f.id)} · ${esc(f.kind)}</span>`).join("")}</div>`;
    return;
  }
  const files = (g.files || []).map((f) => `<span class="pcb-file">${esc(f.name)} <small>${f.lines} L · ${f.bytes} B</small></span>`).join("");
  box.innerHTML = `<div class="pcb-files">${files}<span class="pcb-file">${g.drill_hits} ${esc(tr("pcbDrillHits"))}</span></div>
    <div class="small muted" translate="no">SHA-256 ${esc(String(g.sha256 || "").slice(0, 24))}… · ${esc(g.preview_name)}</div>
    <pre class="pcb-gerber-pre" translate="no">${esc((g.preview || []).join("\n"))}</pre>`;
}

async function runPcb(opts = {}) {
  const quick = Boolean(opts && opts.quick);
  const status = $("pcbStatus");
  const token = ++runToken;
  if (status) status.textContent = tr("pcbMsgRunning");
  try {
    const res = await fetch("/api/pcb", {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify(requestFromUi()),
    });
    const data = await res.json();
    if (!res.ok) throw new Error(data?.error || data?.message || `HTTP ${res.status}`);
    if (token !== runToken) return true; // a newer run owns the board; never overwrite it with an older answer
    last = data;
    focusedNet = null;
    populateComponentEditor();
    if (!quick) {
      if ($("pcbAdvice")) $("pcbAdvice").innerHTML = "";
      $("pcbTable").innerHTML = "";
      $("pcbGerber").innerHTML = "";
      const c = $("canvasPcbPulse");
      if (c) prepCanvas(c).ctx.clearRect(0, 0, c.width, c.height);
    }
    renderMetrics();
    if (status) status.textContent = tr("pcbMsgDone");
    await animateBoard(token, quick);
    return true;
  } catch (err) {
    if (status) status.textContent = `PCB: ${err.message}`;
    return false;
  }
}

function rerender() {
  if (!last) {
    renderSteps(-1);
    return;
  }
  renderMetrics();
  renderTable();
  renderGerber();
  renderAdvice();
  if (last.mode === "carrier") drawPulse(1);
  else drawViolationChart();
}

if (typeof document !== "undefined") {
  const init = () => {
    $("btnRunPcb")?.addEventListener("click", () => runPcb());
    $("btnPcbSyncProj")?.addEventListener("click", syncFromActiveProject);
    $("btnPcbDownloadZip")?.addEventListener("click", downloadGerberZip);
    $("btnPcbDownloadKicad")?.addEventListener("click", downloadKicadPcb);
    $("btnPcbDownloadSvg")?.addEventListener("click", downloadBoardSvg);
    $("selPcbComp")?.addEventListener("change", syncCompCoordsFromSelect);
    const previewCoordCollision = () => {
      const refdes = $("selPcbComp")?.value;
      const x = Number($("numPcbX")?.value);
      const y = Number($("numPcbY")?.value);
      if (!refdes || !Number.isFinite(x) || !Number.isFinite(y) || last?.mode !== "carrier") {
        clearCollisionUi();
        return;
      }
      const comp = (last.components || []).find((c) => c.refdes === refdes);
      setCollisionUi(refdes, findCollisions(refdes, x, y, comp?.rotation_deg));
    };
    $("numPcbX")?.addEventListener("input", previewCoordCollision);
    $("numPcbY")?.addEventListener("input", previewCoordCollision);
    $("btnPcbRotate")?.addEventListener("click", () => rotateSelected(90));
    $("btnPcbApplyMove")?.addEventListener("click", () => {
      const refdes = $("selPcbComp")?.value;
      const x = Number($("numPcbX")?.value);
      const y = Number($("numPcbY")?.value);
      if (!refdes || !Number.isFinite(x) || !Number.isFinite(y)) return;
      moveComponent(refdes, x, y);
    });
    $("btnPcbResetLayout")?.addEventListener("click", () => {
      if (overridesMap.size) applyOverrides(new Map());
    });
    $("btnPcbSaveLayout")?.addEventListener("click", saveLayoutJson);
    $("btnPcbLoadLayout")?.addEventListener("click", () => $("inpPcbLoadLayout")?.click());
    $("inpPcbLoadLayout")?.addEventListener("change", (e) => {
      const f = e.target?.files?.[0];
      if (f) loadLayoutJson(f);
      if (e.target) e.target.value = "";
    });
    $("btnPcbUndo")?.addEventListener("click", () => stepHistory(undoStack, redoStack));
    $("btnPcbRedo")?.addEventListener("click", () => stepHistory(redoStack, undoStack));
    $("btnPcbZoomIn")?.addEventListener("click", () => zoomBoard(1.4));
    $("btnPcbZoomOut")?.addEventListener("click", () => zoomBoard(1 / 1.4));
    $("btnPcbFit")?.addEventListener("click", () => { viewBox = null; applyViewBox(); });
    $("chkPcbGrid")?.addEventListener("change", () => { const svg = boardSvg(); if (svg && last) drawGrid(svg); });
    $("pcbBoardView")?.addEventListener("keydown", onBoardKey);
    ["selPcbBoard", "selPcbStackup", "selPcbRouter", "chkPcbTop", "chkPcbBottom", "chkPcbSilk"].forEach((id) =>
      $(id)?.addEventListener("change", () => { if (last) runPcb({ quick: true }); }),
    );
    document.addEventListener("detforge:lang", rerender);
    window.addEventListener("resize", () => { if (last) rerender(); });
    renderSteps(-1);
  };
  if (document.readyState === "loading") document.addEventListener("DOMContentLoaded", init);
  else init();
}
