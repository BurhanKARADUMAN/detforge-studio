// Enlarge any plot panel to (almost) the full window. Every `.plot-box` that shows a chart, a board
// view or a table gets one ⤢ button in its toolbar; Esc, the button or the backdrop restores it.
// The panel is not moved in the DOM (no lost state); charts redraw through the window `resize` event.

const tr = (key) => (window.dfT ? window.dfT(key) : key);
const CONTENT = "canvas, .pcb-board-view, .pcb-table, .pcb-gerber";
let open = null;
let backdrop = null;

const redraw = () => requestAnimationFrame(() => window.dispatchEvent(new Event("resize")));

function setButton(btn, on) {
  const key = on ? "panelRestore" : "panelEnlarge";
  btn.textContent = on ? "✕" : "⤢";
  btn.setAttribute("data-i18n-title", key);
  btn.setAttribute("aria-expanded", String(on));
  btn.setAttribute("aria-label", tr(key));
  btn.title = tr(key);
}

function closePanel(restoreFocus = true) {
  if (!open) return;
  const { box, btn } = open;
  open = null;
  box.classList.remove("df-max");
  box.style.removeProperty("--df-n");
  backdrop?.remove();
  backdrop = null;
  setButton(btn, false);
  if (restoreFocus && btn.isConnected && btn.offsetParent !== null) {
    btn.focus({ preventScroll: true });
  }
  redraw();
}

function openPanel(box, btn) {
  closePanel();
  const big = [...box.querySelectorAll("canvas, .pcb-board-view")].filter((e) => e.offsetParent !== null);
  box.style.setProperty("--df-n", String(Math.max(1, big.length)));
  backdrop = document.createElement("div");
  backdrop.className = "df-max-backdrop";
  backdrop.addEventListener("click", closePanel);
  box.before(backdrop);
  box.classList.add("df-max");
  open = { box, btn };
  setButton(btn, true);
  btn.focus({ preventScroll: true });
  redraw();
}

function decorate(box) {
  if (box.querySelector(":scope .df-max-btn") || !box.querySelector(CONTENT)) return;
  const btn = document.createElement("button");
  btn.type = "button";
  btn.className = "btn ghost small df-max-btn";
  btn.setAttribute("translate", "no");
  setButton(btn, false);
  btn.addEventListener("click", () => (open?.box === box ? closePanel() : openPanel(box, btn)));
  const bar = box.querySelector(".canvas-toolbar");
  if (bar) bar.appendChild(btn);
  else {
    btn.classList.add("df-max-float");
    box.classList.add("df-max-host");
    box.prepend(btn);
  }
}

function init() {
  // Large single charts sit directly in the tab; give them the same frame as the others.
  // When a .canvas-toolbar immediately precedes the canvas, move it into the wrapper so the
  // enlarge button sits cleanly in the toolbar instead of floating over the right Y-axis labels.
  document.querySelectorAll(".tab-panel canvas.main-canvas").forEach((c) => {
    if (c.closest(".plot-box") || c.closest(".viewport-3d-split")) return;
    const box = document.createElement("div");
    box.className = "plot-box df-max-wrap";
    const prev = c.previousElementSibling;
    c.before(box);
    if (prev && prev.classList.contains("canvas-toolbar")) {
      box.appendChild(prev);
    }
    box.appendChild(c);
  });
  document.querySelectorAll(".tab-panel .plot-box").forEach((box) => {
    if (!box.querySelector(".plot-box")) decorate(box);
  });
  // Capture phase: Esc restores the panel first and does not reach the global shortcuts.
  document.addEventListener(
    "keydown",
    (e) => {
      if (e.key !== "Escape" || !open) return;
      e.stopPropagation();
      closePanel();
    },
    true,
  );
  document.addEventListener("click", (e) => {
    if (open && e.target.closest?.("button.tab, .cat-btn")) closePanel(false);
  });
  document.addEventListener("detforge:tab-changed", () => {
    if (open) closePanel(false);
  });
}

if (document.readyState === "loading") document.addEventListener("DOMContentLoaded", init);
else init();
