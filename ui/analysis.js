// Analysis tab (EA.6): run Python / ROOT scripts on archived runs.
//
// Talks to df-server (8787): /api/runs, /api/analysis/{templates,template,env,user,run},
// /api/job/{id}, /api/run/{id}/analysis/{aid}[/log|/file/..|/export.zip].
// Every POST under /api/analysis/ carries X-DetForge-Client (the server refuses it otherwise).

const $ = (id) => document.getElementById(id);
const CLIENT_HEADER = { "X-DetForge-Client": "studio" };
const POLL_MS = 500;
const MAX_TABLE_ROWS = 200;
// translated text from app.js; `{name}` placeholders filled from vars
const tr = (key, vars) => (window.dfT ? window.dfT(key, vars) : key);

const BUILTIN_TPL_I18N = {
  light_collection: { title: "anTplLightCollectionTitle", desc: "anTplLightCollectionDesc" },
  mca_calibration: { title: "anTplMcaCalibrationTitle", desc: "anTplMcaCalibrationDesc" },
  photopeak_fwhm: { title: "anTplPhotopeakFwhmTitle", desc: "anTplPhotopeakFwhmDesc" },
  pulse_shape: { title: "anTplPulseShapeTitle", desc: "anTplPulseShapeDesc" },
  sweep_compare: { title: "anTplSweepCompareTitle", desc: "anTplSweepCompareDesc" },
};
const BUILTIN_SETTING_I18N = {
  PHOTOPEAK_WINDOW_KEV: "anTplSetPhotopeakWindowKev",
  LINES_KEV: "anTplSetLinesKev",
  BIN_KEV: "anTplSetBinKev",
  CLIP_MARGIN: "anTplSetClipMargin",
  WINDOW_SIGMA: "anTplSetWindowSigma",
  MIN_PEAK_FRACTION: "anTplSetMinPeakFraction",
  BINS_PER_SIGMA: "anTplSetBinsPerSigma",
  CFD_FRACTION: "anTplSetCfdFraction",
  CFD_DELAY_NS: "anTplSetCfdDelayNs",
  LE_THRESHOLD_MV: "anTplSetLeThresholdMv",
  COMPARE_RUNS: "anTplSetCompareRuns",
  LOG_X: "anTplSetLogX",
  MAX_NEAR_RAIL_PCT: "anTplSetMaxNearRailPct",
};
function tplTitle(t) {
  const m = t && t.origin === "builtin" ? BUILTIN_TPL_I18N[t.id] : null;
  return m ? tr(m.title) : (t?.title ?? "");
}
function tplDesc(t) {
  const m = t && t.origin === "builtin" ? BUILTIN_TPL_I18N[t.id] : null;
  return m ? tr(m.desc) : (t?.description ?? "");
}
function tplSettingDesc(t, key, fallback) {
  const k = t && t.origin === "builtin" ? BUILTIN_SETTING_I18N[key] : null;
  return k ? tr(k) : fallback;
}

const SCRATCH = {
  python: `# Empty analysis. The run of the selected archive is available as:
import detforge as df

run = df.load_run()          # files listed in run.files, units in run.units(name)
print(run.run_id, run.kind, run.summary)

# t = run.events()           # pandas DataFrame (study runs)
# df.save_table(t.describe(), "stats", index=True)
# import matplotlib.pyplot as plt; plt.hist(t.peak_mv, 100); df.save_figure(name="peaks")
df.report("# My analysis\\n\\nWrite results here.")
`,
  cpp: `// Empty analysis (ROOT macro). The run of the selected archive is available as:
#include "detforge.h"

void analysis() {
  auto run = detforge::Run::current();
  std::cout << run.run_id() << std::endl;
  // TH1D* h = detforge::spectrum_hist(run);   // study runs
  // TCanvas c; h->Draw(); detforge::save_canvas(&c, "spectrum");
  detforge::report("# My analysis");
  detforge::progress(1, 1);
}
`,
};

const state = {
  runs: [],
  templates: [],
  env: null,
  envCheck: null, // live result of /api/analysis/env/check
  envChecking: false,
  key: "", // "builtin:<id>" | "user:<id>" | "" (empty script)
  lang: "python",
  loadedSource: "",
  job: null, // {jobId, runId, analysisId}
  shown: null, // {runId, analysisId}
  editor: null,
};

// ------------------------------------------------------------------ helpers
function esc(text) {
  return String(text ?? "").replace(/[&<>"']/g, (c) => ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;", "'": "&#39;" })[c]);
}

async function api(url, opts = {}) {
  const res = await fetch(url, opts);
  let data = {};
  try {
    data = await res.json();
  } catch {
    /* non-JSON body */
  }
  if (!res.ok) {
    const issues = (data.issues || []).map((i) => i.message).filter((m) => m && m !== data.error);
    const err = new Error([data.error || `HTTP ${res.status}`, ...issues].join(" — "));
    err.status = res.status;
    throw err;
  }
  return data;
}

function postJson(url, body) {
  return api(url, {
    method: "POST",
    headers: { "Content-Type": "application/json", ...CLIENT_HEADER },
    body: body == null ? "" : JSON.stringify(body),
  });
}

const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
const fileUrl = (runId, aid, name) =>
  `/api/run/${encodeURIComponent(runId)}/analysis/${encodeURIComponent(aid)}/file/${name.split("/").map(encodeURIComponent).join("/")}`;

function setStatus(html, cls = "muted") {
  const el = $("anStatus");
  el.className = `small ${cls}`;
  el.innerHTML = html;
}

function setProgress(fraction) {
  const bar = $("anProgress");
  if (fraction == null) {
    bar.hidden = true;
    return;
  }
  bar.hidden = false;
  $("anProgressFill").style.width = `${(Math.min(Math.max(fraction, 0), 1) * 100).toFixed(1)}%`;
}

function utc(unix) {
  return new Date(unix * 1000).toISOString().replace("T", " ").slice(0, 19);
}

function selectedRun() {
  return state.runs.find((r) => r.run_id === $("anRun").value) || null;
}

function currentTemplate() {
  if (!state.key) return null;
  const [origin, id] = state.key.split(":");
  return state.templates.find((t) => t.origin === origin && t.id === id) || null;
}

function isDirty() {
  return state.editor && state.editor.getValue() !== state.loadedSource;
}

function confirmDiscard() {
  return !isDirty() || window.confirm(tr("anConfirmDiscard"));
}

// ------------------------------------------------------------------ runs
async function loadRuns(selectId) {
  const prev = selectId || $("anRun").value;
  try {
    const data = await api("/api/runs");
    state.runs = (data.runs || []).filter((r) => !r.problem).sort((a, b) => b.created_unix - a.created_unix);
  } catch (err) {
    state.runs = [];
    setStatus(`${tr("anRunsUnavailable")}: ${esc(err.message)}`, "err-text");
  }
  const sel = $("anRun");
  if (!state.runs.length) {
    sel.innerHTML = `<option value="">${tr("anNoRuns")}</option>`;
  } else {
    sel.innerHTML = state.runs
      .map((r) => {
        const label = `${r.test ? "[TEST] " : ""}${r.run_id} · ${r.kind} · ${r.project_name || r.label || ""}`;
        return `<option value="${esc(r.run_id)}">${esc(label.length > 90 ? label.slice(0, 87) + "…" : label)}${r.pinned ? " 📌" : ""}</option>`;
      })
      .join("");
    if (state.runs.some((r) => r.run_id === prev)) {
      sel.value = prev;
    } else {
      const tpl = currentTemplate();
      const pref = tpl?.kind ? state.runs.find((r) => r.kind === tpl.kind) : state.runs.find((r) => r.kind === "study");
      if (pref) sel.value = pref.run_id;
    }
  }
  onRunChanged();
}

function onRunChanged() {
  const run = selectedRun();
  const base = run ? `/api/run/${encodeURIComponent(run.run_id)}` : null;
  for (const [id, path] of [["anRunZip", "export.zip"], ["anRunReport", "report.md"], ["anRunPlot", "report.png"]]) {
    const a = $(id);
    if (base) {
      a.href = `${base}/${path}`;
      a.removeAttribute("aria-disabled");
    } else {
      a.removeAttribute("href");
      a.setAttribute("aria-disabled", "true");
    }
  }
  // The plot only exists for runs with a spectrum or sweep table.
  $("anRunPlot").hidden = true;
  if (base) {
    fetch(`${base}/report`)
      .then((r) => (r.ok ? r.json() : null))
      .then((j) => {
        if (j && j.has_png && selectedRun() === run) $("anRunPlot").hidden = false;
      })
      .catch(() => {});
  }
  renderInfo();
  loadHistory();
}

// ------------------------------------------------------------------ templates
async function loadTemplates(selectKey) {
  let data;
  try {
    data = await api("/api/analysis/templates");
  } catch (err) {
    $("anInfo").innerHTML = `<span class="err-text">${tr("anTemplatesUnavailable")}: ${esc(err.message)}</span>`;
    return;
  }
  state.templates = data.templates || [];
  loadTemplatesLabels();
  if ((data.invalid || []).length) {
    console.warn("invalid analysis templates", data.invalid);
  }
  const key = selectKey ?? (state.key || (state.templates[0] ? `${state.templates[0].origin}:${state.templates[0].id}` : ""));
  $("anTemplate").value = key;
  await openTemplate($("anTemplate").value, state.lang, true);
}

/** Template drop-down (group titles follow the UI language). */
function loadTemplatesLabels() {
  const group = (origin, title) => {
    const items = state.templates.filter((t) => t.origin === origin);
    if (!items.length) return "";
    return `<optgroup label="${title}">${items
      .map((t) => `<option value="${origin}:${esc(t.id)}">${esc(tplTitle(t))} [${t.applies_to.join("/")}]</option>`)
      .join("")}</optgroup>`;
  };
  $("anTemplate").innerHTML =
    group("builtin", tr("anGroupBuiltin")) + group("user", tr("anGroupUser")) + `<option value="">${tr("anEmptyScriptOpt")}</option>`;
}

async function openTemplate(key, lang, force = false) {
  if (!force && !confirmDiscard()) {
    $("anTemplate").value = state.key;
    return;
  }
  state.key = key;
  const t = currentTemplate();
  const langs = t ? t.languages : ["python", "cpp"];
  // a user copy may have only one language: the other can still be written and saved
  const editable = t && t.origin === "user" ? ["python", "cpp"] : langs;
  if (!editable.includes(lang)) lang = editable[0];
  $("anLangPy").disabled = !editable.includes("python");
  $("anLangCpp").disabled = !editable.includes("cpp");
  let source;
  if (!t) {
    source = SCRATCH[lang];
  } else if (t.languages.includes(lang)) {
    try {
      const d = await api(`/api/analysis/template/${t.origin}/${encodeURIComponent(t.id)}/${lang}`);
      source = d.source;
    } catch (err) {
      source = "";
      setStatus(`${tr("anTemplateLoadFailed")}: ${esc(err.message)}`, "err-text");
    }
  } else {
    source = SCRATCH[lang];
  }
  setLang(lang);
  state.loadedSource = source;
  state.editor.setValue(source);
  state.editor.clearHistory();
  updateDirty();
  $("anDelete").hidden = !(t && t.origin === "user");
  renderInfo();
}

function setLang(lang) {
  state.lang = lang;
  $("anLangPy").classList.toggle("active", lang === "python");
  $("anLangCpp").classList.toggle("active", lang === "cpp");
  state.editor.setOption("mode", lang === "python" ? "python" : "text/x-c++src");
  $("anFileLabel").textContent = lang === "python" ? "analysis.py" : `analysis.C  (${tr("anDefinesVoid")})`;
}

function renderInfo() {
  const t = currentTemplate();
  const run = selectedRun();
  const parts = [];
  if (t) {
    const copy = t.derived_from ? tr("anYourCopyOf", { src: esc(t.derived_from) }) : tr("anYourCopy");
    parts.push(`<b>${esc(tplTitle(t))}</b>${t.origin === "user" ? ` <span class="muted">(${copy})</span>` : ""} — ${esc(tplDesc(t))}`);
    if (run && run.kind && !t.applies_to.includes(run.kind)) {
      parts.push(`<span class="warn-text">${tr("anKindMismatch", { want: esc(t.applies_to.join(" / ")), got: esc(run.kind) })}</span>`);
    }
    const settings = Object.entries(t.settings || {});
    if (settings.length) {
      parts.push(
        `<details><summary>${tr("anSettings")}</summary>${settings
          .map(([k, v]) => `<div><code>${esc(k)}</code> — ${esc(tplSettingDesc(t, k, v))}</div>`)
          .join("")}</details>`
      );
    }
  } else {
    parts.push(tr("anEmptyScriptInfo"));
  }
  const envHtml = envPanel();
  $("anInfo").innerHTML = parts.join("<br>") + envHtml;
}

/** Environment state: copyable setup commands, "check again", built-in (Rust) fallback. */
function envPanel() {
  const env = state.env;
  const chk = state.envCheck;
  if (!env) return "";
  const ready = chk ? chk.ready : env.configured;
  if (ready && !state.envChecking) {
    return chk ? `<div class="small st-done">✓ ${tr("anEnvReady", { py: esc(chk.python_version || ""), root: chk.root_ok ? esc(chk.root_version || "ROOT") : tr("anRootMissing") })}</div>` : "";
  }
  let reason;
  if (state.envChecking) reason = tr("anEnvChecking");
  else if (!chk) reason = tr("anEnvNotConfigured");
  else if (!chk.python_ok) reason = tr("anEnvNoPython", { py: esc(chk.python), detail: esc(chk.detail || "") });
  else reason = tr("anEnvMissingModules", { mods: esc(chk.missing_modules.join(", ")) });
  const cmds = (env.setup_commands || chk?.setup_commands || [])
    .map(
      (c, i) => `<div class="copy-cmd"><span class="muted">${i + 1}.</span><code>${esc(c)}</code>
        <button class="btn small" data-copy="${esc(c)}">${tr("anCopy")}</button></div>`
    )
    .join("");
  return `<div class="an-env warn-text"><div>⚠ ${reason}</div>
    <div class="small muted">${tr("anEnvSetupHelp")}</div>${cmds}
    <div class="fem-empty-actions">
      <button class="btn" id="anEnvRecheck" ${state.envChecking ? "disabled" : ""}>↻ ${tr("anEnvRecheck")}</button>
      <button class="btn" id="anBuiltinPeak">${tr("anBuiltinPeak")}</button>
    </div>
    <div class="small muted">${tr("anBuiltinHelp")}</div></div>`;
}

async function recheckEnv() {
  state.envChecking = true;
  renderInfo();
  try {
    state.env = { ...state.env, ...(await api("/api/analysis/env")) };
    state.envCheck = await api("/api/analysis/env/check");
  } catch (err) {
    state.envCheck = { ready: false, python_ok: false, python: state.env?.python || "?", detail: err.message, missing_modules: [] };
  } finally {
    state.envChecking = false;
    renderInfo();
  }
}

/** Photopeak refit in Rust (no Python needed): shown as a table in the Tables sub-tab. */
async function builtinPhotopeak() {
  const run = selectedRun();
  if (!run) {
    setStatus(tr("anSelectRunFirst"), "warn-text");
    return;
  }
  try {
    const d = await api(`/api/run/${encodeURIComponent(run.run_id)}/builtin/photopeak`);
    const f = d.photopeak;
    const n = (v, k = 4) => (Number.isFinite(v) ? Number(v).toPrecision(k) : "—");
    const rows = [
      [tr("anPkMean"), `${n(f.mean_mv, 6)} ± ${n(f.mean_err_mv, 2)} mV`],
      ["σ", `${n(f.sigma_mv)} ± ${n(f.sigma_err_mv, 2)} mV`],
      ["FWHM", `${n(f.fwhm_mv)} mV`],
      [tr("anPkResolution"), `${n(f.resolution_pct)} ± ${n(f.resolution_err_pct, 2)} %`],
      [tr("anPkEngine"), f.engine_resolution_pct != null ? `${n(f.engine_resolution_pct)} %` : "—"],
      ["χ²/ndf", n(f.chi2_ndf, 3)],
      [tr("anPkWindow"), `${n(f.window_mv[0])} … ${n(f.window_mv[1])} mV`],
      [tr("anPkEvents"), String(f.events_used)],
    ];
    clearResults();
    $("anSub-tables").innerHTML = `<div><div class="small"><b>${tr("anBuiltinPeak")}</b> · ${esc(run.run_id)}</div>
      <div class="an-table-wrap"><table class="an-table"><tbody>${rows
        .map(([k, v]) => `<tr><td class="txt">${esc(k)}</td><td>${esc(v)}</td></tr>`)
        .join("")}</tbody></table></div><div class="muted small">${tr("anBuiltinModel")}</div></div>`;
    activateSub("tables");
    setStatus(tr("anBuiltinDone", { run: esc(run.run_id) }), "st-done");
  } catch (err) {
    setStatus(`${tr("anBuiltinPeak")}: ${esc(err.message)}`, "err-text");
  }
}

function updateDirty() {
  $("anDirty").hidden = !isDirty();
}

// ------------------------------------------------------------------ save / delete
async function saveCopy() {
  const t = currentTemplate();
  const suggested = t ? (t.origin === "user" ? t.id : `${t.id}_copy`) : "my_analysis";
  const id = window.prompt(tr("anPromptCopyName"), suggested);
  if (id == null) return;
  const name = id.trim();
  const exists = state.templates.some((x) => x.origin === "user" && x.id === name);
  if (exists && !(t && t.origin === "user" && t.id === name) && !window.confirm(tr("anConfirmOverwrite", { name }))) return;
  const body = { id: name, lang: state.lang, source: state.editor.getValue() };
  if (t && t.origin === "builtin") {
    // a new copy inherits title, description, settings, run kinds of the built-in template
    body.derived_from = t.id;
  } else if (t && t.origin === "user" && t.id !== name && !exists) {
    // copy of a copy: carry over what the server cannot look up
    body.title = `${t.title} (copy)`;
    body.description = t.description;
    body.applies_to = t.applies_to;
  }
  try {
    const saved = await postJson("/api/analysis/user", body);
    state.loadedSource = body.source;
    await loadTemplates(`user:${saved.id}`);
    setStatus(`${tr("anSavedAs")} <code>analysis/user/${esc(saved.id)}/${state.lang === "python" ? "analysis.py" : "analysis.C"}</code>.`, "st-done");
  } catch (err) {
    setStatus(`${tr("anSaveFailed")}: ${esc(err.message)}`, "err-text");
  }
}

async function deleteCopy() {
  const t = currentTemplate();
  if (!t || t.origin !== "user") return;
  if (!window.confirm(tr("anConfirmDelete", { id: t.id }))) return;
  try {
    await postJson(`/api/analysis/user/${encodeURIComponent(t.id)}/delete`, null);
    state.loadedSource = state.editor.getValue(); // nothing left to protect
    const back = t.derived_from && state.templates.some((x) => x.origin === "builtin" && x.id === t.derived_from) ? `builtin:${t.derived_from}` : undefined;
    state.key = "";
    await loadTemplates(back);
    setStatus(tr("anDeleted", { id: esc(t.id) }));
  } catch (err) {
    setStatus(`${tr("anDeleteFailed")}: ${esc(err.message)}`, "err-text");
  }
}

// ------------------------------------------------------------------ run / cancel
function setRunButton(mode) {
  const b = $("anRunBtn");
  b.classList.toggle("cancel", mode !== "idle");
  b.disabled = mode === "cancelling";
  b.dataset.mode = mode;
  b.textContent = tr({ idle: "anRunBtn", running: "anCancelBtn", cancelling: "anCancelling" }[mode]);
}

async function runAnalysis() {
  if (state.job) return cancelAnalysis();
  const run = selectedRun();
  if (!run) {
    setStatus(tr("anSelectRunFirst"), "warn-text");
    return;
  }
  const t = currentTemplate();
  const body = {
    run_id: run.run_id,
    lang: state.lang,
    source: state.editor.getValue(),
    name: t ? (t.origin === "user" ? `user/${t.id}` : t.id) + (isDirty() ? " (edited)" : "") : "scratch",
  };
  const timeout = parseInt($("anTimeout").value, 10);
  const mem = parseInt($("anMem").value, 10);
  if (timeout > 0) body.timeout_s = timeout;
  if (mem > 0) body.mem_mb = mem;
  let sub;
  try {
    sub = await postJson("/api/analysis/run", body);
  } catch (err) {
    setStatus(`${tr("anCannotStart")}: ${esc(err.message)}`, "err-text");
    return;
  }
  state.job = { jobId: sub.job_id, runId: sub.run_id, analysisId: sub.analysis_id };
  setRunButton("running");
  setProgress(0);
  clearResults();
  activateSub("console");
  $("anResultZip").hidden = true;
  let tick = 0;
  try {
    for (;;) {
      const job = await api(`/api/job/${sub.job_id}`);
      if (job.status === "done") {
        setProgress(1);
        await showAnalysis(sub.run_id, sub.analysis_id, job.result);
        break;
      }
      if (job.status === "error") {
        setStatus(`${tr("anFailedToRun")}: ${esc(job.error || "error")}`, "err-text");
        break;
      }
      if (job.status === "cancelled") {
        setStatus(tr("anCancelled", { id: esc(sub.analysis_id) }), "st-cancelled");
        await refreshLog(sub.run_id, sub.analysis_id);
        break;
      }
      if (job.cancel_requested) setRunButton("cancelling");
      const p = job.progress;
      setProgress(p && p.total > 0 ? p.fraction : null);
      setStatus(
        job.status === "queued"
          ? `${tr("anQueued")}${job.queue_position ? ` (#${job.queue_position})` : ""}…`
          : `${tr("anRunning")} ${esc(body.name)} (${state.lang === "python" ? "Python" : "ROOT"})${p && p.total > 0 ? ` · ${(p.fraction * 100).toFixed(0)}%` : ""}…`,
        "st-running"
      );
      if (job.status === "running" && tick++ % 2 === 0) await refreshLog(sub.run_id, sub.analysis_id);
      await sleep(POLL_MS);
    }
  } catch (err) {
    setStatus(`${tr("anLostTrack")}: ${esc(err.message)}`, "err-text");
  } finally {
    state.job = null;
    setRunButton("idle");
    if ($("anProgress").hidden === false) setTimeout(() => setProgress(null), 800);
    loadHistory();
  }
}

async function cancelAnalysis() {
  const job = state.job;
  if (!job) return;
  setRunButton("cancelling");
  try {
    const res = await fetch(`/api/job/${job.jobId}/cancel`, { method: "POST" });
    if (!res.ok && res.status !== 409) throw new Error(`HTTP ${res.status}`);
  } catch (err) {
    setRunButton("running");
    setStatus(`${tr("anCancelFailed")}: ${esc(err.message)}`, "err-text");
  }
}

async function refreshLog(runId, aid) {
  try {
    const log = await api(`/api/run/${encodeURIComponent(runId)}/analysis/${encodeURIComponent(aid)}/log`);
    $("anStdout").textContent = log.stdout || "";
    $("anStderr").textContent = log.stderr || "";
  } catch {
    /* not started yet */
  }
}

// ------------------------------------------------------------------ results
function activateSub(name) {
  document.querySelectorAll(".an-subtab").forEach((b) => b.classList.toggle("active", b.dataset.sub === name));
  document.querySelectorAll(".an-sub").forEach((p) => p.classList.toggle("active", p.id === `anSub-${name}`));
}

function clearResults() {
  $("anSub-plots").innerHTML = "";
  $("anSub-tables").innerHTML = "";
  $("anStdout").textContent = "";
  $("anStderr").textContent = "";
  $("anReport").textContent = "";
}

function parseCsv(text) {
  const rows = [];
  let row = [];
  let cur = "";
  let quoted = false;
  for (let i = 0; i < text.length; i++) {
    const c = text[i];
    if (quoted) {
      if (c === '"' && text[i + 1] === '"') {
        cur += '"';
        i++;
      } else if (c === '"') quoted = false;
      else cur += c;
    } else if (c === '"') quoted = true;
    else if (c === ",") {
      row.push(cur);
      cur = "";
    } else if (c === "\n") {
      row.push(cur);
      rows.push(row);
      row = [];
      cur = "";
      if (rows.length > MAX_TABLE_ROWS + 1) return { rows, more: true };
    } else if (c !== "\r") cur += c;
  }
  if (cur !== "" || row.length) {
    row.push(cur);
    rows.push(row);
  }
  return { rows, more: false };
}

function fmtCell(v) {
  if (v === "") return "";
  const n = Number(v);
  if (!Number.isFinite(n)) return { text: v, txt: true };
  if (Number.isInteger(n) && Math.abs(n) < 1e9) return { text: String(n) };
  const a = Math.abs(n);
  return { text: a !== 0 && (a < 1e-3 || a >= 1e6) ? n.toExponential(4) : n.toPrecision(6).replace(/\.?0+$/, "") };
}

function tableHtml(text) {
  const { rows, more } = parseCsv(text);
  if (!rows.length) return `<div class="muted small">(${tr("anEmpty")})</div>`;
  const [head, ...body] = rows;
  const shown = body.slice(0, MAX_TABLE_ROWS);
  return `<div class="an-table-wrap"><table class="an-table"><thead><tr>${head.map((h) => `<th>${esc(h)}</th>`).join("")}</tr></thead><tbody>${shown
    .map(
      (r) =>
        `<tr>${r
          .map((v) => {
            const f = fmtCell(v);
            return typeof f === "string" ? `<td></td>` : `<td class="${f.txt ? "txt" : ""}" title="${esc(v)}">${esc(f.text)}</td>`;
          })
          .join("")}</tr>`
    )
    .join("")}</tbody></table></div>${more || body.length > MAX_TABLE_ROWS ? `<div class="muted small">${tr("anFirstRows", { n: MAX_TABLE_ROWS })}</div>` : ""}`;
}

async function showAnalysis(runId, aid, rec) {
  if (!rec || !rec.outputs) {
    try {
      rec = await api(`/api/run/${encodeURIComponent(runId)}/analysis/${encodeURIComponent(aid)}`);
    } catch (err) {
      setStatus(`${tr("anCannotLoad", { id: esc(aid) })}: ${esc(err.message)}`, "err-text");
      return;
    }
  }
  state.shown = { runId, analysisId: aid };
  clearResults();
  const ok = rec.status === "done";
  const extra = rec.status === "running" ? "" : ` · ${(rec.elapsed_ms / 1000).toFixed(1)} s · ${tr("anOutputFiles", { n: rec.outputs.length })}`;
  setStatus(
    `<span class="st-${esc(rec.status)}">${esc(rec.status)}</span> · ${esc(rec.name || "")} · ${esc(runId)} · ${esc(aid)}${extra}${
      rec.message && !ok ? ` — ${esc(rec.message)}` : ""
    }${rec.input_modified ? ` · <span class="err-text">${tr("anInputModified")}</span>` : ""}`,
    "small"
  );
  const zip = $("anResultZip");
  if (rec.status !== "running") {
    zip.href = `/api/run/${encodeURIComponent(runId)}/analysis/${encodeURIComponent(aid)}/export.zip`;
    zip.hidden = false;
  }
  $("anStdout").textContent = rec.stdout_tail || "";
  $("anStderr").textContent = rec.stderr_tail || "";
  const outputs = rec.outputs || [];
  const names = new Set(outputs.map((o) => o.name));

  // plots: PNG preferred, SVG shown only without a PNG twin
  const images = outputs.filter(
    (o) => o.kind === "image" && !(o.name.endsWith(".svg") && names.has(o.name.replace(/\.svg$/, ".png")))
  );
  $("anSub-plots").innerHTML = images.length
    ? images
        .map((o) => {
          const svg = o.name.endsWith(".png") ? o.name.replace(/\.png$/, ".svg") : null;
          return `<div><div class="an-figure"><img loading="lazy" alt="${esc(o.name)}" src="${fileUrl(runId, aid, "out/" + o.name)}"></div>
            <div class="an-figure-cap"><span>${esc(o.name)}</span><a href="${fileUrl(runId, aid, "out/" + o.name)}" download>PNG</a>${
            svg && names.has(svg) ? `<a href="${fileUrl(runId, aid, "out/" + svg)}" download>SVG</a>` : ""
          }</div></div>`;
        })
        .join("")
    : `<div class="muted small">${tr("anNoPlots")}</div>`;

  // tables: tables.json order and titles first, then any other CSV
  let listed = [];
  if (names.has("tables.json")) {
    try {
      listed = await (await fetch(fileUrl(runId, aid, "out/tables.json"))).json();
    } catch {
      listed = [];
    }
  }
  const seen = new Set();
  const tables = [];
  for (const e of Array.isArray(listed) ? listed : []) {
    if (e && names.has(e.file) && !seen.has(e.file)) {
      seen.add(e.file);
      tables.push({ file: e.file, title: e.title || e.file });
    }
  }
  for (const o of outputs) if (o.kind === "table" && !seen.has(o.name)) tables.push({ file: o.name, title: o.name });
  const parts = [];
  for (const tb of tables) {
    const url = fileUrl(runId, aid, "out/" + tb.file);
    let body;
    try {
      body = tableHtml(await (await fetch(url)).text());
    } catch (err) {
      body = `<div class="err-text small">${esc(err.message)}</div>`;
    }
    parts.push(`<div><div class="small"><b>${esc(tb.title)}</b> <a href="${url}" download class="muted">${esc(tb.file)}</a></div>${body}</div>`);
  }
  $("anSub-tables").innerHTML = parts.length ? parts.join("") : `<div class="muted small">${tr("anNoTables")}</div>`;

  if (names.has("report.md")) {
    try {
      $("anReport").textContent = await (await fetch(fileUrl(runId, aid, "out/report.md"))).text();
    } catch {
      /* ignore */
    }
  } else {
    $("anReport").textContent = tr("anNoReport");
  }
  activateSub(images.length ? "plots" : tables.length ? "tables" : "console");
}

async function loadHistory() {
  const run = selectedRun();
  const box = $("anHistory");
  if (!run) {
    box.innerHTML = "";
    return;
  }
  try {
    const data = await api(`/api/run/${encodeURIComponent(run.run_id)}/analyses`);
    const list = (data.analyses || []).slice().sort((a, b) => b.created_unix - a.created_unix);
    box.innerHTML = list.length
      ? list
          .map(
            (r) => `<div class="an-hist-row" data-aid="${esc(r.analysis_id)}">
              <span>${esc(r.name || r.analysis_id)} <span class="muted">· ${r.lang === "cpp" ? "ROOT" : "Python"} · ${esc(utc(r.created_unix))} UTC</span></span>
              <span class="st-${esc(r.status)}">${esc(r.status)}</span>
              <span class="muted">${(r.elapsed_ms / 1000).toFixed(1)} s</span></div>`
          )
          .join("")
      : `<div class="muted small">${tr("anNoHistory")}</div>`;
  } catch (err) {
    box.innerHTML = `<div class="err-text small">${esc(err.message)}</div>`;
  }
}

// ------------------------------------------------------------------ setup
async function init() {
  if (typeof window.CodeMirror !== "function") {
    $("anInfo").innerHTML = `<span class="err-text">${tr("anEditorFailed")}</span>`;
    return;
  }
  state.editor = window.CodeMirror.fromTextArea($("anEditor"), {
    lineNumbers: true,
    mode: "python",
    theme: "material-darker",
    indentUnit: 4,
    tabSize: 4,
    indentWithTabs: false,
    matchBrackets: true,
    extraKeys: {
      "Ctrl-Enter": () => runAnalysis(),
      "Cmd-Enter": () => runAnalysis(),
      "Ctrl-S": () => saveCopy(),
      "Cmd-S": () => saveCopy(),
      Tab: (cm) => cm.execCommand(cm.somethingSelected() ? "indentMore" : "insertSoftTab"),
    },
  });
  state.editor.on("change", updateDirty);

  $("anRun").addEventListener("change", onRunChanged);
  $("anRunsRefresh").addEventListener("click", () => loadRuns());
  $("anTemplate").addEventListener("change", (e) => openTemplate(e.target.value, state.lang));
  for (const b of [$("anLangPy"), $("anLangCpp")]) {
    b.addEventListener("click", () => {
      if (b.dataset.lang !== state.lang && confirmDiscard()) openTemplate(state.key, b.dataset.lang, true);
    });
  }
  $("anRunBtn").addEventListener("click", runAnalysis);
  $("anSave").addEventListener("click", saveCopy);
  $("anDelete").addEventListener("click", deleteCopy);
  document.querySelectorAll(".an-subtab").forEach((b) => b.addEventListener("click", () => activateSub(b.dataset.sub)));
  $("anHistory").addEventListener("click", (e) => {
    const row = e.target.closest(".an-hist-row");
    const run = selectedRun();
    if (row && run) showAnalysis(run.run_id, row.dataset.aid);
  });
  $("anInfo").addEventListener("click", (e) => {
    const b = e.target.closest("button");
    if (!b) return;
    if (b.dataset.copy) {
      navigator.clipboard?.writeText(b.dataset.copy).then(
        () => (b.textContent = tr("anCopied")),
        () => (b.textContent = "✗")
      );
    } else if (b.id === "anEnvRecheck") recheckEnv();
    else if (b.id === "anBuiltinPeak") builtinPhotopeak();
  });
  document.addEventListener("detforge:lang", () => {
    setRunButton(state.job ? $("anRunBtn").dataset.mode || "running" : "idle");
    if (state.editor) setLang(state.lang);
    if (state.templates.length) {
      const key = $("anTemplate").value;
      loadTemplatesLabels();
      $("anTemplate").value = key;
    }
    renderInfo();
  });
  for (const id of ["anRunZip", "anRunReport", "anRunPlot"]) {
    $(id).addEventListener("click", (e) => {
      if (!selectedRun()) e.preventDefault();
    });
  }
  // the editor measures itself only while visible
  document.querySelector('.tab[data-tab="analysis"]').addEventListener("click", () => setTimeout(() => state.editor.refresh(), 0));
  // a study or sweep finished in the other tabs: its archive is selectable here
  document.addEventListener("detforge:run-archived", (e) => loadRuns(e.detail && e.detail.run_id));
  window.addEventListener("beforeunload", (e) => {
    if (isDirty()) {
      e.preventDefault();
      e.returnValue = "";
    }
  });

  try {
    state.env = await api("/api/analysis/env");
    $("anTimeout").value = state.env.default_timeout_s;
    $("anTimeout").max = state.env.max_timeout_s;
    $("anMem").value = state.env.default_mem_mb;
    $("anMem").max = state.env.max_mem_mb;
    $("anMem").min = state.env.min_mem_mb || 512;
  } catch {
    // legacy server (7878) has no analysis API
    $("anInfo").innerHTML = `<span class="warn-text">${tr("anNoApi")}</span>`;
    for (const id of ["anRunBtn", "anSave"]) $(id).disabled = true;
    return;
  }
  setRunButton("idle");
  await loadTemplates();
  await loadRuns();
  // live check only when the profile says nothing is configured (it starts WSL once)
  if (!state.env.configured) recheckEnv();
  // deep link: /#analysis opens this tab
  if (location.hash === "#analysis") document.querySelector('.tab[data-tab="analysis"]').click();
}

init();
