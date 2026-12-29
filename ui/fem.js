// FEM multiphysics view: section colour map (y = centre plane) and line plots of the
// heat / structural / electrostatics artifacts in `report.physics`. A study with a `physics`
// block delivers them through the "detforge:physics" event from app.js; "Run FEM only" posts
// the current project to the df-server job API (`POST /api/fem` → poll `/api/job/{id}`).

const $ = (id) => document.getElementById(id);
const POLL_MS = 400;
let physics = null;
let lastCztCompare = null;
const FEM_EXAMPLES = [
  "examples/fem_czt_pixelated.dfproj.json",
  "examples/fem_cdte_detector.dfproj.json",
  "examples/fem_sipm_heating.dfproj.json",
];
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

async function exportFemFieldToRamo() {
  const project = window.dfGetProject?.();
  const btn = $("btnFemToField");
  const status = $("femStatus");
  if (!project?.physics?.electrostatics) {
    if (status) status.textContent = tr("femNoElectrostatics");
    return;
  }
  if (btn) btn.disabled = true;
  if (status) status.textContent = tr("femExportingField");
  try {
    const res = await fetch("/api/fem-export-field", {
      method: "POST",
      headers: { "Content-Type": "application/json", "X-DetForge-Client": "ui" },
      body: JSON.stringify({ project }),
    });
    const d = await res.json().catch(() => ({}));
    if (!res.ok) throw new Error(d.error || d.message || `HTTP ${res.status}`);
    if (status) {
      status.textContent = tr("femExportedField", {
        path: d.rel_path,
        phiw: Number(d.phi_w_mid).toFixed(3),
      });
    }
    window.dfRegisterExportedField?.(d.rel_path, d.material);
  } catch (err) {
    if (status) status.textContent = `${tr("femError")}: ${err.message}`;
  } finally {
    if (btn) btn.disabled = false;
  }
}

function renderCztComparison() {
  const card = $("femCztCompareCard");
  if (!card || !lastCztCompare) return;
  card.style.display = "";
  const d = lastCztCompare;
  const pl = d.planar || {};
  const px = d.pixelated || {};
  const imp = d.improvement || {};
  const mbox = $("femCztMetrics");
  if (mbox) {
    const sgn = (v, u = "") => `${Number(v) >= 0 ? "+" : ""}${Number(v).toFixed(1)}${u}`;
    const irrad = d.config?.irradiation || "cathode";
    mbox.innerHTML = [
      [tr("femCztMPhiw"), `${Number(px.phi_w_mid).toFixed(4)} vs ${Number(pl.phi_w_mid).toFixed(3)}`, `w/L = ${Number(d.config?.w_over_l || 0.4).toFixed(2)} · ${irrad}`],
      [tr("femCztMCce"), `${Number(px.mean_cce_pct).toFixed(1)}±${Number(px.mean_cce_err_pct || 0).toFixed(1)}% vs ${Number(pl.mean_cce_pct).toFixed(1)}%`, `${sgn(imp.delta_cce_pct, "%")} (${tr("femCztPixelGain")})`],
      [tr("femCztMTail"), `${Number(px.tail_fraction_pct).toFixed(1)}±${Number(px.tail_fraction_err_pct || 0).toFixed(1)}% vs ${Number(pl.tail_fraction_pct).toFixed(1)}%`, `${sgn(imp.delta_tail_pct, "%")} ${tr("femCztHoleTail")}`],
      [tr("femCztMFwhm"), `${Number(px.fwhm_kev).toFixed(2)}±${Number(px.fwhm_err_kev || 0).toFixed(2)} vs ${Number(pl.fwhm_kev).toFixed(2)} keV`, `R: ${Number(px.resolution_pct).toFixed(2)}% · Shared ${Number(px.charge_shared_fraction_pct || 0).toFixed(1)}% · Compton ${Number(px.compton_fraction_pct || 0).toFixed(0)}%`],
    ].map(([t, v, sub]) => `<div class="metric-card"><span>${escHtml(t)}</span><strong>${escHtml(v)}</strong><small>${escHtml(sub)}</small></div>`).join("");
  }

  // 1. Overlaid 662 keV 3D Semiconductor MCA spectrum (Planar amber dashed vs Pixelated cyan solid)
  const cMca = $("canvasFemCztMca");
  if (cMca && Array.isArray(pl.mca_energy_kev) && Array.isArray(px.mca_energy_kev)) {
    const { ctx, w, h } = fitCanvas(cMca);
    ctx.fillStyle = "#0b1220";
    ctx.fillRect(0, 0, w, h);
    const pad = { l: 52, r: 16, t: 18, b: 30 };
    const pw = w - pad.l - pad.r;
    const ph = h - pad.t - pad.b;
    const xs = px.mca_energy_kev;
    const eMin = xs[0] ?? 0;
    const eMax = xs[xs.length - 1] ?? 750;
    const maxCnt = Math.max(1, ...(pl.mca_counts || [1]), ...(px.mca_counts || [1])) * 1.08;
    const X = (e) => pad.l + ((e - eMin) / Math.max(1e-9, eMax - eMin)) * pw;
    const Y = (c) => pad.t + ph - (c / maxCnt) * ph;
    ctx.strokeStyle = "rgba(148,163,184,0.16)";
    for (let k = 0; k <= 4; k++) {
      const y = pad.t + (k / 4) * ph;
      ctx.beginPath(); ctx.moveTo(pad.l, y); ctx.lineTo(pad.l + pw, y); ctx.stroke();
    }
    const drawCurve = (es, ys, stroke, fill, dash = []) => {
      ctx.save();
      ctx.beginPath();
      es.forEach((e, i) => {
        const x = X(e), y = Y(ys[i] || 0);
        if (i === 0) ctx.moveTo(x, y); else ctx.lineTo(x, y);
      });
      ctx.strokeStyle = stroke;
      ctx.lineWidth = 2;
      ctx.setLineDash(dash);
      ctx.stroke();
      ctx.lineTo(X(es[es.length - 1]), pad.t + ph);
      ctx.lineTo(X(es[0]), pad.t + ph);
      ctx.closePath();
      ctx.fillStyle = fill;
      ctx.fill();
      ctx.restore();
    };
    drawCurve(pl.mca_energy_kev, pl.mca_counts, "#f59e0b", "rgba(245,158,11,0.14)", [5, 3]);
    drawCurve(px.mca_energy_kev, px.mca_counts, "#22d3ee", "rgba(34,211,238,0.18)", []);
    ctx.fillStyle = "#94a3b8";
    ctx.font = "11px monospace";
    for (let k = 0; k <= 4; k++) {
      const ev = eMin + (k / 4) * (eMax - eMin);
      ctx.fillText(`${ev.toFixed(0)}${k === 4 ? " keV" : ""}`, pad.l + (k / 4) * pw - (k === 4 ? 36 : 12), h - 10);
      ctx.fillText(`${Math.round(((4 - k) / 4) * maxCnt)}`, 6, pad.t + (k / 4) * ph + 4);
    }
  }

  // 2. Depth CCE(z) and weighting potential Phi_w(z)
  const cCce = $("canvasFemCztCce");
  if (cCce && Array.isArray(pl.cce_z_um) && Array.isArray(px.cce_z_um)) {
    const { ctx, w, h } = fitCanvas(cCce);
    ctx.fillStyle = "#0b1220";
    ctx.fillRect(0, 0, w, h);
    const pad = { l: 48, r: 16, t: 22, b: 30 };
    const pw = w - pad.l - pad.r;
    const ph = h - pad.t - pad.b;
    const zs = px.cce_z_um;
    const zMax = zs[zs.length - 1] || 5000;
    const X = (z) => pad.l + (z / Math.max(1e-9, zMax)) * pw;
    const Y = (v) => pad.t + ph - Math.max(0, Math.min(1.05, v)) / 1.05 * ph;
    ctx.strokeStyle = "rgba(148,163,184,0.16)";
    for (let k = 0; k <= 4; k++) {
      const y = pad.t + (k / 4) * ph;
      ctx.beginPath(); ctx.moveTo(pad.l, y); ctx.lineTo(pad.l + pw, y); ctx.stroke();
    }
    const plotLine = (xs, ys, color, dash = [], lw = 2) => {
      ctx.save();
      ctx.strokeStyle = color;
      ctx.lineWidth = lw;
      ctx.setLineDash(dash);
      ctx.beginPath();
      xs.forEach((z, i) => { if (i === 0) ctx.moveTo(X(z), Y(ys[i])); else ctx.lineTo(X(z), Y(ys[i])); });
      ctx.stroke();
      ctx.restore();
    };
    plotLine(pl.cce_z_um, pl.cce_total, "#f59e0b", [6, 3], 2.2);
    plotLine(px.cce_z_um, px.cce_total, "#22d3ee", [], 2.4);
    plotLine(pl.cce_z_um, pl.ramo_phi_w, "rgba(245,158,11,0.5)", [2, 3], 1.4);
    plotLine(px.cce_z_um, px.ramo_phi_w, "rgba(34,211,238,0.55)", [2, 3], 1.4);
    ctx.font = "10px monospace";
    ctx.fillStyle = "#e2e8f0";
    ctx.fillText("CCE(z): solid=Pixel, dash=Planar · dotted=Φw(z)", pad.l + 4, 14);
    ctx.fillStyle = "#94a3b8";
    ctx.fillText("0 mm (Anode)", pad.l, h - 10);
    ctx.fillText(`${(zMax / 1000).toFixed(1)} mm (Cathode)`, w - pad.r - 110, h - 10);
    ctx.fillText("1.0", 10, pad.t + 10);
    ctx.fillText("0.5", 10, pad.t + ph * 0.52);
    ctx.fillText("0.0", 10, pad.t + ph);
  }
}

async function runFemCompareCzt() {
  const btn = $("btnFemCompareCzt");
  const status = $("femStatus");
  if (btn) btn.disabled = true;
  if (status) status.textContent = tr("femCztRunning");
  try {
    const irrad = $("selFemCztIrrad")?.value || "cathode";
    const res = await fetch("/api/fem-compare-czt", {
      method: "POST",
      headers: { "Content-Type": "application/json", "X-DetForge-Client": "ui" },
      body: JSON.stringify({ energy_kev: 661.657, width_mm: 10.0, thickness_mm: 5.0, pixel_mm: 2.0, bias_v: -500.0, irradiation: irrad, events: 6000, cells: 12 }),
    });
    const d = await res.json().catch(() => ({}));
    if (!res.ok) throw new Error(d.error || d.message || `HTTP ${res.status}`);
    lastCztCompare = d;
    renderCztComparison();
    if (status) {
      status.textContent = tr("femCztDone", {
        ccePx: Number(d.pixelated?.mean_cce_pct).toFixed(1),
        ccePl: Number(d.planar?.mean_cce_pct).toFixed(1),
        phiPx: Number(d.pixelated?.phi_w_mid).toFixed(3),
      });
    }
  } catch (err) {
    if (status) status.textContent = `${tr("femError")}: ${err.message}`;
  } finally {
    if (btn) btn.disabled = false;
  }
}

if (typeof document !== "undefined" && $("btnRunFem")) {
  $("btnRunFem").addEventListener("click", runFemOnly);
  $("btnFemToField")?.addEventListener("click", exportFemFieldToRamo);
  $("btnFemCompareCzt")?.addEventListener("click", runFemCompareCzt);
  document.addEventListener("detforge:physics", (e) => showPhysics(e.detail));
  document.addEventListener("detforge:lang", () => { showPhysics(physics); if (lastCztCompare) renderCztComparison(); });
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
  window.addEventListener("resize", () => { if (physics) showPhysics(physics); if (lastCztCompare) renderCztComparison(); });
  document.addEventListener("click", (e) => {
    if (e.target?.dataset?.tab === "fem") setTimeout(() => { if (physics) showPhysics(physics); if (lastCztCompare) renderCztComparison(); }, 0);
  });
}

if (typeof document !== "undefined" && location.hash === "#fem") {
  document.querySelector('.tab[data-tab="fem"]')?.click();
}
