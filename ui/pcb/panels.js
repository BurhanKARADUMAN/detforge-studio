// UI panels for the PCB EDA editor: top bar, left toolbar (working tools only),
// Layer Manager (visibility, opacity, active layer), Properties Inspector,
// board text and library forms, bottom status bar (X, Y, dX, dY, mm/mil, grid, snap, active layer, track & via size),
// and keyboard shortcuts dialog (`?`).

import { EDA_THEME } from "./doc.js";
import { copperIssues } from "./checks.js";
import { ALIGN_MODES } from "./edit.js";
import { pcbT } from "./i18n.js";

const MM_TO_MIL = 1000 / 25.4;
const GRID_STEPS_MM = [0.1, 0.25, 0.5, 1.0, 2.54];

// Toolbar: [button id, icon paths on a 20 x 20 grid, title key, tool or action name]
const TOOLS = [
  ["pcbToolSelect", '<path d="M4 2l11 8.2-5 .9 3 5.6-2.2 1.1-2.9-5.7L4 15.5z" fill="currentColor"/>', "toolSelect", "select"],
  ["pcbToolPan", '<path d="M10 2v16M2 10h16M7.5 4.5L10 2l2.5 2.5M7.5 15.5L10 18l2.5-2.5M4.5 7.5L2 10l2.5 2.5M15.5 7.5L18 10l-2.5 2.5"/>', "toolPan", "pan"],
  ["pcbToolHighlight", '<circle cx="4" cy="15" r="2.3"/><circle cx="16" cy="5" r="2.3"/><path d="M5.8 13.5L8 11h4l2.3-4.3M8 2v3M3 4l2 2M2 9h3"/>', "toolHighlight", "highlight"],
  ["pcbToolRoute", '<circle cx="4" cy="15.5" r="2.2"/><circle cx="16" cy="4.5" r="2.2"/><path d="M5.7 14L10 9.8V6.5L14.2 4.9"/>', "toolRoute", "route"],
  ["pcbToolDiffPair", '<circle cx="3.5" cy="14" r="1.8"/><circle cx="7" cy="16.5" r="1.8"/><circle cx="13" cy="3.5" r="1.8"/><circle cx="16.5" cy="6" r="1.8"/><path d="M4.8 12.7L11.7 4.8M8.3 15.2L15.2 7.3"/>', "toolDiffPair", "diffpair"],
  ["pcbToolTune", '<path d="M2 10h2.5l1.5-5h2l1.5 10h2l1.5-10h2l1.5 5H18"/>', "toolTune", "tune"],
  ["pcbToolZone", '<path d="M3 4.5L13 3l4 6.5-3.5 7.5L4 15.5z"/><path d="M5.5 8l4-3.5M5 12.5l9-7.5M8.5 14.5l6.5-5.5" opacity="0.7"/>', "toolZone", "zone"],
  ["pcbToolMeasure", '<path d="M2.5 13.5l11-11 4 4-11 11zM5.5 10.5l2 2M8 8l1.5 1.5M10.5 5.5l2 2"/>', "toolMeasure", "measure"],
  ["pcbToolText", '<path d="M4 6V3.5h12V6M10 3.5v13M7.5 16.5h5"/>', "toolText", "text"],
  ["pcbToolEdge", '<path d="M4.5 4.5h11v11h-11z"/><path d="M2.5 2.5h4v4h-4zM13.5 2.5h4v4h-4zM13.5 13.5h4v4h-4zM2.5 13.5h4v4h-4z" fill="#11161f"/>', "toolEdge", "edge"],
];
const ACTIONS = [
  ["pcbActParts", '<circle cx="8.5" cy="8.5" r="5.5"/><path d="M12.7 12.7L17.5 17.5M8.5 6v5M6 8.5h5"/>', "actParts", "parts"],
  ["pcbActLibrary", '<path d="M5 5.5h7v9H5zM2.5 7.5H5M2.5 12.5H5M12 7.5h2.5M16 11v6M13 14h6"/>', "actLibrary", "library"],
  ["pcbActMove", '<path d="M3 3h6v6H3z" stroke-dasharray="2 1.5"/><path d="M11 11h6v6h-6zM7 7l4 4"/>', "actMove", "move"],
  ["pcbActDrag", '<path d="M11 3h6v6h-6zM2 17h5l5.5-8"/><circle cx="2.5" cy="17" r="1"/>', "actDrag", "drag"],
  ["pcbActRotate", '<path d="M4 11a6 6 0 1 0 2-5.5M6 2v4h4"/>', "actRotate", "rotate"],
  ["pcbActFlip", '<path d="M10 2v16" stroke-dasharray="2.5 2"/><path d="M7.5 5v10H2zM12.5 5v10H18z"/>', "actFlip", "flip"],
  ["pcbActLock", '<path d="M4.5 9h11v8h-11zM7 9V6a3 3 0 0 1 6 0v3"/>', "actLock", "lock"],
  ["pcbActCopy", '<path d="M7 7h10v10H7zM13 7V3H3v10h4"/>', "actCopy", "duplicate"],
  ["pcbActDelete", '<path d="M3.5 5.5h13M8 5V3h4v2M5 5.5l1 12h8l1-12M8.5 8.5v6M11.5 8.5v6"/>', "actDelete", "remove"],
  ["pcbToolZeroRel", '<circle cx="10" cy="10" r="5"/><path d="M10 2v5M10 13v5M2 10h5M13 10h5"/>', "toolZeroRel", "zero"],
];
const NEEDS_SELECTION = ["move", "drag", "rotate", "flip", "lock", "duplicate", "remove"];

function toolButton([id, paths, , name]) {
  const isTool = TOOLS.some((t) => t[0] === id);
  const active = name === "select" ? " active" : "";
  const role = isTool ? `data-tool="${name}" aria-pressed="${Boolean(active)}"` : `data-do="${name}"`;
  return `<button id="${id}" class="pcb-ed-tool${active}" type="button" ${role}>`
    + `<svg viewBox="0 0 20 20" aria-hidden="true">${paths}</svg></button>`;
}

function esc(s) {
  return String(s ?? "").replace(/[&<>"']/g, (c) => ({
    "&": "&amp;",
    "<": "&lt;",
    ">": "&gt;",
    '"': "&quot;",
    "'": "&#39;",
  })[c]);
}

export function fmtLen(mm, unit = "mm", digitsMm = 2) {
  const v = Number(mm);
  if (!Number.isFinite(v)) return "—";
  if (unit === "mil") return `${(v * MM_TO_MIL).toFixed(1)} mil`;
  return `${v.toFixed(digitsMm)} mm`;
}

export function fmtCoord(mm, unit = "mm") {
  const v = Number(mm);
  if (!Number.isFinite(v)) return "0.00";
  return unit === "mil" ? (v * MM_TO_MIL).toFixed(1) : v.toFixed(2);
}

/** Build the complete PCB editor DOM inside `host` synchronously so `ui/panels.js` can decorate it. */
export function buildEditorDom(host) {
  host.innerHTML = `
    <div class="canvas-toolbar pcb-ed-topbar" id="pcbEdTopbar">
      <strong id="pcbEdTitle"></strong>
      <span class="pcb-ed-schema-pill" translate="no">detforge.pcb/v2</span>
      <label class="pcb-ed-ctrl">
        <span id="pcbEdLblExample"></span>
        <select id="pcbEdExampleSel">
          <option value="tia_carrier"></option>
          <option value="tia_carrier_4layer"></option>
          <option value="tlv3501_comparator"></option>
          <option value="empty"></option>
          <option value="file" translate="no" hidden></option>
        </select>
      </label>
      <button id="pcbEdOpenBtn" class="pcb-ed-btn pcb-ed-btn-xs" type="button"></button>
      <button id="pcbEdSaveBtn" class="pcb-ed-btn pcb-ed-btn-xs" type="button"></button>
      <input id="pcbEdOpenInput" type="file" accept=".json,application/json" hidden />
      <button id="pcbEdUndoBtn" class="pcb-ed-btn pcb-ed-btn-xs" type="button" translate="no" disabled>↶</button>
      <button id="pcbEdRedoBtn" class="pcb-ed-btn pcb-ed-btn-xs" type="button" translate="no" disabled>↷</button>
      <button id="pcbEdFillZonesBtn" class="pcb-ed-btn pcb-ed-btn-xs" type="button"></button>
      <button id="pcbEdDrcBtn" class="pcb-ed-btn pcb-ed-btn-xs" type="button">
        <span id="pcbEdDrcBtnLbl"></span>
        <span id="pcbEdDrcBadge" class="pcb-ed-drc-badge" translate="no">—</span>
      </button>
      <button id="pcbEdSimBtn" class="pcb-ed-btn pcb-ed-btn-xs" type="button" aria-pressed="false"></button>
      <label class="pcb-ed-ctrl">
        <span id="pcbEdLblNet"></span>
        <select id="pcbEdNetSel"></select>
      </label>
      <button id="pcbEdClearNetBtn" class="pcb-ed-btn pcb-ed-btn-xs" type="button" style="display:none;"></button>
      <button id="pcbEdImportBtn" class="pcb-ed-btn pcb-ed-btn-xs" type="button"></button>
      <input id="pcbEdImportInput" type="file" accept=".kicad_pcb,.kicad_mod,.kicad_sym,.kicad_sch" style="display:none;" />
      <button id="pcbEdFabZipBtn" class="pcb-ed-btn pcb-ed-btn-xs pcb-ed-btn-fab" type="button"></button>
      <button id="pcbEdExportBtn" class="pcb-ed-btn pcb-ed-btn-xs" type="button"></button>
      <span class="pcb-ed-top-spacer"></span>
      <span id="pcbEdTopMsg" class="pcb-ed-top-msg"></span>
      <button id="pcbEdPreviewBtn" class="pcb-ed-btn pcb-ed-btn-xs" type="button" aria-pressed="false"></button>
      <button id="pcbEdZoomOutBtn" class="pcb-ed-btn pcb-ed-btn-xs" type="button" translate="no">−</button>
      <button id="pcbEdZoomInBtn" class="pcb-ed-btn pcb-ed-btn-xs" type="button" translate="no">+</button>
      <button id="pcbEdFitBtn" class="pcb-ed-btn pcb-ed-btn-xs" type="button"></button>
      <button id="pcbEdHelpBtn" class="pcb-ed-btn pcb-ed-btn-xs" type="button" translate="no">?</button>
    </div>

    <div class="pcb-ed-main">
      <div class="pcb-ed-leftbar" id="pcbEdLeftbar" role="toolbar">
        ${TOOLS.map(toolButton).join("")}
        <div class="pcb-ed-tool-sep"></div>
        ${ACTIONS.map(toolButton).join("")}
      </div>

      <div class="pcb-ed-info" id="pcbEdInfo">
        <div id="pcbEdRouteBar" class="pcb-ed-routebar hidden" role="toolbar">
          <button id="pcbRtCornerBtn" class="pcb-ed-btn pcb-ed-btn-xs" type="button" data-rt="corner"></button>
          <button id="pcbRtPostureBtn" class="pcb-ed-btn pcb-ed-btn-xs" type="button" data-rt="posture"></button>
          <button id="pcbRtDrcBtn" class="pcb-ed-btn pcb-ed-btn-xs active" type="button" data-rt="drc"></button>
          <button id="pcbRtGapDecBtn" class="pcb-ed-btn pcb-ed-btn-xs hidden" type="button" data-rt="gapDec" translate="no">−</button>
          <span id="pcbRtGapVal" class="pcb-ed-rt-val hidden" translate="no">0.20 mm</span>
          <button id="pcbRtGapIncBtn" class="pcb-ed-btn pcb-ed-btn-xs hidden" type="button" data-rt="gapInc" translate="no">+</button>
          <button id="pcbRtViaBtn" class="pcb-ed-btn pcb-ed-btn-xs" type="button" data-rt="via"></button>
          <button id="pcbRtBackBtn" class="pcb-ed-btn pcb-ed-btn-xs" type="button" data-rt="back" disabled></button>
          <button id="pcbRtFinishBtn" class="pcb-ed-btn pcb-ed-btn-xs" type="button" data-rt="finish" disabled></button>
          <span id="pcbRtTuneTargetLbl" class="pcb-ed-rt-lbl hidden"></span>
          <input id="pcbRtTuneTarget" class="pcb-ed-rt-in hidden" type="number" step="0.5" min="0.5" max="500" />
          <button id="pcbRtTuneAutoBtn" class="pcb-ed-btn pcb-ed-btn-xs hidden" type="button" data-rt="tuneAuto"></button>
          <button id="pcbRtTuneAmpDecBtn" class="pcb-ed-btn pcb-ed-btn-xs hidden" type="button" data-rt="ampDec" translate="no">A−</button>
          <button id="pcbRtTuneAmpIncBtn" class="pcb-ed-btn pcb-ed-btn-xs hidden" type="button" data-rt="ampInc" translate="no">A+</button>
        </div>
        <div id="pcbEdHud" class="pcb-ed-hud"></div>
      </div>

      <div class="pcb-ed-stage" id="pcbEdStage">
        <canvas id="pcbEdCanvas" tabindex="0"></canvas>
        <div id="pcbEdToast" class="pcb-ed-toast hidden" role="status"></div>
        <form id="pcbEdTextForm" class="pcb-ed-form hidden">
          <strong id="pcbEdTextTitle"></strong>
          <label><span id="pcbEdTextLbl"></span><input id="pcbEdTextVal" type="text" maxlength="200" required /></label>
          <label><span id="pcbEdTextSizeLbl"></span><input id="pcbEdTextSize" type="number" min="0.3" max="50" step="any" required /></label>
          <label><span id="pcbEdTextLayerLbl"></span><select id="pcbEdTextLayer" translate="no"></select></label>
          <div class="pcb-ed-form-row">
            <button id="pcbEdTextCancel" class="pcb-ed-btn" type="button"></button>
            <button id="pcbEdTextOk" class="pcb-ed-btn active" type="submit"></button>
          </div>
        </form>
        <form id="pcbEdLibForm" class="pcb-ed-form pcb-ed-lib hidden">
          <strong id="pcbEdLibTitle"></strong>
          <input id="pcbEdLibSearch" type="search" />
          <div id="pcbEdLibList" class="pcb-ed-lib-list" role="listbox"></div>
          <div class="pcb-ed-form-row">
            <label><span id="pcbEdLibRefLbl"></span><input id="pcbEdLibRef" type="text" maxlength="24" pattern=".*[^ ].*" required /></label>
            <label><span id="pcbEdLibValLbl"></span><input id="pcbEdLibVal" type="text" maxlength="80" /></label>
          </div>
          <div class="pcb-ed-form-row">
            <button id="pcbEdLibCancel" class="pcb-ed-btn" type="button"></button>
            <button id="pcbEdLibOk" class="pcb-ed-btn active" type="submit"></button>
          </div>
        </form>
        <form id="pcbEdZoneForm" class="pcb-ed-form pcb-ed-zone-form hidden">
          <strong id="pcbEdZoneTitle"></strong>
          <div class="pcb-ed-form-grid">
            <label><span id="pcbEdZoneNetLbl"></span><select id="pcbEdZoneNet" translate="no"></select></label>
            <label><span id="pcbEdZoneLayerLbl"></span><select id="pcbEdZoneLayer" translate="no"></select></label>
            <label><span id="pcbEdZoneClrLbl"></span><input id="pcbEdZoneClr" type="number" min="0" max="10" step="0.05" required /></label>
            <label><span id="pcbEdZoneMwLbl"></span><input id="pcbEdZoneMw" type="number" min="0.05" max="10" step="0.05" required /></label>
            <label><span id="pcbEdZoneGapLbl"></span><input id="pcbEdZoneGap" type="number" min="0.05" max="5" step="0.05" required /></label>
            <label><span id="pcbEdZoneSpokeLbl"></span><input id="pcbEdZoneSpoke" type="number" min="0.05" max="5" step="0.05" required /></label>
            <label><span id="pcbEdZonePrioLbl"></span><input id="pcbEdZonePrio" type="number" min="-100" max="100" step="1" required /></label>
          </div>
          <div class="pcb-ed-form-row">
            <button id="pcbEdZoneCancel" class="pcb-ed-btn" type="button"></button>
            <button id="pcbEdZoneOk" class="pcb-ed-btn active" type="submit"></button>
          </div>
        </form>
        <div id="pcbEdNetOverlay" class="pcb-ed-net-overlay hidden">
          <span id="pcbEdNetOverlayText"></span>
          <button id="pcbEdNetOverlayClose" type="button" translate="no">✕</button>
        </div>
        <div id="pcbEdHelpModal" class="pcb-ed-help hidden" role="dialog" aria-modal="false">
          <div class="pcb-ed-help-card">
            <div class="pcb-ed-help-head">
              <strong id="pcbEdHelpTitle"></strong>
              <button id="pcbEdHelpClose" class="pcb-ed-btn pcb-ed-btn-xs" type="button"></button>
            </div>
            <div id="pcbEdHelpList" class="pcb-ed-help-list"></div>
          </div>
        </div>
        <div id="pcbEdExportModal" class="pcb-ed-help hidden" role="dialog" aria-modal="false">
          <div class="pcb-ed-help-card pcb-ed-io-card">
            <div class="pcb-ed-help-head">
              <strong id="pcbEdExportTitle"></strong>
              <button id="pcbEdExportClose" class="pcb-ed-btn pcb-ed-btn-xs" type="button"></button>
            </div>
            <div id="pcbEdExportDrcBox" class="pcb-ed-io-drc"></div>
            <label id="pcbEdExportForceWrap" class="pcb-ed-io-force hidden">
              <input id="pcbEdExportForceDrc" type="checkbox" />
              <span id="pcbEdExportForceLbl"></span>
            </label>
            <div id="pcbEdExportReasonWrap" class="pcb-ed-io-reason hidden">
              <label id="pcbEdExportReasonLbl" for="pcbEdExportReason"></label>
              <input id="pcbEdExportReason" class="pcb-ed-io-reason-in" type="text" maxlength="300" />
            </div>
            <div id="pcbEdExportEasyedaNote" class="pcb-ed-io-note hidden"></div>
            <div class="pcb-ed-io-row">
              <label class="pcb-ed-ctrl">
                <span id="pcbEdExportVerLbl"></span>
                <select id="pcbEdExportVer">
                  <option value="kicad8"></option>
                  <option value="kicad7"></option>
                </select>
              </label>
              <button id="pcbEdExportRefreshDrc" class="pcb-ed-btn pcb-ed-btn-xs" type="button"></button>
            </div>
            <div class="pcb-ed-io-actions">
              <button id="pcbEdExpZip" class="pcb-ed-btn pcb-ed-btn-primary" type="button"></button>
              <div class="pcb-ed-io-grid">
                <button id="pcbEdExpKicadPcb" class="pcb-ed-btn pcb-ed-btn-xs" type="button" translate="no"></button>
                <button id="pcbEdExpKicadSch" class="pcb-ed-btn pcb-ed-btn-xs" type="button" translate="no"></button>
                <button id="pcbEdExpKicadSym" class="pcb-ed-btn pcb-ed-btn-xs" type="button" translate="no"></button>
                <button id="pcbEdExpKicadMod" class="pcb-ed-btn pcb-ed-btn-xs" type="button" translate="no"></button>
                <button id="pcbEdExpCpl" class="pcb-ed-btn pcb-ed-btn-xs" type="button" translate="no"></button>
                <button id="pcbEdExpBom" class="pcb-ed-btn pcb-ed-btn-xs" type="button" translate="no"></button>
                <button id="pcbEdExpIpc356" class="pcb-ed-btn pcb-ed-btn-xs" type="button" translate="no"></button>
              </div>
            </div>
            <div id="pcbEdExportStatus" class="pcb-ed-io-status"></div>
          </div>
        </div>
        <div id="pcbEdIoReportModal" class="pcb-ed-help hidden" role="dialog" aria-modal="false">
          <div class="pcb-ed-help-card pcb-ed-io-card">
            <div class="pcb-ed-help-head">
              <strong id="pcbEdIoReportTitle"></strong>
              <button id="pcbEdIoReportClose" class="pcb-ed-btn pcb-ed-btn-xs" type="button"></button>
            </div>
            <div id="pcbEdIoReportBody" class="pcb-ed-io-report-body"></div>
          </div>
        </div>
      </div>

      <aside class="pcb-ed-right">
        <section class="pcb-ed-pane">
          <div class="pcb-ed-pane-head">
            <span id="pcbEdLayersTitle"></span>
            <div class="pcb-ed-pane-actions">
              <button id="pcbEdLayersAllBtn" class="pcb-ed-btn pcb-ed-btn-xs" type="button"></button>
              <button id="pcbEdLayersActBtn" class="pcb-ed-btn pcb-ed-btn-xs" type="button"></button>
            </div>
          </div>
          <div id="pcbEdLayersBody" class="pcb-ed-pane-body"></div>
        </section>

        <section class="pcb-ed-pane">
          <div class="pcb-ed-pane-head">
            <span id="pcbEdInspTitle"></span>
          </div>
          <div id="pcbEdInspBody" class="pcb-ed-pane-body"></div>
        </section>
      </aside>

      <aside id="pcbEdSim" class="pcb-sim hidden"></aside>

      <section id="pcbEdDrcDrawer" class="pcb-ed-drc-drawer hidden" aria-label="DRC / ERC">
        <div class="pcb-drc-head">
          <strong id="pcbDrcTitle"></strong>
          <div class="pcb-drc-tabs" role="tablist">
            <button type="button" class="pcb-ed-btn pcb-ed-btn-xs active" data-drc-tab="drc" role="tab" aria-selected="true"></button>
            <button type="button" class="pcb-ed-btn pcb-ed-btn-xs" data-drc-tab="erc" role="tab" aria-selected="false"></button>
            <button type="button" class="pcb-ed-btn pcb-ed-btn-xs" data-drc-tab="rules" role="tab" aria-selected="false"></button>
            <button type="button" class="pcb-ed-btn pcb-ed-btn-xs" data-drc-tab="waivers" role="tab" aria-selected="false"></button>
          </div>
          <span id="pcbDrcSummary" class="pcb-drc-summary"></span>
          <span class="pcb-ed-top-spacer"></span>
          <select id="pcbDrcFilterSel" class="pcb-drc-filter">
            <option value="active"></option>
            <option value="all"></option>
            <option value="error"></option>
            <option value="warning"></option>
            <option value="waived"></option>
          </select>
          <button id="pcbDrcRunBtn" type="button" class="pcb-ed-btn pcb-ed-btn-xs active"></button>
          <button id="pcbDrcMarkersBtn" type="button" class="pcb-ed-btn pcb-ed-btn-xs active"></button>
          <button id="pcbDrcCloseBtn" type="button" class="pcb-ed-btn pcb-ed-btn-xs"></button>
        </div>
        <div id="pcbDrcBody" class="pcb-drc-body"></div>
      </section>
    </div>

    <div class="pcb-ed-statusbar" id="pcbEdStatusbar">
      <span class="pcb-ed-st-item" translate="no">
        <span class="pcb-ed-st-lbl">X</span>
        <span id="pcbStX" class="pcb-ed-st-coord">0.00</span>
      </span>
      <span class="pcb-ed-st-item" translate="no">
        <span class="pcb-ed-st-lbl">Y</span>
        <span id="pcbStY" class="pcb-ed-st-coord">0.00</span>
      </span>
      <span class="pcb-ed-st-item" translate="no">
        <span class="pcb-ed-st-lbl">dX</span>
        <span id="pcbStDx" class="pcb-ed-st-coord">0.00</span>
      </span>
      <span class="pcb-ed-st-item" translate="no">
        <span class="pcb-ed-st-lbl">dY</span>
        <span id="pcbStDy" class="pcb-ed-st-coord">0.00</span>
      </span>
      <span class="pcb-ed-st-sep"></span>
      <button id="pcbStUnitBtn" class="pcb-ed-btn pcb-ed-btn-xs" type="button" translate="no">mm</button>
      <span class="pcb-ed-st-item">
        <button id="pcbStGridBtn" class="pcb-ed-btn pcb-ed-btn-xs active" type="button"></button>
        <select id="pcbStGridSel"></select>
      </span>
      <button id="pcbStSnapBtn" class="pcb-ed-btn pcb-ed-btn-xs active" type="button"></button>
      <span class="pcb-ed-st-sep"></span>
      <span class="pcb-ed-st-item">
        <span id="pcbStLayerLbl" class="pcb-ed-st-lbl"></span>
        <span id="pcbStLayerDot" class="pcb-ed-st-dot"></span>
        <strong id="pcbStLayerVal" translate="no">F.Cu</strong>
      </span>
      <span class="pcb-ed-st-sep"></span>
      <span class="pcb-ed-st-item">
        <span id="pcbStTrackLbl" class="pcb-ed-st-lbl"></span>
        <span id="pcbStTrackVal" translate="no">0.25 mm</span>
      </span>
      <span class="pcb-ed-st-item">
        <span id="pcbStViaLbl" class="pcb-ed-st-lbl"></span>
        <span id="pcbStViaVal" translate="no">0.60 / 0.30 mm</span>
      </span>
    </div>
  `;
}

export class PcbEditorPanels {
  constructor(host, view, actions = {}) {
    this.host = host;
    this.view = view;
    this.actions = actions;
    this.$ = (id) => host.querySelector(`#${id}`);
    this._bindControls();
    this.refreshTexts();
  }

  _bindControls() {
    this.$("pcbEdExampleSel")?.addEventListener("change", (e) => {
      this.actions.onSelectExample?.(e.target.value);
    });
    this.$("pcbEdNetSel")?.addEventListener("change", (e) => {
      this.view.setHighlightedNet(e.target.value || null);
    });
    this.$("pcbEdClearNetBtn")?.addEventListener("click", () => {
      this.view.setHighlightedNet(null);
    });
    this.$("pcbEdNetOverlayClose")?.addEventListener("click", () => {
      this.view.setHighlightedNet(null);
    });

    this.$("pcbEdZoomInBtn")?.addEventListener("click", () => this.view.zoomBy(1.28));
    this.$("pcbEdZoomOutBtn")?.addEventListener("click", () => this.view.zoomBy(1 / 1.28));
    this.$("pcbEdFitBtn")?.addEventListener("click", () => this.view.fitToBoard());
    this.$("pcbEdHelpBtn")?.addEventListener("click", () => this.toggleHelp());
    this.$("pcbEdHelpClose")?.addEventListener("click", () => this.toggleHelp(false));
    this.$("pcbEdHelpModal")?.addEventListener("click", (e) => {
      if (e.target === this.$("pcbEdHelpModal")) this.toggleHelp(false);
    });

    this.host.querySelectorAll(".pcb-ed-tool[data-tool]").forEach((btn) => {
      btn.addEventListener("click", () => {
        this.view.setTool(btn.dataset.tool);
        this.view.canvas.focus({ preventScroll: true }); // shortcuts work right away
      });
    });
    this.host.querySelectorAll(".pcb-ed-tool[data-do]").forEach((btn) => {
      btn.addEventListener("click", () => {
        this.view.canvas.focus({ preventScroll: true });
        this.actions.onAction?.(btn.dataset.do);
      });
    });
    this.host.querySelectorAll("#pcbEdRouteBar [data-rt]").forEach((btn) => {
      btn.addEventListener("click", () => {
        this.view.canvas.focus({ preventScroll: true });
        this.actions.onRouteCmd?.(btn.dataset.rt);
      });
    });
    const tuneIn = this.$("pcbRtTuneTarget");
    tuneIn?.addEventListener("keydown", (e) => {
      e.stopPropagation();
      if (e.key === "Escape") this.view.canvas.focus({ preventScroll: true });
    });
    tuneIn?.addEventListener("change", (e) => {
      const raw = e.target.value.trim();
      this.actions.onTuneTarget?.(raw === "" ? null : Number(raw));
    });
    for (const [id, name] of [
      ["pcbEdUndoBtn", "undo"],
      ["pcbEdRedoBtn", "redo"],
      ["pcbEdFillZonesBtn", "fillZones"],
      ["pcbEdSaveBtn", "save"],
      ["pcbEdOpenBtn", "open"],
      ["pcbEdPreviewBtn", "preview"],
    ]) {
      this.$(id)?.addEventListener("click", () => this.actions.onAction?.(name));
    }
    this.$("pcbEdOpenInput")?.addEventListener("change", (e) => {
      const file = e.target.files?.[0];
      if (file) this.actions.onOpenFile?.(file);
      e.target.value = ""; // the same file can be opened again
    });
    this._bindForms();

    this.$("pcbEdLayersAllBtn")?.addEventListener("click", () => this.view.showAllLayers());
    this.$("pcbEdLayersActBtn")?.addEventListener("click", () => this.view.showActiveLayerOnly());

    this.$("pcbStUnitBtn")?.addEventListener("click", () => {
      this.view.setUnit(this.view.unit === "mm" ? "mil" : "mm");
      this.refreshGridOptions();
      this.updateCursor(this.view.getCursorSnapshot());
      this.renderInspector();
    });
    this.$("pcbStGridBtn")?.addEventListener("click", () => {
      this.view.setGridVisible(!this.view.gridVisible);
    });
    this.$("pcbStGridSel")?.addEventListener("change", (e) => {
      this.view.setGridStepMm(Number(e.target.value));
    });
    this.$("pcbStSnapBtn")?.addEventListener("click", () => {
      this.view.setSnapEnabled(!this.view.snapEnabled);
    });
  }

  _bindForms() {
    const text = this.$("pcbEdTextForm");
    const lib = this.$("pcbEdLibForm");
    const zone = this.$("pcbEdZoneForm");
    text.addEventListener("submit", (e) => {
      e.preventDefault();
      const value = this.$("pcbEdTextVal").value.trim();
      if (!value) return;
      const target = this._textTarget;
      this.closeForms();
      this.actions.onText?.(target, {
        text: value, size: Number(this.$("pcbEdTextSize").value), layer: this.$("pcbEdTextLayer").value,
      });
    });
    lib.addEventListener("submit", (e) => {
      e.preventDefault();
      const ref = this._libPick;
      if (!ref) return;
      this.closeForms();
      this.actions.onPlace?.(ref, this._library[ref], {
        prefix: this.$("pcbEdLibRef").value.trim(), value: this.$("pcbEdLibVal").value.trim(),
      });
    });
    zone.addEventListener("submit", (e) => {
      e.preventDefault();
      const target = this._zoneTarget;
      if (!target?.poly?.length) return;
      this.closeForms();
      this.actions.onZone?.(target.poly, {
        net: this.$("pcbEdZoneNet").value,
        layer: this.$("pcbEdZoneLayer").value,
        clearance: Number(this.$("pcbEdZoneClr").value),
        min_width: Number(this.$("pcbEdZoneMw").value),
        thermal_gap: Number(this.$("pcbEdZoneGap").value),
        thermal_spoke: Number(this.$("pcbEdZoneSpoke").value),
        priority: Math.round(Number(this.$("pcbEdZonePrio").value) || 0),
      });
    });
    this.$("pcbEdTextCancel").addEventListener("click", () => this.closeForms());
    this.$("pcbEdLibCancel").addEventListener("click", () => this.closeForms());
    this.$("pcbEdZoneCancel").addEventListener("click", () => this.closeForms());
    this.$("pcbEdLibSearch").addEventListener("input", () => this.renderLibrary());
    this.$("pcbEdLibList").addEventListener("click", (e) => {
      const row = e.target.closest("[data-fp]");
      if (row) this.pickFootprint(row.dataset.fp);
    });
    for (const form of [text, lib, zone]) {
      form.addEventListener("keydown", (e) => {
        e.stopPropagation(); // typing never triggers application shortcuts
        if (e.key === "Escape") this.closeForms();
      });
    }
  }

  /** Close open overlay forms; returns true when one was open. */
  closeForms() {
    const open = [this.$("pcbEdTextForm"), this.$("pcbEdLibForm"), this.$("pcbEdZoneForm")]
      .filter((f) => f && !f.classList.contains("hidden"));
    for (const f of open) f.classList.add("hidden");
    if (open.length) (this.focusTarget?.() || this.view.canvas).focus({ preventScroll: true });
    return open.length > 0;
  }

  openZoneForm(target) {
    this.closeForms();
    this._zoneTarget = target;
    const doc = this.view.doc;
    const nets = doc?.nets || [];
    const netOpts = [`<option value="">${esc(pcbT("inspNetNone"))}</option>`];
    let defaultNet = "";
    for (const n of nets) {
      const label = n.name === "0" ? "GND (0)" : n.name;
      netOpts.push(`<option value="${esc(n.name)}">${esc(label)}</option>`);
      if (!defaultNet && /^(0|gnd|agnd|dgnd)$/i.test(n.name)) defaultNet = n.name;
    }
    if (!defaultNet && nets.length) defaultNet = nets[0].name;
    this.$("pcbEdZoneNet").innerHTML = netOpts.join("");
    this.$("pcbEdZoneNet").value = defaultNet;

    const cuLayers = doc?.copperLayers || ["F.Cu", "B.Cu"];
    this.$("pcbEdZoneLayer").innerHTML = cuLayers.map((l) => `<option value="${esc(l)}">${esc(l)}</option>`).join("");
    this.$("pcbEdZoneLayer").value = cuLayers.includes(target.layer) ? target.layer : cuLayers[0];
    this.$("pcbEdZoneClr").value = String(Math.max(0.25, doc?.rules?.minClearanceMm || 0.25));
    this.$("pcbEdZoneMw").value = "0.20";
    this.$("pcbEdZoneGap").value = "0.25";
    this.$("pcbEdZoneSpoke").value = "0.30";
    this.$("pcbEdZonePrio").value = "0";
    this.$("pcbEdZoneForm").classList.remove("hidden");
    this.$("pcbEdZoneNet").focus();
  }

  /** `target` is `{ x, y }` for a new text or `{ item }` to change one. */
  openTextForm(target) {
    this.closeForms();
    this._textTarget = target;
    const active = this.view.activeLayer;
    const layer = target.item?.layer
      || (/SilkS|Fab/.test(active) ? active : active.startsWith("B.") ? "B.SilkS" : "F.SilkS");
    const layers = this.view.doc.availableLayers.filter((l) => EDA_THEME.layers[l].group !== "assist" && l !== "Edge.Cuts");
    this.$("pcbEdTextLayer").innerHTML = layers.map((l) => `<option>${esc(l)}</option>`).join("");
    this.$("pcbEdTextLayer").value = layer;
    this.$("pcbEdTextVal").value = target.item?.text || "";
    this.$("pcbEdTextSize").value = String(target.item?.size || 1);
    this.$("pcbEdTextForm").classList.remove("hidden");
    this.$("pcbEdTextVal").focus();
  }

  openLibrary(library) {
    this.closeForms();
    this._library = library;
    this.$("pcbEdLibSearch").value = "";
    if (library[this._libPick]) this.renderLibrary();
    else this.pickFootprint(Object.keys(library)[0]);
    this.$("pcbEdLibForm").classList.remove("hidden");
    this.$("pcbEdLibSearch").focus();
  }

  renderLibrary() {
    const words = this.$("pcbEdLibSearch").value.toLowerCase().split(" ").filter(Boolean);
    const rows = Object.entries(this._library || {}).filter(([ref, fp]) => {
      const text = `${ref} ${fp.description || ""} ${(fp.tags || []).join(" ")}`.toLowerCase();
      return words.every((w) => text.includes(w));
    });
    this.$("pcbEdLibList").innerHTML = rows.map(([ref, fp]) => `
      <button type="button" role="option" translate="no" data-fp="${esc(ref)}" class="pcb-ed-lib-row${ref === this._libPick ? " active" : ""}" aria-selected="${ref === this._libPick}">
        <b>${esc(ref)}</b><i>${fp.pads.length} pad</i><span>${esc(fp.description || "")}</span>
      </button>`).join("") || `<div class="pcb-ed-insp-hint">${esc(pcbT("libNone"))}</div>`;
  }

  pickFootprint(ref) {
    this._libPick = ref;
    // Only a suggestion: a package name says little about the part that goes into it
    this.$("pcbEdLibRef").value = /^R_/.test(ref) ? "R" : /^SiPM/.test(ref) ? "D" : "U";
    this.renderLibrary();
  }

  /** Readout above the canvas. Without `text` it says what the current tool does. */
  setHud(text) {
    const el = this.$("pcbEdHud");
    const idle = { pan: "hudPan", highlight: "hudHighlight" }[this.view.tool] || "hudSelect";
    el.textContent = text || pcbT(idle);
    el.title = el.textContent;
    el.classList.toggle("idle", !text);
  }

  /** Short notice over the canvas; stays readable where the top bar has no room for it. */
  toast(text) {
    const el = this.$("pcbEdToast");
    el.textContent = text;
    el.classList.remove("hidden");
    clearTimeout(this._toastTimer);
    this._toastTimer = setTimeout(() => el.classList.add("hidden"), 4500);
  }

  hideToast() {
    this.$("pcbEdToast").classList.add("hidden");
  }

  /** Enabled state of undo, redo and the commands that need a selection; unsaved marker. */
  syncActions() {
    const doc = this.view.doc;
    if (!doc) return;
    const none = !this.view.selection.length;
    this.host.querySelectorAll(".pcb-ed-tool[data-do]").forEach((btn) => {
      if (NEEDS_SELECTION.includes(btn.dataset.do)) {
        btn.disabled = none && !(btn.dataset.do === "remove" && this.view.tool === "edge");
      }
    });
    for (const [id, dir, key] of [["pcbEdUndoBtn", "undo", "ttlUndo"], ["pcbEdRedoBtn", "redo", "ttlRedo"]]) {
      const list = doc.commands[`${dir}List`];
      this.$(id).disabled = !list.length;
      this.$(id).title = pcbT(key) + (list.length ? `: ${list[list.length - 1].label}` : "");
    }
    this.$("pcbEdSaveBtn").classList.toggle("active", doc.dirty);
    this.$("pcbEdSaveBtn").title = pcbT(doc.dirty ? "ttlSaveDirty" : "ttlSave");
  }

  toggleHelp(force = null) {
    const modal = this.$("pcbEdHelpModal");
    if (!modal) return;
    const show = force === null ? modal.classList.contains("hidden") : Boolean(force);
    modal.classList.toggle("hidden", !show);
  }

  setTopMessage(msg) {
    const el = this.$("pcbEdTopMsg");
    if (el) {
      el.textContent = msg || "";
      el.title = msg || "";
    }
  }

  syncToolButtons(tool) {
    this.host.querySelectorAll(".pcb-ed-tool[data-tool]").forEach((btn) => {
      const on = btn.dataset.tool === tool;
      btn.classList.toggle("active", on);
      btn.setAttribute("aria-pressed", String(on));
    });
    if (this.$("pcbEdHud").classList.contains("idle")) this.setHud("");
    this.syncActions();
  }

  /** Show and update the compact routing controls bar while Route (`X`), DiffPair (`D`), or Tune (`E`) is active. */
  syncRouteBar(router, diffPair = null, tuneTool = null) {
    const bar = this.$("pcbEdRouteBar");
    if (!bar) return;
    const tool = this.view.tool;
    const isRoute = tool === "route";
    const isDiff = tool === "diffpair";
    const isTune = tool === "tune";
    const on = isRoute || isDiff || isTune;
    bar.classList.toggle("hidden", !on);
    if (!router) return;

    const show = (id, vis) => this.$(id)?.classList.toggle("hidden", !vis);
    const routeOrDiff = isRoute || isDiff;
    show("pcbRtCornerBtn", routeOrDiff);
    show("pcbRtPostureBtn", routeOrDiff);
    show("pcbRtDrcBtn", routeOrDiff);
    show("pcbRtViaBtn", routeOrDiff);
    show("pcbRtBackBtn", routeOrDiff);
    show("pcbRtFinishBtn", routeOrDiff);
    show("pcbRtGapDecBtn", isDiff);
    show("pcbRtGapVal", isDiff);
    show("pcbRtGapIncBtn", isDiff);
    show("pcbRtTuneTargetLbl", isTune);
    show("pcbRtTuneTarget", isTune);
    show("pcbRtTuneAutoBtn", isTune);
    show("pcbRtTuneAmpDecBtn", isTune);
    show("pcbRtTuneAmpIncBtn", isTune);

    const cornerBtn = this.$("pcbRtCornerBtn");
    const postureBtn = this.$("pcbRtPostureBtn");
    const drcBtn = this.$("pcbRtDrcBtn");
    const viaBtn = this.$("pcbRtViaBtn");
    const backBtn = this.$("pcbRtBackBtn");
    const finishBtn = this.$("pcbRtFinishBtn");
    const routingActive = isDiff ? Boolean(diffPair?.isRouting) : Boolean(router.isRouting);

    if (cornerBtn) {
      cornerBtn.textContent = pcbT(router.cornerMode === "arc" ? "routeCornerArc" : "routeCorner45");
      cornerBtn.classList.toggle("active", router.cornerMode === "arc");
      cornerBtn.title = pcbT("hkCorner");
    }
    if (postureBtn) {
      postureBtn.textContent = pcbT("routePosture");
      postureBtn.title = pcbT("hkPosture");
    }
    if (drcBtn) {
      const modeKey =
        router.drcMode === "shove"
          ? "routeDrcShove"
          : router.drcMode === "walk"
            ? "routeDrcWalk"
            : "routeDrcFree";
      drcBtn.textContent = pcbT(modeKey);
      drcBtn.classList.toggle("active", router.drcMode !== "free");
      drcBtn.title = pcbT("ttlRouteDrc");
    }
    if (viaBtn) {
      viaBtn.textContent = pcbT("routeViaBtn");
      viaBtn.title = pcbT("hkVia");
    }
    if (backBtn) {
      backBtn.textContent = pcbT("routeBackBtn");
      backBtn.title = pcbT("hkStepBack");
      backBtn.disabled = !routingActive;
    }
    if (finishBtn) {
      finishBtn.textContent = pcbT("routeFinishBtn");
      finishBtn.disabled = !routingActive;
    }

    if (isDiff && diffPair) {
      const gVal = this.$("pcbRtGapVal");
      if (gVal) gVal.textContent = fmtLen(diffPair.currentGapMm(), this.view.unit, 2);
    }

    if (isTune && tuneTool) {
      const lbl = this.$("pcbRtTuneTargetLbl");
      if (lbl) lbl.textContent = pcbT("tuneTargetLbl");
      const autoBtn = this.$("pcbRtTuneAutoBtn");
      if (autoBtn) {
        autoBtn.textContent = pcbT("tuneAutoBtn");
        autoBtn.classList.toggle("active", tuneTool.targetLengthMm === null);
      }
      const inp = this.$("pcbRtTuneTarget");
      if (inp && document.activeElement !== inp) {
        inp.placeholder = pcbT("tuneAutoTarget");
        inp.value = tuneTool.targetLengthMm !== null ? String(tuneTool.targetLengthMm) : "";
      }
    }

    // Mirror active net-class trace & via size into status bar while routing
    if (isRoute && this.view.doc) {
      const unit = this.view.unit;
      const tVal = this.$("pcbStTrackVal");
      const vVal = this.$("pcbStViaVal");
      const w = router.currentWidthMm();
      const rules = router.active?.rules || this.view.doc.rulesForNet(router.hoverSnap?.net || "");
      if (tVal) tVal.textContent = fmtLen(w, unit, 2);
      if (vVal && rules) {
        vVal.textContent = `${fmtCoord(rules.viaDiaMm, unit)}/${fmtCoord(rules.viaDrillMm, unit)} ${unit}`;
      }
    } else {
      this.updateStatusBar();
    }
  }

  refreshTexts() {
    const set = (id, key) => {
      const el = this.$(id);
      if (el) el.textContent = pcbT(key);
    };
    const setTitle = (id, key) => {
      const el = this.$(id);
      if (el) el.title = pcbT(key);
    };

    set("pcbEdTitle", "editorTitle");
    set("pcbEdLblExample", "lblExample");
    set("pcbEdLblNet", "lblNetFilter");
    set("pcbEdClearNetBtn", "btnClearNet");
    set("pcbEdImportBtn", "btnImport");
    setTitle("pcbEdImportBtn", "ttlImport");
    set("pcbEdFabZipBtn", "btnFabZip");
    setTitle("pcbEdFabZipBtn", "ttlFabZip");
    set("pcbEdExportBtn", "btnExport");
    setTitle("pcbEdExportBtn", "ttlExport");
    set("pcbEdExportTitle", "ioExportTitle");
    set("pcbEdExportClose", "helpClose");
    set("pcbEdExportVerLbl", "ioExportVerLbl");
    set("pcbEdExportForceLbl", "ioForceDrcLbl");
    set("pcbEdExportReasonLbl", "ioOverrideReasonLbl");
    const reasonIn = this.$("pcbEdExportReason");
    if (reasonIn) reasonIn.placeholder = pcbT("ioOverrideReasonPh");
    set("pcbEdExportRefreshDrc", "ioRefreshDrc");
    set("pcbEdExpZip", "ioBtnZip");
    set("pcbEdExpKicadPcb", "ioBtnKicadPcb");
    set("pcbEdExpKicadSch", "ioBtnKicadSch");
    set("pcbEdExpKicadSym", "ioBtnKicadSym");
    set("pcbEdExpKicadMod", "ioBtnKicadMod");
    set("pcbEdExpCpl", "ioBtnCpl");
    set("pcbEdExpBom", "ioBtnBom");
    set("pcbEdExpIpc356", "ioBtnIpc356");
    set("pcbEdIoReportTitle", "ioReportTitle");
    set("pcbEdIoReportClose", "helpClose");
    const verSel = this.$("pcbEdExportVer");
    if (verSel && verSel.options.length >= 2) {
      verSel.options[0].textContent = pcbT("ioExportVerV8");
      verSel.options[1].textContent = pcbT("ioExportVerV7");
    }
    set("pcbEdFitBtn", "btnFit");
    setTitle("pcbEdZoomInBtn", "btnZoomIn");
    setTitle("pcbEdZoomOutBtn", "btnZoomOut");
    setTitle("pcbEdFitBtn", "ttlFit");
    setTitle("pcbEdHelpBtn", "ttlHelp");

    const exSel = this.$("pcbEdExampleSel");
    if (exSel && exSel.options.length >= 4) {
      exSel.options[0].textContent = pcbT("exTia2L");
      exSel.options[1].textContent = pcbT("exTia4L");
      exSel.options[2].textContent = pcbT("exComparator");
      exSel.options[3].textContent = pcbT("exEmpty");
    }

    for (const [id, , key] of [...TOOLS, ...ACTIONS]) {
      setTitle(id, key);
      this.$(id).setAttribute("aria-label", pcbT(key));
    }
    set("pcbEdOpenBtn", "btnOpen");
    set("pcbEdSaveBtn", "btnSave");
    set("pcbEdFillZonesBtn", "btnFillZones");
    setTitle("pcbEdFillZonesBtn", "ttlFillZones");
    setTitle("pcbEdOpenBtn", "ttlOpen");
    set("pcbEdSimBtn", "simBtn");
    setTitle("pcbEdSimBtn", "simTtl");
    set("pcbEdPreviewBtn", "btnPreview");
    setTitle("pcbEdPreviewBtn", "ttlPreview");
    set("pcbEdTextTitle", "formTextTitle");
    set("pcbEdTextLbl", "inspTextContent");
    set("pcbEdTextSizeLbl", "formTextSize");
    set("pcbEdTextLayerLbl", "inspLayer");
    set("pcbEdTextCancel", "btnCancel");
    set("pcbEdTextOk", "btnOk");
    set("pcbEdLibTitle", "formLibTitle");
    this.$("pcbEdLibSearch").placeholder = pcbT("libSearch");
    set("pcbEdLibRefLbl", "libRef");
    set("pcbEdLibValLbl", "inspValue");
    set("pcbEdLibCancel", "btnCancel");
    set("pcbEdLibOk", "btnPlace");
    set("pcbEdZoneTitle", "formZoneTitle");
    set("pcbEdZoneNetLbl", "inspNet");
    set("pcbEdZoneLayerLbl", "inspLayer");
    set("pcbEdZoneClrLbl", "inspClearance");
    set("pcbEdZoneMwLbl", "inspMinWidth");
    set("pcbEdZoneGapLbl", "inspThermalGap");
    set("pcbEdZoneSpokeLbl", "inspThermalSpoke");
    set("pcbEdZonePrioLbl", "inspPriority");
    set("pcbEdZoneCancel", "btnCancel");
    set("pcbEdZoneOk", "formZoneCreate");

    set("pcbEdLayersTitle", "paneLayers");
    set("pcbEdInspTitle", "paneInspector");
    set("pcbEdLayersAllBtn", "btnLayersAll");
    set("pcbEdLayersActBtn", "btnLayersActive");
    setTitle("pcbEdLayersAllBtn", "ttlLayersAll");
    setTitle("pcbEdLayersActBtn", "ttlLayersActive");

    set("pcbStLayerLbl", "stLayer");
    set("pcbStTrackLbl", "stTrack");
    set("pcbStViaLbl", "stVia");
    setTitle("pcbStUnitBtn", "stUnitTitle");
    setTitle("pcbStGridBtn", "stGridTitle");
    setTitle("pcbStSnapBtn", "stSnapTitle");
    setTitle("pcbEdNetOverlayClose", "netBadgeClear");

    set("pcbEdHelpTitle", this._help?.title || "helpTitle");
    set("pcbEdHelpClose", "helpClose");
    this.renderHelpList();

    this.refreshGridOptions();
    this.renderNetSelector();
    this.renderLayerManager();
    this.renderInspector();
    this.updateStatusBar();
    this.updateHighlightBanner();
    this.syncActions();
  }

  /** Shortcut list of another view (`{ title, rows }`), or null for the one of the board. */
  setHelp(help) {
    this._help = help;
    this.$("pcbEdHelpTitle").textContent = pcbT(help?.title || "helpTitle");
    this.renderHelpList();
  }

  renderHelpList() {
    const list = this.$("pcbEdHelpList");
    if (!list) return;
    const rows = this._help?.rows || [
      ["S", "hkSelect"],
      ["P", "hkPan"],
      ["H", "hkHighlight"],
      ["X", "hkRoute"],
      ["D", "hkDiffPair"],
      ["E", "hkTune"],
      ["Z", "hkZone"],
      ["B", "hkFillZones"],
      ["V", "hkVia"],
      ["/", "hkPosture"],
      ["C", "hkCorner"],
      ["Backspace", "hkStepBack"],
      ["A", "hkParts"],
      ["M", "hkMove"],
      ["G", "hkDrag"],
      ["R", "hkRotate"],
      ["F", "hkFlip"],
      ["L", "hkLock"],
      ["Del", "hkDelete"],
      ["U", "hkExpand"],
      ["T", "hkText"],
      ["Ctrl+M", "hkMeasure"],
      ["Ctrl+Z / Y", "hkUndo"],
      ["Ctrl+C / V", "hkCopy"],
      ["Ctrl+D", "hkDuplicate"],
      ["Ctrl+A", "hkAll"],
      ["Ctrl+S / O", "hkFile"],
      ["Ctrl+Click", "hkMulti"],
      ["Home", "hkFit"],
      ["+ / −", "hkLayer"],
      ["Space", "hkRelZero"],
      ["Alt+3", "hkPreview"],
      ["2 / 3 / F", "hkPreviewKeys"],
      ["Esc", "hkEsc"],
      ["?", "hkHelp"],
    ];
    list.innerHTML = rows
      .map(([k, msgKey]) => `<kbd translate="no">${esc(k)}</kbd><span>${esc(pcbT(msgKey))}</span>`)
      .join("");
  }

  refreshGridOptions() {
    const sel = this.$("pcbStGridSel");
    if (!sel) return;
    const cur = this.view.gridStepMm;
    const unit = this.view.unit;
    sel.innerHTML = GRID_STEPS_MM.map((step) => {
      const label = unit === "mil" ? `${(step * MM_TO_MIL).toFixed(1)} mil` : `${step} mm`;
      const selected = Math.abs(step - cur) < 1e-6 ? " selected" : "";
      return `<option value="${step}"${selected}>${esc(label)}</option>`;
    }).join("");
  }

  renderNetSelector() {
    const sel = this.$("pcbEdNetSel");
    if (!sel) return;
    const nets = this.view.doc?.nets || [];
    const cur = this.view.highlightedNet || "";
    const opts = [`<option value="">${esc(pcbT("optNoNetHighlight"))}</option>`];
    for (const n of nets) {
      const label = n.name === "0" ? "GND (0)" : n.name;
      const selected = cur === n.name ? " selected" : "";
      opts.push(`<option value="${esc(n.name)}"${selected} translate="no">${esc(label)}</option>`);
    }
    sel.innerHTML = opts.join("");
  }

  updateHighlightBanner() {
    const net = this.view.highlightedNet;
    const overlay = this.$("pcbEdNetOverlay");
    const txt = this.$("pcbEdNetOverlayText");
    const clrBtn = this.$("pcbEdClearNetBtn");
    const sel = this.$("pcbEdNetSel");
    if (sel) sel.value = net || "";
    if (clrBtn) clrBtn.style.display = net ? "" : "none";
    if (overlay && txt) {
      if (net) {
        const shown = net === "0" ? "GND (0)" : net;
        txt.textContent = `${pcbT("netBadgePrefix")} ${shown}`;
        overlay.classList.remove("hidden");
      } else {
        overlay.classList.add("hidden");
      }
    }
    this.renderInspector();
  }

  renderLayerManager() {
    const body = this.$("pcbEdLayersBody");
    if (!body) return;
    const doc = this.view.doc;
    const layerNames = doc?.availableLayers || Object.keys(EDA_THEME.layers);
    const groups = [
      { id: "copper", label: pcbT("grpCopper") },
      { id: "tech", label: pcbT("grpTech") },
      { id: "assist", label: pcbT("grpAssist") },
    ];

    let html = "";
    for (const grp of groups) {
      const items = layerNames.filter((n) => EDA_THEME.layers[n]?.group === grp.id);
      if (!items.length) continue;
      html += `<div class="pcb-ed-layer-grp">${esc(grp.label)}</div>`;
      for (const name of items) {
        const meta = EDA_THEME.layers[name];
        const st = this.view.layers[name] || { visible: true, opacity: 1 };
        const isAct = this.view.activeLayer === name;
        const canAct = grp.id !== "assist"; // the ratsnest is a guide, not a layer to work on
        const pct = Math.round(st.opacity * 100);
        const displayName = name === "Ratsnest" ? pcbT("layerRatsnest") : name;
        const trAttr = name === "Ratsnest" ? "" : ' translate="no"';
        html += `
          <div class="pcb-ed-layer-row${isAct ? " active" : ""}${st.visible ? "" : " hidden-layer"}" data-layer="${esc(name)}">
            ${canAct ? `<button type="button" class="pcb-ed-layer-act" data-act="${esc(name)}" title="${esc(pcbT("ttlActiveLayer"))}" aria-label="${esc(pcbT("ttlActiveLayer"))}: ${esc(name)}" translate="no">${isAct ? "▶" : "·"}</button>` : "<span></span>"}
            <span class="pcb-ed-layer-swatch" style="background:${meta.color}"></span>
            <input type="checkbox" class="pcb-ed-layer-vis" data-vis="${esc(name)}"${st.visible ? " checked" : ""} title="${esc(pcbT("ttlLayerVis"))}" aria-label="${esc(displayName)}" />
            <span class="pcb-ed-layer-name"${canAct ? ` data-pick="${esc(name)}"` : ""}${trAttr} title="${esc(displayName)}">${esc(displayName)}</span>
            <input type="range" class="pcb-ed-layer-op" data-op="${esc(name)}" min="10" max="100" step="5" value="${pct}" title="${esc(pcbT("ttlLayerOpacity"))}: ${pct}%" />
          </div>
        `;
      }
    }
    body.innerHTML = html;

    body.querySelectorAll("[data-act], [data-pick]").forEach((el) => {
      el.addEventListener("click", () => {
        const l = el.dataset.act || el.dataset.pick;
        if (l) this.view.setActiveLayer(l);
      });
    });
    body.querySelectorAll(".pcb-ed-layer-vis").forEach((chk) => {
      chk.addEventListener("change", () => {
        this.view.setLayerState(chk.dataset.vis, { visible: chk.checked });
      });
    });
    body.querySelectorAll(".pcb-ed-layer-op").forEach((rng) => {
      rng.addEventListener("input", () => {
        const val = Number(rng.value) / 100;
        this.view.setLayerState(rng.dataset.op, { opacity: val });
      });
    });
  }

  /** Update the existing rows in place: rebuilding them would end a slider drag or drop focus. */
  syncLayerManager() {
    this.$("pcbEdLayersBody")?.querySelectorAll(".pcb-ed-layer-row").forEach((rowEl) => {
      const name = rowEl.dataset.layer;
      const st = this.view.layers[name];
      if (!st) return;
      const isAct = this.view.activeLayer === name;
      rowEl.classList.toggle("active", isAct);
      rowEl.classList.toggle("hidden-layer", !st.visible);
      const act = rowEl.querySelector(".pcb-ed-layer-act");
      if (act) act.textContent = isAct ? "▶" : "·";
      rowEl.querySelector(".pcb-ed-layer-vis").checked = st.visible;
      const rng = rowEl.querySelector(".pcb-ed-layer-op");
      const pct = Math.round(st.opacity * 100);
      if (Number(rng.value) !== pct) rng.value = String(pct);
      rng.title = `${pcbT("ttlLayerOpacity")}: ${pct}%`;
    });
  }

  updateCursor(snap) {
    const u = this.view.unit;
    const set = (id, v) => {
      const el = this.$(id);
      if (el) el.textContent = fmtCoord(v, u);
    };
    set("pcbStX", snap.x);
    set("pcbStY", snap.y);
    set("pcbStDx", snap.dx);
    set("pcbStDy", snap.dy);
  }

  updateStatusBar() {
    const unit = this.view.unit;
    const uBtn = this.$("pcbStUnitBtn");
    if (uBtn) uBtn.textContent = unit;

    const gBtn = this.$("pcbStGridBtn");
    if (gBtn) {
      gBtn.textContent = pcbT("stGrid");
      gBtn.classList.toggle("active", this.view.gridVisible);
    }

    const sBtn = this.$("pcbStSnapBtn");
    if (sBtn) {
      sBtn.textContent = `${pcbT("stSnap")}: ${pcbT(this.view.snapEnabled ? "stSnapOn" : "stSnapOff")}`;
      sBtn.classList.toggle("active", this.view.snapEnabled);
    }

    const lVal = this.$("pcbStLayerVal");
    const lDot = this.$("pcbStLayerDot");
    const act = this.view.activeLayer;
    if (lVal) lVal.textContent = act;
    if (lDot) lDot.style.background = EDA_THEME.layers[act]?.color || "#94a3b8";

    const rules = this.view.doc?.rules;
    const tVal = this.$("pcbStTrackVal");
    const vVal = this.$("pcbStViaVal");
    if (tVal && rules) tVal.textContent = fmtLen(rules.defaultTraceWidthMm, unit, 2);
    if (vVal && rules) {
      vVal.textContent = `${fmtCoord(rules.defaultViaDiaMm, unit)}/${fmtCoord(rules.defaultViaDrillMm, unit)} ${unit}`;
    }
  }

  renderInspector() {
    const body = this.$("pcbEdInspBody");
    if (!body) return;
    const doc = this.view.doc;
    if (!doc) {
      body.innerHTML = `<div class="pcb-ed-insp-hint">${esc(pcbT("msgLoading"))}</div>`;
      return;
    }
    const unit = this.view.unit;
    const sel = this.view.selected;
    const row = (kKey, val, wrap = false, tone = "") =>
      `<span class="pcb-ed-insp-k">${esc(pcbT(kKey))}</span><span class="pcb-ed-insp-v${wrap ? " wrap" : ""}${tone ? ` ${tone}` : ""}" title="${esc(val)}">${esc(val)}</span>`;
    const { shorts, dangling } = copperIssues(doc);
    const shortRows = (uid) => shorts.filter((s) => s.uids.includes(uid))
      .map((s) => row("inspShort", s.labels.join(" ↔ "), true, "bad")).join("");

    const link = (kKey, url) => (/^https?:\/\/\S+$/i.test(url || "")
      ? `<span class="pcb-ed-insp-k">${esc(pcbT(kKey))}</span><a class="pcb-ed-insp-v" href="${esc(url)}" target="_blank" rel="noopener noreferrer" title="${esc(url)}">${esc(url.replace(/^https?:\/\//i, ""))}</a>`
      : row(kKey, url || pcbT("inspNotInSource")));

    // Editable row
    const edit = (kKey, field, val, { type = "text", step = 0.1, off = false } = {}) =>
      `<label class="pcb-ed-insp-k" for="pcbInsp_${field}">${esc(pcbT(kKey))}</label>`
      + `<input id="pcbInsp_${field}" class="pcb-ed-insp-in" data-field="${field}" type="${type}"${type === "number" ? ` step="${step}"` : ' maxlength="200"'} value="${esc(val)}"${off ? " disabled" : ""} />`;
    const len = (mm) => (unit === "mil" ? (mm * MM_TO_MIL).toFixed(1) : String(Math.round(mm * 1e4) / 1e4));

    if (this.view.selection.length > 1) {
      const count = {};
      for (const e of this.view.selection) count[e.entityType] = (count[e.entityType] || 0) + 1;
      const titles = {
        part: "inspPartTitle", pad: "inspPadTitle", track: "inspTrackTitle",
        via: "inspViaTitle", zone: "inspZoneTitle", text: "inspTextTitle",
      };
      body.innerHTML = `
        <div class="pcb-ed-insp-title">
          <strong>${esc(pcbT("inspMultiTitle"))}</strong>
          <span class="pcb-ed-insp-badge" translate="no">${this.view.selection.length}</span>
        </div>
        <div class="pcb-ed-insp-grid">${Object.entries(count).map(([t, n]) => row(titles[t], String(n))).join("")}</div>
        <div class="pcb-ed-layer-grp" style="margin-top:8px;">${esc(pcbT("inspAlign"))}</div>
        <div class="pcb-ed-align">${ALIGN_MODES.map((m) => `<button type="button" class="pcb-ed-btn pcb-ed-btn-xs" data-align="${m}">${esc(pcbT(`align_${m}`))}</button>`).join("")}</div>
      `;
      body.querySelectorAll("[data-align]").forEach((btn) => {
        btn.addEventListener("click", () => this.actions.onAlign?.(btn.dataset.align));
      });
      return;
    }

    if (!sel) {
      const b = doc.bounds;
      const thick = doc.raw?.board?.thickness_mm ?? 1.6;
      const finish = doc.raw?.board?.stackup?.surface_finish || pcbT("inspNotInSource");
      const netChips = doc.nets.slice(0, 24).map((n) => {
        const active = this.view.highlightedNet === n.name ? " active" : "";
        const lbl = n.name === "0" ? "GND (0)" : n.name;
        return `<button type="button" class="pcb-ed-net-chip${active}" data-net-chip="${esc(n.name)}" translate="no">${esc(lbl)}</button>`;
      }).join("");
      body.innerHTML = `
        <div class="pcb-ed-insp-title">
          <strong>${esc(pcbT("inspBoardTitle"))}</strong>
          <span class="pcb-ed-insp-badge" translate="no">${doc.copperLayers.length} Cu</span>
        </div>
        <div class="pcb-ed-insp-grid">
          ${row("inspName", doc.name, true)}
          ${row("inspSize", `${fmtCoord(b.width, unit)} × ${fmtCoord(b.height, unit)} ${unit}`)}
          ${row("inspThickness", fmtLen(thick, unit, 2))}
          ${row("inspFinish", finish)}
          ${row("inspCounts", pcbT("inspCountsVal", {
            parts: doc.parts.length,
            pads: doc.pads.length,
            tracks: doc.tracks.length,
            vias: doc.vias.length,
            nets: doc.nets.length,
          }), true)}
          ${shorts.length ? row("inspShorts", String(shorts.length), false, "bad") : ""}
          ${dangling.length ? row("inspDangling", String(dangling.length), false, "warn") : ""}
        </div>
        ${netChips ? `<div class="pcb-ed-layer-grp" style="margin-top:8px;">${esc(pcbT("inspNetsTitle"))}</div><div class="pcb-ed-net-chips">${netChips}</div>` : ""}
        <div class="pcb-ed-insp-hint">${esc(pcbT("inspNoSelection"))}</div>
      `;
      this._bindInspectorNetButtons(body);
      return;
    }

    const netActionBtn = (net) => {
      if (!net) return "";
      const isHl = this.view.highlightedNet === net;
      return `<div class="pcb-ed-insp-actions">
        <button type="button" class="pcb-ed-btn pcb-ed-btn-xs${isHl ? " active" : ""}" data-net-toggle="${esc(net)}">
          ${esc(pcbT(isHl ? "btnUnhighlightNet" : "btnHighlightNet"))}: ${esc(net === "0" ? "GND" : net)}
        </button>
      </div>`;
    };

    if (sel.entityType === "part") {
      const partNets = [...new Set(sel.pads.map((p) => p.net).filter(Boolean))];
      const chips = partNets.map((n) => {
        const active = this.view.highlightedNet === n ? " active" : "";
        return `<button type="button" class="pcb-ed-net-chip${active}" data-net-chip="${esc(n)}" translate="no">${esc(n === "0" ? "GND" : n)}</button>`;
      }).join("");
      body.innerHTML = `
        <div class="pcb-ed-insp-title">
          <strong>${esc(pcbT("inspPartTitle"))}</strong>
          <span class="pcb-ed-insp-badge" translate="no">${esc(sel.refdes)}</span>
        </div>
        <div class="pcb-ed-insp-grid">
          ${row("inspId", sel.id)}
          ${edit("inspRefdes", "refdes", sel.refdes)}
          ${edit("inspValue", "value", sel.value)}
          ${row("inspMpn", sel.mpn || pcbT("inspNotInSource"))}
          ${row("inspFootprint", sel.footprintRef || pcbT("inspNotInSource"), true)}
          ${link("inspDatasheet", sel.datasheet)}
          ${edit("inspX", "x", len(sel.x), { type: "number", off: sel.locked })}
          ${edit("inspY", "y", len(sel.y), { type: "number", off: sel.locked })}
          ${edit("inspRotDeg", "rot", sel.rot, { type: "number", step: 15, off: sel.locked })}
          ${row("inspSide", pcbT(sel.side === "bottom" ? "inspSideBottom" : "inspSideTop"))}
          ${row("inspLocked", pcbT(sel.locked ? "inspYes" : "inspNo"))}
          ${row("inspPads", String(sel.pads.length))}
        </div>
        ${chips ? `<div class="pcb-ed-layer-grp" style="margin-top:8px;">${esc(pcbT("inspNetsTitle"))}</div><div class="pcb-ed-net-chips">${chips}</div>` : ""}
      `;
      this._bindInspectorNetButtons(body);
      this._bindInspectorFields(body, sel);
      return;
    }

    if (sel.entityType === "pad") {
      body.innerHTML = `
        <div class="pcb-ed-insp-title">
          <strong>${esc(pcbT("inspPadTitle"))}</strong>
          <span class="pcb-ed-insp-badge" translate="no">${esc(sel.refdes)}.${esc(sel.num)}</span>
        </div>
        <div class="pcb-ed-insp-grid">
          ${row("inspRefdes", sel.refdes)}
          ${row("inspPadNum", sel.num)}
          ${row("inspNet", sel.net || pcbT("inspNetNone"))}
          ${row("inspPadKind", sel.kind)}
          ${row("inspPadShape", sel.shape)}
          ${row("inspPos", `${fmtCoord(sel.x, unit)}, ${fmtCoord(sel.y, unit)} ${unit}`)}
          ${row("inspPadSize", `${fmtCoord(sel.w, unit)} × ${fmtCoord(sel.h, unit)} ${unit}`)}
          ${row("inspDrill", sel.drill ? fmtLen(sel.drill, unit, 2) : pcbT("inspNotInSource"))}
          ${row("inspLayers", sel.layers.join(", "), true)}
        </div>
        ${netActionBtn(sel.net)}
      `;
      this._bindInspectorNetButtons(body);
      return;
    }

    if (sel.entityType === "track") {
      body.innerHTML = `
        <div class="pcb-ed-insp-title">
          <strong>${esc(pcbT("inspTrackTitle"))}</strong>
          <span class="pcb-ed-insp-badge" translate="no">${esc(sel.layer)}</span>
        </div>
        <div class="pcb-ed-insp-grid">
          ${row("inspId", sel.id)}
          ${row("inspNet", sel.net || pcbT("inspNetNone"))}
          ${dangling.includes(sel.uid) ? row("inspState", pcbT("inspDanglingVal"), true, "warn") : ""}
          ${shortRows(sel.uid)}
          ${row("inspLayer", sel.layer)}
          ${edit("inspWidth", "width", len(sel.width), { type: "number", step: 0.05 })}
          ${row("inspLength", fmtLen(sel.lengthMm, unit, 2))}
          ${row("inspStart", `${fmtCoord(sel.a[0], unit)}, ${fmtCoord(sel.a[1], unit)} ${unit}`)}
          ${row("inspEnd", `${fmtCoord(sel.b[0], unit)}, ${fmtCoord(sel.b[1], unit)} ${unit}`)}
        </div>
        ${netActionBtn(sel.net)}
      `;
      this._bindInspectorNetButtons(body);
      this._bindInspectorFields(body, sel);
      return;
    }

    if (sel.entityType === "via") {
      body.innerHTML = `
        <div class="pcb-ed-insp-title">
          <strong>${esc(pcbT("inspViaTitle"))}</strong>
          <span class="pcb-ed-insp-badge" translate="no">${esc(sel.from)}→${esc(sel.to)}</span>
        </div>
        <div class="pcb-ed-insp-grid">
          ${row("inspId", sel.id)}
          ${row("inspNet", sel.net || pcbT("inspNetNone"))}
          ${shortRows(sel.uid)}
          ${row("inspPos", `${fmtCoord(sel.x, unit)}, ${fmtCoord(sel.y, unit)} ${unit}`)}
          ${row("inspDia", fmtLen(sel.dia, unit, 2))}
          ${row("inspDrill", fmtLen(sel.drill, unit, 2))}
          ${row("inspSpan", `${sel.from} ↔ ${sel.to}`)}
        </div>
        ${netActionBtn(sel.net)}
      `;
      this._bindInspectorNetButtons(body);
      return;
    }

    if (sel.entityType === "zone") {
      const netOpts = [`<option value="">${esc(pcbT("inspNetNone"))}</option>`];
      for (const n of doc.nets) {
        const lbl = n.name === "0" ? "GND (0)" : n.name;
        netOpts.push(`<option value="${esc(n.name)}"${sel.net === n.name ? " selected" : ""}>${esc(lbl)}</option>`);
      }
      const layerOpts = doc.copperLayers
        .map((l) => `<option value="${esc(l)}"${sel.layer === l ? " selected" : ""}>${esc(l)}</option>`)
        .join("");
      const fillTxt = sel.fill
        ? pcbT("inspZoneFilledVal", { islands: sel.islandCount, area: sel.fillAreaMm2.toFixed(1) })
        : pcbT("inspZoneUnfilled");
      body.innerHTML = `
        <div class="pcb-ed-insp-title">
          <strong>${esc(pcbT("inspZoneTitle"))}</strong>
          <span class="pcb-ed-insp-badge" translate="no">${esc(sel.layer)}</span>
        </div>
        <div class="pcb-ed-insp-grid">
          ${row("inspId", sel.id)}
          <label class="pcb-ed-insp-k" for="pcbInsp_net">${esc(pcbT("inspNet"))}</label>
          <select id="pcbInsp_net" class="pcb-ed-insp-in" data-field="net" translate="no">${netOpts.join("")}</select>
          <label class="pcb-ed-insp-k" for="pcbInsp_layer">${esc(pcbT("inspLayer"))}</label>
          <select id="pcbInsp_layer" class="pcb-ed-insp-in" data-field="layer" translate="no">${layerOpts}</select>
          ${edit("inspClearance", "clearance", len(sel.clearance), { type: "number", step: 0.05 })}
          ${edit("inspMinWidth", "min_width", len(sel.minWidth), { type: "number", step: 0.05 })}
          ${edit("inspThermalGap", "thermal_gap", len(sel.thermalGap), { type: "number", step: 0.05 })}
          ${edit("inspThermalSpoke", "thermal_spoke", len(sel.thermalSpoke), { type: "number", step: 0.05 })}
          ${edit("inspPriority", "priority", String(sel.priority), { type: "number", step: 1 })}
          ${row("inspZoneFill", fillTxt)}
        </div>
        <div class="pcb-ed-insp-actions">
          <button type="button" class="pcb-ed-btn pcb-ed-btn-xs active" data-zone-refill="1">${esc(pcbT("btnRefillZone"))}</button>
          ${sel.net ? `<button type="button" class="pcb-ed-btn pcb-ed-btn-xs${this.view.highlightedNet === sel.net ? " active" : ""}" data-net-toggle="${esc(sel.net)}">${esc(pcbT(this.view.highlightedNet === sel.net ? "btnUnhighlightNet" : "btnHighlightNet"))}: ${esc(sel.net === "0" ? "GND" : sel.net)}</button>` : ""}
        </div>
      `;
      this._bindInspectorNetButtons(body);
      this._bindInspectorFields(body, sel);
      body.querySelector("[data-zone-refill]")?.addEventListener("click", () => {
        this.actions.onAction?.("fillZones");
      });
      return;
    }

    if (sel.entityType === "text") {
      body.innerHTML = `
        <div class="pcb-ed-insp-title">
          <strong>${esc(pcbT("inspTextTitle"))}</strong>
          <span class="pcb-ed-insp-badge" translate="no">${esc(sel.layer)}</span>
        </div>
        <div class="pcb-ed-insp-grid">
          ${row("inspId", sel.id)}
          ${edit("inspTextContent", "text", sel.text)}
          ${row("inspLayer", sel.layer)}
          ${edit("inspX", "x", len(sel.x), { type: "number" })}
          ${edit("inspY", "y", len(sel.y), { type: "number" })}
          ${edit("inspTextSize", "size", len(sel.size), { type: "number" })}
          ${edit("inspRotDeg", "rot", sel.rot, { type: "number", step: 15 })}
        </div>
      `;
      this._bindInspectorFields(body, sel);
    }
  }

  _bindInspectorFields(body, sel) {
    body.querySelectorAll("[data-field]").forEach((inp) => {
      const shown = inp.value;
      inp.addEventListener("change", () => {
        const f = inp.dataset.field;
        const raw = inp.value.trim();
        let v = raw;
        let ok = raw !== "" || f === "value" || f === "net";
        if (inp.type === "number") {
          v = Number(raw);
          if (f === "rot") v = ((v % 360) + 360) % 360;
          else if (f === "priority") v = Math.round(v);
          else v = Math.round((this.view.unit === "mil" ? v / MM_TO_MIL : v) * 1e6) / 1e6;
          ok = ok && Number.isFinite(v) && Math.abs(v) <= 2000 && (f !== "size" || v >= 0.3);
          if (f === "clearance") ok = ok && v >= 0 && v <= 20;
          if (f === "width") ok = ok && v >= 0.05 && v <= 50;
          if (f === "min_width" || f === "thermal_gap" || f === "thermal_spoke") ok = ok && v >= 0.05 && v <= 20;
          if (f === "priority") ok = ok && Math.abs(v) <= 1000;
        }
        if (ok) this.actions.onField?.(sel.entityType, sel.id, { [f]: v });
        else inp.value = shown;
      });
    });
  }

  _bindInspectorNetButtons(body) {
    body.querySelectorAll("[data-net-toggle], [data-net-chip]").forEach((btn) => {
      btn.addEventListener("click", () => {
        const net = btn.dataset.netToggle || btn.dataset.netChip;
        if (!net) return;
        this.view.setHighlightedNet(this.view.highlightedNet === net ? null : net);
      });
    });
  }
}
