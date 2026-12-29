// Single entry point for the DetForge PCB EDA editor (`ui/pcb/`).
// Loaded by `ui/index.html` before `ui/panels.js` so the editor shell is decorated with enlarge (`⤢`).

import { copperIssues } from "./checks.js";
import { buildSyntheticPerfDoc, PcbDocument } from "./doc.js";
import { detectFootprintLibraryDiffs, PcbDrcPanel } from "./drc.js";
import { pcbT } from "./i18n.js";
import { PcbIoController } from "./io.js";
import { buildEditorDom, PcbEditorPanels } from "./panels.js";
import { openParts } from "./parts.js";
import { bomFromDoc, clipFromLibraryPart, hasPersonalUseParts } from "./place.js";
import { PcbPreview } from "./preview.js";
import { SchematicEditor } from "./sch.js";
import { PcbSimPanel } from "./sim.js";
import { PcbTools } from "./tools.js";
import { PcbCanvasView } from "./view.js";

function initPcbEditor() {
  const host = document.getElementById("pcbEditorHost");
  if (!host || host.dataset.pcbEdMounted === "1") return;
  host.dataset.pcbEdMounted = "1";

  buildEditorDom(host);
  const canvas = host.querySelector("#pcbEdCanvas");
  const doc = new PcbDocument();
  let panels = null;
  let tools = null;
  let preview = null;
  let drcPanel = null;
  let sch = null;
  let sim = null;
  let library = null; // built-in footprints, fetched when the library is first opened
  let shownExample = "tia_carrier";
  let loadedOnce = false;
  let loadSeq = 0;
  let knownShorts = 0; // short circuits before the last edit

  const view = new PcbCanvasView(canvas, {
    onCursorMove: (snap) => {
      panels?.updateCursor(snap);
      sim?.onCursor();
    },
    onSelectionChange: () => {
      panels?.renderInspector();
      panels?.syncActions();
      sch?.onBoardSelection();
    },
    onHighlightChange: () => {
      panels?.updateHighlightBanner();
      sch?.onBoardHighlight();
    },
    onLayersChange: () => {
      panels?.syncLayerManager();
      sim?.onLayers();
      panels?.updateStatusBar();
      tools?.router?._refreshHud();
      tools?.diffPair?.refreshHud();
      tools?.tuneTool?.refreshHud();
      tools?.zoneTool?.refreshHud();
      panels?.syncRouteBar(tools?.router, tools?.diffPair, tools?.tuneTool);
    },
    onStatusChange: () => panels?.updateStatusBar(),
    onToolChange: (tool) => {
      panels?.syncToolButtons(tool);
      panels?.syncRouteBar(tools?.router, tools?.diffPair, tools?.tuneTool);
      view.resize(); // the routing buttons may have changed the height of the canvas
    },
  });

  const formatTopSummary = () =>
    doc.syntheticPerf
      ? `${pcbT("perfBadge")} · ${doc.pads.length} pad · ${doc.tracks.length} seg`
      : pcbT("msgLoaded", {
          name: doc.name,
          parts: doc.parts.length,
          pads: doc.pads.length,
          tracks: doc.tracks.length,
          vias: doc.vias.length,
        });

  const applyDoc = (rawDoc, opts = {}) => {
    doc.load(rawDoc, opts);
    knownShorts = copperIssues(doc).shorts.length;
    view.setDocument(doc);
    panels.renderNetSelector();
    panels.renderLayerManager();
    panels.renderInspector();
    panels.updateStatusBar();
    panels.updateHighlightBanner();
    panels.setTopMessage(formatTopSummary());
    panels.syncActions();
    panels.syncRouteBar(tools?.router, tools?.diffPair, tools?.tuneTool);
    sim?.onDocumentLoaded(); // before the preview, which shows the map of the simulation
    preview.showDocument();
    drcPanel?.onDocumentLoaded();
    sch?.onLoaded();
    document.dispatchEvent(new CustomEvent("detforge:pcb-doc-changed", {
      detail: { kind: "loaded", name: doc.name, dirty: doc.dirty, tracks: doc.tracks.length },
    }));
  };

  const showSource = (value, name = "") => {
    const sel = host.querySelector("#pcbEdExampleSel");
    const file = sel.querySelector('[value="file"]');
    file.hidden = value !== "file";
    file.textContent = name;
    sel.value = value;
    shownExample = value;
  };

  /** Unsaved edits are dropped only when the user agrees. */
  const mayReplace = () => !doc.dirty || window.confirm(pcbT("askDiscard"));

  const validate = async (body) => {
    const res = await fetch("/api/pcb-doc/validate", {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body,
    });
    if (res.ok) return null;
    const data = await res.json().catch(() => null);
    return data?.error || `HTTP ${res.status}`;
  };

  /** Download the document. It is saved even when it breaks a rule, and then says which one. */
  const saveDoc = async () => {
    if (!doc.raw) return;
    const body = `${JSON.stringify(doc.raw, null, 1)}\n`;
    const stem = doc.name.replace(/[^\p{L}\p{N}]+/gu, "_").replace(/^_+|_+$/g, "").slice(0, 60) || "pcb";
    const link = document.createElement("a");
    link.href = URL.createObjectURL(new Blob([body], { type: "application/json" }));
    link.download = `${stem}.dfpcb.json`;
    link.click();
    setTimeout(() => URL.revokeObjectURL(link.href), 10000);
    doc.markSaved();
    panels.syncActions();
    try {
      const issue = await validate(body);
      const done = hasPersonalUseParts(doc.raw) ? "msgSavedPersonal" : "msgSaved";
      panels.toast(issue ? pcbT("msgSavedIssue", { err: issue }) : pcbT(done, { file: link.download }));
    } catch (err) {
      panels.toast(pcbT("msgSavedIssue", { err: err?.message || String(err) }));
    }
  };

  /** Open a saved document. The current one stays when the file is not a valid document. */
  const openFile = async (file) => {
    const seq = ++loadSeq;
    try {
      const text = await file.text();
      const parsed = JSON.parse(text);
      if (parsed?.schema !== "detforge.pcb/v2") throw new Error(pcbT("msgNotPcb"));
      const issue = await validate(text);
      if (issue) throw new Error(issue);
      if (seq !== loadSeq || !mayReplace()) return false;
      applyDoc(parsed);
      showSource("file", file.name);
      // PLAN.md §8.3: notify if any footprint's pads differ from the current built-in library without modifying the file
      let fpDiffs = [];
      try {
        if (!library) {
          const r = await fetch("/api/pcb-doc/footprints");
          if (r.ok) library = (await r.json()).footprints;
        }
        fpDiffs = detectFootprintLibraryDiffs(parsed, library);
      } catch (_) {}
      panels.toast(
        fpDiffs.length
          ? pcbT("msgOpenedFpDiff", { file: file.name, list: fpDiffs.join(", ") })
          : pcbT("msgOpened", { file: file.name }),
      );
      return true;
    } catch (err) {
      if (seq === loadSeq) panels.toast(pcbT("msgLoadErr", { err: err?.message || String(err) }));
      return false;
    }
  };

  const openLibrary = async () => {
    try {
      if (!library) {
        const res = await fetch("/api/pcb-doc/footprints");
        if (!res.ok) throw new Error(`HTTP ${res.status}`);
        library = (await res.json()).footprints;
      }
      // Footprints that came with the document can be placed too
      panels.openLibrary({ ...library, ...doc.raw?.footprints });
    } catch (err) {
      panels.toast(pcbT("msgLibErr", { err: err?.message || String(err) }));
    }
  };

  /** Component search: the chosen part comes back on the pointer, with its data for the document. */
  const findParts = () => {
    if (!doc.raw) return;
    openParts({
      onPlace: (part) => {
        if (sch.active) {
          sch.placeLibraryPart(part);
          return;
        }
        canvas.focus({ preventScroll: true });
        tools.placeClip(clipFromLibraryPart(part));
      },
      projectBom: () => bomFromDoc(doc.raw),
    });
  };

  const loadExample = async (kind = "tia_carrier") => {
    const seq = ++loadSeq;
    panels.setTopMessage(pcbT("msgLoading"));
    try {
      const res = await fetch("/api/pcb-doc/example", {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({ kind, routed: true }),
      });
      const data = await res.json();
      if (!res.ok) throw new Error(data?.error || `HTTP ${res.status}`);
      if (seq !== loadSeq) return false;
      showSource(kind);
      applyDoc(data.doc);
      loadedOnce = true;
      return true;
    } catch (err) {
      if (seq === loadSeq) {
        loadedOnce = Boolean(doc.raw); // let the next tab open retry a failed first load
        panels.setTopMessage(pcbT("msgLoadErr", { err: err?.message || String(err) }));
      }
      return false;
    }
  };

  panels = new PcbEditorPanels(host, view, {
    onSelectExample: (kind) => {
      if (mayReplace()) loadExample(kind);
      else host.querySelector("#pcbEdExampleSel").value = shownExample;
    },
    onAction: (name) => {
      const run = {
        parts: findParts,
        library: openLibrary,
        move: () => tools.startMove(),
        drag: () => tools.startMove({ drag: true }),
        rotate: () => tools.rotate(),
        flip: () => tools.flip(),
        lock: () => tools.toggleLock(),
        duplicate: () => tools.duplicate(),
        remove: () => tools.remove(),
        undo: () => tools.undo(),
        redo: () => tools.redo(),
        fillZones: () => tools.zoneTool.refillAll(),
        zero: zeroRelative,
        save: saveDoc,
        open: () => host.querySelector("#pcbEdOpenInput").click(),
        preview: () => preview.toggle(),
      };
      run[name]();
    },
    onAlign: (mode) => tools.align(mode),
    onField: (type, id, patch) => tools.setFields(type, id, patch),
    onText: (target, fields) => tools.putText(target, fields),
    onZone: (poly, fields) => tools.zoneTool.createZone(poly, fields),
    onPlace: (ref, body, opts) => (sch.active ? sch.placePackage(ref, body, opts) : tools.placeFootprint(ref, body, opts)),
    onOpenFile: openFile,
    onRouteCmd: (cmd) => {
      const isDiff = view.tool === "diffpair";
      const run = {
        corner: () => {
          tools.router.toggleCornerMode();
          if (isDiff) tools.diffPair._recomputePreview();
        },
        posture: () => {
          tools.router.flipPosture();
          if (isDiff) tools.diffPair._recomputePreview();
        },
        drc: () => {
          tools.router.toggleDrcMode();
          if (isDiff) tools.diffPair._recomputePreview();
        },
        via: () => (isDiff ? tools.diffPair.placeViaPairAndSwitchLayer() : tools.router.placeViaAndSwitchLayer()),
        back: () => (isDiff ? tools.diffPair.stepBack() : tools.router.stepBack()),
        finish: () => (isDiff ? tools.diffPair.finish() : tools.router.finish()),
        gapDec: () => tools.diffPair.stepGap(-0.05),
        gapInc: () => tools.diffPair.stepGap(0.05),
        tuneAuto: () => tools.tuneTool.setTargetLengthMm(null),
        ampDec: () => tools.tuneTool.stepAmplitude(-0.25),
        ampInc: () => tools.tuneTool.stepAmplitude(0.25),
      };
      run[cmd]?.();
    },
    onTuneTarget: (val) => tools.tuneTool.setTargetLengthMm(val),
  });

  const io = new PcbIoController(host, {
    getDoc: () => doc,
    applyDoc: (rawDoc) => applyDoc(rawDoc),
    setTopMessage: (msg) => panels.setTopMessage(msg),
  });
  const zeroRelative = () => {
    view.zeroRelativeOrigin();
    panels.setTopMessage(pcbT("stZeroHint"));
  };

  tools = new PcbTools(doc, view, {
    setHud: (text) => panels.setHud(text),
    message: (text) => panels.toast(text),
    openText: (target) => panels.openTextForm(target),
    openZone: (target) => panels.openZoneForm(target),
    closeForms: () => panels.closeForms(),
    openParts: findParts,
    save: saveDoc,
    open: () => host.querySelector("#pcbEdOpenInput").click(),
    onRouteState: () => panels.syncRouteBar(tools?.router, tools?.diffPair, tools?.tuneTool),
  });
  drcPanel = new PcbDrcPanel(host, doc, view, {
    onToast: (text) => panels.toast(text),
    onDrawerToggle: () => view.resize(),
  });
  tools.drc = drcPanel;
  sch = new SchematicEditor(host, doc, view, {
    panels,
    tools,
    resizeBoard: () => view.resize(),
    openLibrary,
    findParts,
    save: saveDoc,
    open: () => host.querySelector("#pcbEdOpenInput").click(),
    closeDialogs: () => io.closeOpen(),
    onMode: (mode) => {
      if (mode === "board") return;
      preview.close();
      if (sim.open) sim.toggle(false); // no room beside the schematic, and a map needs its scale
    },
  });
  doc.onEdited = (uids) => {
    view.refreshDocument(uids);
    if (view.highlightedNet && !doc.netMap.has(view.highlightedNet)) view.setHighlightedNet(null);
    panels.renderNetSelector();
    panels.updateStatusBar();
    panels.setTopMessage(formatTopSummary());
    sim.onDocumentEdited();
    preview.refresh();
    drcPanel.onDocumentEdited();
    sch.onEdited();
    const { shorts } = copperIssues(doc);
    if (shorts.length > knownShorts) {
      const what = shorts[shorts.length - 1].labels.join(" ↔ ");
      panels.toast(pcbT("msgShortMade", { what, n: shorts.length }));
    }
    knownShorts = shorts.length;
    document.dispatchEvent(new CustomEvent("detforge:pcb-doc-changed", {
      detail: { kind: "edited", name: doc.name, dirty: doc.dirty, tracks: doc.tracks.length, uids },
    }));
  };
  doc.commands.onChange(() => panels.syncActions());

  preview = new PcbPreview(host.querySelector(".pcb-ed-main:not(.pcb-sch-main)"), () => doc, (open) => {
    if (open) sch.setMode("board"); // the preview covers the board area
    host.classList.toggle("pcb-pv-open", open);
    const btn = host.querySelector("#pcbEdPreviewBtn");
    btn.classList.toggle("active", open);
    btn.setAttribute("aria-pressed", String(open));
    if (open) tools.escape(); // an unfinished gesture must not go on under the preview
    else {
      view.resize();
      canvas.focus({ preventScroll: true });
    }
  });
  sim = new PcbSimPanel(host, doc, view, {
    onToast: (text) => panels.toast(text),
    undo: () => tools.undo(),
    onMap: () => preview.refreshMap(),
    beforeOpen: () => sch.setMode("board"),
  });
  preview.sim = sim;
  preview.tools = tools;

  // Keyboard shortcuts — active ONLY when the canvas itself has focus (never inside inputs/selects)
  canvas.addEventListener("keydown", (e) => {
    if (tools.key(e)) {
      e.preventDefault();
      e.stopPropagation();
      return;
    }
    if (e.altKey && !e.ctrlKey && e.code === "Digit3") { // AltGr also reports Ctrl
      preview.open();
      e.preventDefault();
      return;
    }
    if (e.ctrlKey || e.metaKey || e.altKey) return;
    const key = e.key;
    const low = key.toLowerCase();
    if (key === "Escape") {
      // One step at a time: unfinished gesture, then tool, selection and highlight. With nothing
      // left to cancel the key goes on to the page (it closes the enlarged panel).
      const help = host.querySelector("#pcbEdHelpModal");
      if (!help.classList.contains("hidden")) panels.toggleHelp(false);
      else if (!io.closeOpen() && !tools.escape()) {
        if (view.tool === "select" && !view.selection.length && !view.highlightedNet) return;
        view.setTool("select");
        view.selectEntity(null);
        view.setHighlightedNet(null);
      }
    } else if (key === "Home") {
      view.fitToBoard();
    } else if (key === "+" || key === "=") {
      view.cycleCopperLayer(1);
    } else if (key === "-") {
      view.cycleCopperLayer(-1);
    } else if (low === "s") {
      view.setTool("select");
    } else if (low === "p") {
      view.setTool("pan");
    } else if (low === "h") {
      view.setTool("highlight");
    } else if (key === " ") {
      zeroRelative();
    } else if (key === "?") {
      panels.toggleHelp();
    } else {
      return;
    }
    e.preventDefault();
    e.stopPropagation();
  });

  // Fill the visible part of the tab, so the status bar is on screen even at 1366x768; the heading
  // of the analysis section below stays in view as a hint that there is more to scroll to.
  const tabPanel = document.getElementById("tab-pcb");
  const fitHeight = () => {
    if (tabPanel?.clientHeight) host.style.height = `${Math.max(480, tabPanel.clientHeight - 62)}px`;
  };
  if (tabPanel && typeof ResizeObserver !== "undefined") new ResizeObserver(fitHeight).observe(tabPanel);

  // Resize observer so tab activation, panel collapse, and enlarge (`⤢`) always redraw crisply
  if (typeof ResizeObserver !== "undefined") {
    const ro = new ResizeObserver((entries) => {
      const rect = entries[0]?.contentRect;
      if (!rect || rect.width < 40 || rect.height < 40) return;
      const wasZero = view.cssW <= 120 && view.cssH <= 120;
      view.resize();
      if (!loadedOnce) {
        loadedOnce = true;
        loadExample("tia_carrier");
      } else if (wasZero && doc.raw) {
        view.fitToBoard();
      }
    });
    ro.observe(canvas);
  }
  window.addEventListener("resize", () => {
    fitHeight(); // the observer reports only with the next painted frame
    if (canvas.offsetParent !== null) view.resize();
  });

  // Language switch synchronization with DetForge Studio
  document.addEventListener("detforge:lang", () => {
    panels.refreshTexts();
    io.refreshTexts();
    drcPanel?.refreshTexts();
    sch.refreshTexts();
    tools.toolHud();
    panels.syncRouteBar(tools?.router, tools?.diffPair, tools?.tuneTool);
    panels.hideToast();
    sim.refreshTexts();
    preview.refreshTexts();
    if (doc.raw) {
      panels.setTopMessage(formatTopSummary());
    }
  });

  // The tab bar is one scrolling row while this tab is open (editor.css); keep the tab in view
  const revealTab = () => document.querySelector('.tab[data-tab="pcb"]')
    ?.scrollIntoView({ block: "nearest", inline: "center" });

  // Load immediately if the PCB tab is already visible on load; otherwise on first tab open
  const pcbPanel = document.getElementById("tab-pcb");
  if (pcbPanel?.classList.contains("active")) {
    loadedOnce = true;
    loadExample("tia_carrier");
  } else {
    document.querySelector('.tab[data-tab="pcb"]')?.addEventListener("click", () => {
      requestAnimationFrame(() => {
        revealTab();
        const wasZero = view.cssW <= 120 && view.cssH <= 120;
        fitHeight();
        view.resize();
        if (!loadedOnce) {
          loadedOnce = true;
          loadExample("tia_carrier");
        } else if (wasZero && doc.raw) {
          view.fitToBoard();
        } else {
          view.requestRender();
        }
      });
    });
  }

  // Test & benchmark handle exposed on window (for Playwright smoke and perf benchmark)
  window.__dfPcbEditor = {
    getDoc: () => doc,
    getView: () => view,
    getTools: () => tools,
    getRouter: () => tools.router,
    getDiffPairTool: () => tools.diffPair,
    getTuneTool: () => tools.tuneTool,
    getPreview: () => preview,
    getZoneTool: () => tools.zoneTool,
    getDrcPanel: () => drcPanel,
    getSchematic: () => sch,
    getSim: () => sim,
    getCopperIssues: () => copperIssues(doc),
    loadExample,
    loadDoc: (rawDoc, opts) => applyDoc(rawDoc, opts),
    /** One-click gallery example: built-in board, inputs of the board simulation, then the named solvers in order. */
    runSimulationExample: async ({ board, simulation, run = [] }) => {
      if (!mayReplace()) return false;
      loadedOnce = true; // the tab must not load its own first board over this one
      if (!(await loadExample(board))) return false;
      applyDoc({ ...doc.raw, simulation });
      sim.toggle(true);
      for (const tab of run) {
        sim.setTab(tab);
        await sim.run(tab);
      }
      return true;
    },
    openExport: () => io.openExportModal(),
    importKiCadText: (content, filename, format) => io.importText(content, filename, format),
    fit: () => {
      fitHeight();
      view.resize();
      view.fitToBoard();
    },
    setUnit: (u) => {
      view.setUnit(u);
      panels.refreshGridOptions();
      panels.updateCursor(view.getCursorSnapshot());
      panels.renderInspector();
    },
    setActiveLayer: (l) => view.setActiveLayer(l),
    setLayerState: (l, patch) => view.setLayerState(l, patch),
    setHighlightedNet: (n) => view.setHighlightedNet(n),
    selectPartByRefdes: (refdes) => {
      const part = doc.parts.find((p) => p.refdes === refdes) || null;
      view.selectEntity(part);
      return part;
    },
    selectTrackByNet: (netName) => {
      const wanted = String(netName || "").toLowerCase();
      const tracks = doc.tracks
        .filter((k) => String(k.net || "").toLowerCase() === wanted)
        .sort((a, b) => (b.lengthMm || 0) - (a.lengthMm || 0));
      const picked = tracks[0] || null;
      view.selectEntity(picked);
      return picked;
    },
    runPerfBenchmark: ({ pads = 5000, tracks = 20000, frames = 60, restore = true } = {}) => {
      const prevRaw = doc.raw;
      const prevPerf = doc.syntheticPerf;
      const tBuild0 = performance.now();
      const synth = buildSyntheticPerfDoc(pads, tracks);
      applyDoc(synth, { syntheticPerf: true });
      view.resize();
      view.fitToBoard();
      const buildAndCacheMs = Number((performance.now() - tBuild0).toFixed(2));
      const metrics = view.measurePanZoomPerf(frames);
      const summary = {
        pads: doc.pads.length,
        tracks: doc.tracks.length,
        vias: doc.vias.length,
        buildAndCacheMs,
        ...metrics,
      };
      if (restore && prevRaw) {
        applyDoc(prevRaw, { syntheticPerf: prevPerf });
      }
      return summary;
    },
  };
}

// Run immediately (ES modules execute deferred after HTML parsing), or on DOMContentLoaded fallback
if (document.readyState === "loading") {
  document.addEventListener("DOMContentLoaded", initPcbEditor);
} else {
  initPcbEditor();
}
