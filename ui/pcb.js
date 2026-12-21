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

const STEPS = ["pcbStepPlace", "pcbStepAir", "pcbStepRoute", "pcbStepDrc", "pcbStepPar", "pcbStepPulse", "pcbStepGerber"];

function requestFromUi() {
  const num = (id, fb) => {
    const v = Number($(id)?.value);
    return Number.isFinite(v) ? v : fb;
  };
  return {
    board: $("selPcbBoard")?.value || "carrier",
    router: $("selPcbRouter")?.value || "astar",
    feedback_r_ohm: num("numPcbRf", 1000),
    bandwidth_mhz: num("numPcbBw", 150),
    show_top: $("chkPcbTop")?.checked ?? true,
    show_bottom: $("chkPcbBottom")?.checked ?? true,
    show_silk: $("chkPcbSilk")?.checked ?? true,
    show_labels: true,
  };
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
    `<span style="color:${pass ? "#34d399" : "#f87171"}">${esc(tr(pass ? "pcbDrcPass" : "pcbDrcFail"))}</span>`,
    `${d.error_count ?? 0} ${esc(tr("pcbErrors"))} · ${d.warning_count ?? 0} ${esc(tr("pcbWarnings"))} · ${d.connected_nets ?? 0}/${d.total_nets ?? 0} net`,
  );
  if (last.mode === "carrier") {
    const din = (last.parasitics?.nets || []).find((n) => n.net === "det_in");
    if (din) html += metric(tr("pcbMDetIn"), `${fmt(din.c_pf, 2)} pF · ${fmt(din.l_nh, 1)} nH`, `${fmt(din.length_mm, 1)} mm · Z₀ ${fmt(din.z0_ohm, 0)} Ω · ${fmt(din.delay_ps, 0)} ps`);
    const i2 = last.impact || {};
    const i4 = last.impact_4layer || {};
    const sgn = (v) => (Number(v) > 0 ? "+" : "") + fmt(v, 0);
    html += metric(
      tr("pcbMTiming"),
      `LE ${sgn(i2.timing_shift_ps)} · CFD ${sgn(i2.cfd_shift_ps)} ps`,
      `${esc(tr("pcbMTiming4"))}: LE ${sgn(i4.timing_shift_ps)} · CFD ${sgn(i4.cfd_shift_ps)} ps`,
    );
    html += metric(
      tr("pcbMCoupling"),
      `+${fmt(i2.feedback_coupling_c_pf, 3)} pF`,
      `C<sub>f</sub> ${fmt(i2.nominal_cf_pf, 2)} → ${fmt(i2.effective_cf_pf, 2)} pF · BW ${fmt(i2.effective_bw_mhz, 0)} MHz (${fmt(i2.delta_bw_pct, 1)}%)`,
    );
  }
  box.innerHTML = html;
}

/** Inject the board SVG with an airwire layer, then animate copper drawing. */
async function animateBoard(token) {
  const view = $("pcbBoardView");
  if (!view || !last) return;
  view.innerHTML = last.svg || "";
  const svg = view.querySelector("svg");
  if (!svg) return;
  svg.removeAttribute("width");
  svg.removeAttribute("height");
  svg.setAttribute("preserveAspectRatio", "xMidYMid meet");
  const NS = "http://www.w3.org/2000/svg";
  const copper = [...svg.querySelectorAll("#F_Cu line, #B_Cu line")];
  const vias = [...svg.querySelectorAll("#Vias circle")];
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
  const ds = last.drc?.summary || {};
  counter.innerHTML = `DRC · <span class="${ds.passed ? "ok" : "bad"}">${ds.error_count ?? 0} ${esc(tr("pcbErrors"))} · ${ds.warning_count ?? 0} ${esc(tr("pcbWarnings"))}</span>`;
  await sleep(500);
  if (token !== runToken) return;
  if (last.mode === "carrier") {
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
  const i2 = last.impact || {};
  const i4 = last.impact_4layer || {};
  const sev = String(i2.severity || "");
  const sevCls = /negligible/i.test(sev) ? "ok" : /moderate/i.test(sev) ? "warn" : "bad";
  const tick = (s) => esc(s).replace(/`([^`]+)`/g, "<code>$1</code>");
  box.innerHTML = `<div class="pcb-advice-head"><span>${esc(tr("pcbAdvice2"))}</span><span class="pcb-sev ${sevCls}">${esc(sev)}</span></div>
    <ul>${pick(i2).map((r) => `<li>${tick(r)}</li>`).join("")}</ul>
    <div class="pcb-advice-head"><span>${esc(tr("pcbAdvice4"))}</span><span class="pcb-sev">${esc(String(i4.severity || ""))}</span></div>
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
  const i2 = last.impact;
  const i4 = last.impact_4layer || {};
  const t = i2.t_ns || [];
  if (!t.length) return;
  // zoom on the leading edge and peak, where timing is decided
  const peakT = i2.baseline?.t_peak_ns ?? t[Math.floor(t.length / 4)];
  const tMax = Math.min(t[t.length - 1], Math.max(4 * peakT, peakT + 15));
  const series = [
    { y: i2.baseline_mv, c: "#94a3b8", label: tr("pcbCurveIdeal"), dash: [5, 4] },
    { y: i2.parasitic_mv, c: "#f43f5e", label: tr("pcbCurve2") },
    { y: i4.parasitic_mv, c: "#22d3ee", label: tr("pcbCurve4") },
  ].filter((s) => Array.isArray(s.y) && s.y.length === t.length);
  let vMax = 1;
  series.forEach((s) => s.y.forEach((v, k) => { if (t[k] <= tMax && v > vMax) vMax = v; }));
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
  const nShow = Math.max(2, Math.round(t.length * frac));
  series.forEach((s) => {
    ctx.strokeStyle = s.c;
    ctx.lineWidth = 2;
    ctx.setLineDash(s.dash || []);
    ctx.beginPath();
    let started = false;
    for (let k = 0; k < nShow; k++) {
      if (t[k] > tMax) break;
      const x = X(t[k]);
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
    ctx.fillText(`CFD 50%: Δt₂ₗ = ${fmt(i2.cfd_shift_ps, 0)} ps · Δt₄ₗ = ${fmt(i4.cfd_shift_ps, 0)} ps`, pad.left + 8, pad.top + 16);
    drawEdgeInset(ctx, series, t, i2, w, h, pad);
  }
}

/** Zoomed inset of the rising edge around the 50 % CFD crossing, where the
 * picosecond-level timing shift caused by the parasitics becomes visible. */
function drawEdgeInset(ctx, series, t, i2, w, h, pad) {
  const tc = i2.baseline?.t_cfd_50_ns;
  if (!Number.isFinite(tc)) return;
  const half = 0.6; // ns either side of the crossing
  const t0 = tc - half, t1 = tc + half;
  const iw = Math.min(250, w * 0.42), ih = Math.min(150, h * 0.45);
  const ix = w - pad.right - iw - 6, iy = h - pad.bottom - ih - 6;
  let vLo = Infinity, vHi = -Infinity;
  series.forEach((s) => s.y.forEach((v, k) => { if (t[k] >= t0 && t[k] <= t1) { vLo = Math.min(vLo, v); vHi = Math.max(vHi, v); } }));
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
    for (let k = 0; k < t.length; k++) {
      if (t[k] < t0 || t[k] > t1) continue;
      if (!started) { ctx.moveTo(X(t[k]), Y(s.y[k])); started = true; } else ctx.lineTo(X(t[k]), Y(s.y[k]));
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
      .map((v) => `<tr><td><code class="${v.severity === "Error" ? "bad" : "warn"}">${esc(v.code)}</code></td><td>${esc(v.net || v.refdes || "")}</td><td>${esc(v.message)}</td></tr>`)
      .join("")}</tbody></table>`;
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

async function runPcb() {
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
    last = data;
    focusedNet = null;
    if ($("pcbAdvice")) $("pcbAdvice").innerHTML = "";
    $("pcbTable").innerHTML = "";
    $("pcbGerber").innerHTML = "";
    const c = $("canvasPcbPulse");
    if (c) prepCanvas(c).ctx.clearRect(0, 0, c.width, c.height);
    renderMetrics();
    if (status) status.textContent = `${tr("pcbMsgDone")} · ${fmt(data.elapsed_ms, 1)} ms`;
    await animateBoard(token);
  } catch (err) {
    if (status) status.textContent = `PCB: ${err.message}`;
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
    $("btnRunPcb")?.addEventListener("click", runPcb);
    ["selPcbBoard", "selPcbRouter", "chkPcbTop", "chkPcbBottom", "chkPcbSilk"].forEach((id) =>
      $(id)?.addEventListener("change", () => { if (last) runPcb(); }),
    );
    document.addEventListener("detforge:lang", rerender);
    window.addEventListener("resize", () => { if (last) rerender(); });
    renderSteps(-1);
  };
  if (document.readyState === "loading") document.addEventListener("DOMContentLoaded", init);
  else init();
}
