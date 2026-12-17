// FEM multiphysics view: section colour map (y = centre plane) and line plots of the
// heat / structural / electrostatics artifacts in `report.physics`. A study with a `physics`
// block delivers them through the "detforge:physics" event from app.js; "Run FEM only" posts
// the current project to the df-server job API (`POST /api/fem` → poll `/api/job/{id}`).

const $ = (id) => document.getElementById(id);
const POLL_MS = 400;
let physics = null;
const FEM_EXAMPLES = ["examples/fem_sipm_heating.dfproj.json", "examples/fem_cdte_detector.dfproj.json"];
// translated text from app.js (key itself when the main UI is absent, e.g. unit tests)
const tr = (key, vars) => (typeof window !== "undefined" && window.dfT ? window.dfT(key, vars) : key);

// Perceptually ordered colour map (viridis key points), linear interpolation in RGB.
const CMAP = [
  [68, 1, 84],
  [59, 82, 139],
  [33, 145, 140],
  [94, 201, 98],
  [253, 231, 37],
];

export function colorAt(t) {
  const x = Math.min(1, Math.max(0, Number.isFinite(t) ? t : 0)) * (CMAP.length - 1);
  const i = Math.min(CMAP.length - 2, Math.floor(x));
  const f = x - i;
  return CMAP[i].map((c, k) => Math.round(c + f * (CMAP[i + 1][k] - c)));
}

/** Finite min/max of an array with nulls; [0, 1] when empty, widened when flat. */
export function range(values) {
  let lo = Infinity;
  let hi = -Infinity;
  for (const v of values) {
    if (v === null || v === undefined || !Number.isFinite(v)) continue;
    if (v < lo) lo = v;
    if (v > hi) hi = v;
  }
  if (!Number.isFinite(lo)) return [0, 1];
  if (hi - lo < 1e-12 * Math.max(1, Math.abs(hi))) return [lo - 0.5, hi + 0.5];
  return [lo, hi];
}

const STAGES = [
  ["heat", "femHeat"],
  ["structural", "femStructural"],
  ["electrostatics", "femElectrostatics"],
];

function artifact(ph, key) {
  const a = ph?.[key];
  if (!a) return null;
  return key === "electrostatics" ? a.field : a;
}

function collect(ph, what) {
  const out = [];
  for (const [key, name] of STAGES) {
    const a = artifact(ph, key);
    for (const item of a?.[what] || []) {
      const where = what === "slices" ? `${item.plane} = ${item.coord_mm.toFixed(2)} mm` : tr("femAlong", { axis: item.axis });
      out.push({ label: `${tr(name)}: ${item.quantity} [${item.unit}] (${where})`, item });
    }
  }
  return out;
}

const fmt = (v, d = 3) => (Number.isFinite(v) ? Number(v).toPrecision(d) : "—");

function metrics(ph) {
  const cards = [];
  const h = ph.heat;
  if (h) {
    const regs = Object.values(h.region_temperature_k || {});
    const tmax = regs.length ? Math.max(...regs.map((s) => s.max)) : NaN;
    cards.push([tr("femHeat"), h.sensor_temperature_k != null ? `${h.sensor_temperature_k.toFixed(2)} K ${tr("femSensor")}` : `${fmt(tmax, 5)} K max`,
      `${h.total_power_w.toPrecision(3)} W · ${tr(h.transient ? "femTransient" : "femSteady")} · ${h.mesh.tets.toLocaleString()} ${tr("femTets")}`]);
  }
  const s = ph.structural;
  if (s) {
    cards.push([tr("femStructural"), `${fmt(s.max_displacement_um)} µm`,
      `von Mises max ${fmt(s.max_von_mises_mpa)} MPa${s.thermal_coupling ? ` · ${tr("femThermalStrain")}` : ""}`]);
  }
  const e = ph.electrostatics;
  if (e) {
    const f = e.field;
    const r = e.ramo;
    cards.push([tr("femElectrostatics"), `${fmt(f.max_field_v_per_m / 1e5)} kV/cm max`,
      `V ${f.potential_range_v[0]}…${f.potential_range_v[1]} V · ${f.solve.iterations} ${tr("femPcgIt")}`]);
    if (r) {
      cards.push(["Shockley–Ramo", `${r.integrated_charge_fc.toFixed(3)} fC`,
        `e⁻ ${r.electron_collection_ns.toFixed(1)} ns · h⁺ ${r.hole_collection_ns.toFixed(1)} ns`]);
    }
  }
  $("femMetrics").innerHTML = cards
    .map(([t, v, sub]) => `<div class="metric-card"><span>${t}</span><strong>${v}</strong><small>${sub}</small></div>`)
    .join("");
}

function fitCanvas(c) {
  const dpr = window.devicePixelRatio || 1;
  const w = c.clientWidth || 600;
  const h = c.clientHeight || 300;
  c.width = Math.round(w * dpr);
  c.height = Math.round(h * dpr);
  const ctx = c.getContext("2d");
  ctx.setTransform(dpr, 0, 0, dpr, 0, 0);
  ctx.clearRect(0, 0, w, h);
  ctx.font = "11px system-ui, sans-serif";
  return { ctx, w, h };
}

function drawSlice(sl) {
  const { ctx, w, h } = fitCanvas($("canvasFemSlice"));
  if (!sl) return;
  const pad = { l: 46, r: 70, t: 12, b: 30 };
  const [u0, u1] = sl.u_range_mm;
  const [v0, v1] = sl.v_range_mm;
  // keep the aspect ratio of the physical section
  const availW = w - pad.l - pad.r;
  const availH = h - pad.t - pad.b;
  const scale = Math.min(availW / Math.max(u1 - u0, 1e-9), availH / Math.max(v1 - v0, 1e-9));
  const pw = (u1 - u0) * scale;
  const ph = (v1 - v0) * scale;
  const ox = pad.l;
  const oy = pad.t + (availH - ph) / 2;
  const [lo, hi] = range(sl.values);
  const img = ctx.createImageData(sl.nu, sl.nv);
  for (let iv = 0; iv < sl.nv; iv++) {
    for (let iu = 0; iu < sl.nu; iu++) {
      const v = sl.values[iv * sl.nu + iu];
      // v grows upwards on screen
      const p = ((sl.nv - 1 - iv) * sl.nu + iu) * 4;
      if (v === null || v === undefined) {
        img.data[p + 3] = 0;
        continue;
      }
      const [r, g, b] = colorAt((v - lo) / (hi - lo));
      img.data.set([r, g, b, 255], p);
    }
  }
  const off = document.createElement("canvas");
  off.width = sl.nu;
  off.height = sl.nv;
  off.getContext("2d").putImageData(img, 0, 0);
  ctx.imageSmoothingEnabled = false;
  ctx.drawImage(off, ox, oy, pw, ph);
  ctx.strokeStyle = "#556";
  ctx.strokeRect(ox, oy, pw, ph);
  ctx.fillStyle = "#9aa";
  ctx.fillText(`${u0.toFixed(1)}`, ox, oy + ph + 14);
  ctx.fillText(`${u1.toFixed(1)} mm (x)`, ox + pw - 52, oy + ph + 14);
  ctx.fillText(`${v0.toFixed(1)}`, 4, oy + ph);
  ctx.fillText(`${v1.toFixed(1)} z`, 4, oy + 10);
  // colour bar
  const bx = w - pad.r + 14;
  for (let i = 0; i < ph; i++) {
    const [r, g, b] = colorAt(1 - i / ph);
    ctx.fillStyle = `rgb(${r},${g},${b})`;
    ctx.fillRect(bx, oy + i, 12, 1);
  }
  ctx.fillStyle = "#9aa";
  ctx.fillText(fmt(hi, 4), bx + 16, oy + 9);
  ctx.fillText(fmt(lo, 4), bx + 16, oy + ph);
  ctx.fillText(sl.unit, bx, oy + ph + 14);
}

function drawLine(ln) {
  const { ctx, w, h } = fitCanvas($("canvasFemLine"));
  if (!ln) return;
  const pad = { l: 58, r: 14, t: 12, b: 30 };
  const pts = ln.points_mm.map((x, i) => [x, ln.values[i]]).filter(([, v]) => v !== null && Number.isFinite(v));
  if (!pts.length) return;
  const [x0, x1] = range(pts.map((p) => p[0]));
  const [y0, y1] = range(pts.map((p) => p[1]));
  const X = (x) => pad.l + ((x - x0) / (x1 - x0)) * (w - pad.l - pad.r);
  const Y = (y) => h - pad.b - ((y - y0) / (y1 - y0)) * (h - pad.t - pad.b);
  ctx.strokeStyle = "#334";
  ctx.strokeRect(pad.l, pad.t, w - pad.l - pad.r, h - pad.t - pad.b);
  ctx.strokeStyle = "#21918c";
  ctx.lineWidth = 2;
  ctx.beginPath();
  pts.forEach(([x, y], i) => (i ? ctx.lineTo(X(x), Y(y)) : ctx.moveTo(X(x), Y(y))));
  ctx.stroke();
  ctx.lineWidth = 1;
  ctx.fillStyle = "#9aa";
  ctx.fillText(`${x0.toFixed(1)}`, pad.l, h - 10);
  ctx.fillText(`${x1.toFixed(1)} mm (${ln.axis})`, w - pad.r - 70, h - 10);
  ctx.fillText(fmt(y1, 4), 4, pad.t + 10);
  ctx.fillText(fmt(y0, 4), 4, h - pad.b);
  ctx.fillText(ln.unit, 4, h / 2);
}

function fillSelect(id, entries, draw) {
  const sel = $(id);
  sel.innerHTML = entries.map((e, i) => `<option value="${i}">${e.label}</option>`).join("");
  sel.onchange = () => draw(entries[Number(sel.value)]?.item);
  draw(entries[0]?.item);
}

/** Why the tab is empty and what one click fixes: open an example or attach a FEM block. */
function renderEmpty() {
  const project = window.dfGetProject?.();
  const hasBlock = !!project?.physics;
  const reason = !project ? tr("femEmptyNoProject") : hasBlock ? tr("femEmptyNotRun") : tr("femEmptyNoBlock", { name: escHtml(project.name || "") });
  const examples = FEM_EXAMPLES.map(
    (p) => `<button class="btn" data-fem-open="${p}">${tr("femOpenExample", { name: p.split("/").pop().replace(".dfproj.json", "") })}</button>`
  ).join(" ");
  const add = project && !hasBlock ? `<button class="btn" data-fem-add="1">${tr("femAddBlock")}</button>` : "";
  const run = hasBlock ? `<button class="btn primary" data-fem-run="1">${tr("btnRunFem")}</button>` : "";
  $("femEmpty").innerHTML = `<p>${reason}</p><p class="small muted">${tr("femEmptyHelp")}</p><div class="fem-empty-actions">${run} ${examples} ${add}</div>`;
}

function escHtml(text) {
  return String(text).replace(/[&<>"']/g, (c) => ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;", "'": "&#39;" })[c]);
}

function openExample(path) {
  const sel = $("selProject");
  if (!sel) return;
  if (![...sel.options].some((o) => o.value === path)) {
    $("femStatus").textContent = tr("femExampleMissing", { path });
    return;
  }
  sel.value = path;
  sel.dispatchEvent(new Event("change"));
}

/** Attach the physics block of the heating example (FR4 board + SiPM die + ASIC) as a starting point. */
async function addFemBlock() {
  const status = $("femStatus");
  try {
    const r = await fetch("/api/load-project", {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({ path: FEM_EXAMPLES[0] }),
    });
    const d = await r.json();
    if (!r.ok || !d.project?.physics) throw new Error(d.error || `HTTP ${r.status}`);
    if (window.dfSetPhysics?.(d.project.physics)) status.textContent = tr("femBlockAdded");
    renderEmpty();
  } catch (err) {
    status.textContent = `${tr("femError")}: ${err.message}`;
  }
}

export function showPhysics(ph) {
  physics = ph || null;
  const empty = !physics || !STAGES.some(([k]) => physics[k]);
  $("femEmpty").style.display = empty ? "" : "none";
  $("femBody").style.display = empty ? "none" : "";
  if (empty) {
    renderEmpty();
    return;
  }
  metrics(physics);
  fillSelect("selFemSlice", collect(physics, "slices"), drawSlice);
  fillSelect("selFemLine", collect(physics, "lines"), drawLine);
}

async function runFemOnly() {
  const project = window.dfGetProject?.();
  const btn = $("btnRunFem");
  const status = $("femStatus");
  if (!project) return;
  if (!project.physics) {
    status.textContent = tr("femNoBlock");
    return;
  }
  btn.disabled = true;
  status.textContent = tr("femSubmitting");
  try {
    const res = await fetch("/api/fem", {
      method: "POST",
      headers: { "Content-Type": "application/json", "X-DetForge-Client": "ui" },
      body: JSON.stringify(project),
    });
    const sub = await res.json().catch(() => ({}));
    if (res.status !== 202) throw new Error(sub.error || tr("femSubmitFailed", { status: res.status }));
    for (;;) {
      const r = await fetch(`/api/job/${sub.job_id}`);
      const job = await r.json().catch(() => ({}));
      if (!r.ok) throw new Error(job.error || tr("femPollFailed", { status: r.status }));
      if (job.status === "done") {
        showPhysics(job.result?.physics);
        status.textContent = tr("femJobDone", { id: sub.job_id });
        return;
      }
      if (job.status === "error") throw new Error(job.error || tr("femJobFailed"));
      if (job.status === "cancelled") {
        status.textContent = tr("femJobCancelled");
        return;
      }
      status.textContent = `${tr("femJob")} ${sub.job_id}: ${job.status}${job.stage ? " · " + job.stage : ""}`;
      await new Promise((ok) => setTimeout(ok, POLL_MS));
    }
  } catch (err) {
    status.textContent = `${tr("femError")}: ${err.message}`;
  } finally {
    btn.disabled = false;
  }
}

if (typeof document !== "undefined" && $("btnRunFem")) {
  $("btnRunFem").addEventListener("click", runFemOnly);
  document.addEventListener("detforge:physics", (e) => showPhysics(e.detail));
  document.addEventListener("detforge:lang", () => showPhysics(physics));
  $("femEmpty").addEventListener("click", (e) => {
    const b = e.target.closest("button");
    if (!b) return;
    if (b.dataset.femOpen) openExample(b.dataset.femOpen);
    else if (b.dataset.femAdd) addFemBlock();
    else if (b.dataset.femRun) runFemOnly();
  });
  // the selected project changed: the empty state names it
  // another project was opened: results of the previous one no longer apply
  document.addEventListener("detforge:project", () => showPhysics(null));
  renderEmpty();
  window.addEventListener("resize", () => physics && showPhysics(physics));
  document.addEventListener("click", (e) => {
    if (e.target?.dataset?.tab === "fem" && physics) setTimeout(() => showPhysics(physics), 0);
  });
}

if (typeof document !== "undefined" && location.hash === "#fem") {
  document.querySelector('.tab[data-tab="fem"]')?.click();
}
