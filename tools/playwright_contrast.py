#!/usr/bin/env python3
"""Text contrast audit of every tab and window, in Turkish and English (RK.1).

Rule: 4.5:1, or 3:1 for text above 18 px and bold text above 14 px. There is no exception list:
disabled controls, placeholders and SVG text are measured like everything else. The colour behind
a text is composited from all ancestors (background, every gradient stop, opacity). Text painted on
a <canvas> has no DOM node and is NOT measured here.
Called by `playwright_smoke.py`; also runs alone: `python tools/playwright_contrast.py [--shots DIR]`.
"""

import argparse
import os
import subprocess
import sys
import time
import urllib.request

AUDIT_JS = r"""(rootSel) => {
  const probe = document.createElement('canvas').getContext('2d', { willReadFrequently: true });
  const cache = new Map();
  const rgba = (s) => {
    if (cache.has(s)) return cache.get(s);
    let out;
    const m = /^rgba?\(([^)]+)\)$/.exec(s);
    if (m) {
      const a = m[1].split(/[ ,\/]+/).map(Number);
      out = [a[0], a[1], a[2], a[3] === undefined ? 1 : a[3]];
    } else {
      probe.clearRect(0, 0, 1, 1);
      probe.fillStyle = s;
      probe.fillRect(0, 0, 1, 1);
      const d = probe.getImageData(0, 0, 1, 1).data;
      out = [d[0], d[1], d[2], d[3] / 255];
    }
    cache.set(s, out);
    return out;
  };
  const over = (f, b) => {
    const a = f[3] + b[3] * (1 - f[3]);
    if (a <= 0) return [0, 0, 0, 0];
    return [0, 1, 2].map((i) => (f[i] * f[3] + b[i] * b[3] * (1 - f[3])) / a).concat(a);
  };
  const lum = (c) => {
    const f = (v) => { v /= 255; return v <= 0.04045 ? v / 12.92 : ((v + 0.055) / 1.055) ** 2.4; };
    return 0.2126 * f(c[0]) + 0.7152 * f(c[1]) + 0.0722 * f(c[2]);
  };
  const ratio = (a, b) => {
    const [x, y] = [lum(a), lum(b)];
    return (Math.max(x, y) + 0.05) / (Math.min(x, y) + 0.05);
  };
  const WHITE = [255, 255, 255, 1];
  const stops = (image) => (image.match(/rgba?\([^)]+\)/g) || []).map(rgba);
  /** Worst contrast of `ink` painted on element `e`, over all gradient stops behind it. */
  const worst = (e, ink, behind = []) => {
    let pairs = [[ink, [0, 0, 0, 0]]];
    for (const c of behind) pairs = pairs.map(([t, b]) => [over(t, c), over(b, c)]);
    for (let x = e; x; x = x.parentElement) {
      const cs = getComputedStyle(x);
      const layers = cs.backgroundImage === 'none' ? [] : stops(cs.backgroundImage);
      if (layers.length) pairs = pairs.flatMap(([t, b]) => layers.map((g) => [over(t, g), over(b, g)]));
      const bg = rgba(cs.backgroundColor);
      const op = Number(cs.opacity);
      pairs = pairs.map(([t, b]) => {
        const [t2, b2] = [over(t, bg), over(b, bg)];
        return [[t2[0], t2[1], t2[2], t2[3] * op], [b2[0], b2[1], b2[2], b2[3] * op]];
      });
      if (pairs.length > 64) pairs = pairs.slice(0, 64);
    }
    return pairs.map(([t, b]) => [over(t, WHITE), over(b, WHITE)])
      .map(([t, b]) => ({ k: ratio(t, b), t, b })).sort((p, q) => p.k - q.k)[0];
  };
  const name = (e) => {
    const parts = [];
    for (let p = e, i = 0; i < 3 && p && p !== document.body; i++, p = p.parentElement) {
      const cls = typeof p.className === 'string' ? p.className.trim().split(/\s+/).filter(Boolean) : [];
      parts.unshift(p.id ? `#${p.id}` : [p.tagName.toLowerCase(), ...cls].join('.'));
      if (p.id) break;
    }
    return parts.join('>');
  };
  const shown = (e) => {
    if (!e.checkVisibility({ opacityProperty: true, visibilityProperty: true })) return false;
    const r = e.getBoundingClientRect();
    return r.width > 0 && r.height > 0;
  };
  const low = new Map();
  let measured = 0;
  const judge = (e, text, cs, ink, behind) => {
    measured += 1;
    const px = parseFloat(cs.fontSize);
    const need = px > 18 || (px > 14 && Number(cs.fontWeight) >= 700) ? 3 : 4.5;
    const w = worst(e, ink, behind);
    if (w.k >= need) return;
    const key = name(e);
    if (low.has(key) && low.get(key).ratio <= w.k) return;
    const css = (c) => `rgb(${c.slice(0, 3).map(Math.round).join(',')})`;
    low.set(key, { sel: key, ratio: Math.floor(w.k * 100) / 100, need, text: text.slice(0, 40), ink: css(w.t), on: css(w.b) });
  };

  const root = rootSel ? document.querySelector(rootSel) : document.body;
  const walk = document.createTreeWalker(root, NodeFilter.SHOW_TEXT);
  const svgShapes = new Map();
  for (let n = walk.nextNode(); n; n = walk.nextNode()) {
    const text = n.textContent.trim();
    const e = n.parentElement;
    if (!text || !e || e.closest('script,style,option,title,desc,noscript,textarea') || !shown(e)) continue;
    const cs = getComputedStyle(e);
    const svg = e.closest('svg');
    if (!svg) {
      judge(e, text, cs, rgba(cs.color), []);
      continue;
    }
    // SVG text: shapes drawn earlier that lie under the middle of the text form its background
    if (cs.fill === 'none' || cs.fill.startsWith('url')) continue;
    if (!svgShapes.has(svg)) {
      svgShapes.set(svg, [...svg.querySelectorAll('rect,circle,ellipse,polygon,path')]
        .filter((s) => !s.closest('defs,clipPath,mask,pattern,symbol') && shown(s)));
    }
    const r = e.getBoundingClientRect();
    const mid = new DOMPoint(r.left + r.width / 2, r.top + r.height / 2);
    const chain = (el) => { let o = 1; for (let x = el; x && x !== svg; x = x.parentElement) o *= Number(getComputedStyle(x).opacity); return o; };
    const behind = [];
    for (const s of svgShapes.get(svg)) {
      if (!(s.compareDocumentPosition(e) & Node.DOCUMENT_POSITION_FOLLOWING)) continue;
      const sc = getComputedStyle(s);
      if (sc.fill === 'none' || sc.fill.startsWith('url')) continue;
      const m = s.getScreenCTM();
      if (!m || !s.isPointInFill(mid.matrixTransform(m.inverse()))) continue;
      const c = rgba(sc.fill);
      behind.unshift([c[0], c[1], c[2], c[3] * Number(sc.fillOpacity) * chain(s)]);
    }
    const c = rgba(cs.fill);
    judge(svg, text, cs, [c[0], c[1], c[2], c[3] * Number(cs.fillOpacity) * chain(e)], behind);
  }
  for (const e of root.querySelectorAll('input,select,textarea')) {
    if (['checkbox', 'radio', 'range', 'color', 'file', 'hidden'].includes(e.type) || !shown(e)) continue;
    const typed = e.tagName === 'SELECT' ? e.selectedOptions[0]?.textContent.trim() : e.value;
    const cs = getComputedStyle(e, typed ? null : '::placeholder');
    const text = typed || e.placeholder;
    if (!text) continue;
    const ink = rgba(cs.color);
    judge(e, text, getComputedStyle(e), typed ? ink : [ink[0], ink[1], ink[2], ink[3] * Number(cs.opacity)], []);
  }
  return { measured, low: [...low.values()] };
}"""

# Notices and result boxes that wait for a condition: show them for the measurement, then put them back
REVEAL_JS = r"""(sel) => {
  const root = document.querySelector(sel);
  const kept = [];
  for (const e of [root, ...root.querySelectorAll('*')]) {
    if (e.classList.contains('hidden') || e.style.display === 'none' || (e.tagName === 'DETAILS' && !e.open)) {
      kept.push([e, e.className, e.getAttribute('style'), e.open]);
      e.classList.remove('hidden');
      if (e.style.display === 'none') e.style.display = '';
      if (e.tagName === 'DETAILS') e.open = true;
    }
  }
  window.__dfRevealed = kept;
}"""
RESTORE_JS = r"""() => {
  for (const [e, cls, style, open] of window.__dfRevealed || []) {
    if (typeof cls === 'string') e.className = cls;
    if (style === null) e.removeAttribute('style'); else e.setAttribute('style', style);
    if (e.tagName === 'DETAILS') e.open = open;
  }
  delete window.__dfRevealed;
}"""

# The first primary button of these tabs needs hardware or starts a Python/ROOT process: it is not pressed,
# but every text of the tab is measured, also the notices that wait for a result
NO_RUN = ("analysis", "hw")
RUN_LIMIT_S = 60
# A queued job is polled every 400 ms (JOB_POLL_MS in ui/app.js): between two polls no request is open
JOB_QUIET_S = 1.5


class ContrastLog:
    """Collects low-contrast texts; every place (tab, window, state) is measured with `look`."""

    def __init__(self):
        self.low = {}
        self.places = 0
        self.measured = 0

    def look(self, page, place, root=None):
        # Colours must be measured at rest, not in the middle of a CSS transition
        page.evaluate("() => document.getAnimations().forEach((a) => { try { a.finish(); } catch (_) { /* endless */ } })")
        res = page.evaluate(AUDIT_JS, root)
        self.places += 1
        self.measured += res["measured"]
        for r in res["low"]:
            old = self.low.get(r["sel"])
            if old is None or r["ratio"] < old["ratio"]:
                self.low[r["sel"]] = {**r, "place": place}
        return res

    def failures(self):
        return [
            f"RK.1 contrast {r['ratio']}:1 < {r['need']}:1 at {r['place']}: {r['sel']} {r['text']!r} {r['ink']} on {r['on']}"
            for r in sorted(self.low.values(), key=lambda r: (r["place"], r["ratio"]))
        ]


class Requests:
    """Open requests of the page, and whether it is polling a queued job."""

    def __init__(self, page):
        self.open = {}
        self.last_job = None
        page.on("request", self._start)
        page.on("requestfinished", self._end)
        page.on("requestfailed", self._end)

    def _start(self, r):
        self.open[r] = time.monotonic()
        if "/api/job/" in r.url:
            self.last_job = time.monotonic()

    def _end(self, r):
        self.open.pop(r, None)
        if "/api/job/" in r.url:
            self.last_job = time.monotonic()

    def busy(self):
        return bool(self.open) or (self.last_job is not None and time.monotonic() - self.last_job < JOB_QUIET_S)

    def wait(self, page):
        """Waits until a started calculation is answered and its job is done; False at the limit."""
        end = time.monotonic() + RUN_LIMIT_S
        while self.busy() and time.monotonic() < end:
            page.wait_for_timeout(100)
        page.wait_for_timeout(300)  # the result is drawn
        return not self.busy()

    def describe(self, page, base_url):
        """Who is late: the server (direct request) or the browser (its own resource timing)?"""
        now = time.monotonic()
        late = [f"{r.method} {r.url[len(base_url):]} open {now - t:.0f} s" for r, t in self.open.items()]
        try:
            with urllib.request.urlopen(f"{base_url}/api/runs", timeout=30) as r:
                r.read()
            direct = f"{time.monotonic() - now:.1f} s"
        except OSError as exc:
            direct = f"no answer ({exc})"
        ended = page.evaluate(
            "() => performance.getEntriesByType('resource').slice(-6).map((e) => `${new URL(e.name).pathname} ${Math.round(e.duration)} ms`)"
        )
        return f"{late or 'job still running'}; direct GET /api/runs: {direct}; last answers in the browser: {ended}"


def self_test(page):
    """The meter must give the known WCAG values, otherwise a clean result means nothing."""
    page.set_content(
        """<body style="background:#fff"><p id="a" style="color:#000">x</p><p id="b" style="color:#777">x</p>
        <div style="background:#0f172a"><p id="c" style="color:#0f172a">x</p></div>
        <div style="opacity:.5"><p id="d" style="color:#000">x</p></div>
        <p id="e" style="color:#fff;background:linear-gradient(90deg,#000,#fff)">x</p>
        <p id="f" style="color:#949494;font-size:19px">x</p>
        <style>input::placeholder{color:#ccc;opacity:1}</style>
        <input id="g" placeholder="x" style="background:white">
        <button id="h" disabled style="color:#ccc;background:#fff;border:0">x</button>
        <svg width="40" height="40"><rect width="40" height="40" fill="#111"/><text id="i" x="10" y="25" fill="#222">xx</text></svg></body>"""
    )
    got = {r["sel"].split(">")[-1]: r["ratio"] for r in page.evaluate(AUDIT_JS, None)["low"]}
    svg = got.pop("svg", got.pop("body>svg", None))
    # #777 on white is 4.478; black at 50% on white is 3.95 (rgb 127.5); equal colours are 1
    want = {"#b": (4.47, 4.48), "#c": (1, 1), "#d": (3.9, 4.0), "#e": (1, 1), "#g": (1.6, 1.61), "#h": (1.6, 1.61)}
    bad = [k for k, (lo, hi) in want.items() if not lo <= got.get(k, -1) <= hi]
    bad += [k for k in got if k not in want]
    if svg is None or not 1 <= svg < 1.5:
        bad.append(f"svg text {svg}")
    return [f"RK.1 contrast meter is wrong for {bad}: {got}"] if bad else []


def run_contrast_step(browser, base_url, shots=None, theme="light"):
    """Measures all tabs, their waiting notices and all windows in TR and EN; returns failures."""
    theme = "dark" if theme == "dark" else "light"
    log = ContrastLog()
    context = browser.new_context(viewport={"width": 1866, "height": 920})
    problems = []
    try:
        page = context.new_page()
        problems += self_test(page)
        requests = Requests(page)
        page.on("pageerror", lambda e: problems.append(f"RK.1 contrast ({theme}) page error: {e}"))

        def shot(name):
            if shots:
                os.makedirs(shots, exist_ok=True)
                prefix = f"{theme}_" if theme != "light" else ""
                page.screenshot(path=os.path.join(shots, f"RK.1_contrast_{prefix}{name}.png"))

        def open_app(lang):
            page.goto(f"{base_url}/?lang={lang}", wait_until="networkidle", timeout=60000)
            if theme == "dark":
                cur_theme = page.evaluate("() => document.documentElement.dataset.theme || 'light'")
                if cur_theme != "dark":
                    page.click("#btnThemeToggle")
                    page.wait_for_timeout(120)
                if page.evaluate("() => document.documentElement.dataset.theme") != "dark":
                    problems.append(f"RK.1 contrast ({theme}): failed to activate dark theme ({lang})")
            page.click("#catBtnAll")
            page.wait_for_timeout(200)

        def run_tab(lang, tab):
            """Presses the first primary button of the open tab; False when no result came.

            A tab that started its own calculation has a disabled button: its result is awaited too."""
            run = page.locator(f"#tab-{tab} button.primary:visible:enabled")
            if tab not in NO_RUN and run.count():
                run.first.click()
                page.wait_for_timeout(500)
            elif not requests.busy():
                return True
            answered = requests.wait(page)
            log.look(page, f"{lang}/{tab} (after run)")
            return answered

        for lang in ("tr", "en"):
            open_app(lang)
            tabs = page.eval_on_selector_all(".tab[data-tab]", "els => els.map((e) => e.dataset.tab)")
            if len(tabs) != 22:
                problems.append(f"RK.1 contrast expected 22 tabs, found {len(tabs)}")
            for tab in tabs:
                page.click(f'.tab[data-tab="{tab}"]')
                page.wait_for_timeout(250)
                log.look(page, f"{lang}/{tab}")
                if not run_tab(lang, tab):
                    # The result must be measured, so the tab is run once more on a fresh page; a second stall fails
                    print(f"[CONTRAST] {lang}/{tab} stalled, trying once more: {requests.describe(page, base_url)}")
                    requests.open.clear()
                    open_app(lang)
                    page.click(f'.tab[data-tab="{tab}"]')
                    page.wait_for_timeout(250)
                    if not run_tab(lang, tab):
                        problems.append(
                            f"RK.1 contrast: {lang}/{tab} gave no result in 2 x {RUN_LIMIT_S} s, not measured: "
                            f"{requests.describe(page, base_url)}"
                        )
                page.evaluate(REVEAL_JS, f"#tab-{tab}")
                log.look(page, f"{lang}/{tab} (waiting notices)", f"#tab-{tab}")
                page.evaluate(RESTORE_JS)
                if tab in ("mca", "calib"):
                    shot(f"{tab}_{lang}")

            # PCB editor: tools, forms, help and each kind of selection
            page.click('.tab[data-tab="pcb"]')
            page.wait_for_function("() => (window.__dfPcbEditor?.getDoc()?.tracks?.length || 0) > 0", timeout=15000)
            for kind in ("parts", "pads", "tracks", "vias", "zones", "texts"):
                page.evaluate("(k) => { const e = window.__dfPcbEditor; e.getView().setSelection(e.getDoc()[k].slice(0, 1)); }", kind)
                log.look(page, f"{lang}/pcb selected {kind}", "#pcbEditorHost")
            page.evaluate("() => { const e = window.__dfPcbEditor; e.getView().setSelection(e.getDoc().parts.slice(0, 2)); e.setHighlightedNet(e.getDoc().nets[0].name); }")
            log.look(page, f"{lang}/pcb multi + net", "#pcbEditorHost")
            for tool in page.eval_on_selector_all(".pcb-ed-tool[data-tool]", "els => els.map((e) => e.dataset.tool)"):
                page.evaluate("(t) => window.__dfPcbEditor.getView().setTool(t)", tool)
                log.look(page, f"{lang}/pcb tool {tool}", "#pcbEditorHost")
            page.evaluate("() => { const e = window.__dfPcbEditor; e.getView().setTool('select'); e.setHighlightedNet(null); }")
            page.click("#pcbActLibrary")
            page.wait_for_selector("#pcbEdLibForm:not(.hidden)", timeout=5000)
            log.look(page, f"{lang}/pcb library form", "#pcbEditorHost")
            page.click("#pcbEdLibCancel")

            # Schematic (PE.7): empty sheet, difference list, properties; it stays open so that its window is measured below
            page.click("#pcbSchView_sch")
            log.look(page, f"{lang}/pcb schematic empty", "#pcbEditorHost")
            page.click("#pcbSchToSch")
            page.wait_for_selector("#pcbSchSyncBody .pcb-sch-change", timeout=15000)
            log.look(page, f"{lang}/pcb schematic differences", "#pcbEditorHost")
            page.click("#pcbSchSyncApply")
            page.wait_for_selector("#pcbSchSyncModal", state="hidden", timeout=15000)
            page.evaluate(
                "() => { const e = window.__dfPcbEditor, s = e.getSchematic(); s.selected = new Set([e.getDoc().raw.schematic.symbols[0].id]); s._changed(); }"
            )
            log.look(page, f"{lang}/pcb schematic symbol", "#pcbEditorHost")
            page.evaluate("() => window.__dfPcbEditor.getDoc().markSaved()")

            # Windows: the parts dialog is built when opened, the others are in the page
            page.click("#pcbSchActParts")  # same dialog as #pcbActParts of the board
            page.wait_for_selector("#dlgPartsDialog", state="visible", timeout=5000)
            page.wait_for_timeout(250)
            log.look(page, f"{theme}/{lang}/window dlgPartsDialog")
            page.keyboard.press("Escape")
            for opener, box in (("#btnHelpMenu", "helpPopover"), ("#btnAbout", "aboutModal"), ("#btnDiagBadge", "diagDrawer")):
                if page.locator(opener).count() and page.locator(opener).is_visible():
                    page.click(opener)
                    page.wait_for_timeout(300)
                    log.look(page, f"{theme}/{lang}/window {box} (opened)")
                    if box == "aboutModal":
                        shot(f"about_{lang}")
                    page.evaluate("(id) => document.getElementById(id).classList.add('hidden')", box)
            boxes = page.eval_on_selector_all(".modal-backdrop[id], dialog[id], [role=dialog][id]", "els => els.map((e) => e.id)")
            for box in boxes:
                page.evaluate(REVEAL_JS, f"#{box}")
                res = log.look(page, f"{theme}/{lang}/window {box}", f"#{box}")
                if not res["measured"] and box != "dlgPartsDialog":
                    problems.append(f"RK.1 contrast ({theme}): window {box} showed no text ({lang})")
                page.evaluate(RESTORE_JS)
    except Exception as exc:
        problems.append(f"RK.1 contrast ({theme}) stopped: {exc}")
    finally:
        context.close()
    print(f"[CONTRAST:{theme}] {log.measured} texts in {log.places} places (TR + EN), {len(log.low)} below the limit")
    return problems + log.failures()


def main():
    from playwright.sync_api import sync_playwright

    from playwright_smoke import find_server_binary, launch_browser, wait_for_server

    repo = os.path.abspath(os.path.join(os.path.dirname(__file__), ".."))
    ap = argparse.ArgumentParser()
    ap.add_argument("--server")
    ap.add_argument("--port", type=int, default=8821)
    ap.add_argument("--shots", help="folder for screenshots")
    ap.add_argument("--theme", choices=("light", "dark", "both"), default="both")
    a = ap.parse_args()
    base = f"http://127.0.0.1:{a.port}"
    proc = subprocess.Popen(
        [find_server_binary(repo, a.server), "--port", str(a.port)], cwd=repo, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL
    )
    try:
        wait_for_server(base)
        with sync_playwright() as p:
            browser = launch_browser(p)
            themes = ("light", "dark") if a.theme == "both" else (a.theme,)
            failures = []
            for th in themes:
                failures += run_contrast_step(browser, base, a.shots, theme=th)
            browser.close()
    finally:
        proc.terminate()
        proc.wait(timeout=10)
    for f in failures:
        print(f"  [ASSERT] {f}")
    print(f"PLAYWRIGHT_CONTRAST_RESULT={'FAIL' if failures else 'PASS'}")
    return 1 if failures else 0


if __name__ == "__main__":
    sys.stdout.reconfigure(encoding="utf-8", errors="replace")
    sys.exit(main())
