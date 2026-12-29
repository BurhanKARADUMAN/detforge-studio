#!/usr/bin/env python3
"""Offline Playwright test of the realistic 2D and interactive 3D board preview (PE.8).

Uses its own `df-server` like `playwright_parts.py` (temporary root, hand-written sample parts,
unusable proxy). Colors, holes and the mirrored bottom side are read back from the pixels of both
canvases at board coordinates; the 3D model is the hand-written OBJ of the sample part.
Called by `playwright_smoke.py`; also runs alone: `python tools/playwright_preview.py [--shots DIR]`.
"""

import argparse
import os
import shutil
import sys
import tempfile

from playwright_parts import REPO, _start

# Pixel of the visible canvas at a board position [x, y, z], as [r, g, b, a], or null when outside.
HELPERS = """() => {
  const ed = window.__dfPcbEditor;
  const image = () => {
    const p = ed.getPreview();
    p.renderNow();
    const src = p.mode === '2d' ? p.c2 : p.c3;
    const c = document.createElement('canvas');
    c.width = src.width; c.height = src.height;
    const g = c.getContext('2d', { willReadFrequently: true });
    g.drawImage(src, 0, 0);
    return { g, w: c.width, h: c.height };
  };
  const place = (x, y, z) => {
    const p = ed.getPreview();
    if (p.mode === '2d') {
      const k = p.side === 'bottom' ? -1 : 1;
      return [0.5 * p.c2.clientWidth + k * (x - p.cam2.cx) * p.cam2.s, 0.5 * p.c2.clientHeight - (y - p.cam2.cy) * p.cam2.s];
    }
    const { back, right, up, eye } = p.board._basis();
    const d = [x - eye[0], y - eye[1], z - eye[2]];
    const dot = (v) => v[0] * d[0] + v[1] * d[1] + v[2] * d[2];
    const f = 0.5 * p.c3.clientHeight / Math.tan(20 * Math.PI / 180) / -dot(back);
    return [0.5 * p.c3.clientWidth + dot(right) * f, 0.5 * p.c3.clientHeight - dot(up) * f];
  };
  window.__pv = {
    place,
    at: (pts) => {
      const { g, w, h } = image();
      const p = ed.getPreview();
      const r = w / (p.mode === '2d' ? p.c2 : p.c3).clientWidth;
      return pts.map(([x, y, z]) => {
        const [u, v] = place(x, y, z || 0).map((q) => Math.floor(q * r));
        return u < 0 || v < 0 || u >= w || v >= h ? null : [...g.getImageData(u, v, 1, 1).data];
      });
    },
    grid: () => {
      const { g, w, h } = image();
      const d = g.getImageData(0, 0, w, h).data;
      const out = [];
      for (let j = 0; j < 40; j++) for (let i = 0; i < 60; i++) {
        const k = 4 * (Math.floor((j + 0.5) * h / 40) * w + Math.floor((i + 0.5) * w / 60));
        out.push(d[k], d[k + 1], d[k + 2]);
      }
      return out;
    },
  };
}"""

LAYOUT = """() => {
  const root = document.getElementById('pcbEdPreview');
  const box = root.getBoundingClientRect();
  const out = [];
  const seen = [...root.querySelectorAll('.pcb-pv-bar > *')].filter((e) => e.offsetWidth && !e.matches('.pcb-ed-st-sep, .pcb-ed-top-spacer'));
  const rects = seen.map((e) => [e.id || e.textContent.slice(0, 20), e.getBoundingClientRect()]);
  rects.forEach(([n, a], i) => {
    if (a.left < box.left - 1 || a.right > box.right + 1) out.push(`outside: ${n}`);
    for (const [m, b] of rects.slice(i + 1)) {
      if (a.left < b.right - 1 && b.left < a.right - 1 && a.top < b.bottom - 1 && b.top < a.bottom - 1) out.push(`overlap: ${n} / ${m}`);
    }
  });
  for (const e of root.querySelectorAll('button, .pcb-pv-row, .pcb-pv-row > *, .pcb-pv-note, #pcbPvList')) {
    if (e.offsetWidth && e.scrollWidth > e.clientWidth + 1 && getComputedStyle(e).display !== 'inline') out.push(`cut: ${e.id || e.textContent.slice(0, 40)}`);
  }
  return out.concat(root.innerText.match(/\\bpv[A-Z]\\w+/g) || []);
}"""


def _rgb(text):
    return [int(text[i:i + 2], 16) for i in (1, 3, 5)]


def _near(px, want, tol):
    return px is not None and all(abs(a - b) <= tol for a, b in zip(px, want))


def _record_http_error(resp, failures):
    """Record 4xx/5xx status and URL without calling blocking resp.text() in sync event handlers."""
    status = getattr(resp, "status", 0)
    if status >= 400:
        failures.append(f"PE.8 HTTP {status}: {getattr(resp, 'url', '')}")


def run_preview_step(browser, server_bin, port, shots=None, info=None):
    """Runs the whole flow; returns the list of failures (empty = pass)."""
    failures = []
    info = info if info is not None else {}
    tmp = tempfile.mkdtemp(prefix="df_preview_ui_")
    root = os.path.join(tmp, "root")
    os.makedirs(root)
    for d in ("examples", "library", "calibration", "validation"):
        shutil.copytree(os.path.join(REPO, d), os.path.join(root, d), ignore=shutil.ignore_patterns("user_parts", "user_projects"))
    proc, port = _start(server_bin, port, root, os.path.join(tmp, "settings", "parts_settings.json"))
    base = f"http://127.0.0.1:{port}"
    contexts = []

    def check(name, ok, detail=""):
        if not ok:
            failures.append(f"PE.8 {name}: {detail}")

    def open_page(size, script=None):
        context = browser.new_context(viewport={"width": size[0], "height": size[1]})
        contexts.append(context)
        if script:
            context.add_init_script(script)
        page = context.new_page()
        page.on("pageerror", lambda e: failures.append(f"PE.8 page error: {e}"))
        page.on("console", lambda m: failures.append(f"PE.8 console: {m.text}") if m.type == "error" else None)
        page.on("response", lambda r: _record_http_error(r, failures))
        page.goto(f"{base}/?lang=en", wait_until="networkidle", timeout=30000)
        page.click("#btnLangEn")
        page.click("#catBtnAll")
        page.click('.tab[data-tab="pcb"]')
        page.wait_for_function("() => (window.__dfPcbEditor?.getDoc()?.parts?.length || 0) >= 4", timeout=30000)
        page.evaluate(HELPERS)
        return page

    try:
        page = open_page((1366, 768))

        def shot(name, target=None):
            if shots:
                os.makedirs(shots, exist_ok=True)
                (target or page).screenshot(path=os.path.join(shots, f"PE.8_{name}.png"))

        def stats():
            return page.evaluate("() => window.__dfPcbEditor.getPreview().stats()")

        def pixels(points):
            return page.evaluate("(p) => window.__pv.at(p)", points)

        def grid():
            return page.evaluate("() => window.__pv.grid()")

        def changed(a, b):
            n = len(a) // 3
            return sum(max(abs(a[3 * i + k] - b[3 * i + k]) for k in range(3)) > 12 for i in range(n)) / n

        # The example has no drilled pad: add one hand-written through-hole part on a free spot
        page.evaluate(
            """() => {
              const e = window.__dfPcbEditor, raw = JSON.parse(JSON.stringify(e.getDoc().raw));
              raw.footprints.TH1 = { name: 'TH1', pads: [{ num: '1', kind: 'thru_hole', shape: 'circle', x: 0, y: 0, w: 2, h: 2, drill: 1, rot: 0, layers: ['F.Cu', 'B.Cu', 'F.Mask', 'B.Mask'] }] };
              raw.parts.push({ ...raw.parts[0], id: 'TP1', refdes: 'TP1', footprint_ref: 'TH1', side: 'top', x: 28, y: 20, rot: 0, locked: false, pin_nets: {} });
              e.loadDoc(raw);
            }"""
        )
        # What the document says, straight from its own data
        spots = page.evaluate(
            """() => {
              const d = window.__dfPcbEditor.getDoc();
              const drilled = d.pads.filter((p) => p.drill > 0).sort((a, b) => b.drill - a.drill)[0];
              const smd = d.pads.filter((p) => p.kind === 'smd' && p.layers.includes('F.Cu') && p.layers.includes('F.Mask'))
                .sort((a, b) => b.w * b.h - a.w * a.h)[0];
              const xs = d.outlinePoly.map((p) => p[0]), ys = d.outlinePoly.map((p) => p[1]);
              return { drilled: drilled && [drilled.x, drilled.y], ring: drilled && [drilled.x + 0.25 * (Math.min(drilled.w, drilled.h) + drilled.drill), drilled.y],
                smd: smd && [smd.x, smd.y], box: [Math.min(...xs), Math.min(...ys), Math.max(...xs), Math.max(...ys)],
                thick: d.raw.board.thickness_mm, finish: d.raw.board.stackup.surface_finish, raw: JSON.stringify(d.raw) };
            }"""
        )
        check("example has a drilled and an SMD pad", spots["drilled"] and spots["smd"], (spots["drilled"], spots["smd"]))
        x0, y0, x1, y1 = spots["box"]
        before = spots["raw"]

        # 1) Alt+3 on the canvas opens the 3D view
        page.locator("#pcbEdCanvas").focus()
        page.keyboard.press("Alt+3")
        page.wait_for_selector("#pcbPvCanvas3d", state="visible", timeout=10000)
        s = stats()
        check("3D view is ready", s["mode"] == "3d" and s["webgl"] and s["thickness"] == spots["thick"], s)
        first = grid()
        back = [first[0], first[1], first[2]]
        filled = sum(not _near(first[3 * i:3 * i + 3], back, 6) for i in range(len(first) // 3)) / (len(first) // 3)
        check("3D view is not empty", filled > 0.15, filled)
        kinds = {p["refdes"]: p["kind"] for p in s["parts"]}
        check("every part is listed", page.locator("#pcbPvList .pcb-pv-row").count() == len(kinds) >= 4, kinds)
        for p in s["parts"]:
            text = page.locator(f'#pcbPvList [data-part="{p["refdes"]}"]').inner_text()
            want = {"generated": "Generated body", "none": "No body", "obj": "Downloaded model"}[p["kind"]]
            check(f"label of {p['refdes']}", want in text and (p["kind"] != "generated" or "representative" in text), text)
        shot("3d_1366_en")

        # 2) rotate, zoom and pan with the pointer
        box = page.locator("#pcbPvCanvas3d").bounding_box()
        cx, cy = box["x"] + box["width"] / 2, box["y"] + box["height"] / 2

        def drag(dx, dy, button="left"):
            page.mouse.move(cx, cy)
            page.mouse.down(button=button)
            page.mouse.move(cx + dx, cy + dy, steps=4)
            page.mouse.up(button=button)

        cam = stats()["cam"]
        drag(120, 0)
        turned = stats()["cam"]
        check("drag rotates", abs(turned["yaw"] - cam["yaw"]) > 0.5 and turned["dist"] == cam["dist"] and changed(first, grid()) > 0.05, turned)
        page.mouse.wheel(0, -300)
        page.wait_for_timeout(80)
        check("wheel zooms in", stats()["cam"]["dist"] < cam["dist"], stats()["cam"])
        drag(60, 30, "right")
        panned = stats()["cam"]
        check("right drag pans", panned["target"] != turned["target"] and panned["yaw"] == turned["yaw"], panned)
        page.keyboard.press("Home")
        check("Home shows the whole board again", stats()["cam"] == cam, stats()["cam"])

        # 3) straight from above: pad finish, mask color, through hole; from below mirrored
        page.click("#pcbPvTop")
        thick = spots["thick"]
        hole, ring = [*spots["drilled"], 0.5 * thick], [*spots["ring"], thick]
        corners = page.evaluate("([a, b, z]) => [window.__pv.place(...a, z), window.__pv.place(...b, z)]", [[x0, y0], [x1, y1], thick])
        check("top view: x to the right, y up", corners[0][0] < corners[1][0] and corners[0][1] > corners[1][1], corners)
        for w in range(2):
            check("top view: whole board on screen", 0 <= corners[w][0] <= box["width"] and 0 <= corners[w][1] <= box["height"], corners)
        page.select_option("#pcbPvFinish", "gold")
        gold = pixels([ring, hole])
        check("3D pad is gold", _near(gold[0], _rgb("#dcb65c"), 40) and gold[0][2] < gold[0][0] - 60, gold)
        check("3D hole goes through the board", _near(gold[1], back, 30), gold)
        page.select_option("#pcbPvFinish", "hasl")
        check("3D pad is tin", _near(pixels([ring])[0], _rgb("#cbd0d4"), 40), pixels([ring]))
        green = grid()
        page.select_option("#pcbPvMask", "red")
        check("mask color changes the 3D board", changed(green, grid()) > 0.1)
        shot("3d_ust_kirmizi_hasl")
        page.click("#pcbPvBottom")
        s = stats()
        corners = page.evaluate("([a, b, z]) => [window.__pv.place(...a, z), window.__pv.place(...b, z)]", [[x0, y0], [x1, y1], 0])
        check("bottom view is mirrored", s["side"] == "bottom" and corners[0][0] > corners[1][0] and corners[0][1] > corners[1][1], corners)
        check("bottom button is on", page.locator("#pcbPvBottom").get_attribute("aria-pressed") == "true")
        shot("3d_alt")

        # 4) realistic 2D: exact colors at document positions, holes stay open
        page.keyboard.press("2")
        page.wait_for_selector("#pcbPvCanvas2d", state="visible", timeout=5000)
        page.click("#pcbPvTop")
        for choice, color in (("gold", "#dcb65c"), ("hasl", "#cbd0d4")):
            page.select_option("#pcbPvFinish", choice)
            px = pixels([spots["smd"], spots["ring"], spots["drilled"]])
            check(f"2D pads are {choice}", _near(px[0], _rgb(color), 4) and _near(px[1], _rgb(color), 4), px)
            check("2D hole is open", px[2][3] == 0, px)
        seen = set()
        for mask in ("green", "red", "blue", "black", "white", "yellow", "purple"):
            page.select_option("#pcbPvMask", mask)
            own = page.evaluate("() => window.__dfPcbEditor.getPreview().stats().mask")
            tones = [tuple(_rgb(own["base"])), tuple(_rgb(own["copper"]))]
            view = grid()
            share = sum(any(_near(view[3 * i:3 * i + 3], t, 4) for t in tones) for i in range(len(view) // 3)) / (len(view) // 3)
            check(f"2D mask {mask}", share > 0.1, share)
            seen.add(tones[0])
        check("mask colors differ", len(seen) == 7, seen)
        page.select_option("#pcbPvMask", "green")
        page.select_option("#pcbPvFinish", "gold")
        shot("2d_ust")
        top = pixels([spots["smd"]])[0]
        page.keyboard.press("f")
        check("F shows the other side", stats()["side"] == "bottom")
        check("SMD pad of the top is not on the bottom", not _near(pixels([spots["smd"]])[0], top[:3], 4), pixels([spots["smd"]]))
        corners = page.evaluate("([a, b]) => [window.__pv.place(...a), window.__pv.place(...b)]", [[x0, y0], [x1, y1]])
        check("2D bottom is mirrored", corners[0][0] > corners[1][0], corners)
        shot("2d_alt")

        # 5) the look is kept in the browser, the document is not touched; Esc goes back
        raw = page.evaluate("() => JSON.stringify(window.__dfPcbEditor.getDoc().raw)")
        check("document is unchanged", raw == before)
        check("look is remembered", page.evaluate("() => JSON.parse(localStorage.getItem('df_pcb_look'))") == {"mask": "green", "finish": "gold"})
        page.keyboard.press("Escape")
        check("Esc returns to the editor", not page.locator("#pcbEdPreview").is_visible() and page.evaluate("() => document.activeElement.id") == "pcbEdCanvas")

        # 6) the preview follows edits and undo while it is open
        page.click("#pcbEdPreviewBtn")
        page.wait_for_selector("#pcbEdPreview", state="visible", timeout=5000)
        page.keyboard.press("3")
        count = len(stats()["parts"])
        page.evaluate("() => { const e = window.__dfPcbEditor; e.selectPartByRefdes(e.getDoc().parts.find((p) => !p.locked).refdes); e.getTools().remove(); }")
        check("removed part leaves the preview", len(stats()["parts"]) == count - 1, stats()["parts"])
        page.click("#pcbEdUndoBtn")
        check("undo brings it back", len(stats()["parts"]) == count, stats()["parts"])
        page.click("#pcbPvClose")

        # 6b) AV.5: covered editor controls stay hidden while preview is open (normal & enlarged),
        #     and become visible & clickable again when preview closes
        page.click("#pcbEdPreviewBtn")
        page.wait_for_selector("#pcbEdPreview", state="visible", timeout=5000)
        av5_tools = ("#pcbToolSelect", "#pcbToolPan", "#pcbToolHighlight", "#pcbToolRoute", "#pcbToolMeasure")
        for sel in (*av5_tools, "#pcbEdLeftbar", "#pcbEdStage", ".pcb-ed-main:not(.pcb-sch-main) > .pcb-ed-right"):
            check(f"AV.5 {sel} hidden under preview", not page.locator(sel).is_visible())
        page.click("#pcbEditorHost .pcb-ed-topbar .df-max-btn")
        page.wait_for_selector("#pcbEditorHost.df-max", timeout=5000)
        for sel in av5_tools:
            check(f"AV.5 {sel} hidden under enlarged preview", not page.locator(sel).is_visible())
        page.click("#pcbPvClose")
        page.wait_for_selector("#pcbEdPreview", state="hidden", timeout=5000)
        for sel, tool_name in zip(av5_tools, ("select", "pan", "highlight", "route", "measure")):
            page.locator(sel).click(timeout=3000)
            cur = page.evaluate("() => window.__dfPcbEditor.getView().tool")
            check(f"AV.5 {sel} clickable after preview close", cur == tool_name, cur)
        page.locator("#pcbToolSelect").click(timeout=3000)
        page.click("#pcbEditorHost .pcb-ed-topbar .df-max-btn")
        page.wait_for_function("() => !document.getElementById('pcbEditorHost').classList.contains('df-max')", timeout=5000)

        # 7) parts from the library: OBJ model, both sides, and bodies without a source
        res = page.evaluate(
            """async () => {
              const r = await fetch('/api/parts/install', { method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify({ provider: 'ornek', id: 'syn-opamp5' }) });
              return r.status;
            }"""
        )
        check("sample part is stored", res == 200, res)
        page.evaluate(
            """() => {
              const e = window.__dfPcbEditor, raw = JSON.parse(JSON.stringify(e.getDoc().raw));
              raw.tracks = []; raw.vias = []; raw.zones = [];
              const src = raw.parts[0];
              const pads = (n) => [-1, 1].map((k, i) => ({ num: String(i + 1), kind: 'smd', shape: 'rect', x: k * n, y: 0, w: 1, h: 1.2, rot: 0, layers: ['F.Cu', 'F.Paste', 'F.Mask'] }));
              const model = 'library/user_parts/ornek/syn-opamp5/model.obj';
              raw.footprints = { BARE: { name: 'BARE', pads: pads(1.5), graphics: [] },
                YARD: { name: 'YARD', pads: pads(1.5), graphics: [], courtyard: { min_x: -3, min_y: -2, max_x: 3, max_y: 2 } } };
              const [x, y] = [e.getDoc().bounds.minX + 8, e.getDoc().bounds.minY + 8];
              const part = (id, ref, side, i, m) => ({ ...src, id, refdes: id, footprint_ref: ref, side, x: x + 9 * i, y, rot: 90, locked: false, pin_nets: {}, model3d: m });
              raw.parts = [part('U1', 'BARE', 'top', 0, model), part('U2', 'BARE', 'bottom', 1, model), part('U3', 'YARD', 'top', 2), part('U4', 'BARE', 'top', 3),
                part('U5', 'YARD', 'top', 4, 'library/user_parts/ornek/absent/model.obj')];
              e.loadDoc(raw);
              e.getPreview().open('3d');
            }"""
        )
        page.wait_for_function(
            """() => { const p = window.__dfPcbEditor.getPreview();
              return [...p.models.values()].length === 2 && [...p.models.values()].every((m) => m.state !== 'loading') && p.stats().parts[0].kind === 'obj'; }""",
            timeout=15000,
        )
        parts = {p["refdes"]: p for p in stats()["parts"]}
        check("body kinds", [parts[k]["kind"] for k in ("U1", "U2", "U3", "U4", "U5")] == ["obj", "obj", "generated", "none", "generated"], parts)
        # the hand-written cube is 1.6 x 3 x 1 mm; the parts are turned by 90 degrees
        size = [round(v, 3) for v in parts["U1"]["size"]]
        check("OBJ size", size == [1.6, 3.0, 1.0], size)
        b1, b2 = parts["U1"]["box"], parts["U2"]["box"]
        check("OBJ stands on the top", abs(b1[2] - thick) < 1e-6 and abs(b1[3] - b1[0] - 3) < 1e-6, b1)
        check("OBJ hangs under the bottom", abs(b2[5]) < 1e-6 and abs(b2[2] + 1) < 1e-6, b2)
        check("courtyard body", parts["U3"]["from"] == "courtyard" and parts["U3"]["size"][:2] == [6, 4], parts["U3"])
        texts = {k: page.locator(f'#pcbPvList [data-part="{k}"]').inner_text() for k in parts}
        check("labels", "Downloaded model" in texts["U1"] and "courtyard" in texts["U3"] and "no body size" in texts["U4"] and "not in the library on this computer" in texts["U5"], texts)
        page.click("#pcbPvTop")
        mid = page.evaluate("(b) => window.__pv.place(0.5 * (b[0] + b[3]), 0.5 * (b[1] + b[4]), b[5])", b1)
        page.mouse.move(box["x"] + mid[0], box["y"] + mid[1])
        tip = page.locator("#pcbPvTip").inner_text() if page.locator("#pcbPvTip").is_visible() else ""
        check("pointer label", tip.startswith("U1 · Downloaded model"), tip)
        bare = pixels([[0.5 * (b1[0] + b1[3]), 0.5 * (b1[1] + b1[4]), b1[5]]])[0]
        check("OBJ is drawn", not any(_near(bare, _rgb(c), 12) for c in ("#0d5a34", "#dcb65c")), bare)
        page.click("#pcbPvFit")
        page.evaluate("() => { const p = window.__dfPcbEditor.getPreview(); p.zoom(1.6); }")
        page.wait_for_timeout(80)
        shot("3d_obj")
        page.click("#pcbPvClose")
        with page.expect_response(lambda r: r.url.endswith("/api/parts/model"), timeout=5000) as again:
            page.click("#pcbEdPreviewBtn")
        check("a missing model is looked up again on open", "absent" in (again.value.request.post_data or ""), again.value.request.post_data)
        page.wait_for_function(
            "() => [...window.__dfPcbEditor.getPreview().models.values()].every((m) => m.state !== 'loading')", timeout=5000
        )
        failures[:] = [
            f for f in failures
            if not (("PE.8 console" in f and "404" in f) or ("PE.8 HTTP 404:" in f and "/api/parts/model" in f))
        ]  # U5: its missing file is part of the test

        # 8) lost WebGL context: a clear message, and the picture comes back with the context
        page.click("#pcbPvFit")
        whole = grid()
        page.evaluate("() => { const c = document.getElementById('pcbPvCanvas3d'); window.__lose = c.getContext('webgl').getExtension('WEBGL_lose_context'); window.__lose.loseContext(); }")
        page.wait_for_selector("#pcbPvMessage", state="visible", timeout=5000)
        page.evaluate("() => window.__lose.restoreContext()")
        page.wait_for_selector("#pcbPvMessage", state="hidden", timeout=5000)
        check("3D view survives a lost context", changed(whole, grid()) < 0.01)
        page.click("#pcbPvClose")

        # 9) a document without a board edge says so
        page.evaluate(
            """() => { const e = window.__dfPcbEditor, raw = JSON.parse(JSON.stringify(e.getDoc().raw));
              raw.board.outline = []; e.loadDoc(raw); e.getPreview().open('3d'); }"""
        )
        text = page.locator("#pcbPvMessage").inner_text()
        check("no board edge", "no closed board edge" in text, text)
        page.click("#pcbPv2d")
        check("no board edge, 2D", page.locator("#pcbPvMessage").is_visible())
        page.click("#pcbPvClose")

        # 10) layout in both languages at both sizes
        page.evaluate("() => window.__dfPcbEditor.loadExample('tia_carrier')")
        for size in ((1366, 768), (1600, 900), (1920, 1080)):
            page.set_viewport_size({"width": size[0], "height": size[1]})
            for lang in ("En", "Tr"):
                page.click(f"#btnLang{lang}")
                for mode in ("3d", "2d"):
                    page.evaluate("(m) => window.__dfPcbEditor.getPreview().open(m)", mode)
                    page.wait_for_timeout(150)
                    bad = page.evaluate(LAYOUT)
                    check(f"layout {size[0]} {lang} {mode}", not bad, bad)
                    bar = page.locator("#pcbEdTopbar").bounding_box()["height"]
                    items = page.evaluate(
                        """() => { const t = document.getElementById('pcbEdTopbar');
                          return [t.clientWidth, ...[...t.children].filter((e) => e.offsetWidth).map((e) => [e.id || e.className, Math.round(e.offsetWidth), e.offsetTop])]; }"""
                    )
                    check(f"top bar is one line, {size[0]} {lang}", bar < 50, (bar, items))
                    if lang == "Tr":
                        shot(f"{mode}_{size[0]}_tr")
        page.click("#pcbPvClose")
        page.click("#pcbEdHelpBtn")
        cut = page.evaluate("() => { const c = document.querySelector('#pcbEdHelpModal .pcb-ed-help-card'); return [c.scrollWidth - c.clientWidth, c.innerText.includes('Alt+3')]; }")
        check("shortcut is in the help list", cut[0] <= 1 and cut[1], cut)
        page.click("#pcbEdHelpClose")

        # 11) time of one 2D frame on the 5,000 pad board, drawing finished (pixel read back)
        info["frame_ms"] = page.evaluate(
            """() => {
              const e = window.__dfPcbEditor, p = e.getPreview();
              e.runPerfBenchmark({ frames: 1, restore: false });
              p.open('2d');
              const t = [];
              for (let i = 0; i < 30; i++) {
                p.zoom(i % 2 ? 1.05 : 1 / 1.05);
                const a = performance.now();
                p.renderNow();
                p.c2.getContext('2d').getImageData(0, 0, 1, 1);
                t.push(performance.now() - a);
              }
              const built = performance.now();
              p.setMode('3d');
              p.renderNow();
              return { median2d: t.sort((a, b) => a - b)[15], open3d: performance.now() - built, pads: e.getDoc().pads.length, tracks: e.getDoc().tracks.length };
            }"""
        )
        check("large board opens in 3D", stats()["webgl"] and len(stats()["parts"]) > 0, info)

        # 12) no WebGL: a clear message, and the 2D view still works
        page = open_page(
            (1366, 768),
            """const real = HTMLCanvasElement.prototype.getContext;
               HTMLCanvasElement.prototype.getContext = function (kind, ...a) { return /webgl/.test(kind) ? null : real.call(this, kind, ...a); };""",
        )
        page.click("#pcbEdPreviewBtn")
        page.wait_for_selector("#pcbPvMessage", state="visible", timeout=5000)
        text = page.locator("#pcbPvMessage").inner_text()
        check("message without WebGL", "needs WebGL" in text and not page.locator("#pcbPvList").is_visible(), text)
        for button in ("#pcbPvTop", "#pcbPvZoomIn", "#pcbPvFit"):
            page.click(button)
        shot("webgl_yok")
        page.click("#pcbPv2d")
        page.select_option("#pcbPvFinish", "gold")
        px = pixels([spots["smd"]])[0]
        check("2D works without WebGL", not page.locator("#pcbPvMessage").is_visible() and _near(px, _rgb("#dcb65c"), 4), px)
    except Exception as exc:  # a step that cannot go on is a failure, the server still gets closed
        failures.append(f"PE.8 stopped: {exc}")
    finally:
        for context in contexts:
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
    ap.add_argument("--port", type=int, default=8823)
    ap.add_argument("--shots", help="folder for screenshots")
    a = ap.parse_args()
    info = {}
    with sync_playwright() as p:
        browser = launch_browser(p)
        failures = run_preview_step(browser, find_server_binary(REPO, a.server), a.port, a.shots, info)
        browser.close()
    for f in failures:
        print(f"  [ASSERT] {f}")
    print(f"frame times: {info.get('frame_ms')}")
    print(f"PLAYWRIGHT_PREVIEW_RESULT={'FAIL' if failures else 'PASS'}")
    return 1 if failures else 0


if __name__ == "__main__":
    sys.exit(main())
