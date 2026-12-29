// Detector-to-board single flow UI (ZN.2): 4-step strip (Detector -> Preamplifier -> Board -> Result)
// without adding a new tab. Uses the active project, catalog, PCB editor (`detforge.pcb/v2`) and
// `POST /api/chain/v1`. Every step displays where its inputs come from; editing a trace on the board
// marks Result as stale and offers one-click refresh; bare vs board timing is shown side-by-side
// with difference and MC statistical uncertainty alongside the permanent blind-test warning.

const $ = (id) => document.getElementById(id);
const tr = (key, vars) => (typeof window !== "undefined" && window.dfT ? window.dfT(key, vars) : key);
const lang = () => (typeof window !== "undefined" && window.dfGetCurrentLang ? window.dfGetCurrentLang() : "tr");
const esc = (s) =>
  String(s ?? "").replace(/[&<>"']/g, (c) => ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;", "'": "&#39;" })[c]);

function numOrNull(v) {
  if (v == null || typeof v === "boolean") return null;
  if (typeof v === "string" && v.trim() === "") return null;
  const n = Number(v);
  return Number.isFinite(n) ? n : null;
}

function fmt(v, d = 2) {
  const n = numOrNull(v);
  return n == null ? "\u2014" : n.toFixed(d);
}

function fmtSigned(v, d = 2) {
  const n = numOrNull(v);
  if (n == null) return "\u2014";
  return `${n >= 0 ? "+" : ""}${n.toFixed(d)}`;
}

function locText(obj) {
  if (!obj) return "";
  if (typeof obj === "string") return obj;
  return obj[lang()] || obj.en || obj.tr || "";
}

const state = {
  activeStep: null, // null | "detector" | "preamp" | "board" | "result"
  running: false,
  stale: false,
  staleReason: "", // "" | "board" | "inputs"
  lastResponse: null,
  lastRequest: null,
  lastSignature: null,
  lastComputedAt: null,
  inputSources: {
    crystal: "project",
    sensor: "project",
    coupling: "project",
    preamp: "project",
  },
  syncedOnce: false,
  notes: [], // functions, so a language change can print them again
  preferredNet: "det_in",
};

function catalog() {
  return window.dfGetAppState?.()?.catalog || [];
}

function activeProject() {
  return window.dfGetProject?.() || null;
}

function resolveProjectExpr(expr, proj) {
  const fn = window.__dfUi?.evalSimpleParam;
  if (typeof fn === "function") {
    const v = fn(expr, proj?.parameters);
    if (numOrNull(v) != null) return v;
  }
  const s = String(expr ?? "").trim();
  if (!s) return null;
  const p = proj?.parameters?.[s];
  if (p) return numOrNull(p.expr);
  return numOrNull(s);
}

function resolveProjectTempK(proj) {
  const fn = window.__dfUi?.ucmpProjectTempC;
  if (typeof fn === "function") {
    const r = fn(proj);
    if (r && numOrNull(r.tempC) != null) return Number((r.tempC + 273.15).toFixed(2));
  }
  const raw = resolveProjectExpr(proj?.electronics?.temperature_k ?? "T_op", proj);
  if (raw != null && raw >= 200 && raw <= 400) return raw;
  return null;
}

function resolveProjectBiasV(proj) {
  const fn = window.__dfUi?.ucmpProjectBiasV;
  if (typeof fn === "function") {
    const r = fn(proj);
    if (r && numOrNull(r.biasV) != null) return r.biasV;
  }
  return resolveProjectExpr(proj?.sensor?.bias_v, proj);
}

function nominalSipmBias(sensorObj) {
  const p = sensorObj?.parameters || {};
  const vbr = numOrNull(p.breakdown_v);
  const vov = numOrNull(p.nominal_overvoltage_v);
  if (vbr != null && vov != null && vbr + vov > 0) return Number((vbr + vov).toFixed(2));
  return null; // no overvoltage in the catalog: the field stays empty and the run asks for it
}

function setSourceTag(elId, kind) {
  const el = $(elId);
  if (!el) return;
  const key = { project: "cfSrcProj", catalog: "cfSrcCatalog", default: "cfSrcDefault" }[kind] || "cfSrcCustom";
  el.textContent = tr(key);
  el.dataset.srcKind = kind;
}

function populateCatalogSelects() {
  const cat = catalog();
  const scints = cat.filter((c) => c.category === "scintillator");
  const sipms = cat.filter((c) => c.category === "sipm");

  const selC = $("selCfCrystal");
  if (selC) {
    const cur = selC.value;
    selC.innerHTML = scints
      .map((c) => `<option value="${esc(c.id)}" translate="no">${esc(c.vendor ? `${c.vendor} - ${c.part_number}` : c.part_number || c.id)}</option>`)
      .join("");
    if (cur && scints.some((c) => c.id === cur)) selC.value = cur;
  }

  const selS = $("selCfSensor");
  if (selS) {
    const cur = selS.value;
    selS.innerHTML = sipms
      .map((c) => `<option value="${esc(c.id)}" translate="no">${esc(c.vendor ? `${c.vendor} - ${c.part_number}` : c.part_number || c.id)}</option>`)
      .join("");
    if (cur && sipms.some((c) => c.id === cur)) selS.value = cur;
  }
}

function updateDetectorCatalogMeta() {
  const cat = catalog();
  const cObj = cat.find((c) => c.id === $("selCfCrystal")?.value);
  const sObj = cat.find((c) => c.id === $("selCfSensor")?.value);
  const cMeta = $("cfCrystalMeta");
  if (cMeta) {
    if (cObj) {
      const ly = numOrNull(cObj.parameters?.light_yield_ph_per_mev);
      const decay = numOrNull(cObj.parameters?.decay_time_ns);
      const ref = cObj.datasheet_ref || cObj.id;
      const parts = [];
      if (ly != null) parts.push(`${Math.round(ly)} ph/MeV`);
      if (decay != null) parts.push(`tau=${decay} ns`);
      cMeta.textContent = `${tr("cfCatRefPrefix")}: ${ref}${parts.length ? ` (${parts.join(", ")})` : ""}`;
    } else {
      cMeta.textContent = "";
    }
  }
  const sMeta = $("cfSensorMeta");
  if (sMeta) {
    if (sObj) {
      const p = sObj.parameters || {};
      const parts = [];
      if (numOrNull(p.breakdown_v) != null) parts.push(`V_br=${p.breakdown_v} V`);
      if (numOrNull(p.terminal_capacitance_pf) != null) parts.push(`C=${p.terminal_capacitance_pf} pF`);
      if (numOrNull(p.tau_rise_ns) != null) parts.push(`tau_r=${p.tau_rise_ns} ns`);
      const ref = sObj.datasheet_ref || sObj.id;
      sMeta.textContent = `${tr("cfCatRefPrefix")}: ${ref}${parts.length ? ` (${parts.join(", ")})` : ""}`;
    } else {
      sMeta.textContent = "";
    }
  }
}

/** Project name and the notes of the last sync, in the current language. */
function renderDetectorSource() {
  const notice = $("cfDetNotice");
  if (notice) {
    notice.textContent = state.notes.map((n) => n()).join(" ");
    notice.classList.toggle("hidden", !state.notes.length);
  }
  const src = $("cfDetSourceLine");
  if (src) src.textContent = tr("cfDetSrcNamed", { project: activeProject()?.name || tr("cfNoProjectName") });
}

function syncFromActiveProject(opts = {}) {
  const proj = activeProject();
  const cat = catalog();
  populateCatalogSelects();
  const notes = [];
  // A value the project does not give is filled with a default, and shown as one
  const defaulted = [];
  const orDefault = (group, label, value, ok, fallback) => {
    if (value != null && ok(value)) return value;
    defaulted.push([label, fallback]);
    state.inputSources[group] = "default";
    return fallback;
  };
  const positive = (v) => v > 0;

  const scints = cat.filter((c) => c.category === "scintillator");
  const sipms = cat.filter((c) => c.category === "sipm");

  // 1. Crystal
  const projCrystalId = proj?.scintillator_component_id || "";
  if (scints.some((c) => c.id === projCrystalId)) {
    if ($("selCfCrystal")) $("selCfCrystal").value = projCrystalId;
    state.inputSources.crystal = "project";
  } else if (scints.length) {
    if ($("selCfCrystal")) $("selCfCrystal").value = scints[0].id;
    state.inputSources.crystal = "catalog";
  }

  const scintGeo = (proj?.geometry || []).find((g) => g.role === "scintillator") || proj?.geometry?.[0];
  let sx = null;
  let sy = null;
  let sz = null;
  if (scintGeo?.shape?.kind === "box") {
    const gx = resolveProjectExpr(scintGeo.shape.x_mm, proj);
    const gy = resolveProjectExpr(scintGeo.shape.y_mm, proj);
    const gz = resolveProjectExpr(scintGeo.shape.z_mm, proj);
    if (gx != null && gx > 0) sx = gx;
    if (gy != null && gy > 0) sy = gy;
    if (gz != null && gz > 0) sz = gz;
  } else if (scintGeo?.shape?.kind === "cylinder") {
    const r = resolveProjectExpr(scintGeo.shape.radius_mm, proj);
    const l = resolveProjectExpr(scintGeo.shape.length_mm, proj);
    if (r != null && r > 0) {
      sx = Number((2 * r).toFixed(2));
      sy = sx;
    }
    if (l != null && l > 0) sz = l;
    notes.push(() => tr("cfNoteBoxApproximation"));
  } else if (scintGeo?.shape?.kind === "hex-prism") {
    const af = resolveProjectExpr(scintGeo.shape.across_flats_mm, proj);
    const l = resolveProjectExpr(scintGeo.shape.length_mm, proj);
    if (af != null && af > 0) {
      sx = af;
      sy = af;
    }
    if (l != null && l > 0) sz = l;
    notes.push(() => tr("cfNoteBoxApproximation"));
  }
  sx = orDefault("crystal", "X (mm)", sx, positive, 3);
  sy = orDefault("crystal", "Y (mm)", sy, positive, 3);
  sz = orDefault("crystal", "Z (mm)", sz, positive, 20);
  if ($("numCfX")) $("numCfX").value = String(sx);
  if ($("numCfY")) $("numCfY").value = String(sy);
  if ($("numCfZ")) $("numCfZ").value = String(sz);

  // 2. SiPM sensor (endpoint requires a SiPM with catalog parameters)
  const projSenId = proj?.sensor?.component_id || "";
  const projSenObj = cat.find((c) => c.id === projSenId);
  let chosenSipm = sipms.find((c) => c.id === projSenId) || null;
  let biasV = null;
  if (chosenSipm) {
    state.inputSources.sensor = "project";
    biasV = resolveProjectBiasV(proj);
    if (biasV == null) {
      biasV = nominalSipmBias(chosenSipm);
      state.inputSources.sensor = "catalog";
    }
  } else if (sipms.length) {
    chosenSipm = sipms.find((c) => c.id === "hamamatsu.s14160_3015ps") || sipms[0];
    state.inputSources.sensor = "catalog";
    biasV = nominalSipmBias(chosenSipm);
    if (projSenObj) {
      const names = { projSensor: projSenObj.part_number || projSenObj.id, picked: chosenSipm.part_number || chosenSipm.id };
      notes.push(() => tr("cfNoteSipmRequired", names));
    }
  }
  if (chosenSipm && $("selCfSensor")) $("selCfSensor").value = chosenSipm.id;
  if ($("numCfBias")) $("numCfBias").value = biasV != null ? String(biasV) : "";
  const tempK = orDefault("sensor", "T (K)", resolveProjectTempK(proj), positive, 298.15);
  if ($("numCfTemp")) $("numCfTemp").value = String(tempK);

  // 3. Coupling & Source
  const lce = numOrNull(proj?.sensor?.optical_collection_eff);
  const energyKev = resolveProjectExpr(proj?.source?.energy_kev, proj);
  const events = numOrNull(proj?.source?.events);
  state.inputSources.coupling = "project";
  if ($("numCfLce")) $("numCfLce").value = String(orDefault("coupling", "cfLblLce", lce, (v) => v > 0 && v <= 1, 0.45));
  if ($("numCfEnergy")) $("numCfEnergy").value = String(orDefault("coupling", "cfLblEnergy", energyKev, positive, 511));
  // The endpoint takes 100 to 50000 events; a project outside that range is brought to the nearest limit
  const eventsFit = events == null ? null : Math.min(50000, Math.max(100, Math.round(events)));
  if (events != null && eventsFit !== Math.round(events)) notes.push(() => tr("cfNoteEventsClamped", { project: events, used: eventsFit }));
  if ($("numCfEvents")) $("numCfEvents").value = String(orDefault("coupling", "cfLblEvents", eventsFit, positive, 3000));

  // 4. Preamp
  const rf = resolveProjectExpr(proj?.electronics?.feedback_r_ohm, proj);
  const bw = resolveProjectExpr(proj?.electronics?.bandwidth_mhz, proj);
  const vcc = numOrNull(proj?.electronics?.rail_v);
  state.inputSources.preamp = "project";
  if ($("numCfRf")) $("numCfRf").value = String(orDefault("preamp", "R_f (\u03a9)", rf, positive, 330));
  if ($("numCfBw")) $("numCfBw").value = String(orDefault("preamp", "BW (MHz)", bw, positive, 150));
  if ($("numCfVcc")) $("numCfVcc").value = String(orDefault("preamp", "V_cc (V)", vcc, positive, 3.3));
  if (defaulted.length) {
    const fields = () => defaulted.map(([label, v]) => `${label.startsWith("cf") ? tr(label) : label} = ${v}`).join(", ");
    notes.push(() => tr("cfNoteDefaults", { fields: fields() }));
  }
  state.notes = notes;
  renderDetectorSource();

  setSourceTag("cfSrcCrystal", state.inputSources.crystal);
  setSourceTag("cfSrcSensor", state.inputSources.sensor);
  setSourceTag("cfSrcCoupling", state.inputSources.coupling);
  setSourceTag("cfSrcPreamp", state.inputSources.preamp);
  updateDetectorCatalogMeta();
  renderPreampUpstream();
  state.syncedOnce = true;

  if (!opts.silent) {
    checkStaleness("inputs");
  }
}

function getPcbDocRaw() {
  const raw = window.__dfPcbEditor?.getDoc?.()?.raw;
  if (!raw) return null;
  const { simulation, assembly, ...board } = raw; // inputs of simulation and assembly are not part of the board
  return board;
}

function routedNetsOf(raw) {
  if (!raw) return [];
  const routed = new Set((raw.tracks || []).map((t) => String(t.net || "").trim()).filter(Boolean));
  const padNets = new Set();
  for (const p of raw.parts || []) {
    for (const n of Object.values(p.pad_nets || {})) {
      if (n) padNets.add(String(n).trim());
    }
  }
  const names = (raw.nets || [])
    .map((n) => String(n.name || "").trim())
    .filter((n) => n && routed.has(n) && padNets.has(n));
  if (names.length) return [...new Set(names)];
  return [...routed];
}

function syncBoardControls() {
  const raw = getPcbDocRaw();
  const sel = $("selCfInputNet");
  const chip = $("cfBoardDocChip");
  if (chip) {
    if (raw) {
      const nTracks = (raw.tracks || []).length;
      const nParts = (raw.parts || []).length;
      chip.textContent = tr("cfBoardDocInfo", {
        name: raw.name || "detforge.pcb/v2",
        parts: nParts,
        tracks: nTracks,
      });
    } else {
      chip.textContent = tr("cfBoardDocNotLoaded");
    }
  }
  if (!sel) return;
  const nets = routedNetsOf(raw);
  const prev = sel.value || state.preferredNet;
  if (!nets.length) {
    sel.innerHTML = `<option value="det_in" translate="no">det_in</option>`;
    return;
  }
  sel.innerHTML = nets
    .map((n) => `<option value="${esc(n)}" translate="no">${esc(n === "0" ? "GND (0)" : n)}</option>`)
    .join("");
  if (nets.includes(prev)) {
    sel.value = prev;
  } else if (nets.includes("det_in")) {
    sel.value = "det_in";
  } else {
    sel.value = nets[0];
  }
  state.preferredNet = sel.value;
}

async function ensureBoardLoaded() {
  if (getPcbDocRaw()) {
    syncBoardControls();
    return getPcbDocRaw();
  }
  if (window.__dfPcbEditor?.loadExample) {
    await window.__dfPcbEditor.loadExample("tia_carrier");
    syncBoardControls();
  }
  return getPcbDocRaw();
}

function buildChainRequest(pcbRaw) {
  const crystalId = $("selCfCrystal")?.value || "";
  const sensorId = $("selCfSensor")?.value || "";
  const sx = numOrNull($("numCfX")?.value);
  const sy = numOrNull($("numCfY")?.value);
  const sz = numOrNull($("numCfZ")?.value);
  const biasV = numOrNull($("numCfBias")?.value);
  const tempK = numOrNull($("numCfTemp")?.value);
  const lce = numOrNull($("numCfLce")?.value);
  const energyKev = numOrNull($("numCfEnergy")?.value);
  const events = numOrNull($("numCfEvents")?.value);
  const rf = numOrNull($("numCfRf")?.value);
  const bw = numOrNull($("numCfBw")?.value);
  const vcc = numOrNull($("numCfVcc")?.value);

  const missing = [];
  if (!crystalId) missing.push("crystal.component_id");
  if (!sensorId) missing.push("sensor.component_id");
  if (sx == null || sy == null || sz == null || sx <= 0 || sy <= 0 || sz <= 0) missing.push("crystal.size_mm");
  if (biasV == null || biasV <= 0) missing.push("sensor.bias_v");
  if (tempK == null || tempK < 200 || tempK > 400) missing.push("sensor.temperature_k");
  if (lce == null || lce <= 0 || lce > 1) missing.push("coupling.optical_collection_eff");
  if (rf == null || rf <= 0) missing.push("preamp.rf_ohm");
  if (bw == null || bw <= 0) missing.push("preamp.bw_mhz");
  if (vcc == null || vcc <= 0) missing.push("preamp.vcc_v");
  if (energyKev == null || energyKev <= 0) missing.push("source.energy_kev");
  if (events == null || events < 100) missing.push("source.events");
  if (missing.length) {
    throw new Error(tr("cfErrInvalidFields", { fields: missing.join(", ") }));
  }

  const seed = numOrNull(activeProject()?.source?.seed) ?? 2026;
  const req = {
    crystal: { component_id: crystalId, size_mm: [sx, sy, sz] },
    sensor: { component_id: sensorId, bias_v: biasV, temperature_k: tempK },
    coupling: { optical_collection_eff: lce },
    preamp: { rf_ohm: rf, bw_mhz: bw, vcc_v: vcc },
    source: { energy_kev: energyKev, events: Math.round(events), seed: Math.round(seed) },
  };
  const includeBoard = $("chkCfIncludeBoard")?.checked !== false;
  if (includeBoard && pcbRaw) {
    const net = $("selCfInputNet")?.value || "det_in";
    req.pcb = { doc: pcbRaw, input_net: net };
  }
  return req;
}

function currentInputSignature() {
  try {
    const req = buildChainRequest(getPcbDocRaw());
    return JSON.stringify(req);
  } catch (_) {
    return null;
  }
}

function renderPreampUpstream() {
  const box = $("cfPreampUpstream");
  if (!box) return;
  const cat = catalog();
  const cObj = cat.find((c) => c.id === $("selCfCrystal")?.value);
  const sObj = cat.find((c) => c.id === $("selCfSensor")?.value);
  const cName = cObj ? (cObj.part_number || cObj.id) : ($("selCfCrystal")?.value || "\u2014");
  const sName = sObj ? `${sObj.vendor || ""} ${sObj.part_number || sObj.id}`.trim() : ($("selCfSensor")?.value || "\u2014");
  const sizeTxt = `${$("numCfX")?.value || "\u2014"} \u00d7 ${$("numCfY")?.value || "\u2014"} \u00d7 ${$("numCfZ")?.value || "\u2014"} mm`;
  const biasTxt = `${$("numCfBias")?.value || "\u2014"} V · ${$("numCfTemp")?.value || "\u2014"} K`;
  const lceTxt = `${$("numCfLce")?.value || "\u2014"} · ${$("numCfEnergy")?.value || "\u2014"} keV (N=${$("numCfEvents")?.value || "\u2014"})`;
  box.innerHTML = `
    <div class="cf-up-row"><span>${esc(tr("cfCardCrystal"))}</span><strong>${esc(cName)} (${esc(sizeTxt)})</strong></div>
    <div class="cf-up-row"><span>${esc(tr("cfCardSensor"))}</span><strong>${esc(sName)} (${esc(biasTxt)})</strong></div>
    <div class="cf-up-row"><span>${esc(tr("cfCardCoupling"))}</span><strong>LCE ${esc(lceTxt)}</strong></div>
    <div class="cf-up-row"><span>${esc(tr("cfUpChargeOrigin"))}</span><strong>${esc(tr("cfUpChargeEngine"))}</strong></div>
  `;
}

function updateStripUi() {
  const stepBtns = [
    ["detector", "btnCfStepDetector"],
    ["preamp", "btnCfStepPreamp"],
    ["board", "btnCfStepBoard"],
    ["result", "btnCfStepResult"],
  ];
  for (const [key, id] of stepBtns) {
    const btn = $(id);
    if (!btn) continue;
    btn.classList.toggle("active", state.activeStep === key);
    btn.classList.toggle("done", Boolean(state.lastResponse) && !state.stale);
    btn.setAttribute("aria-pressed", String(state.activeStep === key));
  }

  const resBtn = $("btnCfStepResult");
  if (resBtn) resBtn.classList.toggle("stale", Boolean(state.stale));
  $("cfStaleBadge")?.classList.toggle("hidden", !state.stale);
  $("cfBoardStaleNote")?.classList.toggle("hidden", !state.stale);
  $("cfResultStaleBanner")?.classList.toggle("hidden", !(state.stale && state.lastResponse));

  const runBtn = $("btnCfRun");
  if (runBtn) {
    runBtn.disabled = state.running;
    runBtn.textContent = state.running
      ? tr("cfBtnRunning")
      : state.stale
        ? tr("cfBtnRefresh")
        : state.lastResponse
          ? tr("cfBtnRecompute")
          : tr("cfBtnRun");
  }
  const boardBtn = $("btnCfBoardRefresh");
  if (boardBtn) {
    boardBtn.disabled = state.running;
    boardBtn.textContent = state.running
      ? tr("cfBtnRunning")
      : state.stale
        ? tr("cfBtnRefreshResult")
        : state.lastResponse
          ? tr("cfBtnToResult")
          : tr("cfBtnRunToResult");
  }
  const resRefreshBtn = $("btnCfResultRefresh");
  if (resRefreshBtn) {
    resRefreshBtn.disabled = state.running;
    resRefreshBtn.textContent = state.running ? tr("cfBtnRunning") : tr("cfBtnRefresh");
  }
  const bannerBtn = $("btnCfStaleBannerRefresh");
  if (bannerBtn) bannerBtn.disabled = state.running;

  const staleText = $("cfResultStaleText");
  if (staleText) {
    staleText.textContent = state.staleReason === "board" ? tr("cfResStaleBoardMsg") : tr("cfResStaleMsg");
  }

  const closeBtn = $("btnCfClose");
  if (closeBtn) closeBtn.classList.toggle("hidden", state.activeStep === null);

  const sumEl = $("cfStripSummary");
  if (sumEl) {
    if (state.running) {
      sumEl.textContent = tr("cfStripRunning");
    } else if (state.stale && state.lastResponse) {
      sumEl.textContent = state.staleReason === "board" ? tr("cfStripStaleBoard") : tr("cfStripStaleInputs");
    } else if (state.lastResponse) {
      const r = state.lastResponse.result;
      const b = state.lastResponse.without_board;
      const le = r?.timing?.ctr_leading_edge_fwhm?.value;
      const leB = b?.timing?.ctr_leading_edge_fwhm?.value;
      const rise = r?.rise_time_10_90?.value;
      const net = state.lastResponse.board?.input_net;
      if (b && le != null && leB != null) {
        sumEl.textContent = tr("cfStripDoneBoard", {
          net: net || "det_in",
          bare: fmt(leB, 1),
          board: fmt(le, 1),
          rise: fmt(rise, 2),
        });
      } else if (le != null) {
        sumEl.textContent = tr("cfStripDoneBare", { ctr: fmt(le, 1), rise: fmt(rise, 2) });
      } else {
        sumEl.textContent = tr("cfStripDoneGeneric");
      }
    } else {
      sumEl.textContent = tr("cfStripIdle");
    }
  }
}

function checkStaleness(reason = "inputs") {
  if (!state.lastResponse || !state.lastSignature) return;
  const sig = currentInputSignature();
  const changed = sig == null || sig !== state.lastSignature;
  if (changed) {
    state.stale = true;
    state.staleReason = reason;
  } else {
    state.stale = false;
    state.staleReason = "";
  }
  updateStripUi();
}

function openStep(step) {
  if (!state.syncedOnce) syncFromActiveProject({ silent: true });
  state.activeStep = step;
  const vp = document.querySelector(".viewport-pane");
  const panel = $("chainFlowPanel");
  const boardBar = $("cfBoardBar");

  if (step === "board") {
    vp?.classList.remove("cf-panel-open");
    panel?.classList.add("hidden");
    boardBar?.classList.remove("hidden");
    window.dfActivateTab?.("pcb");
    ensureBoardLoaded();
  } else if (step === "detector" || step === "preamp" || step === "result") {
    boardBar?.classList.add("hidden");
    panel?.classList.remove("hidden");
    vp?.classList.add("cf-panel-open");
    $("cfViewDetector")?.classList.toggle("hidden", step !== "detector");
    $("cfViewPreamp")?.classList.toggle("hidden", step !== "preamp");
    $("cfViewResult")?.classList.toggle("hidden", step !== "result");
    if (step === "detector") {
      populateCatalogSelects();
      updateDetectorCatalogMeta();
    } else if (step === "preamp") {
      renderPreampUpstream();
    } else if (step === "result") {
      renderResultView();
      requestAnimationFrame(() => drawPulseChart());
    }
  } else {
    closePanel();
    return;
  }
  updateStripUi();
}

function closePanel() {
  state.activeStep = null;
  document.querySelector(".viewport-pane")?.classList.remove("cf-panel-open");
  $("chainFlowPanel")?.classList.add("hidden");
  $("cfBoardBar")?.classList.add("hidden");
  updateStripUi();
}

function formatValWithSigma(val, sigma, unit, digits = 1) {
  const v = numOrNull(val);
  if (v == null) return "\u2014";
  const s = numOrNull(sigma);
  if (s != null && s > 0) return `${v.toFixed(digits)} \u00b1 ${s.toFixed(digits)} ${unit}`;
  return `${v.toFixed(digits)} ${unit}`;
}

function formatDiffWithSigma(boardVal, bareVal, boardSig, bareSig, unit, digits = 1) {
  const vb = numOrNull(boardVal);
  const v0 = numOrNull(bareVal);
  if (vb == null || v0 == null) return "\u2014";
  const diff = vb - v0;
  const sb = numOrNull(boardSig);
  const s0 = numOrNull(bareSig);
  const sDiff = sb != null && s0 != null ? Math.hypot(sb, s0) : null;
  if (sDiff != null && sDiff > 0) return `${fmtSigned(diff, digits)} \u00b1 ${sDiff.toFixed(digits)} ${unit}`;
  return `${fmtSigned(diff, digits)} ${unit}`;
}

function renderResultView() {
  const resp = state.lastResponse;
  const emptyEl = $("cfResultEmpty");
  const dataEl = $("cfResultData");
  const ringEl = $("cfRingingBanner");
  const errEl = $("cfResultError");

  if (!resp) {
    emptyEl?.classList.remove("hidden");
    dataEl?.classList.add("hidden");
    ringEl?.classList.add("hidden");
    renderBlindWarning(null, []);
    return;
  }

  emptyEl?.classList.add("hidden");
  dataEl?.classList.remove("hidden");
  if (errEl) errEl.classList.add("hidden");

  const r = resp.result;
  const bare = resp.without_board;
  const hasBoard = Boolean(bare && resp.board);
  const bareBlock = hasBoard ? bare : r;
  const boardBlock = hasBoard ? r : null;

  // Provenance summary line
  const provEl = $("cfResProvenance");
  if (provEl && state.lastRequest) {
    const q = state.lastRequest;
    const bTxt = resp.board
      ? `${resp.board.board_name} (${resp.board.input_net})`
      : tr("cfProvNoBoard");
    provEl.textContent = tr("cfResProvFilled", {
      crystal: `${q.crystal.component_id} [${q.crystal.size_mm.join("x")} mm]`,
      sensor: `${q.sensor.component_id} @ ${q.sensor.bias_v} V`,
      preamp: `R_f=${q.preamp.rf_ohm} \u03a9, BW=${q.preamp.bw_mhz} MHz`,
      board: bTxt,
    });
  }

  const metaTag = $("cfBoardMetaTag");
  if (metaTag) {
    metaTag.textContent = resp.board
      ? `${resp.board.board_name} \u00b7 ${resp.board.input_net}`
      : tr("cfProvNoBoard");
  }

  // Ringing warning (K12): rise time with board < without board
  const ringingShort =
    hasBoard &&
    numOrNull(boardBlock.rise_time_10_90?.value) != null &&
    numOrNull(bareBlock.rise_time_10_90?.value) != null &&
    boardBlock.rise_time_10_90.value < bareBlock.rise_time_10_90.value;
  if (ringEl) {
    if (ringingShort) {
      ringEl.textContent = tr("cfRingingWarn", {
        bare: fmt(bareBlock.rise_time_10_90.value, 3),
        board: fmt(boardBlock.rise_time_10_90.value, 3),
      });
      ringEl.classList.remove("hidden");
    } else {
      ringEl.classList.add("hidden");
      ringEl.textContent = "";
    }
  }

  // Comparison table (bare vs board side-by-side with difference and uncertainty)
  const tbody = $("cfCompareBody");
  if (tbody) {
    const rows = [];
    const originCell = (qty) => {
      if (!qty) return "\u2014";
      const src = locText(qty.source);
      return `<strong>${esc(tr("cfColOrigin"))}:</strong> ${esc(src)} · <code translate="no">${esc(qty.engine || "")}</code>`;
    };

    const addRow = (label, bareHtml, boardHtml, diffHtml, qty, rowCls = "") => {
      rows.push(
        `<tr class="${rowCls}">
          <td><strong>${esc(label)}</strong></td>
          <td class="cf-num">${bareHtml}</td>
          <td class="cf-num">${boardHtml}</td>
          <td class="cf-num cf-diff">${diffHtml}</td>
        </tr>
        <tr class="cf-row-origin ${rowCls}"><td class="cf-origin" colspan="4">${originCell(qty)}</td></tr>`,
      );
    };

    const tBare = bareBlock.timing || {};
    const tBoard = boardBlock?.timing || null;

    addRow(
      tr("cfRowCtrLe"),
      esc(formatValWithSigma(tBare.ctr_leading_edge_fwhm?.value, tBare.ctr_leading_edge_stat_sigma?.value, "ps", 1)),
      tBoard
        ? esc(formatValWithSigma(tBoard.ctr_leading_edge_fwhm?.value, tBoard.ctr_leading_edge_stat_sigma?.value, "ps", 1))
        : "\u2014",
      tBoard
        ? esc(
            formatDiffWithSigma(
              tBoard.ctr_leading_edge_fwhm?.value,
              tBare.ctr_leading_edge_fwhm?.value,
              tBoard.ctr_leading_edge_stat_sigma?.value,
              tBare.ctr_leading_edge_stat_sigma?.value,
              "ps",
              1,
            ),
          )
        : "\u2014",
      (tBoard || tBare).ctr_leading_edge_fwhm,
      "cf-row-timing",
    );

    addRow(
      tr("cfRowCtrCfd"),
      esc(formatValWithSigma(tBare.ctr_cfd_fwhm?.value, tBare.ctr_cfd_stat_sigma?.value, "ps", 1)),
      tBoard
        ? esc(formatValWithSigma(tBoard.ctr_cfd_fwhm?.value, tBoard.ctr_cfd_stat_sigma?.value, "ps", 1))
        : "\u2014",
      tBoard
        ? esc(
            formatDiffWithSigma(
              tBoard.ctr_cfd_fwhm?.value,
              tBare.ctr_cfd_fwhm?.value,
              tBoard.ctr_cfd_stat_sigma?.value,
              tBare.ctr_cfd_stat_sigma?.value,
              "ps",
              1,
            ),
          )
        : "\u2014",
      (tBoard || tBare).ctr_cfd_fwhm,
      "cf-row-timing",
    );

    addRow(
      tr("cfRowThreshold"),
      `${esc(fmt(tBare.leading_edge_threshold?.value, 3))} mV`,
      tBoard ? `${esc(fmt(tBoard.leading_edge_threshold?.value, 3))} mV` : "\u2014",
      tBoard
        ? `${esc(fmtSigned((tBoard.leading_edge_threshold?.value ?? NaN) - (tBare.leading_edge_threshold?.value ?? NaN), 3))} mV`
        : "\u2014",
      (tBoard || tBare).leading_edge_threshold,
    );

    addRow(
      tr("cfRowRiseTime"),
      `${esc(fmt(bareBlock.rise_time_10_90?.value, 3))} ns`,
      boardBlock ? `${esc(fmt(boardBlock.rise_time_10_90?.value, 3))} ns` : "\u2014",
      boardBlock
        ? `${esc(fmtSigned((boardBlock.rise_time_10_90?.value ?? NaN) - (bareBlock.rise_time_10_90?.value ?? NaN), 3))} ns`
        : "\u2014",
      (boardBlock || bareBlock).rise_time_10_90,
      "cf-row-pulse",
    );

    addRow(
      tr("cfRowBoardDelay"),
      "0.0 ps",
      boardBlock ? `${esc(fmtSigned(boardBlock.board_delay?.value, 1))} ps` : "\u2014",
      boardBlock ? `${esc(fmtSigned(boardBlock.board_delay?.value, 1))} ps` : "\u2014",
      (boardBlock || bareBlock).board_delay,
    );

    addRow(
      tr("cfRowPeak"),
      `${esc(fmt(bareBlock.single_cell_peak?.value, 3))} mV`,
      boardBlock ? `${esc(fmt(boardBlock.single_cell_peak?.value, 3))} mV` : "\u2014",
      boardBlock
        ? `${esc(fmtSigned((boardBlock.single_cell_peak?.value ?? NaN) - (bareBlock.single_cell_peak?.value ?? NaN), 3))} mV`
        : "\u2014",
      (boardBlock || bareBlock).single_cell_peak,
    );

    addRow(
      tr("cfRowCharge"),
      `${esc(fmt(bareBlock.single_cell_charge?.value, 4))} pC`,
      boardBlock ? `${esc(fmt(boardBlock.single_cell_charge?.value, 4))} pC` : "\u2014",
      boardBlock
        ? `${esc(fmtSigned((boardBlock.single_cell_charge?.value ?? NaN) - (bareBlock.single_cell_charge?.value ?? NaN), 4))} pC`
        : "\u2014",
      bareBlock.single_cell_charge,
    );

    addRow(
      tr("cfRowNoise"),
      `${esc(fmt(bareBlock.noise_rms?.value, 4))} mV`,
      boardBlock ? `${esc(fmt(boardBlock.noise_rms?.value, 4))} mV<div class="cf-cell-note">${esc(tr("cfNoiseBoardNotMeas"))}</div>` : "\u2014",
      boardBlock ? esc(tr("cfNotMeasured")) : "\u2014",
      (boardBlock || bareBlock).noise_rms,
    );

    tbody.innerHTML = rows.join("");
  }

  // Board parasitics panel
  const parEl = $("cfBoardParList");
  if (parEl) {
    if (!resp.board) {
      parEl.innerHTML = `<div class="muted">${esc(tr("cfNoBoardSelected"))}</div>`;
    } else {
      const b = resp.board;
      const item = (lbl, qty, digits = 3) => {
        const valStr = qty?.value == null ? "\u2014" : `${fmt(qty.value, digits)} ${qty.unit === "1" ? "" : qty.unit}`.trim();
        return `<div class="cf-par-row">
          <div>
            <strong>${esc(lbl)}</strong>
            <div class="cf-par-src">${esc(locText(qty?.source))} · <code translate="no">${esc(qty?.engine || "")}</code></div>
          </div>
          <span class="cf-par-val" translate="no">${esc(valStr)}</span>
        </div>`;
      };
      parEl.innerHTML = [
        item(tr("cfParLength"), b.trace_length, 2),
        item(tr("cfParL"), b.inductance, 3),
        item(tr("cfParC"), b.capacitance, 3),
        item(tr("cfParR"), b.resistance, 4),
        item(tr("cfParCSipm"), b.sensor_capacitance, 1),
        item(tr("cfParDamping"), b.damping_ratio, 3),
      ].join("");
    }
  }

  renderBlindWarning(r?.timing?.warning || null, resp.notes || []);
}

function formatBlindStatusPill(tests) {
  if (!Array.isArray(tests) || !tests.length) return "";
  return tests
    .map((bt) => [bt?.id, bt?.status].filter(Boolean).join(" "))
    .filter(Boolean)
    .join(" \u00b7 ");
}

function renderBlindWarning(warning, notes) {
  const pillEl = $("cfBlindStatusPill");
  const msgEl = $("cfBlindWarningMsg");
  const listEl = $("cfBlindTestsList");
  const notesSec = $("cfNotesSection");
  const notesList = $("cfNotesList");

  if (warning) {
    const tests = Array.isArray(warning.blind_tests) ? warning.blind_tests : [];
    const pillTxt = formatBlindStatusPill(tests);
    if (pillEl) {
      pillEl.textContent = pillTxt;
      pillEl.classList.toggle("hidden", !pillTxt);
      const allPass = tests.length > 0 && tests.every((bt) => String(bt?.status || "").toUpperCase() === "PASS");
      pillEl.classList.toggle("cf-pill-ok", allPass);
    }
    if (msgEl) msgEl.textContent = locText(warning.message);
    if (listEl) {
      listEl.innerHTML = tests
        .map((bt) => {
          const [lo, hi] = Array.isArray(bt.deviation_2x2x3_pct) ? bt.deviation_2x2x3_pct : [null, null];
          const devTxt = lo != null && hi != null ? `${lo.toFixed(1)}% .. ${hi.toFixed(1)}% (n=${bt.n_points_2x2x3})` : "\u2014";
          return `<div class="cf-blind-item">
            <div class="cf-blind-head">
              <strong translate="no">${esc(bt.id)}: ${esc(bt.status)}</strong>
              <span translate="no">${esc(devTxt)}</span>
            </div>
            <div class="cf-blind-src" translate="no">${esc(bt.source || "")}</div>
          </div>`;
        })
        .join("");
    }
  } else {
    if (pillEl) {
      pillEl.textContent = "";
      pillEl.classList.add("hidden");
      pillEl.classList.remove("cf-pill-ok");
    }
    if (msgEl) msgEl.textContent = tr("cfWarnFallback");
    if (listEl) listEl.innerHTML = "";
  }

  if (notesSec && notesList) {
    const items = (notes || []).map(locText).filter(Boolean);
    if (items.length) {
      notesSec.classList.remove("hidden");
      notesList.innerHTML = items.map((s) => `<li>${esc(s)}</li>`).join("");
    } else {
      notesSec.classList.add("hidden");
      notesList.innerHTML = "";
    }
  }
}

function drawPulseChart() {
  const canvas = $("canvasCfPulse");
  if (!canvas) return;
  const dpr = Math.min(window.devicePixelRatio || 1, 2);
  const cssW = Math.max(260, canvas.clientWidth || 420);
  const cssH = Math.max(180, canvas.clientHeight || 220);
  if (canvas.width !== Math.round(cssW * dpr) || canvas.height !== Math.round(cssH * dpr)) {
    canvas.width = Math.round(cssW * dpr);
    canvas.height = Math.round(cssH * dpr);
  }
  const ctx = canvas.getContext("2d");
  ctx.setTransform(dpr, 0, 0, dpr, 0, 0);
  ctx.fillStyle = "#0b111b";
  ctx.fillRect(0, 0, cssW, cssH);

  const resp = state.lastResponse;
  if (!resp) return;
  const bare = resp.without_board || resp.result;
  const board = resp.without_board ? resp.result : null;
  const t0 = bare?.single_cell_t?.value || [];
  const v0 = bare?.single_cell_v?.value || [];
  const t1 = board?.single_cell_t?.value || [];
  const v1 = board?.single_cell_v?.value || [];
  if (t0.length < 2 || v0.length !== t0.length) return;

  // Focus on the rising edge and peak region (up to 40 ns past pulse start or full window)
  let tMin = t0[0];
  let tMax = t0[t0.length - 1];
  let peakIdx = 0;
  for (let i = 1; i < v0.length; i++) if (v0[i] > v0[peakIdx]) peakIdx = i;
  const focusStart = Math.max(tMin, t0[peakIdx] - 12);
  const focusEnd = Math.min(tMax, t0[peakIdx] + 35);
  if (focusEnd > focusStart + 2) {
    tMin = focusStart;
    tMax = focusEnd;
  }

  let yMin = 0;
  let yMax = 1e-6;
  const scanBounds = (ts, vs) => {
    for (let i = 0; i < ts.length; i++) {
      if (ts[i] < tMin || ts[i] > tMax) continue;
      if (vs[i] < yMin) yMin = vs[i];
      if (vs[i] > yMax) yMax = vs[i];
    }
  };
  scanBounds(t0, v0);
  if (t1.length === v1.length) scanBounds(t1, v1);
  yMax *= 1.12;
  if (yMin < 0) yMin *= 1.1;

  const pad = { left: 52, right: 16, top: 14, bottom: 26 };
  const pw = Math.max(20, cssW - pad.left - pad.right);
  const ph = Math.max(20, cssH - pad.top - pad.bottom);
  const mx = (t) => pad.left + ((t - tMin) / Math.max(1e-9, tMax - tMin)) * pw;
  const my = (v) => pad.top + ph - ((v - yMin) / Math.max(1e-9, yMax - yMin)) * ph;

  // Grid & axes
  ctx.strokeStyle = "rgba(148, 163, 184, 0.16)";
  ctx.lineWidth = 1;
  ctx.font = "10px ui-monospace, Consolas, monospace";
  ctx.fillStyle = "#cbd5e1";
  for (let i = 0; i <= 4; i++) {
    const gy = pad.top + (ph * i) / 4;
    ctx.beginPath();
    ctx.moveTo(pad.left, gy);
    ctx.lineTo(pad.left + pw, gy);
    ctx.stroke();
    const yv = yMax - ((yMax - yMin) * i) / 4;
    ctx.textAlign = "right";
    ctx.fillText(yv.toFixed(yv >= 10 ? 1 : 2), pad.left - 6, gy + 3);
  }
  for (let i = 0; i <= 5; i++) {
    const gx = pad.left + (pw * i) / 5;
    ctx.beginPath();
    ctx.moveTo(gx, pad.top);
    ctx.lineTo(gx, pad.top + ph);
    ctx.stroke();
    const tv = tMin + ((tMax - tMin) * i) / 5;
    ctx.textAlign = "center";
    ctx.fillText(`${tv.toFixed(1)}`, gx, pad.top + ph + 14);
  }
  ctx.strokeStyle = "#475569";
  ctx.strokeRect(pad.left, pad.top, pw, ph);
  ctx.textAlign = "right";
  ctx.fillStyle = "#94a3b8";
  ctx.fillText("ns", pad.left + pw, cssH - 3);
  ctx.textAlign = "left";
  ctx.fillText("mV", 6, pad.top + 10);

  const trace = (ts, vs, color, dash = []) => {
    if (ts.length < 2 || ts.length !== vs.length) return;
    ctx.save();
    ctx.strokeStyle = color;
    ctx.lineWidth = 2;
    ctx.setLineDash(dash);
    ctx.beginPath();
    let started = false;
    for (let i = 0; i < ts.length; i++) {
      if (ts[i] < tMin || ts[i] > tMax) continue;
      const x = mx(ts[i]);
      const y = my(vs[i]);
      if (!started) {
        ctx.moveTo(x, y);
        started = true;
      } else {
        ctx.lineTo(x, y);
      }
    }
    ctx.stroke();
    ctx.restore();
  };

  trace(t0, v0, "#38bdf8");
  if (board) trace(t1, v1, "#f59e0b");
}

async function runChain(opts = {}) {
  if (state.running) return state.lastResponse;
  if (!state.syncedOnce) syncFromActiveProject({ silent: true });

  const includeBoard = $("chkCfIncludeBoard")?.checked !== false;
  let pcbRaw = null;
  if (includeBoard) {
    pcbRaw = await ensureBoardLoaded();
  }

  let req;
  try {
    req = buildChainRequest(pcbRaw);
  } catch (err) {
    openStep("result");
    const errEl = $("cfResultError");
    if (errEl) {
      errEl.textContent = err.message;
      errEl.classList.remove("hidden");
    }
    updateStripUi();
    return null;
  }

  const sig = JSON.stringify(req);
  state.running = true;
  updateStripUi();

  try {
    const res = await fetch("/api/chain/v1", {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: sig,
    });
    const data = await res.json().catch(() => ({ error: `HTTP ${res.status}` }));
    if (!res.ok) {
      const issues = Array.isArray(data?.issues)
        ? data.issues.map((i) => `${i.path}: ${i.message}`).join("; ")
        : "";
      throw new Error(issues || data?.error || `HTTP ${res.status}`);
    }
    state.lastRequest = req;
    state.lastResponse = data;
    state.lastSignature = sig;
    state.lastComputedAt = Date.now();
    checkStaleness(includeBoard ? "board" : "inputs"); // the board or an input may have changed while the run was going

    if (opts.openResult !== false) {
      openStep("result");
    } else if (state.activeStep === "result") {
      renderResultView();
      requestAnimationFrame(() => drawPulseChart());
    }
    return data;
  } catch (err) {
    if (opts.openResult !== false) openStep("result");
    const errEl = $("cfResultError");
    if (errEl) {
      errEl.textContent = `${tr("cfErrRequest")}: ${err.message}`;
      errEl.classList.remove("hidden");
    }
    return null;
  } finally {
    state.running = false;
    updateStripUi();
  }
}

function bindEvents() {
  $("btnCfStepDetector")?.addEventListener("click", () => openStep("detector"));
  $("btnCfStepPreamp")?.addEventListener("click", () => openStep("preamp"));
  $("btnCfStepBoard")?.addEventListener("click", () => openStep("board"));
  $("btnCfStepResult")?.addEventListener("click", () => openStep("result"));
  $("btnCfRun")?.addEventListener("click", () => runChain({ openResult: true }));
  $("btnCfClose")?.addEventListener("click", () => closePanel());

  $("btnCfSyncProject")?.addEventListener("click", () => syncFromActiveProject());
  $("btnCfOpenDetSettings")?.addEventListener("click", () => {
    closePanel();
    window.dfSelectTreeNode?.("sensor");
  });
  $("btnCfNextPreamp")?.addEventListener("click", () => openStep("preamp"));
  $("btnCfPrevDetector")?.addEventListener("click", () => openStep("detector"));
  $("btnCfOpenElecSettings")?.addEventListener("click", () => {
    closePanel();
    window.dfSelectTreeNode?.("electronics");
    window.dfActivateTab?.("spice");
  });
  $("btnCfNextBoard")?.addEventListener("click", () => openStep("board"));

  $("btnCfBoardRefresh")?.addEventListener("click", () => {
    if (state.stale || !state.lastResponse) runChain({ openResult: true });
    else openStep("result");
  });
  $("btnCfResultEditBoard")?.addEventListener("click", () => openStep("board"));
  $("btnCfResultRefresh")?.addEventListener("click", () => runChain({ openResult: true }));
  $("btnCfStaleBannerRefresh")?.addEventListener("click", () => runChain({ openResult: true }));

  const markCustom = (group, tagId) => () => {
    state.inputSources[group] = "custom";
    setSourceTag(tagId, "custom");
    if (group === "crystal" || group === "sensor") updateDetectorCatalogMeta();
    renderPreampUpstream();
    checkStaleness("inputs");
  };

  for (const id of ["selCfCrystal", "numCfX", "numCfY", "numCfZ"]) {
    $(id)?.addEventListener("change", markCustom("crystal", "cfSrcCrystal"));
  }
  $("selCfSensor")?.addEventListener("change", () => {
    const sObj = catalog().find((c) => c.id === $("selCfSensor")?.value);
    const nom = nominalSipmBias(sObj);
    if ($("numCfBias")) $("numCfBias").value = nom != null ? String(nom) : "";
    markCustom("sensor", "cfSrcSensor")();
  });
  for (const id of ["numCfBias", "numCfTemp"]) {
    $(id)?.addEventListener("change", markCustom("sensor", "cfSrcSensor"));
  }
  for (const id of ["numCfLce", "numCfEnergy", "numCfEvents"]) {
    $(id)?.addEventListener("change", markCustom("coupling", "cfSrcCoupling"));
  }
  for (const id of ["numCfRf", "numCfBw", "numCfVcc"]) {
    $(id)?.addEventListener("change", markCustom("preamp", "cfSrcPreamp"));
  }

  $("selCfInputNet")?.addEventListener("change", () => {
    state.preferredNet = $("selCfInputNet")?.value || "det_in";
    checkStaleness("board");
  });
  $("chkCfIncludeBoard")?.addEventListener("change", () => checkStaleness("board"));

  // Board edits mark Result as stale immediately
  document.addEventListener("detforge:pcb-doc-changed", () => {
    syncBoardControls();
    checkStaleness("board");
  });

  // Switching to any tab closes the flow overlay (except when Board step activates PCB tab)
  document.addEventListener("detforge:tab-changed", (ev) => {
    const tab = ev.detail;
    if (state.activeStep === "board" && tab === "pcb") return;
    if (state.activeStep !== null) closePanel();
  });

  // Sync automatically when a project is loaded in the main workbench
  document.addEventListener("detforge:project", () => {
    syncFromActiveProject();
  });

  document.addEventListener("detforge:lang", () => {
    if (state.syncedOnce) renderDetectorSource();
    setSourceTag("cfSrcCrystal", state.inputSources.crystal);
    setSourceTag("cfSrcSensor", state.inputSources.sensor);
    setSourceTag("cfSrcCoupling", state.inputSources.coupling);
    setSourceTag("cfSrcPreamp", state.inputSources.preamp);
    updateDetectorCatalogMeta();
    renderPreampUpstream();
    syncBoardControls();
    renderResultView();
    updateStripUi();
    if (state.activeStep === "result") requestAnimationFrame(() => drawPulseChart());
  });

  window.addEventListener("resize", () => {
    if (state.activeStep === "result" && state.lastResponse) drawPulseChart();
  });
}

function initChainFlow() {
  if (!$("chainFlowStrip")) return;
  bindEvents();
  // Wait briefly for app.js initial /api/state project & catalog fetch if not ready yet
  const trySync = () => {
    if (activeProject() && catalog().length) {
      syncFromActiveProject({ silent: true });
      syncBoardControls();
      updateStripUi();
      return true;
    }
    return false;
  };
  if (!trySync()) {
    let attempts = 0;
    const timer = setInterval(() => {
      attempts += 1;
      if (trySync() || attempts >= 40) clearInterval(timer);
    }, 150);
  }
  updateStripUi();

  window.__dfChainFlow = {
    getState: () => ({
      activeStep: state.activeStep,
      running: state.running,
      stale: state.stale,
      staleReason: state.staleReason,
      lastRequest: state.lastRequest,
      lastResponse: state.lastResponse,
    }),
    openStep,
    closePanel,
    runChain,
    syncFromActiveProject,
    /** Detector and preamp inputs as a `/api/chain/v1` body without a board; throws when incomplete. */
    detectorRequest: () => {
      if (!state.syncedOnce) syncFromActiveProject({ silent: true });
      return buildChainRequest(null);
    },
    inputNotes: () => state.notes.map((n) => n()),
    renderBlindWarning,
  };
}

if (document.readyState === "loading") {
  document.addEventListener("DOMContentLoaded", initChainFlow);
} else {
  initChainFlow();
}
