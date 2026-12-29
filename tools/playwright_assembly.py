#!/usr/bin/env python3
"""Offline Playwright test of the detector assembly view (MT.2).

Uses its own `df-server` like `playwright_parts.py`. The sizes come from the example assembly of the
page (marked representative there) and are not measurements. The exported STL is read again here with
an own reader: closed mesh, outward normals, volume.
Called by `playwright_smoke.py`; also runs alone: `python tools/playwright_assembly.py [--shots DIR]`.
"""

import argparse
import math
import os
import shutil
import struct
import sys
import tempfile
from collections import Counter

from playwright_parts import REPO, _start
from playwright_sim import HEAT

# Clipped, overlapping or untranslated things of the assembly mode
LAYOUT = """() => {
  const panel = document.getElementById('pcbAsm'), out = [];
  const box = panel.getBoundingClientRect();
  if (box.right > innerWidth + 1 || box.bottom > innerHeight + 1) out.push(`panel leaves the window: ${box.right} ${box.bottom}`);
  if (document.documentElement.scrollWidth > innerWidth) out.push(`page wider than the window: ${document.documentElement.scrollWidth}`);
  for (const p of panel.querySelectorAll('.pcb-asm-pane')) if (p.offsetWidth && p.scrollWidth > p.clientWidth) out.push(`pane scrolls sideways: ${p.scrollWidth} > ${p.clientWidth}`);
  for (const e of panel.querySelectorAll('button, input, select, p, li, h4, label, span, b, i')) {
    if (!e.offsetWidth) continue;
    const r = e.getBoundingClientRect();
    if (r.left < box.left - 1 || r.right > box.right + 1) out.push(`outside: ${e.id || e.textContent.slice(0, 40)}`);
    if (!e.matches('input, select') && e.scrollWidth > e.clientWidth + 1 && getComputedStyle(e).display !== 'inline') out.push(`cut: ${e.textContent.slice(0, 40)}`);
    if (e.matches('input[type=text]') && e.scrollWidth > e.clientWidth + 1) out.push(`value cut: ${e.dataset.f || e.id} ${e.value}`);
  }
  for (const t of panel.querySelectorAll('.pcb-asm-row, .pcb-asm-line, .pcb-asm-line label, .pcb-asm-tools, .pcb-asm-head, .pcb-asm-choice, .pcb-asm-layer, .pcb-asm-layer label, .pcb-asm-slide, .pcb-asm-check, .pcb-asm-tabs')) {
    const kids = [...t.children].filter((c) => c.offsetWidth).map((c) => c.getBoundingClientRect());
    kids.forEach((a, i) => { for (const b of kids.slice(i + 1)) if (a.left < b.right - 1 && b.left < a.right - 1 && a.top < b.bottom - 1 && b.top < a.bottom - 1) out.push(`overlap in: ${t.textContent.slice(0, 40)}`); });
  }
  const bar = document.querySelector('.pcb-pv-bar'), q = bar.getBoundingClientRect();
  for (const e of bar.children) { const r = e.getBoundingClientRect(); if (e.offsetWidth && (r.right > q.right + 1 || r.left < q.left - 1)) out.push(`outside the bar: ${e.id || e.textContent.slice(0, 30)}`); }
  const badge = document.getElementById('pcbAsmBadge'), s = document.querySelector('.pcb-pv-stage').getBoundingClientRect();
  if (badge.offsetWidth) { const r = badge.getBoundingClientRect(); if (r.right > s.right + 1 || r.bottom > s.bottom + 1 || r.top < s.top - 1) out.push('badge leaves the view'); }
  return out.concat(document.getElementById('pcbEdPreview').innerText.match(/\\basm[A-Z_]\\w+|undefined|NaN|\\[object/g) || []);
}"""

CONTRAST = """() => {
  const lum = (c) => { const f = c.map((v) => { v /= 255; return v <= 0.03928 ? v / 12.92 : ((v + 0.055) / 1.055) ** 2.4; }); return 0.2126 * f[0] + 0.7152 * f[1] + 0.0722 * f[2]; };
  const num = (s) => s.match(/[\\d.]+/g).map(Number);
  const out = [];
  for (const e of document.querySelectorAll('#pcbAsm *, #pcbAsmBadge, .pcb-pv-bar *')) {
    const field = e.matches('input[type=text]');
    if (!e.offsetWidth || e.disabled || !(field || [...e.childNodes].some((n) => n.nodeType === 3 && n.textContent.trim()))) continue;
    let b = e, bg = null;
    while (b && !bg) { const c = num(getComputedStyle(b).backgroundColor); if (c.length < 4 || c[3] > 0.9) bg = c.slice(0, 3); b = b.parentElement; }
    const [x, y] = [lum(num(getComputedStyle(e).color).slice(0, 3)), lum(bg || [255, 255, 255])].sort((a, z) => z - a);
    const k = (x + 0.05) / (y + 0.05);
    if (k < 4.5) out.push(`${e.textContent.slice(0, 30) || e.dataset.f}: ${k.toFixed(2)}`);
  }
  return out;
}"""

# Pixels of the assembly picture: how many are clearly red, and a coarse copy to compare pictures
PIXELS = """() => {
  const a = window.__dfPcbEditor.getPreview().asm;
  a.renderNow();
  const c = document.createElement('canvas');
  [c.width, c.height] = [a.canvas.width, a.canvas.height];
  const g = c.getContext('2d', { willReadFrequently: true });
  g.drawImage(a.canvas, 0, 0);
  const d = g.getImageData(0, 0, c.width, c.height).data;
  let red = 0;
  const grid = [];
  for (let i = 0; i < d.length; i += 4) {
    if (d[i] > 90 && d[i] > 2 * d[i + 1] && d[i] > 2 * d[i + 2]) red += 1;
    if (i % 1012 === 0) grid.push(d[i], d[i + 1], d[i + 2]);
  }
  return { red, grid };
}"""


def read_stl(path):
    """Binary STL -> triangles, open or badly paired edges, wrong normals, volume, extent."""
    with open(path, "rb") as f:
        data = f.read()
    count = struct.unpack_from("<I", data, 80)[0]
    if len(data) != 84 + 50 * count:
        raise ValueError(f"{len(data)} bytes for {count} triangles")
    edges, wrong, volume, points = Counter(), 0, 0.0, []
    for k in range(count):
        v = struct.unpack_from("<12f", data, 84 + 50 * k)
        n, (a, b, c) = v[:3], (v[3:6], v[6:9], v[9:12])
        u, w = [b[i] - a[i] for i in range(3)], [c[i] - a[i] for i in range(3)]
        cross = [u[1] * w[2] - u[2] * w[1], u[2] * w[0] - u[0] * w[2], u[0] * w[1] - u[1] * w[0]]
        size = math.hypot(*cross)
        if size <= 0 or sum(cross[i] * n[i] for i in range(3)) / size < 0.999:
            wrong += 1
        volume += sum(a[i] * (b[(i + 1) % 3] * c[(i + 2) % 3] - b[(i + 2) % 3] * c[(i + 1) % 3]) for i in range(3)) / 6
        edges.update([(a, b), (b, c), (c, a)])
        points += [a, b, c]
    loose = sum(1 for (a, b), n in edges.items() if edges.get((b, a), 0) != n)
    extent = [max(p[i] for p in points) - min(p[i] for p in points) for i in range(3)]
    return {"count": count, "loose": loose, "wrong": wrong, "volume": volume, "extent": extent}


def run_assembly_step(browser, server_bin, port, shots=None):
    """Runs the whole flow; returns the list of failures (empty = pass)."""
    failures = []
    tmp = tempfile.mkdtemp(prefix="df_asm_ui_")
    root = os.path.join(tmp, "root")
    os.makedirs(root)
    for d in ("examples", "library", "calibration", "validation"):
        shutil.copytree(os.path.join(REPO, d), os.path.join(root, d), ignore=shutil.ignore_patterns("user_parts", "user_projects"))
    proc, port = _start(server_bin, port, root, os.path.join(tmp, "settings", "parts_settings.json"))
    contexts = []
    refused = []  # 422 answers the test asks for

    def check(name, ok, detail=""):
        if not ok:
            failures.append(f"MT.2 {name}: {detail}")

    try:
        base = f"http://127.0.0.1:{port}"

        def open_page(script=None):
            context = browser.new_context(viewport={"width": 1366, "height": 768}, accept_downloads=True)
            contexts.append(context)
            page = context.new_page()
            if script:
                page.add_init_script(script)
            page.set_default_timeout(15000)
            page.on("pageerror", lambda e: failures.append(f"MT.2 page error: {e}"))
            page.on("console", lambda m: failures.append(f"MT.2 console: {m.text}") if m.type == "error" and "422" not in m.text else None)
            page.on("response", lambda r: (refused if r.status == 422 and "/api/assembly/" in r.url else failures).append(f"MT.2 HTTP {r.status} {r.url}") if r.status >= 400 else None)
            page.goto(f"{base}/?lang=en", wait_until="networkidle", timeout=30000)
            page.click("#btnLangEn")
            page.click("#catBtnAll")
            page.click('.tab[data-tab="pcb"]')
            page.wait_for_function("() => (window.__dfPcbEditor?.getDoc()?.parts?.length || 0) >= 4", timeout=30000)
            skip = page.get_by_role("button", name="Skip", exact=True)
            if skip.is_visible():
                skip.click()
            return page

        page = open_page()

        def shot(name):
            if shots:
                os.makedirs(shots, exist_ok=True)
                page.wait_for_timeout(120)
                page.screenshot(path=os.path.join(shots, f"MT.2_{name}.png"))

        def js(expr, arg=None):
            return page.evaluate(f"(arg) => {{ const e = window.__dfPcbEditor, d = e.getDoc(), p = e.getPreview(), a = p.asm, v = a.view; return ({expr}); }}", arg)

        def stats():
            return js("a.stats()")

        def settled():
            """Wait for the answer to the present inputs."""
            page.wait_for_function("() => { const s = window.__dfPcbEditor.getPreview().asm.stats(); return !s.checking; }", timeout=30000)
            return stats()

        def tab(name):
            page.click(f'#pcbAsm [data-asm-tab="{name}"]')

        def fill(path, value, kind="f"):
            field = page.locator(f'#pcbAsm [data-{kind}="{path}"]')
            field.fill(value)
            field.press("Tab")

        def hits():
            return page.eval_on_selector_all('#pcbAsm [data-group="collision"]', "els => els.map((e) => e.dataset.finding)")

        def status():
            return page.locator("#pcbAsmStatus").inner_text()

        def slide(selector, value):
            page.locator(selector).fill(str(value))

        def on_top(selector):
            """Nothing is drawn over the element."""
            return page.eval_on_selector(selector, "e => { const o = e.style.pointerEvents, r = e.getBoundingClientRect(); e.style.pointerEvents = 'auto'; const h = document.elementFromPoint(r.left + r.width / 2, r.top + r.height / 2); e.style.pointerEvents = o; return e.contains(h); }")

        def client(point, body):
            """Page position of a point of a body as it is drawn."""
            return js("(() => { const r = a.canvas.getBoundingClientRect(), o = v.offsetOf(arg[1]), q = v.project(arg[0].map((x, k) => x + o[k])); return [r.left + q[0], r.top + q[1]]; })()", [point, body])

        # 1) opens from the board preview; nothing is assumed about crystal, SiPM and box
        page.click("#pcbEdPreviewBtn")
        page.wait_for_selector("#pcbEdPreview", state="visible")
        page.keyboard.press("4")
        page.wait_for_selector("#pcbPvCanvasAsm", state="visible")
        s = settled()
        check("only the board without inputs", s["webgl"] and {b["group"] for b in s["bodies"]} == {"board", "parts"}, [b["id"] for b in s["bodies"]])
        check("empty start is said", "No sizes" in page.locator("#pcbAsm").inner_text())
        check("nothing is called passed without an assembly", "passed" not in status() and "not checked: Crystal, SiPM, Box" in status(), status())
        shot("bos_1366_en")

        # 2) a missing size is named and nothing is made up for it
        tab("sizes")
        page.check('[data-f="crystal.on"]')
        settled()
        text = page.locator("#pcbAsmErrors").inner_text()
        check("missing input is named", "Missing input" in text and "Crystal" in text, text)
        check("missing field is marked", page.locator('#pcbAsm input.bad').count() > 0)
        check("status says it was not checked", "Not checked" in status(), status())
        shot("eksik_girdi_1366_en")
        page.focus("#pcbPvCanvasAsm")
        page.keyboard.press("Control+z")
        check("undo clears it", settled()["errors"] == [] and page.locator("#pcbAsmErrors").count() == 0)

        # 3) example: every body, no collision, representative sizes are marked
        page.click("#pcbAsmExample")
        s = settled()
        page.wait_for_function("() => window.__dfPcbEditor.getPreview().asm.stats().bodies.length > 6")
        s = stats()
        check("all groups are there", {b["group"] for b in s["bodies"]} == {"crystal", "coupling", "sipm", "board", "parts", "enclosure"}, [b["id"] for b in s["bodies"]])
        tab("result")
        check("example has no collision", hits() == [] and page.locator("#pcbAsmNoHits").is_visible() and not s["colliding"], hits())
        badge = page.locator("#pcbAsmBadge").inner_text()
        check("representative sizes are said on the view", all(w in badge for w in ("Representative", "Crystal", "SiPM", "Box")), badge)
        check("rows say representative", page.locator("#pcbAsm .pcb-asm-row i").count() > 0)
        inside = """(() => { const b = v.bounds(), t = document.getElementById('pcbAsmBadge'), w = a.canvas.clientWidth, h = t.offsetTop;
          return [0, 1, 2, 3, 4, 5, 6, 7].map((i) => v.project(b.lo.map((x, k) => (i >> k) & 1 ? b.hi[k] : x))).filter((q) => q[0] < 0 || q[0] > w || q[1] < 0 || q[1] > h); })()"""
        check("the whole assembly is in view above the note", js(inside) == [], js(inside))
        clean = page.evaluate(PIXELS)
        check("nothing is red", clean["red"] == 0, clean["red"])
        shot("ornek_1366_en")

        # 4) move the connector by number -> collision, red, in the list, click goes there
        tab("sizes")
        ref = "J_OUT"
        page.select_option("#pcbAsmPart", label=ref)
        check("a locked part is not edited", page.locator('#pcbAsm [data-part="x"]').is_disabled())
        page.click("#pcbAsmUnlock")
        home = js("(() => { const q = d.raw.parts.find((x) => x.refdes === 'J_OUT'); return [q.x, q.y]; })()")
        fill("x", "33", "part")
        fill("y", "16", "part")
        s = settled()
        check("the collision is in the 3D view", f"part:{ref}" in s["colliding"], s["colliding"])
        check("status counts it", "Collisions: 1" in status(), status())
        shot("carpisma_olcu_1366_en")
        tab("result")
        found = hits()
        check("the collision is in the list", len(found) == 1 and ref in found[0] and "wall_+x" in found[0], found)
        bad = page.evaluate(PIXELS)
        check("the collision is red", bad["red"] > 200, bad["red"])
        # hidden on purpose: the click has to bring it back
        tab("view")
        page.uncheck('[data-show="parts"]')
        tab("result")
        before = stats()["cam"]
        page.click(f'#pcbAsm [data-finding="{found[0]}"]')
        s = stats()
        target = s["mark"]["point"]
        check("the camera goes to the collision", all(abs(p - q) < 1e-6 for p, q in zip(s["cam"]["target"], target)) and s["cam"]["dist"] < before["dist"], (s["cam"], target))
        body = next(b for b in s["bodies"] if b["id"] == f"part:{ref}")
        check("the place is on the connector", all(lo - 0.4 <= p <= hi + 0.4 for lo, p, hi in zip(body["lo"], target, body["hi"])), (target, body["lo"], body["hi"]))
        check("hidden parts come back", s["groups"]["parts"]["show"])
        check("the row is the current one", page.locator(f'#pcbAsm [data-finding="{found[0]}"]').get_attribute("aria-current") == "true")
        close = page.evaluate(PIXELS)
        check("the collision fills more of the view", close["red"] > 2 * bad["red"], (close["red"], bad["red"]))
        shot("carpisma_1366_en")

        # 5) put it right with numbers -> clean; undo and redo give the same two states
        tab("sizes")
        fill("x", str(home[0]), "part")
        fill("y", str(home[1]), "part")
        s = settled()
        tab("result")
        check("clean after the correction", hits() == [] and not s["colliding"] and page.locator("#pcbAsmNoHits").is_visible(), hits())
        page.click("#pcbPvFit")
        check("no red after the correction", page.evaluate(PIXELS)["red"] == 0)
        shot("duzeltildi_1366_en")
        page.focus("#pcbPvCanvasAsm")
        page.keyboard.press("Control+z")
        page.keyboard.press("Control+z")
        check("undo brings the collision back", settled()["colliding"] and len(hits()) == 1, hits())
        page.keyboard.press("Control+y")
        page.keyboard.press("Control+y")
        check("redo corrects it again", settled()["colliding"] == [] and hits() == [], hits())

        # 6) a size and a position of the assembly itself; undo; text that is not a number
        tab("sizes")
        old = page.input_value('[data-f="enclosure.iz"]')
        fill("enclosure.iz", "10")
        s = settled()
        check("a lower box collides", len(s["colliding"]) > 0, s["colliding"])
        page.focus("#pcbPvCanvasAsm")
        page.keyboard.press("Control+z")
        check("undo of a size", settled()["colliding"] == [] and page.input_value('[data-f="enclosure.iz"]') == old, page.input_value('[data-f="enclosure.iz"]'))
        crystal = next(b for b in stats()["bodies"] if b["id"] == "crystal")
        fill("crystal.px", "1,5")
        s = settled()
        moved = next(b for b in s["bodies"] if b["id"] == "crystal")
        was = js("Number(a.raw.assembly.crystal.px.replace(',', '.'))")
        check("decimal comma is read", was == 1.5 and abs(0.5 * (moved["lo"][0] + moved["hi"][0]) - 1.5) < 1e-6, (moved["lo"], moved["hi"]))
        tab("result")
        check("optics are judged again", page.locator('#pcbAsm [data-finding="optics"]').get_attribute("class").endswith("bad"))
        tab("sizes")
        page.click("#pcbAsmSeat")
        s = settled()
        seated = next(b for b in s["bodies"] if b["id"] == "crystal")
        check("seat puts the crystal back", all(abs(p - q) < 1e-6 for p, q in zip(seated["lo"] + seated["hi"], crystal["lo"] + crystal["hi"])), (seated["lo"], crystal["lo"]))
        fill("crystal.z", "abc")
        check("not a number is said", "abc" in page.locator("#pcbAsmErrors").inner_text())
        fill("crystal.z", "-4")
        settled()
        text = page.locator("#pcbAsmErrors").inner_text()
        check("a refused size names its field", "Crystal" in text and "Size Z" in text, text)
        fill("crystal.z", "10")
        check("valid again", settled()["errors"] == [])

        # 7) box as STL: read again here
        info = {}
        for piece in ("whole", "body", "lid"):
            page.select_option("#pcbAsmPiece", piece)
            with page.expect_download() as got:
                page.click("#pcbAsmStl")
            path = os.path.join(tmp, got.value.suggested_filename)
            got.value.save_as(path)
            info[piece] = read_stl(path)
            q = info[piece]
            check(f"STL {piece} is closed", q["loose"] == 0 and q["wrong"] == 0 and q["volume"] > 0, q)
            check(f"STL {piece} file name", got.value.suggested_filename == f"enclosure_{piece}.stl", got.value.suggested_filename)
            page.wait_for_function("(n) => document.getElementById('pcbAsmStlInfo').textContent.includes(n)", arg=f"enclosure_{piece}.stl")
            said = page.locator("#pcbAsmStlInfo").inner_text()
            check(f"STL {piece} outcome is shown", f"{q['count']} triangles" in said and "0 open edges" in said and "representative" in said, said)
        e = js("a.raw.assembly.enclosure")
        num = {k: float(e[k]) for k in ("ix", "iy", "iz", "wall")}
        outer = [num["ix"] + 2 * num["wall"], num["iy"] + 2 * num["wall"], num["iz"] + 2 * num["wall"]]
        check("STL size is the box size", all(abs(p - q) < 1e-4 for p, q in zip(info["whole"]["extent"], outer)), (info["whole"]["extent"], outer))
        lid = outer[0] * outer[1] * num["wall"]
        check("lid volume", abs(info["lid"]["volume"] - lid) < 1e-3 * lid, (info["lid"]["volume"], lid))
        check("body and lid make the box", abs(info["body"]["volume"] + info["lid"]["volume"] - info["whole"]["volume"]) < 1e-3 * lid, {k: v["volume"] for k, v in info.items()})
        page.locator("#pcbAsmStl").scroll_into_view_if_needed()
        shot("stl_1366_en")

        # 8) hide, fade, explode, cut
        tab("view")
        page.click("#pcbPvFit")
        full = page.evaluate(PIXELS)["grid"]

        def differs(name):
            now = page.evaluate(PIXELS)["grid"]
            n = sum(abs(p - q) > 8 for p, q in zip(now, full))
            check(f"{name} changes the picture", n > 20, n)

        for group in ("crystal", "coupling", "sipm", "board", "enclosure", "parts"):
            page.uncheck(f'[data-show="{group}"]')
            shown = {b["group"] for b in stats()["bodies"] if b["alpha"] > 0}
            check(f"{group} alone is hidden", shown == {"crystal", "coupling", "sipm", "board", "parts", "enclosure"} - {group}, shown)
            if group in ("board", "enclosure"):
                differs(f"hiding {group}")
            page.check(f'[data-show="{group}"]')
            slide(f'[data-alpha="{group}"]', 40)
            alphas = {b["alpha"] for b in stats()["bodies"] if b["group"] == group}
            check(f"{group} fades", alphas == {0.4}, alphas)
        differs("opacity")
        shot("saydam_1366_en")
        for group in ("crystal", "sipm", "board", "parts"):
            slide(f'[data-alpha="{group}"]', 100)
        slide('[data-alpha="enclosure"]', 25)
        page.click("#pcbPvFit")
        slide("#pcbAsmExplode", 8)
        s = stats()
        check("explode moves bodies apart", s["step"] == 8 and js("v.offsetOf('crystal').some((x, k) => Math.abs(x - v.offsetOf('sipm')[k]) >= 7.99)"), s["step"])
        boxes = {b["id"]: b for b in s["bodies"]}
        check("true positions stay", boxes["crystal"]["lo"] == seated["lo"], boxes["crystal"]["lo"])
        differs("explode")
        shot("patlatilmis_1366_en")
        slide("#pcbAsmExplode", 0)
        page.click("#pcbPvFit")
        page.select_option("#pcbAsmSection", "y")
        page.locator("#pcbAsmSectionPos").fill("0")
        page.locator("#pcbAsmSectionPos").press("Tab")
        slide('[data-alpha="enclosure"]', 100)
        check("section state", stats()["section"] == {"on": True, "axis": 1, "pos": 0, "flip": False}, stats()["section"])
        differs("section")
        one = page.evaluate(PIXELS)["grid"]
        page.click("#pcbAsmFlip")
        other = page.evaluate(PIXELS)["grid"]
        check("flip shows the other half", sum(abs(p - q) > 8 for p, q in zip(one, other)) > 20)
        shot("kesit_1366_en")
        page.select_option("#pcbAsmSection", "")
        slide('[data-alpha="enclosure"]', 25)

        # 9) measure an edge of the crystal, its length is the entered one
        for group in ("coupling", "sipm", "board", "parts", "enclosure"):
            page.uncheck(f'[data-show="{group}"]')
        page.click("#pcbPvFit")
        page.click("#pcbAsmMeasure")
        c = next(b for b in stats()["bodies"] if b["id"] == "crystal")
        mid = [0.5 * (p + q) for p, q in zip(c["lo"], c["hi"])]
        ends = [[c["hi"][0], c["lo"][1], z] for z in (c["lo"][2], c["hi"][2])]  # edge nearest to the camera of "fit"
        centre = client(mid, "crystal")
        for p in ends:
            q = client(p, "crystal")
            far = math.hypot(centre[0] - q[0], centre[1] - q[1])
            page.mouse.click(q[0] + 4 * (centre[0] - q[0]) / far, q[1] + 4 * (centre[1] - q[1]) / far)
        text = page.locator("#pcbAsmDistance").inner_text() if page.locator("#pcbAsmDistance").count() else ""
        check("measured length of the crystal", text == "10.000 mm", (text, stats()["measure"]))
        check("a measure on representative bodies says so", "representative" in page.locator('[data-pane="view"]').inner_text())
        shot("olcme_1366_en")
        page.click("#pcbAsmMeasure")
        page.click("#pcbAsmAll")
        check("show all", all(g["show"] for g in stats()["groups"].values()))
        page.click("#pcbPvFit")

        # 10) heat map of the simulation panel on the board of the assembly
        check("no map yet is said", "No map yet" in page.locator("#pcbAsmHeatHint").inner_text())
        page.click("#pcbPvClose")
        page.click("#pcbEdSimBtn")
        page.click('#pcbEdSim [data-sim-tab="thermal"]')
        page.click("#pcbSimHRefUse")
        for path, value in {**HEAT, "copper.via_plating_mm": "0.020..0.025"}.items():
            page.locator(f'#pcbSimBody [data-f="{path}"]').fill(value)
            page.locator(f'#pcbSimBody [data-f="{path}"]').press("Tab")
        page.click('#pcbSimBody [data-sim-add="thermal.parts"]')
        for path, value in {"refdes": "X_TIA", "power_w": "0.15..0.25", "theta_jb_k_w": "35"}.items():
            field = page.locator(f'#pcbSimBody [data-f="thermal.parts.0.{path}"]')
            if field.evaluate("e => e.tagName") == "SELECT":
                field.select_option(value)
            else:
                field.fill(value)
                field.press("Tab")
        page.click("#pcbSimRun")
        page.wait_for_function("() => !window.__dfPcbEditor.getSim().busy", timeout=120000)
        said = page.locator(".pcb-sim-errors")
        check("heat solution", said.count() == 0, said.inner_text() if said.count() else "")
        page.wait_for_function("() => { const s = window.__dfPcbEditor.getSim(); return !s.busy && s.map?.kind === 'temperature'; }")
        page.click("#pcbEdPreviewBtn")
        page.wait_for_selector("#pcbPvCanvasAsm", state="visible")
        s = settled()
        check("the inputs did not change", s["errors"] == [] and not s["stale"] and s["colliding"] == [], s["errors"])
        check("map over the assembly", js("v.mapShown") and "Temperature" in page.locator("#pcbPvLegend").inner_text())
        check("bodies step back for the map", all(b["alpha"] <= 0.3 for b in s["bodies"] if b["group"] != "board"))
        page.click("#pcbPvTop")
        page.locator("#pcbPvMapOpacity").fill("100")
        page.wait_for_timeout(100)
        # A cell of the board that no other body covers: colour and value have to be those of the scale
        spot = js(
            """(() => { const m = e.getSim().map, q = m.layers.get('F.Cu'), cv = a.canvas;
              for (let j = 2; j < q.ny - 2; j++) for (let i = 2; i < q.nx - 2; i++) {
                const k = q.values[j * q.nx + i], x = q.x0 + (i + 0.5) * q.dx, y = q.y0 + (j + 0.5) * q.dy;
                if (k === null || d.pads.some((w) => Math.hypot(w.x - x, w.y - y) < Math.hypot(w.w, w.h) + 0.6)) continue;
                const mt = v.matrix, t = v.scene.thick, w = [0, 1, 2].map((r) => mt[r] * x + mt[4 + r] * y + mt[8 + r] * t + mt[12 + r]);
                const s = v.project(w), h = v.hit(...s);
                if (h?.body.group !== 'board') continue;
                const f = v.facePoint(...s);
                if (!f || Math.hypot(f.x - x, f.y - y) > 0.05) continue;
                return { x, y, k, s, t: Math.round(255 * (k - m.lo) / (m.hi - m.lo)), digits: m.digits, near: [-1, 0, 1].flatMap((b) => [-1, 0, 1].map((c) => q.values[(j + b) * q.nx + i + c])).filter((n) => n !== null) };
              } return null; })()"""
        )
        check("a free cell under the map", spot is not None)
        page.uncheck('[data-show="enclosure"]')
        # The painted face is all over the board mesh: no patch of bare board (green over red) shows through
        for group in ("parts", "crystal", "coupling", "sipm"):
            page.uncheck(f'[data-show="{group}"]')
        bare = js(
            """(() => { a.renderNow(); const c = document.createElement('canvas'); [c.width, c.height] = [a.canvas.width, a.canvas.height];
              const g = c.getContext('2d'); g.drawImage(a.canvas, 0, 0); const r = c.width / a.canvas.clientWidth, mt = v.matrix, out = [];
              const m = e.getSim().map, q = m.layers.get('F.Cu'), bar = document.querySelector('#pcbPvLegend canvas').getContext('2d');
              for (let j = 3; j < q.ny - 3; j += 3) for (let i = 3; i < q.nx - 3; i += 3) {
                const k = q.values[j * q.nx + i], x = q.x0 + (i + 0.5) * q.dx, y = q.y0 + (j + 0.5) * q.dy;
                if (k === null || d.pads.some((w) => Math.hypot(w.x - x, w.y - y) < Math.hypot(w.w, w.h) + 0.6)) continue;
                if ([-2, 0, 2].some((a) => [-2, 0, 2].some((b) => q.values[(j + a) * q.nx + i + b] === null))) continue; // rim of a hole
                const s = v.project([0, 1, 2].map((n) => mt[n] * x + mt[4 + n] * y + mt[8 + n] * v.scene.thick + mt[12 + n])), h = v.hit(...s);
                if (!h || h.body.group !== 'board') continue;
                const px = g.getImageData(Math.round(s[0] * r), Math.round(s[1] * r), 1, 1).data, want = bar.getImageData(Math.round(255 * (k - m.lo) / (m.hi - m.lo)), 0, 1, 1).data;
                out.push([Math.max(...[0, 1, 2].map((n) => Math.abs(px[n] - want[n]))), +x.toFixed(2), +y.toFixed(2), +k.toFixed(1)]);
              } return out; })()"""
        )
        check("the map covers the whole board", len(bare) > 100 and sum(q[0] > 16 for q in bare) <= 0.02 * len(bare), (len(bare), [q for q in bare if q[0] > 16]))
        for group in ("parts", "crystal", "coupling", "sipm"):
            page.check(f'[data-show="{group}"]')
        if spot:
            px = js(
                """(() => { a.renderNow(); const r = a.canvas.width / a.canvas.clientWidth, c = document.createElement('canvas'); [c.width, c.height] = [a.canvas.width, a.canvas.height];
                  const g = c.getContext('2d'); g.drawImage(a.canvas, 0, 0);
                  return [[...g.getImageData(Math.round(arg.s[0] * r), Math.round(arg.s[1] * r), 1, 1).data], [...document.querySelector('#pcbPvLegend canvas').getContext('2d').getImageData(arg.t, 0, 1, 1).data]]; })()""",
                spot,
            )
            shot("sicaklik_ust_1366_en")
            check("map colour is the colour of the scale", all(abs(p - q) <= 6 for p, q in zip(px[0][:3], px[1][:3])), (px, spot))
            box = page.locator("#pcbPvCanvasAsm").bounding_box()
            page.mouse.move(box["x"] + spot["s"][0] - 2, box["y"] + spot["s"][1])
            page.mouse.move(box["x"] + spot["s"][0], box["y"] + spot["s"][1])
            page.wait_for_timeout(80)
            tip = page.locator("#pcbPvTip").inner_text() if page.locator("#pcbPvTip").is_visible() else ""
            eps = 0.51 * 10 ** -spot["digits"]
            check("temperature under the pointer", tip and min(spot["near"]) - eps <= float(tip.split()[0]) <= max(spot["near"]) + eps, (tip, spot))
            check("the pointer label is on top", on_top("#pcbPvTip"))
        page.check('[data-show="enclosure"]')
        page.click("#pcbPvFit")
        shot("sicaklik_1366_en")
        page.select_option("#pcbPvMap", "")
        check("map can be turned off", not js("v.mapShown") and not page.locator("#pcbPvLegend").is_visible())

        # 11) both languages, both window sizes: nothing cut, overlapping, untranslated or faint
        tab("sizes")
        page.select_option("#pcbAsmPart", label=ref)
        fill("x", "33", "part")
        fill("y", "16", "part")
        settled()
        for size in ((1366, 768), (1920, 1080)):
            page.set_viewport_size({"width": size[0], "height": size[1]})
            for lang in ("En", "Tr"):
                page.click(f"#btnLang{lang}")
                settled()
                for name in ("result", "sizes", "view"):
                    tab(name)
                    page.wait_for_timeout(80)
                    bad = page.evaluate(LAYOUT)
                    check(f"layout {size[0]} {lang} {name}", not bad, bad[:6])
                    bad = page.evaluate(CONTRAST)
                    check(f"contrast {size[0]} {lang} {name}", not bad, bad[:6])
                    if lang == "Tr":
                        shot(f"{name}_{size[0]}_tr")
        text = page.locator("#pcbAsm").inner_text()
        check("Turkish texts", "Patlatılmış görünüm" in text and "Kesit düzlemi" in text and "Exploded" not in text, text[:200])
        tab("result")
        text = page.locator("#pcbAsm").inner_text()
        check("Turkish findings", "Çarpışma var: 1" in text and "iç içe" in text and "overlap" not in text, text[:300])
        page.set_viewport_size({"width": 1366, "height": 768})

        # 12) lost WebGL context: message, then the picture is back
        page.click("#btnLangEn")
        settled()
        page.click("#pcbPvFit")
        seen = page.evaluate(PIXELS)["red"]
        page.evaluate("() => { window.__lose = document.getElementById('pcbPvCanvasAsm').getContext('webgl').getExtension('WEBGL_lose_context'); window.__lose.loseContext(); }")
        page.wait_for_selector("#pcbPvMessage", state="visible", timeout=5000)
        page.evaluate("() => window.__lose.restoreContext()")
        page.wait_for_selector("#pcbPvMessage", state="hidden", timeout=5000)
        back = page.evaluate(PIXELS)["red"]
        check("the picture is back after a lost context", seen > 0 and abs(back - seen) <= 0.02 * seen, (seen, back))

        # 13) another document: nothing of the old assembly stays
        page.click("#pcbPvClose")
        page.evaluate("() => window.__dfPcbEditor.loadExample('tia_carrier')")
        page.wait_for_function("() => !window.__dfPcbEditor.getDoc().raw.assembly")
        page.click("#pcbEdPreviewBtn")
        page.wait_for_selector("#pcbPvCanvasAsm", state="visible")
        s = settled()
        page.wait_for_function("() => window.__dfPcbEditor.getPreview().asm.stats().bodies.length > 0")
        s = stats()
        check("a new document has no old bodies", {b["group"] for b in s["bodies"]} == {"board", "parts"} and s["colliding"] == [], [b["id"] for b in s["bodies"]])

        # 14) no WebGL: a clear message, check and sizes still work
        page = open_page(
            """const real = HTMLCanvasElement.prototype.getContext;
               HTMLCanvasElement.prototype.getContext = function (kind, ...a) { return /webgl/.test(kind) ? null : real.call(this, kind, ...a); };"""
        )
        page.click("#pcbEdPreviewBtn")
        page.click("#pcbPvAsm")
        page.wait_for_selector("#pcbPvMessage", state="visible", timeout=5000)
        check("message without WebGL", "needs WebGL" in page.locator("#pcbPvMessage").inner_text(), page.locator("#pcbPvMessage").inner_text())
        check("the message is on top", on_top("#pcbPvMessage"))
        tab("sizes")
        page.click("#pcbAsmExample")
        settled()
        for button in ("#pcbPvTop", "#pcbPvZoomIn", "#pcbPvFit"):
            page.click(button)
        for name in ("view", "sizes", "result"):
            tab(name)
        check("the message stays", page.locator("#pcbPvMessage").is_visible() and on_top("#pcbPvMessage"))
        check("the check works without WebGL", page.locator("#pcbAsmNoHits").is_visible() and page.locator("#pcbAsm .pcb-asm-row").count() > 3, status())
        shot("webgl_yok_1366_en")
        page.click("#btnLangTr")
        check("message in Turkish", "WebGL gerekir" in page.locator("#pcbPvMessage").inner_text())
        check("only the asked refusal", len(refused) == 1, refused)
    except Exception as exc:  # a step that cannot go on is a failure, the server still gets closed
        failures.append(f"MT.2 stopped: {exc}")
        if shots and contexts:
            try:
                contexts[-1].pages[0].screenshot(path=os.path.join(tempfile.gettempdir(), "MT.2_stopped.png"))
            except Exception as shot_exc:
                failures.append(f"MT.2 no screenshot of the stop: {shot_exc}")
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
    ap.add_argument("--port", type=int, default=8821)
    ap.add_argument("--shots", help="folder for screenshots")
    a = ap.parse_args()
    with sync_playwright() as p:
        browser = launch_browser(p)
        failures = run_assembly_step(browser, find_server_binary(REPO, a.server), a.port, a.shots)
        browser.close()
    for f in failures:
        print(f"  [ASSERT] {f}")
    print(f"PLAYWRIGHT_ASSEMBLY_RESULT={'FAIL' if failures else 'PASS'}")
    return 1 if failures else 0


if __name__ == "__main__":
    sys.exit(main())
