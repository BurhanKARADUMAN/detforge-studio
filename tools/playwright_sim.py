#!/usr/bin/env python3
"""Offline Playwright test of the board simulation panel (SM.5).

Uses its own `df-server` like `playwright_parts.py`. The inputs below are illustrative (the ones of
`crates/df-pcb/examples/tia_thermal.rs`), not measurements. What the page shows is compared with the
answer of the server: values under the pointer, colours of the 2D and 3D maps, tables, advice.
Called by `playwright_smoke.py`; also runs alone: `python tools/playwright_sim.py [--shots DIR]`.
"""

import argparse
import json
import os
import shutil
import sys
import tempfile

from playwright_parts import REPO, _start
from playwright_preview import HELPERS, _near

# Clipped, overlapping or untranslated things of the panel, the scale and the top bar
LAYOUT = """() => {
  const panel = document.getElementById('pcbEdSim');
  const out = [];
  const inside = (e, box, name) => {
    const r = e.getBoundingClientRect();
    if (r.left < box.left - 1 || r.right > box.right + 1) out.push(`outside ${name}: ${e.id || e.textContent.slice(0, 40)}`);
  };
  if (panel.offsetWidth) {
    const box = panel.getBoundingClientRect();
    if (box.right > innerWidth + 1) out.push(`panel leaves the window: ${box.right}`);
    for (const e of panel.querySelectorAll('button, input, select, td, th, p, li, summary, h4, label, span')) {
      if (!e.offsetWidth) continue;
      inside(e, box, 'panel');
      if (!e.matches('input, select') && e.scrollWidth > e.clientWidth + 1 && getComputedStyle(e).display !== 'inline') out.push(`cut: ${e.textContent.slice(0, 40)}`);
    }
    for (const t of panel.querySelectorAll('.pcb-sim-field, .pcb-sim-opacity, .pcb-sim-legend-ticks, .pcb-sim-legend-head, .pcb-sim-row, .pcb-sim-entry-head, tr')) {
      const kids = [...t.children].filter((c) => c.offsetWidth).map((c) => c.getBoundingClientRect());
      kids.forEach((a, i) => { for (const b of kids.slice(i + 1)) if (a.left < b.right - 1 && b.left < a.right - 1 && a.top < b.bottom - 1 && b.top < a.bottom - 1) out.push(`overlap in: ${t.textContent.slice(0, 40)}`); });
    }
  }
  const bar = document.getElementById('pcbEdTopbar');
  for (const e of bar.children) if (e.offsetWidth) inside(e, bar.getBoundingClientRect(), 'top bar');
  const rows = innerWidth < 1500 ? 2 : 1; // the narrow window had two rows before this panel, too
  if (bar.offsetHeight >= 25 + 27 * rows) out.push(`top bar wraps: ${bar.offsetHeight}`);
  return out.concat(document.getElementById('pcbEditorHost').innerText.match(/\\b(sim|cmdSim)[A-Z_]\\w+|undefined|NaN|\\[object/g) || []);
}"""

# Text on its own background, WCAG contrast, of everything visible in the panel
CONTRAST = """() => {
  const lum = (c) => { const f = c.map((v) => { v /= 255; return v <= 0.03928 ? v / 12.92 : ((v + 0.055) / 1.055) ** 2.4; }); return 0.2126 * f[0] + 0.7152 * f[1] + 0.0722 * f[2]; };
  const num = (s) => s.match(/[\\d.]+/g).map(Number);
  const out = [];
  for (const e of document.querySelectorAll('#pcbEdSim *')) {
    if (!e.offsetWidth || e.disabled || ![...e.childNodes].some((n) => n.nodeType === 3 && n.textContent.trim())) continue;
    let b = e, bg = null;
    while (b && !bg) { const c = num(getComputedStyle(b).backgroundColor); if (c.length < 4 || c[3] > 0.9) bg = c.slice(0, 3); b = b.parentElement; }
    const [x, y] = [lum(num(getComputedStyle(e).color).slice(0, 3)), lum(bg || [255, 255, 255])].sort((a, z) => z - a);
    const k = (x + 0.05) / (y + 0.05);
    if (k < 4.5) out.push(`${e.textContent.slice(0, 30)}: ${k.toFixed(2)}`);
  }
  return out;
}"""

RAIL = {
    "rails.0.net": "VCC", "rails.0.sources.0.pad": "C_DEC.1", "rails.0.sources.0.voltage_v": "5",
    "rails.0.loads.0.pad": "X_TIA.VCC", "copper.temperature_c": "22..60", "copper.via_plating_mm": "0,020..0,025",
}
RAIL_CONFIG = {
    "net": "VCC", "sources": [{"pad": "C_DEC.1", "voltage_v": 5}], "loads": [{"pad": "X_TIA.VCC", "current_a": [0.03, 0.05]}],
    "temperature_c": [22, 60], "via_plating_mm": [0.020, 0.025],
}
HEAT = {
    "thermal.ambient_c": "22..26", "thermal.emissivity_top": "0.80..0.90", "thermal.emissivity_bottom": "0.80..0.90",
    "thermal.copper_k_w_mk": "385", "thermal.dielectric_k_in_plane_w_mk": "0.8", "thermal.dielectric_k_through_w_mk": "0.3",
}


def run_sim_step(browser, server_bin, port, shots=None):
    """Runs the whole flow; returns the list of failures (empty = pass)."""
    failures = []
    tmp = tempfile.mkdtemp(prefix="df_sim_ui_")
    root = os.path.join(tmp, "root")
    os.makedirs(root)
    for d in ("examples", "library", "calibration", "validation"):
        shutil.copytree(os.path.join(REPO, d), os.path.join(root, d), ignore=shutil.ignore_patterns("user_parts", "user_projects"))
    proc, port = _start(server_bin, port, root, os.path.join(tmp, "settings", "parts_settings.json"))
    context = None
    refused = []  # 422 answers the test asks for

    def check(name, ok, detail=""):
        if not ok:
            failures.append(f"SM.5 {name}: {detail}")

    try:
        base = f"http://127.0.0.1:{port}"
        context = browser.new_context(viewport={"width": 1366, "height": 768})
        page = context.new_page()
        page.set_default_timeout(15000)
        page.on("pageerror", lambda e: failures.append(f"SM.5 page error: {e}"))
        page.on("console", lambda m: failures.append(f"SM.5 console: {m.text}") if m.type == "error" and "422" not in m.text else None)
        page.on("response", lambda r: (refused if r.status == 422 and "/api/pcb/sim/" in r.url else failures).append(f"SM.5 HTTP {r.status} {r.url}") if r.status >= 400 else None)

        def shot(name):
            if shots:
                os.makedirs(shots, exist_ok=True)
                page.screenshot(path=os.path.join(shots, f"SM.5_{name}.png"))

        def js(expr, arg=None):
            return page.evaluate(
                "(arg) => { const e = window.__dfPcbEditor, d = e.getDoc(), v = e.getView(), s = e.getSim(), p = e.getPreview();"
                f" return ({expr}); }}",
                arg,
            )

        def raw():
            return json.loads(js("JSON.stringify(d.raw)"))

        def fill(values):
            for path, value in values.items():
                field = page.locator(f'#pcbSimBody [data-f="{path}"]')
                if field.evaluate("e => e.tagName") == "SELECT":
                    field.select_option(value)
                else:
                    field.fill(value)
                    field.press("Tab")

        def tab(name):
            page.click(f'#pcbEdSim [data-sim-tab="{name}"]')

        def solve():
            """Press the button; returns the answer of the last request."""
            with page.expect_response(lambda r: "/api/pcb/sim/" in r.url and r.request.method == "POST", timeout=120000) as got:
                page.click("#pcbSimRun")
            answer = got.value.json()
            page.wait_for_function("() => !window.__dfPcbEditor.getSim().busy", timeout=120000)
            return answer

        def status():
            return page.locator("#pcbSimStatus").inner_text()

        def errors():
            return page.locator(".pcb-sim-errors").inner_text() if page.locator(".pcb-sim-errors").count() else ""

        def cell_of(m, key, layer="F.Cu"):
            """Centre and value of the cell with the largest value on a layer, away from other values."""
            g = next(x for x in m if x["layer"] == layer)
            k = max((i for i, v in enumerate(g[key]) if v is not None), key=lambda i: g[key][i])
            dx, dy = g.get("cell_x_mm", g.get("cell_mm")), g.get("cell_y_mm", g.get("cell_mm"))
            return g["x0_mm"] + (k % g["nx"] + 0.5) * dx, g["y0_mm"] + (k // g["nx"] + 0.5) * dy, g[key][k]

        def hover(x, y):
            u, w = js("(() => { const r = v.canvas.getBoundingClientRect(), q = v.worldToScreen(...arg); return [r.left + q[0], r.top + q[1]]; })()", [x, y])
            page.mouse.move(u - 3, w - 3)
            page.mouse.move(u, w)
            page.wait_for_timeout(60)
            return page.locator("#pcbSimTip").inner_text() if page.locator("#pcbSimTip").is_visible() else ""

        def shown(text):
            return float(text.split()[0])

        page.goto(f"{base}/?lang=en", wait_until="networkidle", timeout=30000)
        page.click("#btnLangEn")
        page.click("#catBtnAll")
        page.click('.tab[data-tab="pcb"]')
        page.wait_for_function("() => (window.__dfPcbEditor?.getDoc()?.parts?.length || 0) >= 4", timeout=30000)
        page.evaluate(HELPERS)
        skip = page.get_by_role("button", name="Skip", exact=True)
        if skip.is_visible():
            skip.click()

        # 1) opens beside the board; nothing is filled in for the user, a missing input is named
        page.click("#pcbEdSimBtn")
        page.wait_for_selector("#pcbEdSim", state="visible")
        check("panel takes the place of the right dock", not page.locator(".pcb-ed-main:not(.pcb-sch-main) > .pcb-ed-right").is_visible())
        blank = page.eval_on_selector_all("#pcbSimBody input[type=text], #pcbSimBody select", "els => els.map((e) => e.value).filter(Boolean)")
        check("inputs start empty", blank == [], blank)
        shot("bos_girdi_1366_en")
        fill(RAIL)
        solve()
        check("missing current is named", "Current" in errors() and "issing" in errors(), errors())
        check("the field is marked", "bad" in page.locator('[data-f="rails.0.loads.0.current_a"]').get_attribute("class"))
        check("no result without inputs", js("s.map === null && !s.results.dc"))
        shot("eksik_girdi")
        fill({"rails.0.loads.0.current_a": "abc"})
        page.click("#pcbSimRun")
        check("text that is not a number", "abc" in errors(), errors())
        fill({"rails.0.loads.0.current_a": "0.03..0.05"})

        # 2) voltage drop: table, map, scale and the value under the pointer are those of the solver
        dc = solve()
        check("result is current", status() == "The result belongs to the current input.", status())
        text = page.locator("#pcbSimBody").inner_text()
        check("not validated by measurement is said", "measure" in page.locator(".pcb-sim-valid").first.inner_text().lower(), text[:200])
        drop = dc["loads"][0]["drop_mv"]
        cells = page.locator(".pcb-sim-table td").first.inner_text()
        shown_drop = [float(q) for q in cells.replace(" mV", "").split(" … ")]
        check("drop in the table", all(abs(a - b) <= 1e-3 * abs(b) for a, b in zip(shown_drop, drop)) and len(shown_drop) == 2, (cells, drop))
        x, y, value = cell_of(dc["maps"], "voltage_v")
        tip = hover(x, y)
        digits = js("s.map.digits")
        check("voltage under the pointer", tip and abs(shown(tip) - value) <= 0.51 * 10**-digits, (tip, value))
        check("voltage in the scale", tip.split()[0] in page.locator("#pcbSimLegend .pcb-sim-legend-value").inner_text(), tip)
        ends = js("[s.map.lo, s.map.hi]")
        every = [v for m in dc["maps"] for v in m["voltage_v"] if v is not None]
        check("scale ends", ends == [min(every), max(every)], ends)
        # colour of the picture = colour of the scale at that value, in the middle of a track, away from pads
        x, y, value = js(
            """(() => { const m = s.map.layers.get('F.Cu');
              for (let j = 1; j < m.ny - 1; j++) for (let i = 1; i < m.nx - 1; i++) {
                const x = m.x0 + (i + 0.5) * m.dx, y = m.y0 + (j + 0.5) * m.dy;
                if ([-1, 0, 1].some((a) => [-1, 0, 1].some((b) => m.values[(j + a) * m.nx + i + b] === null))) continue;
                if (d.pads.some((q) => Math.hypot(q.x - x, q.y - y) < 0.5 * Math.hypot(q.w, q.h) + 0.4)) continue;
                return [x, y, m.values[j * m.nx + i]];
              } })()"""
        )
        colours = js(
            """(() => { v.renderNow(); const r = v.canvas.width / v.cssW, g = v.canvas.getContext('2d');
              const q = v.worldToScreen(arg[0], arg[1]); const b = document.querySelector('#pcbSimLegend canvas').getContext('2d');
              const t = Math.round(255 * (arg[2] - s.map.lo) / (s.map.hi - s.map.lo));
              return [[...g.getImageData(q[0] * r, q[1] * r, 1, 1).data], [...b.getImageData(t, 0, 1, 1).data]]; })()""",
            [x, y, value],
        )
        check("2D colour is the colour of the scale", _near(colours[0], colours[1][:3], 3), colours)
        shot("gerilim_1366_en")
        page.select_option("#pcbSimMapKind", "density")
        x, y, value = cell_of(dc["maps"], "density_a_mm2")
        tip = hover(x, y)
        check("density under the pointer", tip and abs(shown(tip) - value) <= 0.51 * 10**-js("s.map.digits"), (tip, value))
        p99 = max(q["p99_density_a_mm2"] for q in dc["cases"][-1]["layers"])
        check("density scale ends at the 99th percentile", js("s.map.hi") == p99 and "≥" in page.locator("#pcbSimLegend .pcb-sim-legend-ticks").inner_text(), (js("s.map.hi"), p99))
        shot("akim_yogunlugu_1366_en")

        # 3) an input or a board change makes the result out of date, undo makes it valid again
        fill({"rails.0.loads.0.current_a": "0.03..0.06"})
        check("stale after an input", "OUT OF DATE" in status().upper(), status())
        check("stale on the scale", page.locator("#pcbSimLegend .pcb-sim-stale-badge").is_visible())
        shot("eskidi")
        page.click("#pcbEdUndoBtn")
        check("undo makes it valid", js("!s.isStale('dc') && !s.map.stale") and page.input_value('[data-f="rails.0.loads.0.current_a"]') == "0.03..0.05", status())
        # a board edit makes it stale as well
        js("(() => { const t = d.raw.tracks.findIndex((q) => q.net === 'VCC'); d.commit('t', { ...d.raw, tracks: d.raw.tracks.map((q, i) => i === t ? { ...q, width: 2 * q.width } : q) }); return 1; })()")
        check("stale after a board edit", js("s.isStale('dc') && s.map.stale"))
        page.click("#pcbEdUndoBtn")
        check("board undo makes it valid", js("!s.isStale('dc') && !s.map.stale"))
        chain = page.evaluate("() => JSON.stringify(window.__dfPcbEditor.getDoc().raw.simulation || null)")
        check("inputs are kept in the document", '"VCC"' in chain, chain)

        # 4) heat: convection from a named source, coupled with the copper loss
        tab("thermal")
        page.wait_for_selector("#pcbSimHRefUse")
        page.click("#pcbSimHRefUse")
        fill(HEAT)
        page.click('#pcbSimBody [data-sim-add="thermal.parts"]')
        fill({"thermal.parts.0.refdes": "X_TIA", "thermal.parts.0.power_w": "0.15..0.25", "thermal.parts.0.theta_jb_k_w": "35"})
        page.check('[data-f="thermal.use_rails"]')
        heat = solve()
        check("heat result", errors() == "" and js("s.map?.kind") == "temperature", errors())
        x, y, value = cell_of(heat["maps"], "temp_c")
        tip = hover(x, y)
        check("temperature under the pointer", tip and abs(shown(tip) - value) <= 0.51 * 10**-js("s.map.digits"), (tip, value))

        # SM.7 (1) EN: thermal map title names the interval end & bound, and hottest/coldest switch works
        hot_title_en = page.locator("#pcbSimLegend .pcb-sim-legend-title").inner_text()
        check("SM.7(1) EN hottest map title names case and h bound", "hottest case" in hot_title_en and "h lower bound" in hot_title_en, hot_title_en)
        check("SM.7(1) case selector visible", page.locator("#pcbSimMapCase").is_visible() and page.locator("#pcbSimMapCase").input_value() == "hottest")
        hot_hi = js("s.map.hi")
        page.select_option("#pcbSimMapCase", "coldest")
        cold_title_en = page.locator("#pcbSimLegend .pcb-sim-legend-title").inner_text()
        cold_hi = js("s.map.hi")
        cold_want = heat["cases"][heat["coldest_case_index"]]["layers"][0]["max_temp_c"]
        check("SM.7(1) EN coldest map title names case and h bound", "coldest case" in cold_title_en and "h upper bound" in cold_title_en, cold_title_en)
        check("SM.7(1) coldest map max matches cold case", cold_hi < hot_hi - 15.0 and abs(cold_hi - cold_want) <= 1e-4, (cold_hi, cold_want, hot_hi))
        cx, cy, cval = cell_of(heat["coldest_maps"], "temp_c")
        ctip = hover(cx, cy)
        check("SM.7(1) coldest pointer value matches cold map", ctip and abs(shown(ctip) - cval) <= 0.51 * 10**-js("s.map.digits"), (ctip, cval))
        page.select_option("#pcbSimMapCase", "hottest")

        # DZ.SM.7 (2): bottom-only emissivity interval must label hottest=lower and coldest=upper
        eps_bot_resp = page.request.post(
            f"{base}/api/pcb/sim/thermal",
            data={
                "doc": {k: v for k, v in raw().items() if k != "simulation"},
                "config": {
                    "ambient_c": 25,
                    "convection_top_w_m2k": 10,
                    "convection_bottom_w_m2k": 10,
                    "emissivity_top": 0.85,
                    "emissivity_bottom": [0.1, 0.9],
                    "copper_k_w_mk": 385,
                    "dielectric_k_in_plane_w_mk": 0.8,
                    "dielectric_k_through_w_mk": 0.3,
                    "via_plating_mm": 0.025,
                    "parts": [{"refdes": "X_TIA", "power_w": 0.5}],
                    "grid_pitch_mm": 1.0,
                    "map_cells": 4000,
                },
            },
        )
        check("DZ.SM.7(2) bottom-only eps thermal request OK", eps_bot_resp.status == 200, eps_bot_resp.status)
        if eps_bot_resp.status == 200:
            eps_bot = eps_bot_resp.json()
            check(
                "DZ.SM.7(2) bottom-only eps returns distinct hottest/coldest maps",
                len(eps_bot.get("cases", [])) == 2
                and len(eps_bot.get("coldest_maps", [])) > 0
                and eps_bot["hottest_case_index"] != eps_bot["coldest_case_index"],
                eps_bot.get("cases"),
            )
            eps_meta_en = js(
                "[s._thermalCaseMeta(arg, 'hottest').caseLabel, s._thermalCaseMeta(arg, 'coldest').caseLabel]",
                eps_bot,
            )
            check(
                "DZ.SM.7(2) EN bottom-only eps labels hottest=lower and coldest=upper",
                eps_meta_en == ["hottest case, ε lower bound", "coldest case, ε upper bound"],
                eps_meta_en,
            )
            eps_edge_en = js(
                """(() => {
                  const mk = (c0, c1) => ({ cases: [c0, c1], hottest_case_index: 1, coldest_case_index: 0, coldest_maps: [{}] });
                  const base = { ambient_c: 25, convection_top_w_m2k: 10, convection_bottom_w_m2k: 10, copper_k_w_mk: 385, energy: { total_gen_w: 0.5 } };
                  const topOnly = mk({ ...base, emissivity_top: 0.9, emissivity_bottom: 0.85 }, { ...base, emissivity_top: 0.1, emissivity_bottom: 0.85 });
                  const mixed = mk({ ...base, emissivity_top: 0.9, emissivity_bottom: 0.1 }, { ...base, emissivity_top: 0.1, emissivity_bottom: 0.9 });
                  return [
                    s._thermalCaseMeta(topOnly, 'hottest').caseLabel,
                    s._thermalCaseMeta(topOnly, 'coldest').caseLabel,
                    s._thermalCaseMeta(mixed, 'hottest').caseLabel,
                    s._thermalCaseMeta(mixed, 'coldest').caseLabel,
                  ];
                })()"""
            )
            check(
                "DZ.SM.7(2) EN top-only and mixed eps bounds",
                eps_edge_en == [
                    "hottest case, ε lower bound",
                    "coldest case, ε upper bound",
                    "hottest case",
                    "coldest case",
                ],
                eps_edge_en,
            )
            page.click("#btnLangTr")
            eps_meta_tr = js(
                "[s._thermalCaseMeta(arg, 'hottest').caseLabel, s._thermalCaseMeta(arg, 'coldest').caseLabel]",
                eps_bot,
            )
            check(
                "DZ.SM.7(2) TR bottom-only eps labels hottest=alt and coldest=üst",
                eps_meta_tr == ["en sıcak durum, ε alt sınırı", "en soğuk durum, ε üst sınırı"],
                eps_meta_tr,
            )
            page.click("#btnLangEn")

        # SM.7 (4) EN: thermal heatmap defaults translucent so tracks are distinguishable & click-selectable, with working opacity slider
        check("SM.7(4) default thermal opacity is 65%", page.locator("#pcbSimMapOpacity").is_visible() and page.locator("#pcbSimMapOpacity").input_value() == "65" and page.locator("#pcbSimMapOpacityVal").inner_text() == "65 %")
        trk_probe = js(
            """(() => {
              const m = s.map.layers.get('F.Cu');
              const bnd = d.bounds;
              const segDist = (px, py, a, b) => {
                const vx = b[0] - a[0], vy = b[1] - a[1], l2 = vx * vx + vy * vy;
                const u = l2 > 1e-12 ? Math.max(0, Math.min(1, ((px - a[0]) * vx + (py - a[1]) * vy) / l2)) : 0;
                return Math.hypot(px - (a[0] + u * vx), py - (a[1] + u * vy));
              };
              const inMap = (px, py) => {
                const i = Math.floor((px - m.x0) / m.dx), j = Math.floor((py - m.y0) / m.dy);
                return i >= 1 && j >= 1 && i < m.nx - 1 && j < m.ny - 1 && m.values[j * m.nx + i] !== null;
              };
              const clearPadsVias = (px, py, padExtra, viaExtra) => inMap(px, py)
                && px > bnd.minX + 1.2 && px < bnd.maxX - 1.2 && py > bnd.minY + 1.2 && py < bnd.maxY - 1.2
                && !d.pads.some((q) => Math.hypot(q.x - px, q.y - py) < 0.5 * Math.hypot(q.w, q.h) + padExtra)
                && !(d.vias || []).some((q) => Math.hypot(q.x - px, q.y - py) < 0.5 * q.dia + viaExtra);
              const clearLabel = (px, py) => !d.parts.some((q) =>
                q.bbox[0] - 0.8 <= px && px <= q.bbox[2] + 0.8 && q.bbox[3] - 0.3 <= py && py <= q.bbox[3] + 2.5
              );
              const clearOff = (px, py) => clearPadsVias(px, py, 0.7, 0.7)
                && !d.parts.some((q) => q.bbox[0] - 0.8 <= px && px <= q.bbox[2] + 0.8 && q.bbox[1] - 0.8 <= py && py <= q.bbox[3] + 2.5)
                && !d.tracks.some((q) => q.pts.length >= 2 && segDist(px, py, q.pts[0], q.pts[q.pts.length - 1]) < 0.5 * q.width + 0.4);
              const tracks = d.tracks.filter((t) => t.layer === 'F.Cu' && !t.arcMid && t.pts.length === 2);
              let best = null;
              for (const t of tracks) {
                const [a, b] = t.pts;
                const len = Math.hypot(b[0] - a[0], b[1] - a[1]);
                if (len < 0.8) continue;
                const nx = -(b[1] - a[1]) / len, ny = (b[0] - a[0]) / len;
                for (const u of [0.5, 0.3, 0.7]) {
                  const mx = a[0] + u * (b[0] - a[0]), my = a[1] + u * (b[1] - a[1]);
                  if (!clearPadsVias(mx, my, 0.4, 0.4) || !clearLabel(mx, my)) continue;
                  if (v.hitTest(mx, my)?.entityType !== 'track') continue;
                  for (const dist of [0.85, 1.15, 0.65]) {
                    for (const sgn of [1, -1]) {
                      const ox = mx + sgn * nx * dist, oy = my + sgn * ny * dist;
                      if (!clearOff(ox, oy) || v.hitTest(ox, oy)) continue;
                      if (!best || len > best.len) best = { len, on: [mx, my], off: [ox, oy] };
                    }
                  }
                }
              }
              let bare = null;
              for (let j = 2; j < m.ny - 2 && !bare; j++) {
                for (let i = 2; i < m.nx - 2 && !bare; i++) {
                  if ([-1, 0, 1].some((dj) => [-1, 0, 1].some((di) => m.values[(j + dj) * m.nx + (i + di)] === null))) continue;
                  const bx = m.x0 + (i + 0.5) * m.dx, by = m.y0 + (j + 0.5) * m.dy;
                  if (clearOff(bx, by) && !v.hitTest(bx, by)) bare = [bx, by];
                }
              }
              return best && bare ? { ...best, bare } : null;
            })()"""
        )
        check("SM.7(4) found probe track on F.Cu", trk_probe is not None, trk_probe)
        if trk_probe:
            px_pair = js(
                """(() => { v.renderNow(); const r = v.canvas.width / v.cssW, g = v.canvas.getContext('2d');
                  const at = (pt) => { const q = v.worldToScreen(pt[0], pt[1]); return [...g.getImageData(Math.round(q[0] * r), Math.round(q[1] * r), 1, 1).data]; };
                  return [at(arg.on), at(arg.off)]; })()""",
                trk_probe,
            )
            rgb_dist = sum((px_pair[0][i] - px_pair[1][i]) ** 2 for i in range(3)) ** 0.5
            check("SM.7(4) tracks are visible through default thermal heatmap", rgb_dist >= 25.0, (px_pair, round(rgb_dist, 1)))
            on_px = js("(() => { const r = v.canvas.getBoundingClientRect(), q = v.worldToScreen(...arg); return [r.left + q[0], r.top + q[1]]; })()", trk_probe["on"])
            page.mouse.click(on_px[0], on_px[1])
            check("SM.7(4) track is click-selectable under thermal heatmap", js("v.selected?.entityType") == "track", js("v.selected?.entityType"))
            page.keyboard.press("Escape")
            # Adjusting opacity slider changes rendered pixels; 100% equals scale ramp color on bare board cell center
            page.locator("#pcbSimMapOpacity").fill("25")
            page.locator("#pcbSimMapOpacity").dispatch_event("input")
            px_25 = js("(() => { v.renderNow(); const r = v.canvas.width / v.cssW, q = v.worldToScreen(...arg); return [...v.canvas.getContext('2d').getImageData(Math.round(q[0] * r), Math.round(q[1] * r), 1, 1).data]; })()", trk_probe["bare"])
            page.locator("#pcbSimMapOpacity").fill("100")
            page.locator("#pcbSimMapOpacity").dispatch_event("input")
            px_100 = js(
                """(() => { v.renderNow(); const r = v.canvas.width / v.cssW, q = v.worldToScreen(...arg);
                  const got = [...v.canvas.getContext('2d').getImageData(Math.round(q[0] * r), Math.round(q[1] * r), 1, 1).data];
                  const m = s.map.layers.get('F.Cu');
                  const i = Math.floor((arg[0] - m.x0) / m.dx), j = Math.floor((arg[1] - m.y0) / m.dy);
                  const v0 = m.values[j * m.nx + i];
                  const t = Math.round(255 * (v0 - s.map.lo) / (s.map.hi - s.map.lo));
                  const bar = [...document.querySelector('#pcbSimLegend canvas').getContext('2d').getImageData(t, 0, 1, 1).data];
                  return [got, bar]; })()""",
                trk_probe["bare"],
            )
            diff_op = sum((px_25[i] - px_100[0][i]) ** 2 for i in range(3)) ** 0.5
            check("SM.7(4) opacity slider changes map translucency", diff_op >= 30.0, (px_25, px_100[0], round(diff_op, 1)))
            check("SM.7(4) at 100% opacity 2D thermal color matches scale", _near(px_100[0], px_100[1][:3], 3), px_100)
            page.locator("#pcbSimMapOpacity").fill("65")
            page.locator("#pcbSimMapOpacity").dispatch_event("input")
        shot("sicaklik_1366_en")

        # 5) the same map on the 3D board and on the realistic 2D view
        page.click("#pcbEdPreviewBtn")
        page.wait_for_selector("#pcbEdPreview", state="visible")
        page.keyboard.press("3")
        page.click("#pcbPvTop")
        check("panel is hidden under the preview", not page.locator("#pcbEdSim").is_visible())
        check("scale over the 3D view", page.locator("#pcbPvLegend").is_visible() and "Temperature" in page.locator("#pcbPvLegend").inner_text())
        check("SM.7(1) preview case selector synced", page.locator("#pcbPvMapCase").is_visible() and page.locator("#pcbPvMapCase").input_value() == "hottest")
        check("SM.7(4) preview opacity slider synced at 65%", page.locator("#pcbPvMapOpacity").is_visible() and page.locator("#pcbPvMapOpacity").input_value() == "65")
        page.select_option("#pcbPvMapCase", "coldest")
        check("SM.7(1) preview coldest switch updates legend", "coldest case" in page.locator("#pcbPvLegend").inner_text())
        page.select_option("#pcbPvMapCase", "hottest")
        # Exact scale-color check in 3D and realistic 2D at 100% opacity (tolerance unchanged)
        page.locator("#pcbPvMapOpacity").fill("100")
        page.locator("#pcbPvMapOpacity").dispatch_event("input")
        page.wait_for_timeout(80)
        thick = js("d.raw.board.thickness_mm")
        spot = js(
            """(() => { const m = s.map.layers.get('F.Cu'), free = [];
              for (let j = 2; j < m.ny - 2; j++) for (let i = 2; i < m.nx - 2; i++) {
                const x = m.x0 + (i + 0.5) * m.dx, y = m.y0 + (j + 0.5) * m.dy, k = m.values[j * m.nx + i];
                if (k === null || d.pads.some((q) => Math.hypot(q.x - x, q.y - y) < Math.hypot(q.w, q.h) + 1)) continue;
                if (p.board.pick(...window.__pv.place(x, y, arg)) || d.parts.some((q) => Math.hypot(q.x - x, q.y - y) < 4)) continue;
                if ((d.vias || []).some((q) => Math.hypot(q.x - x, q.y - y) < 1)) continue;
                free.push([x, y, k]);
              }
              return free.sort((a, b) => b[2] - a[2])[0]; })()""",
            thick,
        )
        want = js("(() => { const t = Math.round(255 * (arg - s.map.lo) / (s.map.hi - s.map.lo)); return [...document.querySelector('#pcbPvLegend canvas').getContext('2d').getImageData(t, 0, 1, 1).data]; })()", spot[2])
        got = page.evaluate("(q) => window.__pv.at(q)", [[spot[0], spot[1], thick]])[0]
        check("3D colour is the colour of the scale", _near(got, want[:3], 6), (got, want, spot))

        def hover_pv():
            box = page.locator("#pcbPvCanvas3d" if js("p.mode") == "3d" else "#pcbPvCanvas2d").bounding_box()
            u, w = page.evaluate("(q) => window.__pv.place(...q)", [spot[0], spot[1], thick])
            page.mouse.move(box["x"] + u - 2, box["y"] + w)
            page.mouse.move(box["x"] + u, box["y"] + w)
            page.wait_for_timeout(60)
            return page.locator("#pcbPvTip").inner_text() if page.locator("#pcbPvTip").is_visible() else ""

        tip = hover_pv()
        # the pointer sits on whole pixels: allow the neighbouring cells
        near = js("(() => { const m = s.map.layers.get('F.Cu'), i = Math.floor((arg[0] - m.x0) / m.dx), j = Math.floor((arg[1] - m.y0) / m.dy), a = []; for (let q = -1; q < 2; q++) for (let r = -1; r < 2; r++) { const k = m.values[(j + q) * m.nx + i + r]; if (k !== null) a.push(k); } return [Math.min(...a), Math.max(...a)]; })()", spot)
        eps = 0.51 * 10**-js("s.map.digits")
        check("value under the pointer in 3D", tip and near[0] - eps <= shown(tip) <= near[1] + eps, (tip, near))
        shot("sicaklik_3b_ust")
        page.click("#pcbPvBottom")
        shot("sicaklik_3b_alt")
        page.click("#pcbPvFit")
        page.select_option("#pcbPvMap", "voltage")
        check("map chosen in the preview", js("s.map.kind") == "voltage" and "Voltage" in page.locator("#pcbPvLegend").inner_text())
        page.wait_for_timeout(100)
        shot("gerilim_3b")
        page.select_option("#pcbPvMap", "density")
        page.wait_for_timeout(100)
        shot("akim_yogunlugu_3b")
        page.select_option("#pcbPvMap", "temperature")
        page.keyboard.press("2")
        page.click("#pcbPvTop")
        got = page.evaluate("(q) => window.__pv.at(q)", [[spot[0], spot[1], 0]])[0]
        check("realistic 2D colour is the colour of the scale", _near(got, want[:3], 3), (got, want))
        tip = hover_pv()
        check("value under the pointer in realistic 2D", tip and near[0] - eps <= shown(tip) <= near[1] + eps, (tip, near))
        page.locator("#pcbPvMapOpacity").fill("65")
        page.locator("#pcbPvMapOpacity").dispatch_event("input")
        page.wait_for_timeout(80)
        shot("sicaklik_gercekci_2b")
        page.select_option("#pcbPvMap", "")
        got = page.evaluate("(q) => window.__pv.at(q)", [[spot[0], spot[1], 0]])[0]
        check("map can be turned off", not _near(got, want[:3], 3) and not page.locator("#pcbPvLegend").is_visible(), got)
        page.click("#pcbPvClose")

        # 6) effect on the SiPM: heat, voltage drop and parasitics, each number from the server
        tab("sipm")
        fill({"sipm.temp.kind": "pad"})
        fill({
            "sipm.input_net": "det_in", "sipm.temp.pad": "D_SIPM.K", "sipm.vbr": "20..25", "sipm.vbr_source": "illustrative",
            "sipm.dcr": "8", "sipm.dcr_source": "illustrative",
        })
        page.click('#pcbSimBody [data-sim-add="sipm.drops"]')
        fill({"sipm.drops.0.kind": "given"})
        fill({"sipm.drops.0.loss_mv": "10..20"})
        fill({"sipm.drops.0.source": "illustrative"})
        sipm = solve()
        check("SiPM result", errors() == "" and page.locator("#pcbSimMetrics").count() == 1, errors())
        rows = page.eval_on_selector_all("#pcbSimMetrics tbody tr", "els => els.map((e) => [e.dataset.metric, ...[...e.cells].map((c) => c.textContent)])")
        nominal = {m["key"]: m for q in sipm["scenarios"] if q["id"] == "nominal" for m in q["metrics"]}
        both = {m["key"]: m for q in sipm["scenarios"] if q["id"] == "all" for m in q["metrics"]}
        check("every metric has a row", [r[0] for r in rows] == list(both), rows)
        for key, _, before, after, _ in rows:
            for side, cell in ((nominal, before), (both, after)):
                want_range = side[key].get("range")
                if want_range:
                    parts = [float(q) for q in cell.split(" … ")]
                    ok = abs(parts[0] - want_range[0]) <= 1e-3 * abs(want_range[0]) and abs(parts[-1] - want_range[1]) <= 1e-3 * abs(want_range[1])
                    check(f"SiPM {key}", ok, (cell, want_range))
                else:
                    check(f"SiPM {key} says it was not computed", cell and not any(c.isdigit() for c in cell), cell)
        warning = (sipm.get("timing_warning") or {}).get("message")
        check("timing warning is shown", not warning or warning["en"] in page.locator("#pcbSimTiming").inner_text(), warning)
        sipm_en_text = page.locator("#pcbSimBody").inner_text()
        check("SM.7(2) EN source labels shown", "thermal: D_SIPM.K" in sipm_en_text and "illustrative" in sipm_en_text, sipm_en_text[:300])
        shot("sipm_etkisi")
        page.select_option("#pcbSimScenario", "heat")
        check("one contribution alone", "eat" in page.locator("#pcbSimMetrics thead").inner_text())

        # 7) power tree: an overloaded regulator is marked
        tab("power")
        page.click('#pcbSimBody [data-sim-add="power.sources"]')
        fill({"power.sources.0.id": "J1", "power.sources.0.voltage_v": "12", "power.sources.0.max_current_a": "1"})
        page.click('#pcbSimBody [data-sim-add="power.regulators"]')
        fill({"power.regulators.0.kind": "ldo"})
        fill({
            "power.regulators.0.id": "U5V", "power.regulators.0.upstream": "J1", "power.regulators.0.vout_v": "5",
            "power.regulators.0.max_current_a": "0.1", "power.regulators.0.quiescent_current_a": "0.005", "power.regulators.0.dropout_v": "1.1",
        })
        page.click('#pcbSimBody [data-sim-add="power.loads"]')
        fill({"power.loads.0.id": "TIA", "power.loads.0.upstream": "U5V", "power.loads.0.current_a": "0.03..0.05"})
        tree = solve()
        check("power tree", errors() == "" and page.locator("#pcbSimTree [data-node]").count() == 3, errors())
        check("nesting follows the feeds", page.locator('#pcbSimTree [data-node="J1"] [data-node="U5V"] [data-node="TIA"]').count() == 1)
        check("no violation is said", not tree["violations"] and page.locator("#pcbSimBody .pcb-sim-ok").count() == 1, tree["violations"])
        shot("guc_agaci")
        fill({"power.loads.0.current_a": "0.2"})
        tree = solve()
        check("overload is marked", tree["violations"] and page.locator('#pcbSimTree [data-node="U5V"].over').count() == 1, tree["violations"])
        shot("guc_agaci_asim")
        page.click("#pcbEdUndoBtn")

        # PLAN.md audit fix: power tree battery life inputs & outputs in EN and TR
        page.check('[data-f="power.sources.0.is_battery"]')
        fill({"power.sources.0.battery.capacity_mah": "2000", "power.sources.0.battery.usable_fraction": "0.85"})
        page.click('#pcbSimBody [data-sim-add="power.sources.0.battery.profile"]')
        page.click('#pcbSimBody [data-sim-add="power.sources.0.battery.profile"]')
        fill({
            "power.sources.0.battery.profile.0.name": "active",
            "power.sources.0.battery.profile.0.duty_fraction": "0.25",
            "power.sources.0.battery.profile.0.default_scale": "1",
            "power.sources.0.battery.profile.1.name": "sleep",
            "power.sources.0.battery.profile.1.duty_fraction": "0.75",
            "power.sources.0.battery.profile.1.default_scale": "0.1",
        })
        bat_tree = solve()
        check("PLAN battery life solved", errors() == "" and len(bat_tree.get("batteries", [])) == 1, errors())
        bat_en = page.locator("#pcbSimBody").inner_text()
        check("PLAN battery life shown in EN", "Battery life: J1" in bat_en and "Estimated runtime (charge)" in bat_en, bat_en[:400])
        page.click("#btnLangTr")
        bat_tr = page.locator("#pcbSimBody").inner_text()
        check("PLAN battery life shown in TR", "Pil ömrü: J1" in bat_tr and "Tahmini ömür (kapasite)" in bat_tr, bat_tr[:400])
        page.click("#btnLangEn")
        page.uncheck('[data-f="power.sources.0.is_battery"]')

        # 8) advice: apply, check with a new solve that the board does what was stated, undo
        tab("advice")
        advice = solve()
        items = advice["recommendations"]
        check("there is board advice", errors() == "" and items and all(q.get("patch") for q in items), (errors(), len(items)))
        shot("oneri")
        item = items[0]
        before = raw()
        page.click(f'[data-sim-apply="{item["id"]}"]')
        after = raw()
        check("the board changed", after != before and after["simulation"] == before["simulation"])
        check("advice is out of date after the change", js("s.isStale('advice') && s.isStale('dc')"))
        shot("oneri_uygulandi")
        tab("dc")
        solve()
        # advice compares before and after on the pitch of the first solution: ask for that pitch
        doc = raw()
        config = {**RAIL_CONFIG, "grid_pitch_mm": dc["mesh"]["pitch_mm"]}
        again = page.request.post(f"{base}/api/pcb/sim/dc", data={"doc": doc, "config": config}).json()
        top = [again["loads"][0]["drop_mv"], item["primary_metric"]["after"]]
        check("the board gives the stated value", item["primary_metric"]["key"] == "max_drop_mv" and all(abs(a - b) <= 1e-9 * abs(b) for a, b in zip(*top)), top)
        tab("advice")
        page.click(f'[data-sim-undo="{item["id"]}"]')
        check("undo of the advice is exact", raw() == before)
        check("advice is valid again", js("!s.isStale('advice')") and page.locator(f'[data-sim-apply="{item["id"]}"]').is_enabled())
        page.uncheck('[data-f="advice.dc"]')
        page.check('[data-f="advice.power"]')
        fill({"advice.buck.efficiency": "0.85..0.9", "advice.buck.dropout_v": "1", "advice.buck.quiescent_current_a": "0.001", "advice.buck.source": "illustrative"})
        advice = solve()
        check("buck advice", errors() == "" and len(advice["recommendations"]) == 1, (errors(), advice["recommendations"]))
        # SM.7 (3) EN: Buck advice on TIA rail shows switching ripple/noise warning, NOT MEASURED, and loss-only badge
        adv_card_en = page.locator(".pcb-sim-advice").first.inner_text()
        check("SM.7(3) EN buck warning and NOT MEASURED", "ripple" in adv_card_en.lower() and "noise" in adv_card_en.lower() and "NOT MEASURED" in adv_card_en, adv_card_en)
        check("SM.7(3) EN TIA rail marked loss only", "loss only" in adv_card_en.lower() and page.locator(".pcb-sim-scope").is_visible(), adv_card_en)
        # Non-SiPM/non-preamp rail still warns on switching ripple/noise + NOT MEASURED without loss-only tag
        generic_adv = page.request.post(
            f"{base}/api/pcb/sim/advice",
            data={
                "config": {
                    "power_tree": {
                        "power_tree": {
                            "sources": [{"id": "J1", "voltage_v": 12, "max_current_a": 1}],
                            "regulators": [{"id": "U3V3", "upstream": "J1", "kind": "ldo", "vout_v": 3.3, "max_current_a": 0.5, "quiescent_current_a": 0.005, "dropout_v": 1.0}],
                            "loads": [{"id": "L_MCU", "upstream": "U3V3", "current_a": 0.1}],
                        },
                        "replacement_buck": {"efficiency": 0.9, "dropout_v": 0.5, "quiescent_current_a": 0.001, "source": "illustrative"},
                    }
                }
            },
        ).json()
        g_rec = generic_adv["recommendations"][0]
        check("SM.7(3) generic rail warns without loss-only scope", g_rec.get("scope_note") is None and "ÖLÇÜLMEDİ" in g_rec["warnings"][0]["tr"] and "NOT MEASURED" in g_rec["warnings"][0]["en"], g_rec)
        page.click("[data-sim-apply]")
        reg = raw()["simulation"]["power"]["regulators"][0]
        check("regulator is a buck now", reg["kind"] == "buck" and reg["efficiency"] == "0.85..0.9" and reg["id"] == "U5V", reg)
        tab("power")
        tree = solve()
        said = advice["recommendations"][0]["primary_metric"]["after"]
        lost = tree["totals"]["total_loss_w"]
        check("power tree gives the stated loss", all(abs(a - b) <= 1e-6 * abs(b) for a, b in zip(lost, said)), (lost, said))
        tab("advice")
        page.click("[data-sim-undo]")
        check("undo restores the LDO", raw()["simulation"]["power"]["regulators"][0]["kind"] == "ldo")

        # 9) layout, language, contrast
        page.select_option("#pcbSimMapKind", "temperature")
        for size in ((1366, 768), (1920, 1080)):
            page.set_viewport_size({"width": size[0], "height": size[1]})
            for lang in ("En", "Tr"):
                page.click(f"#btnLang{lang}")
                for name in ("dc", "thermal", "power", "sipm", "advice"):
                    tab(name)
                    page.wait_for_timeout(60)
                    bad = page.evaluate(LAYOUT)
                    check(f"layout {size[0]} {lang} {name}", not bad, bad[:6])
                    bad = page.evaluate(CONTRAST)
                    check(f"contrast {size[0]} {lang} {name}", not bad, bad[:6])
                    if size == (1366, 768):
                        if name == "thermal":
                            lt = page.locator("#pcbSimLegend .pcb-sim-legend-title").inner_text()
                            op_lbl = page.locator(".pcb-sim-opacity").inner_text()
                            if lang == "Tr":
                                check("SM.7(1) TR hottest title", "en sıcak durum" in lt and "h alt sınırı" in lt, lt)
                                check("SM.7(4) TR opacity label", "Saydamlık" in op_lbl and "65 %" in op_lbl, op_lbl)
                                page.locator("#pcbSimMapOpacity").fill("40")
                                page.locator("#pcbSimMapOpacity").dispatch_event("input")
                                check("SM.7(4) TR opacity slider updates readout", page.locator("#pcbSimMapOpacityVal").inner_text() == "40 %", page.locator("#pcbSimMapOpacityVal").inner_text())
                                page.locator("#pcbSimMapOpacity").fill("65")
                                page.locator("#pcbSimMapOpacity").dispatch_event("input")
                                if trk_probe:
                                    on_px_tr = js("(() => { const r = v.canvas.getBoundingClientRect(), q = v.worldToScreen(...arg); return [r.left + q[0], r.top + q[1]]; })()", trk_probe["on"])
                                    page.mouse.click(on_px_tr[0], on_px_tr[1])
                                    check("SM.7(4) TR track click-selectable under thermal heatmap", js("v.selected?.entityType") == "track", js("v.selected?.entityType"))
                                    page.keyboard.press("Escape")
                                page.select_option("#pcbSimMapCase", "coldest")
                                lt_c = page.locator("#pcbSimLegend .pcb-sim-legend-title").inner_text()
                                check("SM.7(1) TR coldest title", "en soğuk durum" in lt_c and "h üst sınırı" in lt_c, lt_c)
                                shot("thermal_cold_1366_tr")
                                page.select_option("#pcbSimMapCase", "hottest")
                            else:
                                check("SM.7(1) EN hottest title", "hottest case" in lt and "h lower bound" in lt, lt)
                                check("SM.7(4) EN opacity label", "Opacity" in op_lbl and "65 %" in op_lbl, op_lbl)
                        elif name == "sipm":
                            body_txt = page.locator("#pcbSimBody").inner_text()
                            if lang == "Tr":
                                check("SM.7(2) TR SiPM source labels translated", "ısıl çözüm: D_SIPM.K" in body_txt and "temsilî" in body_txt, body_txt[:400])
                                check("SM.7(2) TR no English source labels left", "thermal:" not in body_txt and "illustrative" not in body_txt, body_txt[:400])
                            else:
                                check("SM.7(2) EN SiPM source labels", "thermal: D_SIPM.K" in body_txt and "illustrative" in body_txt, body_txt[:400])
                        elif name == "advice":
                            adv_txt = page.locator(".pcb-sim-advice").first.inner_text()
                            assume_txt = page.locator(".pcb-sim-assume").first.text_content()
                            if lang == "Tr":
                                check("SM.7(3) TR buck warning, OLCULMEDI, and loss-only", "dalgalanma" in adv_txt.lower() and "gürültü" in adv_txt.lower() and "ÖLÇÜLMEDİ" in adv_txt and "yalnız kayıp açısından" in adv_txt.lower(), adv_txt)
                                check("SM.7(2) TR advice assumption translated", "temsilî" in assume_txt and "illustrative" not in assume_txt, assume_txt)
                            else:
                                check("SM.7(3) EN buck warning, NOT MEASURED, and loss-only", "ripple" in adv_txt.lower() and "noise" in adv_txt.lower() and "NOT MEASURED" in adv_txt and "loss only" in adv_txt.lower(), adv_txt)
                    if lang == "Tr":
                        shot(f"{name}_{size[0]}_tr")
        page.click("#pcbEdPreviewBtn")
        page.keyboard.press("3")
        page.wait_for_timeout(100)
        shot("sicaklik_3b_1920_tr")
        page.set_viewport_size({"width": 1366, "height": 768})
        page.wait_for_timeout(100)
        fits = page.evaluate("() => { const a = document.getElementById('pcbPvLegend').getBoundingClientRect(), b = document.getElementById('pcbEdPreview').getBoundingClientRect(), c = document.querySelector('.pcb-pv-stage').getBoundingClientRect(); return a.left >= b.left && a.right <= b.right && a.top >= b.top && a.bottom <= c.top + 1; }")
        check("scale is inside the preview and off the board", fits)
        page.click("#pcbPvClose")

        # beside the schematic the panel makes room; its button brings it back
        page.click("#btnLangEn")
        page.locator(".pcb-sch-switch button", has_text="Both").click()
        check("no panel beside the schematic", not page.locator("#pcbEdSim").is_visible() and page.locator("#pcbSchCanvas").is_visible() and js("v.overlay === null"))
        shot("sema_ile_yan_yana")
        page.click("#pcbEdSimBtn")
        check("the button brings the panel back", page.locator("#pcbEdSim").is_visible() and not page.locator("#pcbSchCanvas").is_visible())

        # 10) closing gives the dock back, a new document drops the results
        page.click("#pcbSimClose")
        check("right dock is back", page.locator(".pcb-ed-main:not(.pcb-sch-main) > .pcb-ed-right").is_visible() and js("v.overlay === null"))
        page.evaluate("() => window.__dfPcbEditor.loadExample('tia_carrier')")
        page.wait_for_function("() => !window.__dfPcbEditor.getDoc().raw.simulation")
        check("a new document has no results", js("Object.keys(s.results).length === 0 && s.map === null"))
        check("only the asked refusal", len(refused) == 1, refused)
    except Exception as exc:  # a step that cannot go on is a failure, the server still gets closed
        failures.append(f"SM.5 stopped: {exc}")
        if shots and context:
            try:
                page.screenshot(path=os.path.join(tempfile.gettempdir(), "SM.5_stopped.png"))
            except Exception as shot_exc:
                failures.append(f"SM.5 no screenshot of the stop: {shot_exc}")
    finally:
        if context:
            context.close()
        proc.terminate()
        try:
            proc.wait(timeout=5)
        except Exception:
            proc.kill()
        shutil.rmtree(tmp, ignore_errors=True)
    return failures


def main():
    from playwright.sync_api import sync_playwright

    from playwright_smoke import find_server_binary, launch_browser

    ap = argparse.ArgumentParser()
    ap.add_argument("--server")
    ap.add_argument("--port", type=int, default=8821)
    ap.add_argument("--shots", help="folder for screenshots")
    a = ap.parse_args()
    with sync_playwright() as p:
        browser = launch_browser(p)
        failures = run_sim_step(browser, find_server_binary(REPO, a.server), a.port, a.shots)
        browser.close()
    for f in failures:
        print(f"  [ASSERT] {f}")
    print(f"PLAYWRIGHT_SIM_RESULT={'FAIL' if failures else 'PASS'}")
    return 1 if failures else 0


if __name__ == "__main__":
    sys.exit(main())
