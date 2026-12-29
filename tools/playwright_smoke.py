#!/usr/bin/env python3
"""Playwright end-to-end smoke test for DetForge Studio Web Workbench.

Starts `df-server` on an ephemeral loopback port, opens the UI in both Turkish
(`tr`) and English (`en`), clicks all 22 tabs, checks that `#selProject` and
`#modelTree` are populated, runs the core interactive workflows, and fails hard
on any `pageerror`, `console.error`, or local 4xx/5xx HTTP response.
"""

import argparse
import json
import math
import os
import struct
import subprocess
import sys
import tempfile
import time
import urllib.request
import zipfile

from playwright.sync_api import sync_playwright

from playwright_adv_route import check_pcb_adv_routing
from playwright_chain_flow import run_chain_flow_step
from playwright_assembly import run_assembly_step
from playwright_contrast import run_contrast_step
from playwright_gallery import run_gallery_step
from playwright_kl1 import run_kl1_step
from playwright_parts import run_parts_step
from playwright_pcb_e2e import run_e2e_step
from playwright_place import run_place_step
from playwright_sim import run_sim_step
from playwright_sim_e2e import run_sim_e2e_step
from playwright_preview import run_preview_step
from playwright_route_faults import check_pcb_route_faults
from playwright_sch import run_sch_step
from playwright_ur2 import run_ur2_step


def find_server_binary(repo_root: str, explicit: str | None) -> str:
    if explicit:
        return os.path.abspath(explicit)
    exe = "df-server.exe" if os.name == "nt" else "df-server"
    for profile in ("release", "debug"):
        cand = os.path.join(repo_root, "target", profile, exe)
        if os.path.isfile(cand):
            return cand
    raise FileNotFoundError(
        f"df-server binary not found under {os.path.join(repo_root, 'target')}"
    )


def wait_for_server(base_url: str, timeout_s: float = 20.0) -> None:
    deadline = time.time() + timeout_s
    while time.time() < deadline:
        try:
            with urllib.request.urlopen(f"{base_url}/api/state", timeout=2) as r:
                if r.status == 200:
                    return
        except Exception:
            time.sleep(0.2)
    raise RuntimeError(f"df-server did not become ready at {base_url} within {timeout_s}s")


def launch_browser(p):
    # Try bundled Chromium first (CI), then Edge/Chrome channels on Windows/macOS.
    errors = []
    for kwargs in (
        {"headless": True},
        {"channel": "msedge", "headless": True},
        {"channel": "chrome", "headless": True},
    ):
        try:
            return p.chromium.launch(**kwargs)
        except Exception as exc:
            errors.append(f"{kwargs}: {exc}")
    raise RuntimeError("Could not launch any Chromium/Edge browser:\n" + "\n".join(errors))


def make_synthetic_chn_bytes() -> bytes:
    """Create a synthetic uncalibrated binary ORTEC .chn file (Cs-137 + Co-60)."""
    true_off, true_slope, n_ch = -10.0, 1.12, 2048
    buf = bytearray(32 + n_ch * 4)
    struct.pack_into("<h", buf, 0, -1)
    struct.pack_into("<I", buf, 12, 15000)  # 300 s live time
    struct.pack_into("<H", buf, 30, n_ch)
    for ch in range(n_ch):
        cnt = 35.0
        for e_kev, amp in ((661.657, 7000.0), (1173.228, 4800.0), (1332.492, 4400.0)):
            cc = (e_kev - true_off) / true_slope
            cnt += amp * math.exp(-0.5 * ((ch - cc) / 3.5) ** 2)
        struct.pack_into("<I", buf, 32 + ch * 4, int(round(cnt)))
    return bytes(buf)


def make_synthetic_neutron_csv() -> str:
    """Create a synthetic 24-pulse negative-polarity waveform CSV."""
    rows = []
    for k in range(12):
        rows.append(
            ",".join(
                f"{100.0 - (60 + 4 * k) * math.exp(-max(0, t - 10) / 4.0) if t >= 10 else 100.0:.2f}"
                for t in range(64)
            )
        )
    for k in range(12):
        rows.append(
            ",".join(
                f"{100.0 - (60 + 4 * k) * (0.5 * math.exp(-max(0, t - 10) / 4.0) + 0.5 * math.exp(-max(0, t - 10) / 22.0)) if t >= 10 else 100.0:.2f}"
                for t in range(64)
            )
        )
    return "\n".join(rows) + "\n"


def make_synthetic_fwhm_csv(sigma_kev: float) -> str:
    """Create a synthetic Gaussian photopeak CSV at 662 keV with explicit FWHM = 2.3548 * sigma_kev."""
    lines = ["# SYNTHETIC EXAMPLE - NOT A MEASUREMENT", "energy [keV],counts"]
    for k in range(451):
        e_kev = k * 2.0
        cnt = 20.0 + 4000.0 * math.exp(-0.5 * ((e_kev - 662.0) / sigma_kev) ** 2)
        lines.append(f"{e_kev:.1f},{int(round(cnt))}")
    return "\n".join(lines) + "\n"


def check_pcb_editing(page, repo_root: str, assertions: list) -> None:
    """PE.3: editing in the PCB editor, driven with the real mouse and keyboard."""
    before = len(assertions)
    shot_dir = os.path.join(repo_root, ".agent", "pcb_eda", "ekran")
    os.makedirs(shot_dir, exist_ok=True)

    def want(ok, msg):
        if not ok:
            assertions.append(f"PE.3 {msg}")

    def ed(expr, arg=None):
        return page.evaluate(
            "(arg) => { const e = window.__dfPcbEditor, d = e.getDoc(), v = e.getView(), t = e.getTools();"
            f" return ({expr}); }}",
            arg,
        )

    def raw():
        return json.loads(ed("JSON.stringify(d.raw)"))

    def part(refdes):
        return next(p for p in raw()["parts"] if p["refdes"] == refdes)

    def at(x, y):
        p = ed(
            "(() => { const r = v.canvas.getBoundingClientRect(), s = v.worldToScreen(...arg);"
            " return [r.left + s[0], r.top + s[1]]; })()",
            [x, y],
        )
        return p[0], p[1]

    def drag(a, b, drop=True):
        page.mouse.move(*at(*a))
        page.mouse.down()
        page.mouse.move(*at((a[0] + b[0]) / 2, (a[1] + b[1]) / 2), steps=4)
        page.mouse.move(*at(*b), steps=4)
        if drop:
            page.mouse.up()

    def key(k):
        page.locator("#pcbEdCanvas").focus()
        page.keyboard.press(k)

    def selected():
        return sorted(ed("v.selection.map((s) => s.refdes ? s.refdes + (s.num ? '.' + s.num : '') : s.uid)"))

    def pick(refdes):
        ed("(e.selectPartByRefdes(arg), 0)", refdes)

    def near(a, b, tol=1e-6):
        return abs(a - b) <= tol

    def undo_redo(name, start):
        """Undo gives exactly the earlier document, redo exactly the edited one."""
        done = raw()
        want(done != start, f"{name}: the document did not change")
        key("Control+z")
        want(raw() == start, f"{name}: undo did not restore the document exactly")
        key("Control+y")
        want(raw() == done, f"{name}: redo did not give the edited document back")
        key("Control+z")

    def spot(refdes):
        """A point where a click selects the part or one of its pads."""
        return ed(
            """(() => {
              const p = d.parts.find((q) => q.refdes === arg);
              const pads = d.pads.filter((q) => q.refdes === arg);
              return [[p.x, p.y], ...pads.map((q) => [q.x, q.y])]
                .find((c) => v.hitTest(...c)?.refdes === arg);
            })()""",
            refdes,
        )

    page.locator("#pcbEdFitBtn").click()
    first = raw()
    netted = ed("d.ratsnest.length")
    want(netted == 0, f"example board should be fully routed, airwires: {netted}")

    # Pads of the example come from the real footprint (plan section 7)
    n_pads = ed("d.pads.filter((p) => p.refdes === 'X_TIA').length")
    want(n_pads == 8, f"X_TIA must show 8 pads, got {n_pads}")

    # Move with the mouse: other items stay, the ratsnest follows while the button is still down
    start = raw()
    x0, y0 = part("X_TIA")["x"], part("X_TIA")["y"]
    sx, sy = spot("X_TIA")
    drag((sx, sy), (sx + 3, sy + 2), drop=False)
    page.wait_for_timeout(80)
    live1 = ed("v.ghost.airwires.map((w) => [w.ax, w.ay, w.bx, w.by])")
    page.mouse.move(*at(sx + 4.8, sy - 3.2), steps=3)
    page.wait_for_timeout(80)
    live2 = ed("v.ghost.airwires.map((w) => [w.ax, w.ay, w.bx, w.by])")
    want(raw() == start, "the document changed before the item was dropped")
    want(len(live1) > 0 and live1 != live2, "ratsnest did not follow the moved part")
    page.screenshot(path=os.path.join(shot_dir, "PE.3_move_ratsnest.png"))
    page.mouse.up()
    moved = part("X_TIA")
    gx, gy = ed("[v.snapCoord(arg[0]), v.snapCoord(arg[1])]", [x0 + 4.8, y0 - 3.2])
    want(near(moved["x"], gx) and near(moved["y"], gy), f"mouse move ended at the wrong place: {moved}")
    want(raw()["tracks"] == start["tracks"], "moving a part changed tracks")
    want(ed("d.ratsnest.length") > 0, "moving a part off its tracks must leave airwires")
    undo_redo("move", start)

    # Esc while moving restores everything
    pick("X_TIA")
    page.mouse.move(*at(sx, sy))
    key("m")
    page.mouse.move(*at(sx + 4, sy + 4), steps=3)
    want("dX" in page.locator("#pcbEdHud").inner_text(), "no readout while moving")
    key("Escape")
    want(raw() == start and not ed("Boolean(t.session)"), "Esc did not cancel the move")

    # Drag (G): attached tracks keep their connection
    pick("X_TIA")
    page.mouse.move(*at(sx, sy))
    key("g")
    page.mouse.move(*at(sx + 1.2, sy), steps=3)
    page.mouse.click(*at(sx + 1.2, sy))
    want(near(part("X_TIA")["x"], ed("v.snapCoord(arg)", x0 + 1.2)), "drag did not move the part")
    want(ed("d.ratsnest.length") == 0, "drag broke the connection to attached tracks")
    want(raw()["tracks"] != start["tracks"], "drag did not take the attached tracks along")
    undo_redo("drag", start)
    broken = ed(
        """d.parts.filter((p) => !p.locked).flatMap((p) => [[1, 0], [0, -1], [-1, 1]].map(([dx, dy]) => {
          v.setSelection([d.find(`part:${p.id}`)]);
          t.startMove({ drag: true, byPointer: true, start: [0, 0] });
          Object.assign(t.session.op, { dx, dy });
          t.commitSession();
          const n = d.ratsnest.length;
          t.undo();
          return n ? `${p.refdes} ${dx},${dy}: ${n}` : '';
        })).filter(Boolean)"""
    )
    want(not broken, f"dragging broke connections: {broken}")
    want(raw() == start, "undo after the drags did not restore the document")

    # Rotate, flip, lock, delete
    pick("X_TIA")
    rot0 = float(part("X_TIA")["rot"])
    key("r")
    want(near(float(part("X_TIA")["rot"]), (rot0 + 90) % 360), "R did not rotate by 90 degrees")
    undo_redo("rotate", start)
    pick("X_TIA")
    key("f")
    want(part("X_TIA")["side"] == "bottom", "F did not move the part to the other side")
    layers = ed("[...new Set(d.pads.filter((p) => p.refdes === 'X_TIA').flatMap((p) => p.layers))]")
    want("B.Cu" in layers and "F.Cu" not in layers, f"flipped pads are on the wrong layers: {layers}")
    undo_redo("flip", start)
    pick("X_TIA")
    key("l")
    want(part("X_TIA")["locked"] is True, "L did not lock the part")
    locked = raw()
    key("r")
    key("Delete")
    drag((sx, sy), (sx + 3, sy))
    want(raw() == locked, "a locked part was changed")
    key("Control+z")
    pick("X_TIA")
    key("Delete")
    want(all(p["refdes"] != "X_TIA" for p in raw()["parts"]), "Del did not delete the part")
    undo_redo("delete", start)
    want(raw() == first, "the document is not back at its start")

    # Selection: click, Ctrl+click, box to the right (inside) and to the left (touching)
    names = [p["refdes"] for p in start["parts"]]
    clickable = [n for n in names if spot(n)]
    want(len(clickable) >= 2, f"parts cannot be clicked: {clickable}")
    key("Escape")
    page.mouse.click(*at(*spot(clickable[0])))
    page.keyboard.down("Control")
    page.mouse.click(*at(*spot(clickable[1])))
    page.keyboard.up("Control")
    want(len(selected()) == 2, f"Ctrl+click did not add to the selection: {selected()}")
    b = ed("d.bounds")
    lo, hi = (b["minX"] - 1.5, b["minY"] - 1.5), (b["maxX"] + 1.5, b["maxY"] + 1.5)
    drag(lo, hi)
    want(set(names) <= set(selected()), f"box selection missed parts: {selected()}")
    page.wait_for_timeout(60)
    page.screenshot(path=os.path.join(shot_dir, "PE.3_box_selection.png"))
    # A narrow box over the middle of a track touches it but does not contain it
    trk = ed(
        """(() => {
          const len = (k) => Math.hypot(k.b[0] - k.a[0], k.b[1] - k.a[1]);
          const k = [...d.tracks].sort((p, q) => len(q) - len(p))[0];
          return { uid: k.uid, m: [(k.a[0] + k.b[0]) / 2, (k.a[1] + k.b[1]) / 2] };
        })()"""
    )
    m = trk["m"]
    boxes = [((m[0] - 0.4, m[1] - 0.4), (m[0] + 0.4, m[1] + 0.4)), ((m[0] + 0.4, m[1] + 0.4), (m[0] - 0.4, m[1] - 0.4))]
    inside, touching = (ed("(t.selectBox(arg[0], arg[1], false), v.selection.map((s) => s.uid))", list(q)) for q in boxes)
    want(trk["uid"] not in inside and trk["uid"] in touching, f"box direction rule: {inside} / {touching}")

    # Align (inspector buttons) and distribute
    drag(lo, hi)
    ed("(v.setSelection(d.parts.filter((p) => !p.locked).slice(0, 3)), 0)")
    page.locator('#pcbEdInspBody [data-align="left"]').click()
    lefts = ed("d.parts.filter((p) => !p.locked).slice(0, 3).map((p) => Math.min(...p.hullPoly.map((q) => q[0])))")
    want(max(lefts) - min(lefts) < 1e-3, f"align left: left edges differ: {lefts}")
    undo_redo("align", start)

    # Copy and paste: new ids and references, same footprint
    pick("X_TIA")
    key("Control+c")
    page.mouse.move(*at(sx, sy))
    key("Control+v")
    page.mouse.move(*at(sx + 6, sy + 6), steps=3)
    page.mouse.click(*at(sx + 6, sy + 6))
    pasted = raw()["parts"]
    want(len(pasted) == len(names) + 1, "paste did not add one part")
    want(len({p["refdes"] for p in pasted}) == len(pasted), "paste repeated a reference designator")
    want(len({p["id"] for p in pasted}) == len(pasted), "paste repeated an id")
    undo_redo("paste", start)

    # Place from the library, through its form
    page.locator("#pcbActLibrary").click()
    page.wait_for_selector("#pcbEdLibForm:not(.hidden)", timeout=5000)
    page.locator("#pcbEdLibSearch").fill("soic")
    rows = page.locator("#pcbEdLibList [data-fp]")
    want(rows.count() >= 1, "library search for 'soic' found nothing")
    rows.first.click()
    page.screenshot(path=os.path.join(shot_dir, "PE.3_library.png"))
    page.locator("#pcbEdLibOk").click()
    page.mouse.move(*at(sx + 5, sy + 7), steps=3)
    page.mouse.click(*at(sx + 5, sy + 7))
    key("Escape")
    placed = raw()["parts"]
    want(len(placed) == len(names) + 1, f"library placement gave {len(placed)} parts")
    want(placed[-1]["footprint_ref"] in raw()["footprints"], "placed part has no footprint body in the document")
    undo_redo("place", start)

    # Text through its form; typing there must not run shortcuts
    key("t")
    page.mouse.click(*at(sx, sy + 6))
    page.wait_for_selector("#pcbEdTextForm:not(.hidden)", timeout=5000)
    page.locator("#pcbEdTextVal").press_sequentially("Grm f")
    want(raw() == start, "typing in the text form changed the document")
    page.locator("#pcbEdTextSize").fill("1.5")
    page.locator("#pcbEdTextOk").click()
    texts = raw()["texts"]
    want(texts and texts[-1]["text"] == "Grm f" and near(texts[-1]["size"], 1.5), f"text was not added: {texts[-1:]}")
    undo_redo("text", start)

    # Board edge: drag the right edge outwards by 4 mm, add a corner by double-click, delete it
    page.locator("#pcbToolEdge").click()
    edge = ed("d.raw.board.outline.map((s) => [(s.a[0] + s.b[0]) / 2, (s.a[1] + s.b[1]) / 2]).sort((p, q) => q[0] - p[0])[0]")
    drag(edge, (edge[0] + 4, edge[1]))
    want(near(ed("d.bounds.maxX"), b["maxX"] + 4, 1e-3), f"board edge moved to {ed('d.bounds.maxX')}, expected {b['maxX'] + 4}")
    page.screenshot(path=os.path.join(shot_dir, "PE.3_edge.png"))
    undo_redo("board edge", start)
    segs = len(start["board"]["outline"])
    page.mouse.dblclick(*at(edge[0], edge[1]))
    want(len(raw()["board"]["outline"]) == segs + 1, "double-click did not add a corner")
    key("Delete")
    want(len(raw()["board"]["outline"]) == segs, "Del did not remove the corner")
    key("Control+z")
    key("Control+z")
    want(raw() == start, "edge edits were not undone")

    # Ruler between two pad centres
    pads = ed("d.pads.filter((p) => p.refdes === 'X_TIA').map((p) => [p.x, p.y])")
    key("Control+m")
    page.mouse.click(*at(*pads[0]))
    page.mouse.click(*at(*pads[-1]))
    dist = math.hypot(pads[-1][0] - pads[0][0], pads[-1][1] - pads[0][1])
    hud = page.locator("#pcbEdHud").inner_text()
    want(hud.startswith(f"{dist:.2f} mm"), f"ruler shows {hud!r}, expected {dist:.2f} mm")
    page.screenshot(path=os.path.join(shot_dir, "PE.3_ruler.png"))
    key("Escape")
    key("Escape")
    want(ed("v.tool") == "select", "Esc did not leave the ruler")

    # Clicking a net dims everything else; the same click again clears it
    key("h")
    pad = ed("(() => { const p = d.pads.find((q) => q.net === 'det_in' && v.hitTest(q.x, q.y) === q); return [p.x, p.y]; })()")
    page.mouse.click(*at(*pad))
    page.wait_for_timeout(60)
    want(ed("v.highlightedNet") == "det_in", "clicking a pad did not highlight its net")
    page.screenshot(path=os.path.join(shot_dir, "PE.3_net.png"))
    page.mouse.click(*at(*pad))
    want(ed("v.highlightedNet") is None, "second click did not clear the net highlight")
    key("Escape")

    # Inspector fields
    pick("X_TIA")
    page.locator("#pcbInsp_x").fill(str(x0 + 2))
    page.locator("#pcbInsp_x").press("Enter")
    want(near(part("X_TIA")["x"], x0 + 2), "inspector X field did not move the part")
    page.locator("#pcbInsp_refdes").fill(next(n for n in names if n != "X_TIA"))
    page.locator("#pcbInsp_refdes").press("Enter")
    want(sorted(p["refdes"] for p in raw()["parts"]) == sorted(names), "a used reference designator was accepted")

    # Shortcuts work only while the canvas has focus
    now = raw()
    page.locator("#pcbEdNetSel").focus()
    for k in ("r", "f", "Delete"):
        page.keyboard.press(k)
    want(raw() == now, "a shortcut ran without canvas focus")

    # Save, change, open: the file gives the same document back
    with page.expect_download(timeout=10000) as dl:
        key("Control+s")
    path = dl.value.path()
    with open(path, "r", encoding="utf-8") as f:
        want(json.load(f) == now, "the saved file differs from the document")
    want(not ed("d.dirty"), "the document is still marked as changed after saving")
    pick("X_TIA")
    key("r")
    want(ed("d.dirty"), "an edit did not mark the document as changed")
    page.once("dialog", lambda d: d.accept())
    with tempfile.TemporaryDirectory(prefix="detforge_pcb_doc_") as tmp:
        saved = os.path.join(tmp, "board.dfpcb.json")
        with open(path, "rb") as src, open(saved, "wb") as dst:
            dst.write(src.read())
        page.locator("#pcbEdOpenInput").set_input_files(saved)
        page.wait_for_function("() => document.getElementById('pcbEdExampleSel').value === 'file'", timeout=10000)
        want(raw() == now, "opening the saved file gave a different document")
        bad = os.path.join(tmp, "bad.json")
        with open(bad, "w", encoding="utf-8") as f:
            json.dump({"schema": "other/v1"}, f)
        page.locator("#pcbEdOpenInput").set_input_files(bad)
        page.wait_for_function("() => document.getElementById('pcbEdToast').textContent.includes('detforge.pcb/v2')", timeout=5000)
        want(raw() == now, "a file of another kind replaced the document")

    # Layout in both languages: tools, forms and inspector fit at 1920x1080 and 1366x768
    for w, h in ((1920, 1080), (1366, 768)):
        page.set_viewport_size({"width": w, "height": h})
        for lang in ("Tr", "En"):
            page.locator(f"#btnLang{lang}").click()
            page.wait_for_timeout(200)
            page.evaluate("() => { document.getElementById('tab-pcb').scrollTop = 0; }")
            page.locator("#pcbEdFitBtn").click()
            pick("X_TIA")
            page.wait_for_timeout(100)
            chk = page.evaluate(
                """() => {
                  const $ = (id) => document.getElementById(id);
                  const tab = $('tab-pcb').getBoundingClientRect();
                  const host = $('pcbEditorHost');
                  const cut = (el) => el.scrollWidth - el.clientWidth;
                  const bar = document.querySelector('.pcb-ed-leftbar');
                  return {
                    height: Math.round(host.getBoundingClientRect().height),
                    statusCut: Math.round($('pcbEdStatusbar').getBoundingClientRect().bottom - tab.bottom),
                    toolsHidden: bar.scrollHeight - bar.clientHeight,
                    inspCut: cut($('pcbEdInspBody')),
                    topCut: cut(document.querySelector('.pcb-ed-topbar')),
                    clipped: [...host.querySelectorAll('.pcb-ed-topbar button, .pcb-ed-topbar select')]
                      .filter((el) => el.offsetParent && el.getBoundingClientRect().right > host.getBoundingClientRect().right + 1)
                      .map((el) => el.id),
                  };
                }"""
            )
            want(
                chk["height"] >= 480 and chk["statusCut"] <= 0 and chk["toolsHidden"] <= 0
                and chk["inspCut"] <= 1 and chk["topCut"] <= 1 and not chk["clipped"],
                f"layout at {w}x{h} {lang}: {chk}",
            )
            page.screenshot(path=os.path.join(shot_dir, f"PE.3_{w}x{h}_{lang.lower()}.png"))
    page.set_viewport_size({"width": 1440, "height": 900})
    page.wait_for_timeout(150)

    # Editing on a large board (not limited by the plan, reported only)
    big = page.evaluate(
        """async () => {
          const e = window.__dfPcbEditor, d = e.getDoc(), v = e.getView(), t = e.getTools();
          const { buildSyntheticPerfDoc } = await import('/pcb/doc.js');
          const keep = d.raw;
          e.loadDoc(buildSyntheticPerfDoc(5000, 20000), { syntheticPerf: true });
          e.fit();
          v.setSelection([d.parts[0]]);
          const ms = (f) => { const t0 = performance.now(); f(); return performance.now() - t0; };
          const begin = ms(() => t.startMove({ byPointer: true, start: [0, 0] }));
          const frames = [];
          for (let i = 0; i < 40; i++) {
            v.cursorWorld.rawX = i * 0.25; v.cursorWorld.rawY = i * 0.1;
            frames.push(ms(() => { t.session.track(t.cursor); v.renderNow(); }));
          }
          const drop = ms(() => { t.commitSession(); v.renderNow(); });
          const undo = ms(() => { t.undo(); v.renderNow(); });
          e.loadDoc(keep);
          e.fit();
          frames.sort((a, b) => a - b);
          const r = (x) => Number(x.toFixed(1));
          return { begin: r(begin), frameMedian: r(frames[20]), frameMax: r(frames[39]), drop: r(drop), undo: r(undo) };
        }"""
    )
    print(f"[PERF:PE.3] move on 5000 pads + 20000 tracks, ms: {big}")
    if len(assertions) == before:
        print("[FLOW] PE.3 PCB editing (move/drag/rotate/flip/delete/select/copy/align/lock/library/text/edge/ruler, undo, save/open) OK")


def check_pcb_routing(page, repo_root: str, assertions: list) -> None:
    """PE.4: interactive routing (45-deg & rounded, snap, V via/layer, real-time DRC + walk-around,
    step-back, net-class width, live length & parasitics.rs Z0, ratsnest update, G track drag)."""
    before = len(assertions)
    shot_dir = os.path.join(repo_root, ".agent", "pcb_eda", "ekran")
    os.makedirs(shot_dir, exist_ok=True)

    def want(ok, msg):
        if not ok:
            assertions.append(f"PE.4 {msg}")

    def ed(expr, arg=None):
        return page.evaluate(
            "(arg) => { const e = window.__dfPcbEditor, d = e.getDoc(), v = e.getView(), t = e.getTools(), r = e.getRouter();"
            f" return ({expr}); }}",
            arg,
        )

    def at(x, y):
        p = ed(
            "(() => { const b = v.canvas.getBoundingClientRect(), s = v.worldToScreen(...arg);"
            " return [b.left + s[0], b.top + s[1]]; })()",
            [x, y],
        )
        return p[0], p[1]

    def key(k):
        page.locator("#pcbEdCanvas").focus()
        page.keyboard.press(k)

    def near(a, b, tol=1e-3):
        return abs(a - b) <= tol

    keep = json.loads(ed("JSON.stringify(d.raw)"))
    fixture = {
        "schema": "detforge.pcb/v2",
        "name": "PE.4 Interactive Routing Fixture",
        "board": {
            "outline": keep["board"]["outline"],
            "cutouts": [],
            "thickness_mm": keep["board"]["thickness_mm"],
            "stackup": keep["board"]["stackup"],
        },
        "rules": keep["rules"],
        "nets": [
            {"id": "net-1", "name": "det_in", "class": "analog_tia"},
            {"id": "net-2", "name": "GND", "class": "power"},
            {"id": "net-3", "name": "v_out", "class": "analog_tia"},
            {"id": "net-4", "name": "other_net", "class": "default"},
        ],
        "footprints": {
            "PAD_1P0": {
                "name": "PAD_1P0",
                "description": "1.0 mm test SMD pad",
                "pads": [{
                    "num": "1", "kind": "smd", "shape": "circle",
                    "x": 0, "y": 0, "rot": 0, "w": 1.0, "h": 1.0,
                    "layers": ["F.Cu", "F.Mask", "F.Paste"],
                }],
            },
            "PAD_OBS": {
                "name": "PAD_OBS",
                "description": "2.0 mm blocking obstacle pad",
                "pads": [{
                    "num": "1", "kind": "smd", "shape": "circle",
                    "x": 0, "y": 0, "rot": 0, "w": 2.0, "h": 2.0,
                    "layers": ["F.Cu", "F.Mask", "F.Paste"],
                }],
            },
        },
        "parts": [
            {"id": "p-1", "refdes": "P1", "value": "", "footprint_ref": "PAD_1P0", "x": 6, "y": 12, "rot": 0, "side": "top", "locked": False, "pad_nets": {"1": "det_in"}},
            {"id": "p-2", "refdes": "P2", "value": "", "footprint_ref": "PAD_1P0", "x": 22, "y": 12, "rot": 0, "side": "top", "locked": False, "pad_nets": {"1": "det_in"}},
            {"id": "p-obs", "refdes": "POBS", "value": "", "footprint_ref": "PAD_OBS", "x": 14, "y": 12, "rot": 0, "side": "top", "locked": True, "pad_nets": {"1": "other_net"}},
            {"id": "p-3", "refdes": "G1", "value": "", "footprint_ref": "PAD_1P0", "x": 6, "y": 6, "rot": 0, "side": "top", "locked": False, "pad_nets": {"1": "GND"}},
            {"id": "p-4", "refdes": "G2", "value": "", "footprint_ref": "PAD_1P0", "x": 22, "y": 6, "rot": 0, "side": "top", "locked": False, "pad_nets": {"1": "GND"}},
            {"id": "p-5", "refdes": "V1", "value": "", "footprint_ref": "PAD_1P0", "x": 6, "y": 18, "rot": 0, "side": "top", "locked": False, "pad_nets": {"1": "v_out"}},
            {"id": "p-6", "refdes": "V2", "value": "", "footprint_ref": "PAD_1P0", "x": 22, "y": 18, "rot": 0, "side": "bottom", "locked": False, "pad_nets": {"1": "v_out"}},
        ],
        "tracks": [],
        "vias": [],
        "zones": [],
        "texts": [],
        "dims": [],
        "schematic": {"symbols": [], "wires": [], "labels": []},
    }

    ed("(e.loadDoc(arg), e.fit(), 0)", fixture)
    page.wait_for_timeout(120)
    want(ed("d.ratsnest.length") == 3, f"fixture expected 3 airwires, got {ed('d.ratsnest.length')}")

    # 1. Activate Route tool (X), magnetic pad snap, net-class width (analog_tia = 0.20 mm), live parasitics.rs Z0
    key("x")
    want(ed("v.tool") == "route", "X did not activate route tool")
    want(not page.locator("#pcbEdRouteBar").evaluate("el => el.classList.contains('hidden')"), "route bar did not show")

    # Click slightly off-center of P1 (6, 12): magnetic snap must lock onto (6, 12)
    page.mouse.move(*at(6.15, 12.12))
    page.mouse.click(*at(6.15, 12.12))
    page.mouse.move(*at(10, 12), steps=3)
    page.wait_for_function("() => window.__dfPcbEditor.getRouter().liveMetrics().z0Ohm !== null", timeout=10000)
    m_tia = ed("r.liveMetrics()")
    head_p1 = ed("r.active.startSnap.pt")
    want(near(head_p1[0], 6.0) and near(head_p1[1], 12.0), f"pad snap failed: {head_p1}")
    want(near(m_tia["widthMm"], 0.20), f"analog_tia width expected 0.20 mm, got {m_tia['widthMm']}")
    want(m_tia["z0Ohm"] is not None and 20.0 < m_tia["z0Ohm"] < 200.0, f"invalid parasitics Z0: {m_tia}")
    want(m_tia["delayPs"] is not None and m_tia["delayPs"] > 0, f"missing live propagation delay: {m_tia}")
    hud_txt = page.locator("#pcbEdHud").inner_text()
    want("Z₀" in hud_txt and "Ω" in hud_txt and "mm" in hud_txt, f"HUD missing length/Z0 readout: {hud_txt!r}")

    # 2. Real-time DRC violation blocks dropping a track on top of obstacle pad POBS (14, 12) in default mode
    page.mouse.move(*at(14, 12), steps=4)
    page.wait_for_timeout(60)
    prev_blk = ed("({ valid: r.active.preview.valid, nVio: r.active.preview.violations.length })")
    want(prev_blk["valid"] is False and prev_blk["nVio"] >= 1, f"expected clearance violation at obstacle: {prev_blk}")
    page.screenshot(path=os.path.join(shot_dir, "PE.4_violation_blocked.png"))
    page.mouse.click(*at(14, 12))
    want(ed("r.active.steps.length") == 0, "default mode allowed committing a violating track")

    # 3. Walk-around obstacle avoidance around POBS (14, 12) to P2 (22, 12) + ratsnest update on completion
    page.mouse.move(*at(22, 12), steps=4)
    page.wait_for_timeout(80)
    prev_walk = ed("({ valid: r.active.preview.valid, walked: r.active.preview.walked, nSeg: r.active.preview.tracks.length, nVio: r.active.preview.violations.length })")
    want(
        prev_walk["valid"] is True and prev_walk["walked"] is True and prev_walk["nVio"] == 0 and prev_walk["nSeg"] >= 2,
        f"walk-around around obstacle failed: {prev_walk}",
    )
    page.screenshot(path=os.path.join(shot_dir, "PE.4_walkaround.png"))
    page.mouse.click(*at(22, 12))
    want(not ed("r.isRouting"), "clicking target pad P2 did not complete route")
    want(ed("d.ratsnest.length") == 2, f"ratsnest did not update after connecting det_in: {ed('d.ratsnest.length')}")

    # 4. Rounded corners (C), power net class (0.50 mm -> lower Z0), step-back (Backspace)
    key("c")
    want(ed("r.cornerMode") == "arc", "C did not switch to rounded arc corners")
    page.mouse.move(*at(6, 6))
    page.mouse.click(*at(6, 6))
    page.mouse.move(*at(14, 9), steps=3)
    page.wait_for_function("() => window.__dfPcbEditor.getRouter().liveMetrics().z0Ohm !== null", timeout=10000)
    m_pwr = ed("r.liveMetrics()")
    want(near(m_pwr["widthMm"], 0.50), f"power net class width expected 0.50 mm, got {m_pwr['widthMm']}")
    want(m_pwr["z0Ohm"] < m_tia["z0Ohm"], f"wider power trace Z0 ({m_pwr['z0Ohm']}) must be < analog_tia Z0 ({m_tia['z0Ohm']})")

    page.mouse.click(*at(14, 9))
    want(ed("r.active.steps.length") == 1, "waypoint click did not commit step 1")
    key("Backspace")
    want(ed("r.active.steps.length") == 0, "Backspace did not step back")
    head_back = ed("r.active.head")
    want(near(head_back[0], 6.0) and near(head_back[1], 6.0), f"step-back head wrong: {head_back}")

    # Complete GND route with rounded corners (arc_mid)
    page.mouse.move(*at(16, 9), steps=3)
    page.mouse.click(*at(16, 9))
    page.mouse.move(*at(22, 6), steps=3)
    page.screenshot(path=os.path.join(shot_dir, "PE.4_rounded_corners.png"))
    page.mouse.click(*at(22, 6))
    want(not ed("r.isRouting"), "GND rounded route did not finish at G2")
    want(ed("d.ratsnest.length") == 1, f"ratsnest did not update after connecting GND: {ed('d.ratsnest.length')}")
    gnd_arcs = ed("d.raw.tracks.filter((k) => k.net === 'GND' && k.arc_mid).length")
    want(gnd_arcs >= 1, f"rounded corner mode produced no arc_mid track on GND: {gnd_arcs}")

    # 5. V via placement + layer switch (F.Cu -> B.Cu) to connect V1 (top) to V2 (bottom)
    key("c")
    want(ed("r.cornerMode") == "45", "C did not switch back to 45-degree corners")
    page.mouse.move(*at(6, 18))
    page.mouse.click(*at(6, 18))
    page.mouse.move(*at(14, 18), steps=3)
    key("v")
    want(ed("v.activeLayer") == "B.Cu", f"V did not switch active layer to B.Cu: {ed('v.activeLayer')}")
    want(ed("r.active.steps.filter((s) => s.via).length") == 1, "V did not queue a via")
    page.mouse.move(*at(22, 18), steps=3)
    page.screenshot(path=os.path.join(shot_dir, "PE.4_via_layers.png"))
    page.mouse.click(*at(22, 18))
    want(not ed("r.isRouting"), "v_out route did not finish at bottom pad V2")
    want(ed("d.raw.vias.length") == 1, f"expected 1 committed via, got {ed('d.raw.vias.length')}")
    want(ed("d.ratsnest.length") == 0, f"all 3 nets should be connected (0 airwires), got {ed('d.ratsnest.length')}")

    # Validate the full routed document (with walk-around, arc_mid, and via) on the Rust server
    val_ok = page.evaluate(
        """async () => {
          const doc = window.__dfPcbEditor.getDoc().raw;
          const res = await fetch('/api/pcb-doc/validate', {
            method: 'POST',
            headers: { 'Content-Type': 'application/json' },
            body: JSON.stringify(doc),
          });
          return { ok: res.ok, status: res.status };
        }"""
    )
    want(val_ok["ok"] is True, f"routed document failed /api/pcb-doc/validate: {val_ok}")

    # Undo/redo of the routed trace + via
    key("Control+z")
    want(ed("d.ratsnest.length") == 1 and ed("d.raw.vias.length") == 0, "undo did not revert v_out route + via")
    key("Control+y")
    want(ed("d.ratsnest.length") == 0 and ed("d.raw.vias.length") == 1, "redo did not restore v_out route + via")

    # 6. Track centerline snap
    ed("v.setActiveLayer('F.Cu')")
    gnd_mid = ed("(() => { const k = d.tracks.find((x) => x.net === 'GND' && !x.arcMid); return [0.5*(k.a[0]+k.b[0]), 0.5*(k.a[1]+k.b[1])]; })()")
    page.mouse.move(*at(gnd_mid[0], gnd_mid[1] + 0.08))
    snap_trk = ed("r.hoverSnap")
    want(snap_trk and snap_trk["kind"] == "track", f"track centerline snap failed: {snap_trk}")

    # 7. Track dragging with G: clean drag preserves connectivity; violating drag is blocked in default mode
    key("Escape")
    want(ed("v.tool") == "select", "Esc did not exit route tool")
    ed("v.setSelection([d.tracks.find((x) => x.net === 'GND' && !x.arcMid)])")
    before_drag = json.loads(ed("JSON.stringify(d.raw)"))
    page.mouse.move(*at(gnd_mid[0], gnd_mid[1]))
    key("g")
    page.mouse.move(*at(gnd_mid[0], gnd_mid[1] - 2.0), steps=3)
    page.mouse.click(*at(gnd_mid[0], gnd_mid[1] - 2.0))
    want(json.loads(ed("JSON.stringify(d.raw)")) != before_drag, "G track drag did not move track")
    want(ed("d.ratsnest.length") == 0, "G track drag broke electrical connectivity")
    key("Control+z")
    want(json.loads(ed("JSON.stringify(d.raw)")) == before_drag, "undo after G track drag failed")

    # Now drag a det_in track onto obstacle pad POBS (14, 12): default mode must refuse to drop
    det_trk = ed("(() => { const k = d.tracks.find((x) => x.net === 'det_in'); v.setSelection([k]); return [0.5*(k.a[0]+k.b[0]), 0.5*(k.a[1]+k.b[1])]; })()")
    page.mouse.move(*at(det_trk[0], det_trk[1]))
    key("g")
    page.mouse.move(*at(14, 12), steps=3)
    page.wait_for_timeout(60)
    drag_vios = ed("t.session?.violations?.length || 0")
    want(drag_vios >= 1, f"expected clearance violation when dragging track onto obstacle, got {drag_vios}")
    page.screenshot(path=os.path.join(shot_dir, "PE.4_track_drag.png"))
    page.mouse.click(*at(14, 12))
    want(json.loads(ed("JSON.stringify(d.raw)")) == before_drag and ed("Boolean(t.session)"), "default mode allowed dropping violating dragged track")
    key("Escape")

    # Restore original TIA carrier document & verify Route bar layout at 1366x768
    ed("(e.loadDoc(arg), e.fit(), 0)", keep)
    page.set_viewport_size({"width": 1366, "height": 768})
    page.wait_for_timeout(150)
    key("x")
    page.wait_for_timeout(120)
    rt_chk = page.evaluate(
        """() => {
          const bar = document.getElementById('pcbEdRouteBar').getBoundingClientRect();
          const stg = document.getElementById('pcbEdStage').getBoundingClientRect();
          const left = document.querySelector('.pcb-ed-leftbar');
          return {
            barVisible: bar.width > 50 && bar.height > 16,
            barInside: bar.right <= stg.right + 1 && bar.bottom <= stg.bottom + 1,
            toolsHidden: left.scrollHeight - left.clientHeight,
          };
        }"""
    )
    want(rt_chk["barVisible"] and rt_chk["barInside"] and rt_chk["toolsHidden"] <= 0, f"PE.4 1366x768 layout: {rt_chk}")
    key("Escape")
    page.set_viewport_size({"width": 1440, "height": 900})
    page.wait_for_timeout(120)
    if len(assertions) == before:
        print("[FLOW] PE.4 interactive routing (45-deg/rounded, snap, V via/layer, DRC walk-around, step-back, net-class Z0, ratsnest, G track drag) OK")


def check_pcb_zones(page, repo_root: str, assertions: list) -> None:
    """PE.5: copper pour zones — Z polygon draw, vertex drag/insert/delete, inspector edits,
    B refill via Rust engine (clearances, board edge, priority, island removal, min width,
    thermal relief), ratsnest connectivity, DRC/Gerber/KiCad export, undo/redo, and 1366x768 layout."""
    before = len(assertions)
    shot_dir = os.path.join(repo_root, ".agent", "pcb_eda", "ekran")
    os.makedirs(shot_dir, exist_ok=True)

    def want(ok, msg):
        if not ok:
            assertions.append(f"PE.5 {msg}")

    def ed(expr, arg=None):
        return page.evaluate(
            "(arg) => { const e = window.__dfPcbEditor, d = e.getDoc(), v = e.getView(), t = e.getTools(), z = e.getZoneTool();"
            f" return ({expr}); }}",
            arg,
        )

    def at(x, y):
        p = ed(
            "(() => { const b = v.canvas.getBoundingClientRect(), s = v.worldToScreen(...arg);"
            " return [b.left + s[0], b.top + s[1]]; })()",
            [x, y],
        )
        return p[0], p[1]

    def key(k):
        page.locator("#pcbEdCanvas").focus()
        page.keyboard.press(k)

    keep = json.loads(ed("JSON.stringify(d.raw)"))
    fixture = {
        "schema": "detforge.pcb/v2",
        "name": "PE.5 Copper Pour Fixture",
        "board": {
            "outline": [
                {"kind": "line", "a": [0, 0], "b": [30, 0]},
                {"kind": "line", "a": [30, 0], "b": [30, 20]},
                {"kind": "line", "a": [30, 20], "b": [0, 20]},
                {"kind": "line", "a": [0, 20], "b": [0, 0]},
            ],
            "cutouts": [
                {"id": "mh-1", "kind": "hole", "center": [26, 16], "dia": 2.0, "plated": False}
            ],
            "thickness_mm": keep["board"]["thickness_mm"],
            "stackup": keep["board"]["stackup"],
        },
        "rules": keep["rules"],
        "nets": [
            {"id": "net-1", "name": "GND", "class": "power"},
            {"id": "net-2", "name": "SIG", "class": "default"},
        ],
        "footprints": {
            "PAD_1P2": {
                "name": "PAD_1P2",
                "description": "1.2 mm test SMD pad",
                "pads": [{
                    "num": "1", "kind": "smd", "shape": "rect",
                    "x": 0, "y": 0, "rot": 0, "w": 1.2, "h": 1.2,
                    "layers": ["F.Cu", "F.Mask", "F.Paste"],
                }],
            },
        },
        "parts": [
            {"id": "p-g1", "refdes": "G1", "value": "", "footprint_ref": "PAD_1P2", "x": 7, "y": 10, "rot": 0, "side": "top", "locked": False, "pad_nets": {"1": "GND"}},
            {"id": "p-g2", "refdes": "G2", "value": "", "footprint_ref": "PAD_1P2", "x": 21, "y": 10, "rot": 0, "side": "top", "locked": False, "pad_nets": {"1": "GND"}},
            {"id": "p-s1", "refdes": "S1", "value": "", "footprint_ref": "PAD_1P2", "x": 14, "y": 10, "rot": 0, "side": "top", "locked": False, "pad_nets": {"1": "SIG"}},
            {"id": "p-s2", "refdes": "S2", "value": "", "footprint_ref": "PAD_1P2", "x": 14, "y": 15, "rot": 0, "side": "top", "locked": False, "pad_nets": {"1": "SIG"}},
        ],
        "tracks": [
            {"id": "trk-sig", "net": "SIG", "layer": "F.Cu", "width": 0.25, "a": [14, 10], "b": [14, 15]}
        ],
        "vias": [],
        "zones": [],
        "texts": [],
        "dims": [],
        "schematic": {"symbols": [], "wires": [], "labels": []},
    }

    ed("(e.loadDoc(arg), e.fit(), v.setActiveLayer('F.Cu'), 0)", fixture)
    page.wait_for_timeout(120)
    want(ed("d.ratsnest.length") == 1, f"expected 1 unconnected GND airwire before pour, got {ed('d.ratsnest.length')}")

    # 1. Activate Zone tool (Z) and draw a 4-vertex polygon covering G1, G2, S1, S2 and MH1
    key("z")
    want(ed("v.tool") == "zone", "Z did not activate zone tool")
    for vx, vy in ((2, 2), (28, 2), (28, 18), (2, 18)):
        page.mouse.move(*at(vx, vy))
        page.mouse.click(*at(vx, vy))
    want(ed("z.drawing?.pts?.length") == 4, f"expected 4 drawn vertices, got {ed('z.drawing?.pts?.length')}")
    # Close polygon via Enter -> Zone Properties form opens
    key("Enter")
    page.wait_for_selector("#pcbEdZoneForm:not(.hidden)", timeout=5000)
    page.select_option("#pcbEdZoneNet", "GND")
    page.select_option("#pcbEdZoneLayer", "F.Cu")
    page.fill("#pcbEdZoneClr", "0.25")
    page.fill("#pcbEdZoneMw", "0.20")
    page.fill("#pcbEdZoneGap", "0.25")
    page.fill("#pcbEdZoneSpoke", "0.30")
    page.locator("#pcbEdZoneOk").click()

    # Wait for Rust fill_zones completion and commit
    page.wait_for_function(
        "() => (window.__dfPcbEditor.getDoc().zones[0]?.islandCount || 0) >= 1",
        timeout=15000,
    )
    z0 = ed("({ n: d.zones.length, isl: d.zones[0].islandCount, area: d.zones[0].fillAreaMm2, rats: d.ratsnest.length })")
    want(z0["n"] == 1 and z0["isl"] == 1 and z0["area"] > 300.0, f"unexpected zone fill result: {z0}")
    want(z0["rats"] == 0, f"GND pour + thermal spokes should close the GND airwire (expected 0 ratsnest), got {z0['rats']}")
    page.screenshot(path=os.path.join(shot_dir, "PE.5_zone_pour.png"))

    # 2. Verify filled document passes Rust DRC, Gerber (G36*/G37*), and KiCad ((zone ... (filled_polygon ...)))
    pipe = page.evaluate(
        """async () => {
          const doc = window.__dfPcbEditor.getDoc().raw;
          const post = async (mode) => {
            const r = await fetch('/api/pcb-doc/convert', {
              method: 'POST',
              headers: { 'Content-Type': 'application/json' },
              body: JSON.stringify({ mode, doc }),
            });
            return { ok: r.ok, status: r.status, data: await r.json() };
          };
          const drc = await post('drc');
          const gbr = await post('gerber');
          const kicad = await post('kicad');
          const gndNet = (drc.data?.drc?.nets || []).find((n) => n.name === 'GND');
          const fcu = gbr.data?.gerber?.gerber_layers?.['F_Cu.gtl'] || '';
          const ktxt = kicad.data?.kicad_pcb || '';
          return {
            drcOk: drc.ok && drc.data?.drc?.summary?.passed === true,
            gndStatus: gndNet?.status,
            gbrRegion: gbr.ok && fcu.includes('G36*') && fcu.includes('G37*'),
            kicadZone: kicad.ok && ktxt.includes('(zone (net ') && ktxt.includes('(filled_polygon'),
          };
        }"""
    )
    want(pipe["drcOk"] and pipe["gndStatus"] == "connected", f"PE.5 DRC/connectivity failed: {pipe}")
    want(pipe["gbrRegion"], f"PE.5 Gerber missing G36*/G37* region: {pipe}")
    want(pipe["kicadZone"], f"PE.5 KiCad missing zone/filled_polygon: {pipe}")

    # 3. Edit zone polygon: drag corner vertex (28, 18) -> (25, 18), then double-click edge to add 5th vertex
    ed("v.setSelection([d.zones[0]])")
    v_start = at(28, 18)
    v_end = at(25, 18)
    page.mouse.move(*v_start)
    page.mouse.down()
    page.mouse.move(*v_end, steps=4)
    page.mouse.up()
    page.wait_for_timeout(80)
    poly_after_drag = ed("d.raw.zones[0].poly")
    want(abs(poly_after_drag[2][0] - 25.0) < 0.6, f"vertex drag did not move corner: {poly_after_drag}")
    want(ed("d.raw.zones[0].fill === undefined"), "editing zone vertex should clear stale fill until B refill")

    # Double-click top edge midpoint (13.5, 18) to insert a 5th vertex
    page.mouse.dblclick(*at(13.5, 18))
    page.wait_for_timeout(80)
    want(ed("d.raw.zones[0].poly.length") == 5, f"dblclick on zone edge did not add vertex: {ed('d.raw.zones[0].poly.length')}")

    # 4. Edit clearance in Inspector (0.25 -> 0.50) and press B to refill -> copper area shrinks cleanly
    page.fill("#pcbInsp_clearance", "0.50")
    page.locator("#pcbInsp_clearance").dispatch_event("change")
    page.wait_for_timeout(80)
    want(abs(ed("d.zones[0].clearance") - 0.50) < 1e-4, "inspector clearance edit did not apply")

    key("b")
    page.wait_for_function(
        "() => (window.__dfPcbEditor.getDoc().zones[0]?.islandCount || 0) >= 1",
        timeout=15000,
    )
    z1 = ed("({ isl: d.zones[0].islandCount, area: d.zones[0].fillAreaMm2, rats: d.ratsnest.length })")
    want(z1["isl"] == 1 and z1["area"] < z0["area"] - 10.0 and z1["rats"] == 0, f"B refill after edit failed: {z0} -> {z1}")
    page.screenshot(path=os.path.join(shot_dir, "PE.5_zone_edited.png"))

    # 5. Undo/Redo of B refill
    key("Control+z")
    want(ed("d.raw.zones[0].fill === undefined"), "Ctrl+Z did not undo B refill")
    key("Control+y")
    want(ed("(d.zones[0]?.islandCount || 0) === 1"), "Ctrl+Y did not redo B refill")

    # 6. 1366x768 layout check with toolbar + topbar + Zone form open
    page.set_viewport_size({"width": 1366, "height": 768})
    page.wait_for_timeout(150)
    ed("(v.setTool('zone'), t.ui.openZone({ poly: [[2,2],[10,2],[10,10],[2,10]], layer: 'F.Cu' }), 0)")
    page.wait_for_timeout(100)
    z_chk = page.evaluate(
        """() => {
          const left = document.querySelector('.pcb-ed-leftbar');
          const top = document.querySelector('.pcb-ed-topbar');
          const frm = document.getElementById('pcbEdZoneForm').getBoundingClientRect();
          const stg = document.getElementById('pcbEdStage').getBoundingClientRect();
          return {
            toolsHidden: left.scrollHeight - left.clientHeight,
            topCut: top.scrollWidth - top.clientWidth,
            formInside: frm.width > 100 && frm.right <= stg.right + 1 && frm.bottom <= stg.bottom + 1,
          };
        }"""
    )
    want(z_chk["toolsHidden"] <= 0 and z_chk["topCut"] <= 1 and z_chk["formInside"], f"PE.5 1366x768 layout: {z_chk}")
    page.screenshot(path=os.path.join(shot_dir, "PE.5_1366x768.png"))
    page.locator("#pcbEdZoneCancel").click()

    # Restore TIA carrier & viewport
    ed("(v.setTool('select'), e.loadDoc(arg), e.fit(), 0)", keep)
    page.set_viewport_size({"width": 1440, "height": 900})
    page.wait_for_timeout(120)
    if len(assertions) == before:
        print("[FLOW] PE.5 copper zones (Z draw, vertex edit, inspector, B refill, thermal connectivity, DRC/Gerber/KiCad, 1366x768) OK")


def check_pcb_drc_erc(page, repo_root: str, assertions: list[str]):
    """PE.6: DRC & ERC panel, configurable rules & net classes, full-board audit,
    incremental live check while moving, click-to-locate, waivers with rationale, and TR/EN layout."""
    before = len(assertions)
    want = lambda ok, msg: None if ok else assertions.append(f"PE.6 {msg}")
    shot_dir = os.path.join(repo_root, ".agent", "pcb_eda", "ekran")
    os.makedirs(shot_dir, exist_ok=True)

    def ed(expr: str, arg=None):
        fn = (
            "(arg) => { const e = window.__dfPcbEditor; const d = e.getDoc(); const v = e.getView();"
            f" const t = e.getTools(); const p = e.getDrcPanel(); return ({expr}); }}"
        )
        return page.evaluate(fn, arg)

    def at(wx: float, wy: float):
        return ed(
            "(() => { const r = document.getElementById('pcbEdCanvas').getBoundingClientRect();"
            " const [x, y] = v.worldToScreen(arg[0], arg[1]); return [r.left + x, r.top + y]; })()",
            [wx, wy],
        )

    # Load a fresh clean TIA carrier (earlier PE.3 editing flow leaves X_TIA shifted by +2 mm)
    ed("(v.setTool('select'), e.loadExample('tia_carrier'))")
    ed("(e.fit(), 0)")
    keep = json.loads(ed("JSON.stringify(d.raw)"))

    # 1. Open DRC/ERC panel on clean TIA carrier -> 0 blocking errors & 0 warnings
    page.locator("#pcbEdDrcBtn").click()
    page.wait_for_selector("#pcbEdDrcDrawer:not(.hidden)", timeout=5000)
    page.wait_for_function(
        "() => window.__dfPcbEditor?.getDrcPanel()?.audit?.summary?.active_errors === 0 && !window.__dfPcbEditor?.getDrcPanel()?.busy",
        timeout=15000,
    )
    badge_ok = (page.locator("#pcbEdDrcBadge").inner_text() or "").strip()
    want(badge_ok == "0", f"clean TIA carrier DRC badge expected '0', got {badge_ok!r}")

    # 2. Configurable rules & net classes: tighten min_trace_width -> triggers errors -> undo restores 0
    page.locator('[data-drc-tab="rules"]').click()
    page.wait_for_selector("#pcbRuleMinW", timeout=5000)
    page.fill("#pcbRuleMinW", "0.35")
    page.locator("#pcbDrcApplyRulesBtn").click()
    page.wait_for_function(
        "() => (window.__dfPcbEditor?.getDrcPanel()?.audit?.summary?.drc_errors || 0) > 0",
        timeout=15000,
    )
    # Add a custom net class and assign det_in to it
    page.fill("#pcbDrcNewNcName", "rf_50")
    page.locator("#pcbDrcAddNcBtn").click()
    page.wait_for_selector('tr[data-nc-row="rf_50"]', timeout=5000)
    page.select_option('[data-net-assign="det_in"]', "rf_50")
    want(
        ed("d.raw.nets.find((n) => n.name === 'det_in')?.class === 'rf_50'"),
        "assigning net class rf_50 to det_in did not update document",
    )
    # Restore via reload for clean deliberate faulty fixture test
    page.locator('[data-drc-tab="drc"]').click()

    # 3. Deliberate faulty board: PE.3 R_OUT overlap + IN- short + silkscreen-over-pad + ERC conflict & unconnected pin
    faulty = json.loads(json.dumps(keep))
    r_out = next(p for p in faulty["parts"] if p["refdes"] == "R_OUT")
    r_out["x"] = 21.3
    r_out["y"] = 12.5
    faulty["tracks"].append({
        "id": "trk-pe6-short",
        "net": "det_in",
        "layer": "F.Cu",
        "width": 0.25,
        "a": [16.025, 13.135],
        "b": [16.025, 10.20],
    })
    faulty["texts"].append({
        "id": "txt-pe6-silk",
        "text": "SILK",
        "layer": "F.SilkS",
        "x": 18.5 - 2.475,
        "y": 12.5 + 0.635,
        "size": 1.0,
        "thickness": 0.15,
        "rot": 0.0,
    })
    j_bias = next(p for p in faulty["parts"] if p["refdes"] == "J_BIAS")
    r_bias = next(p for p in faulty["parts"] if p["refdes"] == "R_BIAS")
    j_bias["pin_types"] = {"+": "output"}
    r_bias["pin_types"] = {"1": "output"}
    faulty["schematic"] = {
        "symbols": [{
            "id": "sym-pe6",
            "refdes": "U_ERC",
            "value": "TEST",
            "kind": "Subcircuit",
            "footprint_ref": "",
            "x": 10.0,
            "y": 10.0,
            "rot": 0.0,
            "pins": [{
                "num": "1",
                "name": "FLOAT_IN",
                "x": 0.0,
                "y": 0.0,
                "net": "",
                "pin_type": "input",
            }],
        }],
        "wires": [],
        "labels": [],
    }
    ed("(e.loadDoc(arg), e.fit(), 0)", faulty)
    page.wait_for_function(
        "() => !window.__dfPcbEditor?.getDrcPanel()?.busy && (window.__dfPcbEditor?.getDrcPanel()?.audit?.summary?.drc_errors || 0) >= 3 && (window.__dfPcbEditor?.getDrcPanel()?.audit?.summary?.erc_errors || 0) >= 2",
        timeout=15000,
    )
    codes = ed("({ drc: p.audit.drc.violations.map((x) => x.code), erc: p.audit.erc.violations.map((x) => x.code) })")
    for need_drc in ("DRC-SHORT", "DRC-PLACE", "DRC-SILK-PAD"):
        want(need_drc in codes["drc"], f"missing {need_drc} in faulty board DRC: {codes['drc']}")
    for need_erc in ("ERC-OUT-CONFLICT", "ERC-UNCONN-PIN"):
        want(need_erc in codes["erc"], f"missing {need_erc} in faulty board ERC: {codes['erc']}")

    # 4. Click-to-locate on first DRC violation pans & zooms camera onto its coordinates
    first_pos = ed("p.audit.drc.violations[0].position_mm")
    page.locator('#pcbDrcBody [data-drc-row="0"]').click()
    page.wait_for_timeout(120)
    cam = ed("({ cx: v.cam.cx, cy: v.cam.cy, s: v.cam.pxPerMm, act: p.activeFinding?.violation?.code })")
    want(
        abs(cam["cx"] - first_pos[0]) < 0.05 and abs(cam["cy"] - first_pos[1]) < 0.05 and cam["s"] >= 20,
        f"click-to-locate did not focus violation {first_pos}: {cam}",
    )

    # 5. Grant a waiver with rationale on first DRC violation -> active errors decrease by 1 -> remove restores it
    err_before = ed("p.audit.summary.drc_errors")
    page.locator('#pcbDrcBody [data-drc-waive="0"]').click()
    page.wait_for_selector("#pcbDrcWaiverReason", timeout=5000)
    page.fill("#pcbDrcWaiverReason", "Reviewed intentional test fixture exception")
    page.locator('#pcbDrcWaiverForm button[type="submit"]').click()
    page.wait_for_function(
        "(prev) => (window.__dfPcbEditor?.getDrcPanel()?.audit?.summary?.drc_errors ?? 999) === prev - 1",
        arg=err_before,
        timeout=15000,
    )
    page.locator('[data-drc-tab="waivers"]').click()
    waiv_txt = (page.locator("#pcbDrcBody").inner_text() or "").strip()
    want("Reviewed intentional test fixture exception" in waiv_txt, f"waiver reason not listed: {waiv_txt!r}")
    page.locator("#pcbDrcBody [data-waiver-rm]").first.click()
    page.wait_for_function(
        "(prev) => (window.__dfPcbEditor?.getDrcPanel()?.audit?.summary?.drc_errors ?? 0) === prev",
        arg=err_before,
        timeout=15000,
    )

    # 6. ERC tab shows conflict and locates on click
    page.locator('[data-drc-tab="erc"]').click()
    erc_txt = (page.locator("#pcbDrcBody").inner_text() or "").strip()
    want("ERC-OUT-CONFLICT" in erc_txt and "ERC-UNCONN-PIN" in erc_txt, f"ERC tab missing violations: {erc_txt!r}")

    # 7. Screenshot at 1920x1080 and 1366x768 with DRC drawer open + TR/EN check
    page.locator('[data-drc-tab="drc"]').click()
    page.locator('#pcbDrcBody [data-drc-row="0"]').click()
    page.locator("#btnLangTr").click()
    page.wait_for_timeout(120)
    want("DRC / ERC Denetimi" in (page.locator("#pcbDrcTitle").inner_text() or ""), "PE.6 TR drawer title mismatch")
    for vw, vh in ((1920, 1080), (1366, 768)):
        page.set_viewport_size({"width": vw, "height": vh})
        page.wait_for_timeout(160)
        ed("(v.resize(), 0)")
        chk = page.evaluate(
            """() => {
              const top = document.querySelector('.pcb-ed-topbar');
              const cRect = document.getElementById('pcbEdCanvas').getBoundingClientRect();
              const dRect = document.getElementById('pcbEdDrcDrawer').getBoundingClientRect();
              const sRect = document.getElementById('pcbEdStatusbar').getBoundingClientRect();
              return {
                topCut: top.scrollWidth - top.clientWidth,
                canvasH: Math.round(cRect.height),
                drawerH: Math.round(dRect.height),
                drawerAboveStatus: Math.round(sRect.top - dRect.bottom) >= -1,
              };
            }"""
        )
        want(
            chk["topCut"] <= 1 and chk["canvasH"] >= 140 and chk["drawerH"] >= 140 and chk["drawerAboveStatus"],
            f"layout failed at {vw}x{vh}: {chk}",
        )
        page.screenshot(path=os.path.join(shot_dir, f"PE.6_{vw}x{vh}.png"))
    page.locator("#btnLangEn").click()
    page.wait_for_timeout(120)
    want("DRC / ERC Audit" in (page.locator("#pcbDrcTitle").inner_text() or ""), "PE.6 EN drawer title mismatch")

    # 8. Incremental live DRC while moving R_OUT onto X_TIA
    page.set_viewport_size({"width": 1440, "height": 900})
    page.wait_for_timeout(120)
    ed("(e.loadDoc(arg), e.fit(), 0)", keep)
    page.locator("#pcbDrcCloseBtn").click()
    page.wait_for_timeout(100)
    ed("e.selectPartByRefdes('R_OUT')")
    page.locator("#pcbEdCanvas").focus()
    page.mouse.move(*at(24.5, 12.5))
    page.keyboard.press("m")
    page.mouse.move(*at(18.5, 12.5), steps=5)
    page.wait_for_timeout(140)
    live_n = ed("t.session?.liveViolations?.length || 0")
    hud_txt = (page.locator("#pcbEdHud").inner_text() or "").strip()
    want(live_n >= 1 and "DRC" in hud_txt, f"live DRC while moving failed: count={live_n}, hud={hud_txt!r}")
    page.keyboard.press("Escape")

    # Restore clean carrier
    ed("(v.setTool('select'), e.loadDoc(arg), e.fit(), 0)", keep)
    page.wait_for_timeout(120)
    if len(assertions) == before:
        print("[FLOW] PE.6 DRC/ERC panel (audit, rules, net classes, click-to-locate, waivers, live move DRC, TR/EN, 1920x1080 & 1366x768) OK")


def check_fab_dialog_layout(page, shot_dir: str, assertions: list[str]) -> None:
    """UR.1: export dialog in its fullest state (DRC errors + rationale field) and the top bar must
    fit without clipped text in TR and EN, at 1920x1080 and 1366x768."""
    before = len(assertions)
    for btn, lang in (("#btnLangTr", "tr"), ("#btnLangEn", "en")):
        page.evaluate("(sel) => document.querySelector(sel).click()", btn)
        for vw, vh in ((1920, 1080), (1366, 768)):
            page.set_viewport_size({"width": vw, "height": vh})
            page.wait_for_timeout(200)
            chk = page.evaluate(
                """() => {
                  const modal = document.getElementById('pcbEdExportModal');
                  const box = modal.firstElementChild.getBoundingClientRect();
                  const top = document.querySelector('.pcb-ed-topbar');
                  const clipped = [...modal.querySelectorAll('button, label, .pcb-ed-io-drc, .pcb-ed-io-note'),
                                   document.getElementById('pcbEdFabZipBtn')]
                    .filter((el) => el.offsetParent && el.scrollWidth - el.clientWidth > 1 && el.clientWidth > 0)
                    .map((el) => el.id || el.className || el.textContent.trim());
                  return {
                    inside: box.left >= 0 && box.top >= 0 && box.right <= innerWidth && box.bottom <= innerHeight,
                    topCut: top.scrollWidth - top.clientWidth,
                    clipped,
                    reasonShown: Boolean(document.getElementById('pcbEdExportReason').offsetParent),
                    label: document.getElementById('pcbEdExportReasonLbl').textContent,
                  };
                }"""
            )
            page.screenshot(path=os.path.join(shot_dir, f"UR.1_{vw}x{vh}_{lang}.png"))
            word = "gerekçesi" if lang == "tr" else "rationale"
            if not (chk["inside"] and chk["topCut"] <= 1 and not chk["clipped"] and chk["reasonShown"] and word in chk["label"]):
                assertions.append(f"UR.1 export dialog layout at {vw}x{vh} {lang}: {chk}")
    page.set_viewport_size({"width": 1440, "height": 900})
    page.wait_for_timeout(150)
    if len(assertions) == before:
        print("[FLOW] UR.1 export dialog layout (TR/EN, 1920x1080 & 1366x768) OK")


def run_smoke(server_bin: str, repo_root: str, port: int, run_workflows: bool) -> int:
    base_url = f"http://127.0.0.1:{port}"
    proc = subprocess.Popen(
        [server_bin, "--port", str(port)],
        cwd=repo_root,
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
    )
    page_errors: list[str] = []
    console_errors: list[str] = []
    bad_responses: list[str] = []
    assertions: list[str] = []

    try:
        wait_for_server(base_url)
        print(f"[INFO] df-server started at {base_url} ({server_bin})")

        with sync_playwright() as p:
            browser = launch_browser(p)
            context = browser.new_context(
                viewport={"width": 1440, "height": 900},
                accept_downloads=True,
            )
            page = context.new_page()

            seen_bad: set[str] = set()
            # Only deliberate negative tests may answer 422, and only while their flag is set.
            expect_pcb_422 = {"on": False, "hit": 0}
            expect_validate_422 = {"on": False, "hit": 0}

            def on_resp(resp):
                if expect_pcb_422["on"] and resp.status == 422 and resp.url.endswith("/api/pcb"):
                    expect_pcb_422["hit"] += 1
                    return
                if expect_validate_422["on"] and resp.status == 422 and resp.url.endswith("/api/validate"):
                    expect_validate_422["hit"] += 1
                    return
                if resp.url.startswith(base_url) and resp.status >= 400:
                    entry = f"{resp.status} {resp.url}"
                    if entry not in seen_bad:
                        seen_bad.add(entry)
                        bad_responses.append(entry)

            context.on("response", on_resp)
            page.on("response", on_resp)
            page.on("pageerror", lambda err: page_errors.append(str(err)))
            page.on(
                "console",
                lambda msg: console_errors.append(f"{msg.type}: {msg.text} ({msg.location})")
                if msg.type == "error"
                and not (expect_pcb_422["on"] and "422" in msg.text and "/api/pcb" in str(msg.location))
                and not (expect_validate_422["on"] and "422" in msg.text and "/api/validate" in str(msg.location))
                else None,
            )

            # 1. Visit TR and EN, verify #selProject and #modelTree populated, click all 22 tabs
            for lang in ("tr", "en"):
                page.goto(f"{base_url}/?lang={lang}", wait_until="networkidle", timeout=30000)
                page.wait_for_timeout(800)

                proj_count = page.locator("#selProject option").count()
                tree_len = len((page.locator("#modelTree").inner_text() or "").strip())
                print(
                    f"[CHECK:{lang}] #selProject options={proj_count}, #modelTree text_len={tree_len}"
                )
                if proj_count == 0:
                    assertions.append(f"[{lang}] #selProject has 0 options")
                if tree_len == 0:
                    assertions.append(f"[{lang}] #modelTree is empty")

                # Reveal all 22 tabs via the category ribbon "All (22)" button
                cat_all = page.locator("#catBtnAll")
                if cat_all.count() > 0 and cat_all.is_visible():
                    cat_all.click()
                    page.wait_for_timeout(120)

                tabs = page.locator(".tab[data-tab]")
                tab_count = tabs.count()
                if tab_count != 22:
                    assertions.append(f"[{lang}] expected 22 tabs, found {tab_count}")
                clicked = []
                for i in range(tab_count):
                    btn = tabs.nth(i)
                    tab_name = btn.get_attribute("data-tab") or f"idx_{i}"
                    if btn.is_visible():
                        btn.click()
                        page.wait_for_timeout(120)
                        panel = page.locator(f"#tab-{tab_name}")
                        if panel.count() == 0 or not panel.is_visible():
                            assertions.append(
                                f"[{lang}] tab panel #tab-{tab_name} not visible after click"
                            )
                        clicked.append(tab_name)
                    else:
                        assertions.append(f"[{lang}] tab button {tab_name} is not visible")
                print(f"[CHECK:{lang}] clicked {len(clicked)}/22 tabs cleanly")

            # 2. Run core interactive workflows in EN mode (skip if page already broke)
            if run_workflows and not page_errors and not assertions:
                print("[INFO] Running core interactive workflows...")
                page.goto(f"{base_url}/?lang=en", wait_until="networkidle", timeout=30000)
                page.wait_for_timeout(500)
                page.locator("#catBtnAll").click()
                page.wait_for_timeout(150)

                # 2a. Compute Study
                page.locator("#btnRun").click()
                page.wait_for_function(
                    "() => (document.getElementById('mcaMetrics')?.children.length || 0) > 0 && !document.getElementById('btnDiagBadge')?.classList.contains('hidden')",
                    timeout=30000,
                )
                diag_text = (page.locator("#btnDiagBadge").inner_text() or "").strip()
                print(f"[FLOW] Compute Study OK (Physics Check: {diag_text})")

                # 2b. Optics
                page.locator('.tab[data-tab="optics"]').click()
                page.locator("#btnRunOptics").click()
                page.wait_for_function(
                    "() => (document.getElementById('opticsMetrics')?.children.length || 0) > 0",
                    timeout=20000,
                )
                gz1_chk = page.evaluate(
                    """() => {
                      const h = window.__dfUi || {};
                      const gUniform = h.opticsHistBinGeometry?.(
                        Array.from({ length: 10 }, (_, i) => [i + 0.5, i + 1])
                      );
                      const gOffset = h.opticsHistBinGeometry?.([[15, 3], [25, 8], [35, 2]]);
                      const gSingle = h.opticsHistBinGeometry?.([[5, 12]]);
                      const placed = [];
                      const ys = [0, 1, 2].map(() => {
                        const y = h.spectroPlacePeakLabelY?.(100, 90, 34, placed, 34, 240, 13);
                        placed.push({ x: 100, y, w: 90, h: 13 });
                        return y;
                      });
                      return { gUniform, gOffset, gSingle, ys };
                    }"""
                )
                gu = gz1_chk.get("gUniform") or {}
                if (
                    abs(float(gu.get("xMin", -1)) - 0.0) > 1e-9
                    or abs(float(gu.get("xMax", -1)) - 10.0) > 1e-9
                    or len(gu.get("edges") or []) != 11
                    or any(
                        abs(0.5 * (gu["edges"][i] + gu["edges"][i + 1]) - (i + 0.5)) > 1e-9
                        for i in range(10)
                    )
                ):
                    assertions.append(f"DZ.GZ.1 uniform optics bin geometry mismatch: {gu}")
                go = gz1_chk.get("gOffset") or {}
                if (
                    abs(float(go.get("xMin", -1)) - 10.0) > 1e-9
                    or abs(float(go.get("xMax", -1)) - 40.0) > 1e-9
                    or go.get("edges") != [10, 20, 30, 40]
                ):
                    assertions.append(f"DZ.GZ.1 offset (t0>0) optics bin geometry mismatch: {go}")
                gs = gz1_chk.get("gSingle") or {}
                if (
                    abs(float(gs.get("xMin", -1)) - 0.0) > 1e-9
                    or abs(float(gs.get("xMax", -1)) - 10.0) > 1e-9
                ):
                    assertions.append(f"DZ.GZ.1 single-bin optics geometry mismatch: {gs}")
                ys = gz1_chk.get("ys") or []
                if len(ys) != 3 or len(set(ys)) != 3 or any(abs(ys[i] - ys[j]) < 13 for i in range(3) for j in range(i + 1, 3)):
                    assertions.append(f"DZ.GZ.1 spectro 3-peak label placement overlapped: {ys}")
                print("[FLOW] Optics OK")

                # 2c. FEM Planar vs Pixelated CZT comparison
                page.locator('.tab[data-tab="fem"]').click()
                page.locator("#btnFemCompareCzt").click()
                page.wait_for_function(
                    "() => (document.getElementById('femCztMetrics')?.children.length || 0) >= 4",
                    timeout=30000,
                )
                print("[FLOW] FEM CZT Comparison OK")

                # 2d. Binary ORTEC .chn upload + Auto-Calibration
                with tempfile.TemporaryDirectory(prefix="detforge_smoke_files_") as tmpdir:
                    chn_path = os.path.join(tmpdir, "smoke_synthetic.chn")
                    with open(chn_path, "wb") as f:
                        f.write(make_synthetic_chn_bytes())
                    page.locator('.tab[data-tab="spectro"]').click()
                    if not page.locator("#chkSpectroAutoCal").is_checked():
                        page.locator("#chkSpectroAutoCal").check()
                    page.locator("#inpSpectroFile").set_input_files(chn_path)
                    page.wait_for_function(
                        "() => (document.getElementById('spectroStatus')?.textContent || '').includes('R²=')",
                        timeout=20000,
                    )
                    print("[FLOW] Spectroscopy .chn + Auto-Cal OK")

                    # 2e. Neutron waveform CSV upload
                    neut_path = os.path.join(tmpdir, "smoke_waveforms.csv")
                    with open(neut_path, "w", encoding="utf-8") as f:
                        f.write(make_synthetic_neutron_csv())
                    page.locator('.tab[data-tab="neutron"]').click()
                    page.locator("#inpNeutCsvFile").set_input_files(neut_path)
                    page.wait_for_function(
                        "() => (document.getElementById('neutMetrics')?.children.length || 0) > 0 && (document.getElementById('neutStatus')?.textContent || '').includes('smoke_waveforms.csv')",
                        timeout=20000,
                    )
                    # A slow example reply that arrives after the upload must not replace the uploaded result
                    held = []

                    def hold_example(route):
                        if "waveform_csv" in (route.request.post_data or ""):
                            route.continue_()
                        else:
                            held.append(route)

                    page.route("**/api/neutron", hold_example)
                    page.locator("#btnRunNeutron").click()
                    for _ in range(100):
                        if held:
                            break
                        page.wait_for_timeout(50)
                    page.locator("#inpNeutCsvFile").set_input_files([])
                    page.locator("#inpNeutCsvFile").set_input_files(neut_path)
                    page.wait_for_function(
                        "() => (document.getElementById('neutStatus')?.textContent || '').includes('smoke_waveforms.csv')",
                        timeout=60000,
                    )
                    with page.expect_response("**/api/neutron", timeout=60000):
                        held[0].continue_()
                    page.wait_for_timeout(300)
                    late = page.locator("#neutStatus").inner_text()
                    if "smoke_waveforms.csv" not in late:
                        assertions.append(f"late example reply replaced the uploaded neutron result: {late}")
                    page.unroute("**/api/neutron")
                    print("[FLOW] Neutron waveform CSV OK")

                # 2f. PCB run + drag-and-drop X_TIA + KiCad (.kicad_pcb) export
                page.locator('.tab[data-tab="pcb"]').click()
                page.locator("#btnRunPcb").click()
                page.wait_for_selector('#DragHandles polygon[data-refdes="X_TIA"]', timeout=25000)
                handle = page.locator('#DragHandles polygon[data-refdes="X_TIA"]')
                box = handle.bounding_box()
                if not box:
                    assertions.append("PCB X_TIA drag handle has no bounding box")
                else:
                    cx = box["x"] + box["width"] / 2
                    cy = box["y"] + box["height"] / 2
                    page.mouse.move(cx, cy)
                    page.mouse.down()
                    page.mouse.move(cx + 18, cy, steps=5)
                    page.mouse.up()
                    page.wait_for_timeout(1200)
                    print("[FLOW] PCB Drag-and-Drop OK")

                # 2f-bis. PCB panel enlarge/Esc, wheel zoom + fit, arrow nudge + undo, rejected position
                vb_js = "() => document.querySelector('#pcbBoardView svg').getAttribute('viewBox').split(/[ ,]+/).map(Number)"
                board_box = page.locator("#pcbBoardView").locator("xpath=ancestor::div[contains(@class,'plot-box')][1]")
                max_btn = board_box.locator(".df-max-btn")
                if max_btn.count() != 1:
                    assertions.append("PCB board panel has no single enlarge button")
                else:
                    max_btn.click()
                    page.wait_for_selector(".plot-box.df-max #pcbBoardView", timeout=5000)
                    big = page.locator("#pcbBoardView").bounding_box()
                    page.keyboard.press("Escape")
                    page.wait_for_function("() => !document.querySelector('.plot-box.df-max')", timeout=5000)
                    small = page.locator("#pcbBoardView").bounding_box()
                    if not big or not small or big["width"] <= small["width"]:
                        assertions.append(f"PCB enlarge did not grow the board view ({small} -> {big})")
                    else:
                        print("[FLOW] PCB enlarge + Esc OK")

                vb0 = page.evaluate(vb_js)
                page.locator("#pcbBoardView").scroll_into_view_if_needed()
                sb = page.locator("#pcbBoardView svg").bounding_box()
                page.mouse.move(sb["x"] + sb["width"] / 2, sb["y"] + sb["height"] / 2)
                page.mouse.wheel(0, -400)
                page.wait_for_timeout(300)
                vb1 = page.evaluate(vb_js)
                if not vb1[2] < vb0[2]:
                    assertions.append(f"PCB wheel did not zoom in: {vb0} -> {vb1}")
                page.locator("#btnPcbFit").click()
                vb2 = page.evaluate(vb_js)
                if any(abs(a - b) > 1e-6 for a, b in zip(vb0, vb2)):
                    assertions.append(f"PCB Fit did not restore the whole board: {vb0} -> {vb2}")
                else:
                    print("[FLOW] PCB wheel zoom + fit OK")

                page.select_option("#selPcbComp", "X_TIA")
                x0 = float(page.locator("#numPcbX").input_value())
                page.locator("#pcbBoardView").focus()
                page.keyboard.press("ArrowRight")
                page.wait_for_function(
                    "(x0) => Math.abs(Number(document.getElementById('numPcbX').value) - (x0 + 0.5)) < 1e-6 && !document.getElementById('btnPcbUndo').disabled",
                    arg=x0,
                    timeout=20000,
                )
                page.locator("#pcbBoardView").focus()
                page.keyboard.press("Control+z")
                page.wait_for_function(
                    "(x0) => Math.abs(Number(document.getElementById('numPcbX').value) - x0) < 1e-6",
                    arg=x0,
                    timeout=20000,
                )
                print("[FLOW] PCB arrow nudge 0.5 mm + undo OK")

                undo_before = page.locator("#btnPcbUndo").is_disabled()
                expect_pcb_422["on"] = True
                page.fill("#numPcbX", "9999")
                page.locator("#btnPcbApplyMove").click()
                page.wait_for_function(
                    "() => (document.getElementById('pcbStatus')?.textContent || '').startsWith('PCB:')",
                    timeout=20000,
                )
                expect_pcb_422["on"] = False
                # the response hook is registered on both context and page, so one answer may count twice
                if expect_pcb_422["hit"] < 1:
                    assertions.append("PCB out-of-board position was not rejected with 422")
                if page.locator("#btnPcbUndo").is_disabled() != undo_before:
                    assertions.append("PCB rejected position changed the undo history")
                page.select_option("#selPcbComp", "X_TIA")  # coordinates fall back to the last accepted placement
                if abs(float(page.locator("#numPcbX").input_value()) - x0) > 1e-6:
                    assertions.append("PCB rejected position was kept in the board state")
                page.fill("#numPcbX", str(x0 + 1.0))
                page.locator("#btnPcbApplyMove").click()
                page.wait_for_function(
                    "() => (document.getElementById('pcbStatus')?.textContent || '').length > 0 && !(document.getElementById('pcbStatus').textContent).startsWith('PCB:') && !document.getElementById('btnPcbUndo').disabled",
                    timeout=20000,
                )
                page.wait_for_selector('#DragHandles polygon[data-refdes="X_TIA"]', timeout=20000)
                print("[FLOW] PCB works again after a rejected position OK")

                # 2f-pb2. PB.2: rotation (button + R key + undo), live drag collision warning, layout JSON save/load
                page.select_option("#selPcbComp", "X_TIA")
                page.locator("#btnPcbRotate").click()
                page.wait_for_function(
                    "() => (document.getElementById('pcbCompAngle')?.textContent || '').trim() === '90°'",
                    timeout=20000,
                )
                page.locator("#pcbBoardView").focus()
                page.keyboard.press("r")
                page.wait_for_function(
                    "() => (document.getElementById('pcbCompAngle')?.textContent || '').trim() === '180°'",
                    timeout=20000,
                )
                page.locator("#pcbBoardView").focus()
                page.keyboard.press("Control+z")
                page.wait_for_function(
                    "() => (document.getElementById('pcbCompAngle')?.textContent || '').trim() === '90°'",
                    timeout=20000,
                )
                page.locator("#pcbBoardView").focus()
                page.keyboard.press("Control+z")
                page.wait_for_function(
                    "() => (document.getElementById('pcbCompAngle')?.textContent || '').trim() === '0°'",
                    timeout=20000,
                )
                print("[FLOW] PCB rotate button + R key + undo OK")

                xt_box = page.locator('#DragHandles polygon[data-refdes="X_TIA"]').bounding_box()
                rf_box = page.locator('#DragHandles polygon[data-refdes="R_F"]').bounding_box()
                if not xt_box or not rf_box:
                    assertions.append("PCB PB.2 missing X_TIA or R_F handle for live collision check")
                else:
                    xt_cx, xt_cy = xt_box["x"] + xt_box["width"] / 2, xt_box["y"] + xt_box["height"] / 2
                    rf_cx, rf_cy = rf_box["x"] + rf_box["width"] / 2, rf_box["y"] + rf_box["height"] / 2
                    page.mouse.move(xt_cx, xt_cy)
                    page.mouse.down()
                    page.mouse.move(rf_cx, rf_cy, steps=6)
                    page.wait_for_timeout(120)
                    col_hidden = page.locator("#pcbCollisionBanner").evaluate("el => el.classList.contains('hidden')")
                    col_text = (page.locator("#pcbCollisionBanner").inner_text() or "").strip()
                    col_hit = page.locator('#DragHandles polygon[data-refdes="R_F"].pcb-collide').count()
                    if col_hidden or "R_F" not in col_text or col_hit < 1:
                        assertions.append(
                            f"PCB live drag collision warning failed: hidden={col_hidden}, text={col_text!r}, hit={col_hit}"
                        )
                    page.mouse.move(xt_cx, xt_cy, steps=4)
                    page.mouse.up()
                    page.wait_for_timeout(120)
                    if not page.locator("#pcbCollisionBanner").evaluate("el => el.classList.contains('hidden')"):
                        assertions.append("PCB collision warning stayed visible after cancelling drag")
                    else:
                        print("[FLOW] PCB live drag collision warning OK")

                page.select_option("#selPcbComp", "X_TIA")
                page.locator("#btnPcbRotate").click()
                page.wait_for_function(
                    "() => (document.getElementById('pcbCompAngle')?.textContent || '').trim() === '90°'",
                    timeout=20000,
                )
                with page.expect_download(timeout=20000) as dl_lay_info:
                    page.locator("#btnPcbSaveLayout").click()
                dl_lay = dl_lay_info.value
                with open(dl_lay.path(), "r", encoding="utf-8") as lf:
                    layout_txt = lf.read()
                layout_doc = json.loads(layout_txt)
                xt_saved = next((c for c in layout_doc.get("components", []) if c.get("refdes") == "X_TIA"), None)
                if layout_doc.get("schema_version") != "detforge.pcb-layout/v1" or not xt_saved or xt_saved.get("rotation_deg") != 90:
                    assertions.append(f"PCB saved layout JSON invalid: {layout_doc.get('schema_version')!r}, X_TIA={xt_saved}")
                else:
                    with tempfile.TemporaryDirectory(prefix="detforge_pcb_layout_") as ldir:
                        lay_path = os.path.join(ldir, "saved_layout.json")
                        with open(lay_path, "w", encoding="utf-8") as lf:
                            lf.write(layout_txt)
                        page.locator("#btnPcbResetLayout").click()
                        page.wait_for_function(
                            "() => (document.getElementById('pcbCompAngle')?.textContent || '').trim() === '0°'",
                            timeout=20000,
                        )
                        page.locator("#inpPcbLoadLayout").set_input_files(lay_path)
                        page.wait_for_function(
                            "() => (document.getElementById('pcbCompAngle')?.textContent || '').trim() === '90°'",
                            timeout=20000,
                        )
                        page.locator("#pcbBoardView").focus()
                        page.keyboard.press("Control+z")
                        page.wait_for_function(
                            "() => (document.getElementById('pcbCompAngle')?.textContent || '').trim() === '0°'",
                            timeout=20000,
                        )
                    print(f"[FLOW] PCB layout JSON save/load + undo OK ({dl_lay.suggested_filename})")

                # 2f-ter. Enlarged canvas panel redraws at its new size (bitmap == CSS box, not stretched)
                page.locator('.tab[data-tab="optuq"]').click()
                page.wait_for_function("() => document.getElementById('canvasOptuqConv')?.width > 0", timeout=30000)
                oq_box = page.locator("#canvasOptuqConv").locator("xpath=ancestor::div[contains(@class,'plot-box')][1]")
                oq_box.locator(".df-max-btn").click()
                page.wait_for_timeout(600)
                fit = page.evaluate(
                    "() => { const c = document.getElementById('canvasOptuqConv'); const d = window.devicePixelRatio || 1;"
                    " return [c.width, Math.floor(c.getBoundingClientRect().width * d), c.height, Math.floor(c.getBoundingClientRect().height * d)]; }"
                )
                page.keyboard.press("Escape")
                if abs(fit[0] - fit[1]) > 2 or abs(fit[2] - fit[3]) > 2:
                    assertions.append(f"canvasOptuqConv not redrawn after enlarge (bitmap vs box): {fit}")
                else:
                    print("[FLOW] Enlarged canvas redraws at new size OK")
                page.locator('.tab[data-tab="pcb"]').click()

                with page.expect_download(timeout=20000) as dl_info:
                    page.locator("#btnPcbDownloadKicad").click()
                dl = dl_info.value
                dl_path = dl.path()
                with open(dl_path, "r", encoding="utf-8") as kf:
                    ktxt = kf.read()
                if not ktxt.startswith("(kicad_pcb "):
                    assertions.append("Downloaded .kicad_pcb does not start with '(kicad_pcb '")
                else:
                    print(f"[FLOW] PCB KiCad export OK ({dl.suggested_filename}, {len(ktxt)} bytes)")

                # 2f-pe2. PE.2: Canvas2D PCB EDA editor (dark theme, layers, inspector, status bar,
                # net highlight, pan/zoom/fit, 5,000-pad / 20,000-track perf, 1920x1080 & 1366x768)
                page.locator('.tab[data-tab="pcb"]').click()
                page.locator("#pcbEditorHost").scroll_into_view_if_needed()
                page.wait_for_selector("#pcbEditorHost #pcbEdCanvas", state="visible", timeout=15000)
                page.wait_for_function(
                    "() => (window.__dfPcbEditor?.getDoc()?.parts?.length || 0) >= 4 && (window.__dfPcbEditor?.getDoc()?.tracks?.length || 0) > 0",
                    timeout=15000,
                )

                # Verify dark EDA background, status bar fields, and enlarge button
                pe2_meta = page.evaluate(
                    """() => {
                      const host = document.getElementById('pcbEditorHost');
                      const bg = getComputedStyle(host).backgroundColor;
                      const tools = Array.from(host.querySelectorAll('.pcb-ed-tool[data-tool]')).map((b) => b.dataset.tool);
                      const maxBtns = host.querySelectorAll('.pcb-ed-topbar .df-max-btn').length;
                      return {
                        bg,
                        tools,
                        maxBtns,
                        layer: document.getElementById('pcbStLayerVal')?.textContent?.trim(),
                        track: document.getElementById('pcbStTrackVal')?.textContent?.trim(),
                        via: document.getElementById('pcbStViaVal')?.textContent?.trim(),
                        unit: document.getElementById('pcbStUnitBtn')?.textContent?.trim(),
                      };
                    }"""
                )
                if pe2_meta["bg"] != "rgb(11, 15, 20)":
                    assertions.append(f"PE.2 dark EDA theme background mismatch: {pe2_meta['bg']!r}")
                if pe2_meta["tools"] != ["select", "pan", "highlight", "route", "diffpair", "tune", "zone", "measure", "text", "edge"]:
                    assertions.append(f"PE.9 left toolbar must only show working tools: {pe2_meta['tools']}")
                if pe2_meta["maxBtns"] != 1:
                    assertions.append(f"PE.2 editor shell expected 1 enlarge button, got {pe2_meta['maxBtns']}")
                if pe2_meta["layer"] != "F.Cu" or "mm" not in (pe2_meta["track"] or "") or "mm" not in (pe2_meta["via"] or ""):
                    assertions.append(f"PE.2 status bar missing layer/track/via readout: {pe2_meta}")

                # Unit toggle mm <-> mil + grid/snap controls
                page.locator("#pcbStUnitBtn").click()
                if (page.locator("#pcbStUnitBtn").inner_text() or "").strip() != "mil":
                    assertions.append("PE.2 mm/mil toggle did not switch to mil")
                if "mil" not in (page.locator("#pcbStTrackVal").inner_text() or ""):
                    assertions.append("PE.2 track width did not update to mil")
                page.locator("#pcbStUnitBtn").click()
                if (page.locator("#pcbStUnitBtn").inner_text() or "").strip() != "mm":
                    assertions.append("PE.2 mm/mil toggle did not switch back to mm")

                # Layer manager: active layer switch, visibility & opacity
                page.locator('#pcbEdLayersBody [data-act="B.Cu"]').click()
                if (page.locator("#pcbStLayerVal").inner_text() or "").strip() != "B.Cu":
                    assertions.append("PE.2 active layer switch to B.Cu did not reflect in status bar")
                page.locator('#pcbEdLayersBody .pcb-ed-layer-vis[data-vis="F.Cu"]').uncheck()
                fcu_vis = page.evaluate("() => window.__dfPcbEditor.getView().layers['F.Cu'].visible")
                if fcu_vis is not False:
                    assertions.append("PE.2 layer visibility checkbox did not hide F.Cu")
                page.locator('#pcbEdLayersBody .pcb-ed-layer-vis[data-vis="F.Cu"]').check()
                page.locator('#pcbEdLayersBody [data-act="F.Cu"]').click()

                # Selection, Properties Inspector, and Net Highlighting
                page.evaluate("() => window.__dfPcbEditor.selectPartByRefdes('X_TIA')")
                insp_txt = (page.locator("#pcbEdInspBody").inner_text() or "").strip()
                if "X_TIA" not in insp_txt:
                    assertions.append(f"PE.2 inspector did not show selected part X_TIA: {insp_txt!r}")
                page.select_option("#pcbEdNetSel", "det_in")
                net_badge_hidden = page.locator("#pcbEdNetOverlay").evaluate("el => el.classList.contains('hidden')")
                if net_badge_hidden or "det_in" not in (page.locator("#pcbEdNetOverlayText").inner_text() or ""):
                    assertions.append("PE.2 net highlight overlay did not appear for det_in")
                page.locator("#pcbEdClearNetBtn").click()

                # A real mouse click on a pad selects that pad; the routed board has no airwires left,
                # and the same board without its copper has one per missing connection.
                page.locator("#pcbEdFitBtn").click()
                pad = page.evaluate(
                    """() => {
                      const e = window.__dfPcbEditor;
                      const p = e.getDoc().pads.find((q) => q.refdes === 'X_TIA' && q.num === 'IN-');
                      const r = document.getElementById('pcbEdCanvas').getBoundingClientRect();
                      const [x, y] = e.getView().worldToScreen(p.x, p.y);
                      return { x: r.left + x, y: r.top + y };
                    }"""
                )
                page.mouse.click(pad["x"], pad["y"])
                insp_pad = page.locator("#pcbEdInspBody").inner_text() or ""
                if "X_TIA.IN-" not in insp_pad or "det_in" not in insp_pad:
                    assertions.append(f"PE.2 canvas click did not select pad X_TIA.IN-: {insp_pad!r}")
                rats = page.evaluate(
                    """() => {
                      const e = window.__dfPcbEditor;
                      const raw = e.getDoc().raw;
                      const routed = e.getDoc().ratsnest.length;
                      e.loadDoc({ ...raw, tracks: [], vias: [], zones: [] });
                      const d = e.getDoc();
                      const want = d.nets.reduce((n, k) => n + Math.max(0, k.padCount - 1), 0);
                      const bare = d.ratsnest.length;
                      e.loadDoc(raw);
                      return { routed, bare, want };
                    }"""
                )
                if rats["routed"] != 0 or rats["bare"] != rats["want"] or rats["want"] == 0:
                    assertions.append(f"PE.2 ratsnest does not match copper connectivity: {rats}")

                # Zoom / Pan / Fit
                page.locator("#pcbEdFitBtn").click()
                s0 = page.evaluate("() => window.__dfPcbEditor.getView().cam.pxPerMm")
                page.locator("#pcbEdZoomInBtn").click()
                s1 = page.evaluate("() => window.__dfPcbEditor.getView().cam.pxPerMm")
                if not (s1 > s0):
                    assertions.append(f"PE.2 zoom in did not increase pxPerMm: {s0} -> {s1}")
                page.locator("#pcbEdFitBtn").click()
                s2 = page.evaluate("() => window.__dfPcbEditor.getView().cam.pxPerMm")
                if abs(s2 - s0) > 1e-3:
                    assertions.append(f"PE.2 fit did not restore pxPerMm: {s0} -> {s2}")

                # Bilingual TR/EN check for PCB editor
                page.locator("#btnLangTr").click()
                page.wait_for_timeout(120)
                if "PCB Editörü" not in (page.locator("#pcbEdTitle").inner_text() or ""):
                    assertions.append("PE.2 TR editor title mismatch")
                page.locator("#btnLangEn").click()
                page.wait_for_timeout(120)
                if "PCB Editor" not in (page.locator("#pcbEdTitle").inner_text() or ""):
                    assertions.append("PE.2 EN editor title mismatch")

                # 5,000-pad + 20,000-track synthetic pan/zoom performance benchmark (median <= 16 ms)
                perf = page.evaluate(
                    "() => window.__dfPcbEditor.runPerfBenchmark({ pads: 5000, tracks: 20000, frames: 60, restore: true })"
                )
                print(
                    f"[PERF:PE.2] pads={perf.get('pads')} tracks={perf.get('tracks')} "
                    f"build_ms={perf.get('buildAndCacheMs')} median_ms={perf.get('medianMs')} "
                    f"p95_ms={perf.get('p95Ms')} max_ms={perf.get('maxMs')} canvas={perf.get('canvas')} "
                    f"full_redraws={perf.get('fullRedraws')} full_redraw_ms={perf.get('fullRedrawMs')}"
                )
                if perf.get("pads") != 5000 or perf.get("tracks") != 20000:
                    assertions.append(f"PE.2 perf benchmark doc counts wrong: {perf}")
                if float(perf.get("medianMs", 999)) > 16.0:
                    assertions.append(f"PE.2 5000-pad/20000-track median frame time > 16 ms: {perf}")

                # Capture screenshots and check layout overflow at 1920x1080 and 1366x768
                shot_dir = os.path.join(repo_root, ".agent", "pcb_eda", "ekran")
                os.makedirs(shot_dir, exist_ok=True)
                for vw, vh in ((1920, 1080), (1366, 768)):
                    page.set_viewport_size({"width": vw, "height": vh})
                    page.wait_for_timeout(200)
                    page.evaluate(
                        """() => {
                          const tab = document.getElementById('tab-pcb');
                          if (tab) tab.scrollTop = 0;
                          window.__dfPcbEditor.getView().resize();
                          window.__dfPcbEditor.fit();
                        }"""
                    )
                    page.wait_for_timeout(150)
                    layout_chk = page.evaluate(
                        """() => {
                          const host = document.getElementById('pcbEditorHost');
                          const canvas = document.getElementById('pcbEdCanvas');
                          const cRect = canvas.getBoundingClientRect();
                          const st = document.getElementById('pcbEdStatusbar').getBoundingClientRect();
                          const tab = document.getElementById('tab-pcb').getBoundingClientRect();
                          return {
                            statusBarCut: Math.round(st.bottom - tab.bottom),
                            hostOverflowX: host.scrollWidth - host.clientWidth,
                            canvasW: Math.round(cRect.width),
                            canvasH: Math.round(cRect.height),
                          };
                        }"""
                    )
                    if layout_chk["statusBarCut"] > 0:
                        assertions.append(f"PE.2 status bar is off screen at {vw}x{vh}: {layout_chk}")
                    if layout_chk["hostOverflowX"] > 2 or layout_chk["canvasW"] < 280 or layout_chk["canvasH"] < 220:
                        assertions.append(f"PE.2 layout check failed at {vw}x{vh}: {layout_chk}")
                    page.screenshot(path=os.path.join(shot_dir, f"PE.2_{vw}x{vh}.png"))
                page.set_viewport_size({"width": 1440, "height": 900})
                page.wait_for_timeout(150)
                print("[FLOW] PE.2 PCB EDA Canvas2D Editor (layers, inspector, net highlight, perf, 1920x1080 & 1366x768) OK")

                # 2f-av5. AV.5: at 1024x700 on the PCB tab, category ribbon buttons must never overlap
                # (catBtnStudy / catBtnAll), and #catBtnAll must not use position: sticky.
                page.set_viewport_size({"width": 1024, "height": 700})
                for lang_btn, lang_tag in (("#btnLangTr", "tr"), ("#btnLangEn", "en")):
                    page.locator(lang_btn).click()
                    page.wait_for_timeout(150)
                    rib = page.evaluate(
                        """() => {
                          const btns = [...document.querySelectorAll('.cat-ribbon .cat-btn')]
                            .filter((e) => e.offsetParent !== null)
                            .map((e) => [e.id, e.getBoundingClientRect()]);
                          const overlaps = [];
                          for (let i = 0; i < btns.length; i++) {
                            const [aId, a] = btns[i];
                            for (let j = i + 1; j < btns.length; j++) {
                              const [bId, b] = btns[j];
                              if (a.left < b.right - 1 && b.left < a.right - 1 && a.top < b.bottom - 1 && b.top < a.bottom - 1) {
                                overlaps.push(`${aId} / ${bId}`);
                              }
                            }
                          }
                          const pos = getComputedStyle(document.getElementById('catBtnAll')).position;
                          return { overlaps, pos };
                        }"""
                    )
                    if rib["overlaps"] or rib["pos"] == "sticky":
                        assertions.append(f"AV.5 cat-ribbon layout at 1024x700 ({lang_tag}): {rib}")
                page.set_viewport_size({"width": 1440, "height": 900})
                page.wait_for_timeout(150)
                print("[FLOW] AV.5 PCB cat-ribbon non-overlap at 1024x700 (TR/EN) OK")

                check_pcb_editing(page, repo_root, assertions)
                check_pcb_routing(page, repo_root, assertions)
                check_pcb_zones(page, repo_root, assertions)
                check_pcb_route_faults(page, repo_root, assertions)
                check_pcb_drc_erc(page, repo_root, assertions)
                check_pcb_adv_routing(page, repo_root, assertions)

                # 2f-pe10 & UR.1: One-click Manufacturing Package ZIP (Gerber X2, separate PTH/NPTH drills,
                # IPC-D-356, BOM, CPL, SUMMARY.md, byte-for-byte determinism), full DRC block & rationale gate,
                # plus KiCad import/export & unsupported-item report
                with page.expect_download(timeout=20000) as dl_fab1_info:
                    page.locator("#pcbEdFabZipBtn").click()
                dl_fab1 = dl_fab1_info.value
                with open(dl_fab1.path(), "rb") as f1:
                    fab_bytes_1 = f1.read()

                with page.expect_download(timeout=20000) as dl_fab2_info:
                    page.locator("#pcbEdFabZipBtn").click()
                dl_fab2 = dl_fab2_info.value
                with open(dl_fab2.path(), "rb") as f2:
                    fab_bytes_2 = f2.read()

                if fab_bytes_1 != fab_bytes_2:
                    assertions.append(
                        f"UR.1 two one-click fab ZIP exports differed ({len(fab_bytes_1)} vs {len(fab_bytes_2)} bytes)"
                    )

                with zipfile.ZipFile(dl_fab1.path(), "r") as zf:
                    znames = set(zf.namelist())
                    fcu_txt = zf.read("gerber/F_Cu.gtl").decode("utf-8", errors="replace")
                    pth_txt = zf.read("gerber/drill-PTH.drl").decode("utf-8", errors="replace")
                    npth_txt = zf.read("gerber/drill-NPTH.drl").decode("utf-8", errors="replace")
                    ipc_txt = zf.read("netlist/ipc356.ipc").decode("utf-8", errors="replace")
                    sum_txt = zf.read("SUMMARY.md").decode("utf-8", errors="replace")
                for need in (
                    "gerber/F_Cu.gtl",
                    "gerber/B_Cu.gbl",
                    "gerber/F_Mask.gts",
                    "gerber/B_Mask.gbs",
                    "gerber/F_Paste.gtp",
                    "gerber/B_Paste.gbp",
                    "gerber/F_SilkS.gto",
                    "gerber/B_SilkS.gbo",
                    "gerber/Edge_Cuts.gm1",
                    "gerber/drill-PTH.drl",
                    "gerber/drill-NPTH.drl",
                    "gerber/drill.drl",
                    "netlist/ipc356.ipc",
                    "assembly/CPL.csv",
                    "assembly/BOM.csv",
                    "SUMMARY.md",
                    "kicad/board.kicad_pcb",
                    "kicad/schematic.kicad_sch",
                    "kicad/symbols.kicad_sym",
                    "drc_report.json",
                    "MANIFEST_SHA256.txt",
                ):
                    if need not in znames:
                        assertions.append(f"UR.1/PE.10 fab ZIP missing {need}: {sorted(znames)}")
                if "%TF.FileFunction,Copper,L1,Top*%" not in fcu_txt or "%TA.AperFunction," not in fcu_txt:
                    assertions.append("UR.1 F_Cu.gtl missing Gerber X2 TF.FileFunction or TA.AperFunction")
                if "TYPE=PLATED" not in pth_txt or "TYPE=NON_PLATED" not in npth_txt:
                    assertions.append("UR.1 PTH/NPTH drill files missing plating separation markers")
                if "P  UNITS CUST 1" not in ipc_txt or not ipc_txt.strip().endswith("999"):
                    assertions.append("UR.1 netlist/ipc356.ipc invalid IPC-D-356 header/terminator")
                if "Read-back check / Geri okuma denetimi:** PASS" not in sum_txt:
                    assertions.append(f"UR.1 SUMMARY.md lacks the Gerber/drill read-back result: {sum_txt[:300]!r}")
                if "Manufacturing Package Summary" not in sum_txt or "PASS" not in sum_txt:
                    assertions.append("UR.1 SUMMARY.md missing readable summary/PASS status")

                # Inject a narrow trace (0.05 mm < 0.15 mm): one-click Fab ZIP must block & open modal,
                # and override checkbox MUST remain locked until a rationale is entered
                page.evaluate(
                    """() => {
                      const e = window.__dfPcbEditor;
                      const orig = e.getDoc().raw;
                      window.__pe10SavedDoc = orig;
                      const bad = structuredClone(orig);
                      if (bad.tracks && bad.tracks.length > 0) bad.tracks[0].width = 0.05;
                      e.loadDoc(bad);
                    }"""
                )
                page.locator("#pcbEdFabZipBtn").click()
                page.wait_for_selector("#pcbEdExportModal", state="visible", timeout=10000)
                page.wait_for_function(
                    "() => document.getElementById('pcbEdExportDrcBox')?.classList.contains('error')",
                    timeout=20000,
                )
                if not page.locator("#pcbEdExpZip").is_disabled():
                    assertions.append("UR.1 ZIP export must be locked when DRC has active errors")
                page.screenshot(path=os.path.join(shot_dir, "PE.10_drc_warning_en.png"))
                page.locator("#pcbEdExportForceDrc").check()
                if not page.locator("#pcbEdExpZip").is_disabled():
                    assertions.append("UR.1 ZIP export must remain locked until DRC override rationale is written")
                ur1_rationale = "Prototype bench verification coupon only"
                page.locator("#pcbEdExportReason").fill(ur1_rationale)
                if page.locator("#pcbEdExpZip").is_disabled():
                    assertions.append("UR.1 ZIP export did not unlock after entering DRC override rationale")
                with page.expect_download(timeout=20000) as dl_ovr_info:
                    page.locator("#pcbEdExpZip").click()
                with zipfile.ZipFile(dl_ovr_info.value.path(), "r") as zf_ovr:
                    ovr_sum = zf_ovr.read("SUMMARY.md").decode("utf-8", errors="replace")
                if ur1_rationale not in ovr_sum or "WARNING / UYARI" not in ovr_sum:
                    assertions.append(f"UR.1 override SUMMARY.md missing rationale: {ovr_sum[:300]!r}")
                check_fab_dialog_layout(page, shot_dir, assertions)
                page.locator("#pcbEdExportClose").click()
                page.wait_for_selector("#pcbEdExportModal", state="hidden", timeout=5000)

                # Import a synthetic KiCad 5 file containing an unsupported (teardrops ...) block
                with tempfile.TemporaryDirectory(prefix="detforge_pe10_imp_") as imp_dir:
                    syn_pcb = os.path.join(imp_dir, "sentetik_v5.kicad_pcb")
                    with open(syn_pcb, "w", encoding="utf-8") as sf:
                        sf.write(
                            '(kicad_pcb (version 20171130) (host pcbnew 5.1.12)\n'
                            '  (general (thickness 1.6))\n'
                            '  (layers (0 F.Cu signal) (31 B.Cu signal) (44 Edge.Cuts user))\n'
                            '  (net 0 "") (net 1 "IN")\n'
                            '  (gr_line (start 0 0) (end 30 0) (layer Edge.Cuts) (width 0.1))\n'
                            '  (gr_line (start 30 0) (end 30 20) (layer Edge.Cuts) (width 0.1))\n'
                            '  (gr_line (start 30 20) (end 0 20) (layer Edge.Cuts) (width 0.1))\n'
                            '  (gr_line (start 0 20) (end 0 0) (layer Edge.Cuts) (width 0.1))\n'
                            '  (module R_0603 (layer F.Cu) (at 15 10)\n'
                            '    (fp_text reference R1 (at 0 -1.5) (layer F.SilkS))\n'
                            '    (fp_text value 10k (at 0 1.5) (layer F.Fab))\n'
                            '    (pad 1 smd rect (at -0.8 0) (size 0.8 0.9) (layers F.Cu F.Paste F.Mask) (net 1 IN))\n'
                            '    (pad 2 smd rect (at 0.8 0) (size 0.8 0.9) (layers F.Cu F.Paste F.Mask) (net 0 ""))\n'
                            '  )\n'
                            '  (teardrops (allow_two_segments yes))\n'
                            ')\n'
                        )
                    page.locator("#pcbEdImportInput").set_input_files(syn_pcb)
                    page.wait_for_selector("#pcbEdIoReportModal", state="visible", timeout=15000)
                    rep_txt = page.locator("#pcbEdIoReportBody").inner_text() or ""
                    if "teardrops" not in rep_txt:
                        assertions.append(f"PE.10 import report did not list unsupported 'teardrops': {rep_txt!r}")
                    page.screenshot(path=os.path.join(shot_dir, "PE.10_import_report_en.png"))
                    page.locator("#pcbEdIoReportClose").click()
                    page.wait_for_selector("#pcbEdIoReportModal", state="hidden", timeout=5000)

                # Restore clean TIA carrier doc
                page.evaluate(
                    "() => { if (window.__pe10SavedDoc) window.__dfPcbEditor.loadDoc(window.__pe10SavedDoc); }"
                )
                print("[FLOW] PE.10 PCB KiCad Import/Export, Unsupported Report, DRC Warning & Single ZIP OK")

                # 2g. Compare My Measurement (MW.3) inside Calibration tab using repo synthetic example
                synth_csv = os.path.join(
                    repo_root, "examples", "user_measurement", "synthetic_cs137.csv"
                )
                if not os.path.isfile(synth_csv):
                    assertions.append(f"Missing repo synthetic example: {synth_csv}")
                else:
                    page.locator('.tab[data-tab="calib"]').click()
                    page.wait_for_selector("#userCompareCard", state="visible", timeout=10000)

                    # (7) Empty comparison charts must be marked empty (no fake grid/axes) before running
                    ov_empty_pre = page.locator("#canvasUcmpOverlay").get_attribute("data-empty")
                    rs_empty_pre = page.locator("#canvasUcmpResid").get_attribute("data-empty")
                    if ov_empty_pre != "1" or rs_empty_pre != "1":
                        assertions.append(
                            f"DY.2 empty ucmp canvases must have data-empty='1', got overlay={ov_empty_pre!r}, resid={rs_empty_pre!r}"
                        )

                    exp_badge = (page.locator("#ucmpExpBadge").inner_text() or "").strip().lower()
                    if exp_badge != "experimental":
                        assertions.append(f"MW.3 experimental badge expected 'experimental', got {exp_badge!r}")

                    role_vals = page.eval_on_selector_all(
                        "#selUcmpRole option", "els => els.map(e => e.value)"
                    )
                    if "ayar" not in role_vals or "sınama" not in role_vals:
                        assertions.append(f"MW.3 dataset role options missing ayar/sınama: {role_vals}")

                    page.wait_for_function(
                        "() => Boolean(document.getElementById('selUcmpRun')?.value)",
                        timeout=20000,
                    )
                    page.locator("#inpUcmpFile").set_input_files(synth_csv)
                    page.wait_for_function(
                        "() => (document.getElementById('ucmpFileInfo')?.textContent || '').includes('synthetic_cs137.csv')",
                        timeout=10000,
                    )
                    page.locator("#selUcmpPreset").select_option("lyso_sipm")
                    page.locator("#selUcmpRole").select_option("sınama")
                    page.locator("#inpUcmpStudyId").fill("smoke_mw3")
                    page.locator("#btnUcmpRun").click()

                    page.wait_for_function(
                        "() => (document.getElementById('ucmpMetrics')?.children.length || 0) >= 4 && !document.getElementById('ucmpSyntheticBanner')?.classList.contains('hidden')",
                        timeout=25000,
                    )

                    syn_en = (page.locator("#ucmpSyntheticBanner").inner_text() or "").strip()
                    if "SYNTHETIC" not in syn_en.upper() or "NOT A MEASUREMENT" not in syn_en.upper():
                        assertions.append(f"MW.3 EN synthetic banner missing explicit synthetic notice: {syn_en!r}")

                    met_en = (page.locator("#ucmpMetrics").inner_text() or "").strip()
                    for tok in ("χ²/ndf", "Peak", "FWHM"):
                        if tok not in met_en:
                            assertions.append(f"MW.3 EN metrics missing {tok!r}: {met_en!r}")

                    ov_xu = page.locator("#canvasUcmpOverlay").get_attribute("data-x-unit") or ""
                    ov_yu = page.locator("#canvasUcmpOverlay").get_attribute("data-y-unit") or ""
                    rs_xu = page.locator("#canvasUcmpResid").get_attribute("data-x-unit") or ""
                    rs_yu = page.locator("#canvasUcmpResid").get_attribute("data-y-unit") or ""
                    if "keV" not in ov_xu or "[" not in ov_yu:
                        assertions.append(f"MW.3 overlay axis units missing: x={ov_xu!r}, y={ov_yu!r}")
                    if "keV" not in rs_xu or "σ" not in rs_yu:
                        assertions.append(f"MW.3 residual axis units missing: x={rs_xu!r}, y={rs_yu!r}")
                    ov_box = page.locator("#canvasUcmpOverlay").bounding_box()
                    rs_box = page.locator("#canvasUcmpResid").bounding_box()
                    if not ov_box or ov_box["width"] < 100 or not rs_box or rs_box["width"] < 100:
                        assertions.append(f"MW.3 canvases missing valid size: overlay={ov_box}, resid={rs_box}")

                    # Verify Turkish localization (TR) and synthetic notice in TR
                    page.locator("#btnLangTr").click()
                    page.wait_for_timeout(200)
                    title_tr = (page.locator("#userCompareTitle").inner_text() or "").strip()
                    syn_tr = (page.locator("#ucmpSyntheticBanner").inner_text() or "").strip()
                    ov_xu_tr = page.locator("#canvasUcmpOverlay").get_attribute("data-x-unit") or ""
                    ov_yu_tr = page.locator("#canvasUcmpOverlay").get_attribute("data-y-unit") or ""
                    if "Ölçümümü karşılaştır" not in title_tr:
                        assertions.append(f"MW.3 TR title mismatch: {title_tr!r}")
                    if "SENTETİK" not in syn_tr.upper() or "ÖLÇÜM DEĞİL" not in syn_tr.upper():
                        assertions.append(f"MW.3 TR synthetic banner mismatch: {syn_tr!r}")
                    if "keV" not in ov_xu_tr or "Sayım" not in ov_yu_tr:
                        assertions.append(f"MW.3 TR overlay axis units mismatch: x={ov_xu_tr!r}, y={ov_yu_tr!r}")

                    # (7) Log axis must not include 'adet'/'cnt', and sign rule must stay Meas - Sim in TR & EN
                    page.locator("#btnUcmpScale").click()
                    page.wait_for_timeout(120)
                    ov_yu_tr_log = page.locator("#canvasUcmpOverlay").get_attribute("data-y-unit") or ""
                    if "log" not in ov_yu_tr_log.lower() or "adet" in ov_yu_tr_log.lower() or "cnt" in ov_yu_tr_log.lower():
                        assertions.append(f"DY.2 TR log axis must not carry adet/cnt: {ov_yu_tr_log!r}")
                    met_tr = (page.locator("#ucmpMetrics").inner_text() or "").strip()
                    if "Ölçüm − Sim" not in met_tr or "Sim − Ölçüm" in met_tr:
                        assertions.append(f"DY.2 TR sign rule mismatch in metrics: {met_tr!r}")

                    # Restore EN and confirm EN title + EN log axis + EN sign rule
                    page.locator("#btnLangEn").click()
                    page.wait_for_timeout(150)
                    ov_yu_en_log = page.locator("#canvasUcmpOverlay").get_attribute("data-y-unit") or ""
                    if "log" not in ov_yu_en_log.lower() or "adet" in ov_yu_en_log.lower() or "cnt" in ov_yu_en_log.lower():
                        assertions.append(f"DY.2 EN log axis must not carry adet/cnt: {ov_yu_en_log!r}")
                    met_en_sign = (page.locator("#ucmpMetrics").inner_text() or "").strip()
                    if "Meas − Sim" not in met_en_sign or "Sim − Meas" in met_en_sign:
                        assertions.append(f"DY.2 EN sign rule mismatch in metrics: {met_en_sign!r}")
                    # Toggle back to linear scale
                    page.locator("#btnUcmpScale").click()
                    page.wait_for_timeout(120)
                    title_en = (page.locator("#userCompareTitle").inner_text() or "").strip()
                    if "Compare my measurement" not in title_en:
                        assertions.append(f"MW.3 EN title mismatch: {title_en!r}")

                    # MW.4: Export comparison report as JSON + HTML and verify provenance/content
                    with page.expect_download(timeout=20000) as dl_json_info:
                        page.locator("#btnUcmpExportJson").click()
                    dl_json = dl_json_info.value
                    with open(dl_json.path(), "r", encoding="utf-8") as jf:
                        rep_json = json.loads(jf.read())
                    if rep_json.get("schema") != "detforge.comparison.report/v1":
                        assertions.append(f"MW.4 JSON schema mismatch: {rep_json.get('schema')!r}")
                    files_list = rep_json.get("files") or []
                    file_roles = {f.get("role") for f in files_list}
                    if "measurement" not in file_roles or "simulation_events" not in file_roles:
                        assertions.append(f"MW.4 JSON missing file provenance roles: {file_roles}")
                    if not all(
                        isinstance(f.get("sha256"), str) and len(f["sha256"]) == 64
                        for f in files_list
                    ):
                        assertions.append(f"MW.4 JSON invalid SHA-256 entries: {files_list}")
                    if not (rep_json.get("version") or {}).get("detforge_version"):
                        assertions.append("MW.4 JSON missing detforge_version")
                    if (rep_json.get("metrics") or {}).get("chi2_ndf") is None:
                        assertions.append("MW.4 JSON missing metrics.chi2_ndf")
                    if (rep_json.get("normalization") or {}).get("mode") is None:
                        assertions.append("MW.4 JSON missing normalization.mode")
                    if not (rep_json.get("warnings") or []):
                        assertions.append("MW.4 JSON missing warnings for synthetic dataset")

                    with page.expect_download(timeout=20000) as dl_html_info:
                        page.locator("#btnUcmpExportHtml").click()
                    dl_html = dl_html_info.value
                    with open(dl_html.path(), "r", encoding="utf-8") as hf:
                        rep_html = hf.read()
                    if not rep_html.startswith("<!DOCTYPE html>"):
                        assertions.append("MW.4 HTML does not start with <!DOCTYPE html>")
                    if "<script" in rep_html.lower():
                        assertions.append("MW.4 HTML must not contain <script> tags")
                    meas_sha = next(
                        (f["sha256"] for f in files_list if f.get("role") == "measurement"), ""
                    )
                    if meas_sha and meas_sha not in rep_html:
                        assertions.append("MW.4 HTML missing measurement SHA-256")
                    if "NOT A MEASUREMENT" not in rep_html:
                        assertions.append("MW.4 HTML missing synthetic warning")

                    print(
                        f"[FLOW] Compare My Measurement + Report Export (MW.3/MW.4: {dl_json.suggested_filename}, {dl_html.suggested_filename}) OK"
                    )

                # 2h. Uncertainty Budget (UQ.2) inside existing MCA & Optimizasyon & UQ tabs
                page.locator('.tab[data-tab="mca"]').click()
                page.wait_for_selector("#mcaUqBudgetBox", state="visible", timeout=15000)
                mca_exp = (page.locator("#mcaUqExpBadge").inner_text() or "").strip().lower()
                if mca_exp != "experimental":
                    assertions.append(f"UQ.2 MCA experimental badge expected 'experimental', got {mca_exp!r}")
                mca_hl = (page.locator("#mcaUqHeadline").inner_text() or "").strip()
                if "±" not in mca_hl or "%" not in mca_hl:
                    assertions.append(f"UQ.2 MCA headline missing value ± uncertainty: {mca_hl!r}")
                mca_leg = (page.locator("#mcaUqLegend").inner_text() or "").strip().lower()
                for src_tok in ("datasheet", "user", "assumption"):
                    if src_tok not in mca_leg:
                        assertions.append(f"UQ.2 MCA legend missing EN source label {src_tok!r}: {mca_leg!r}")

                # Jump from MCA to detailed Uncertainty Budget card inside Optimizasyon & UQ tab
                page.locator("#btnMcaOpenUqBudget").click()
                page.wait_for_selector("#uqBudgetCard", state="visible", timeout=15000)
                uq_exp = (page.locator("#uqBudgetExpBadge").inner_text() or "").strip().lower()
                if uq_exp != "experimental":
                    assertions.append(f"UQ.2 OptUQ experimental badge expected 'experimental', got {uq_exp!r}")
                page.wait_for_function(
                    "() => (document.getElementById('uqBudgetMetrics')?.children.length || 0) >= 4 && (document.getElementById('uqBudgetResultBody')?.children.length || 0) >= 3",
                    timeout=20000,
                )

                # Switch observable to LCE and compute via /api/uncertainty-budget.
                # DZ.2: LCE has no archived-run source here, so the demo inputs are chosen explicitly.
                page.locator("#selUqBudgetObs").select_option("lce")
                page.locator("#chkUqBudgetDemo").check()
                page.locator("#btnRunUqBudget").click()
                page.wait_for_function(
                    "() => (document.getElementById('uqBudgetMetrics')?.innerText || '').includes('LCE') && (document.getElementById('uqBudgetMetrics')?.innerText || '').includes('±')",
                    timeout=20000,
                )
                uq_met_en = (page.locator("#uqBudgetMetrics").inner_text() or "").strip()
                if "±" not in uq_met_en:
                    assertions.append(f"UQ.2 EN metrics missing ± uncertainty: {uq_met_en!r}")
                uq_tbl_en = (page.locator("#uqBudgetResultBody").inner_text() or "").strip().lower()
                for src_tok in ("datasheet", "user", "assumption"):
                    if src_tok not in uq_tbl_en:
                        assertions.append(f"UQ.2 EN result table missing source label {src_tok!r}: {uq_tbl_en!r}")
                bar_box = page.locator("#canvasUqBudgetBars").bounding_box()
                bar_xu_en = page.locator("#canvasUqBudgetBars").get_attribute("data-x-unit") or ""
                if not bar_box or bar_box["width"] < 100 or bar_box["height"] < 100:
                    assertions.append(f"UQ.2 contribution bar canvas invalid size: {bar_box}")
                if "%" not in bar_xu_en:
                    assertions.append(f"UQ.2 EN bar chart X-axis unit missing '%': {bar_xu_en!r}")

                # Switch to Turkish (TR) and verify localized labels, source tags, and bar chart axis
                page.locator("#btnLangTr").click()
                page.wait_for_timeout(200)
                uq_title_tr = (page.locator("#uqBudgetTitle").inner_text() or "").strip()
                uq_tbl_tr = (page.locator("#uqBudgetResultBody").inner_text() or "").strip().lower()
                bar_xu_tr = page.locator("#canvasUqBudgetBars").get_attribute("data-x-unit") or ""
                if "Belirsizlik Bütçesi" not in uq_title_tr:
                    assertions.append(f"UQ.2 TR title mismatch: {uq_title_tr!r}")
                for src_tok in ("veri sayfası", "kullanıcı", "varsayım"):
                    if src_tok not in uq_tbl_tr:
                        assertions.append(f"UQ.2 TR result table missing source label {src_tok!r}: {uq_tbl_tr!r}")
                if "%" not in bar_xu_tr or "Varyans" not in bar_xu_tr:
                    assertions.append(f"UQ.2 TR bar chart X-axis unit mismatch: {bar_xu_tr!r}")

                # Restore EN and verify EN title
                page.locator("#btnLangEn").click()
                page.wait_for_timeout(150)
                uq_title_en = (page.locator("#uqBudgetTitle").inner_text() or "").strip()
                if "Uncertainty Budget" not in uq_title_en:
                    assertions.append(f"UQ.2 EN title mismatch: {uq_title_en!r}")
                print("[FLOW] Uncertainty Budget (UQ.2: MCA + Opt & UQ, TR/EN, bar chart, sources) OK")

                # 2i. DZ.2 / DY.2: no invented defaults, strict inputs, demo labelling, uneven axes
                hooks = page.evaluate("() => Object.keys(window.__dfUi || {})")
                for need in (
                    "strictFiniteNumber",
                    "ucmpComputeActiveSetup",
                    "ucmpProjectBiasV",
                    "ucmpNearestIndex",
                    "ucmpFx",
                    "uqRowsFromActiveRun",
                    "renderUqBudgetParamRows",
                    "buildUqBudgetPayload",
                    "validateUqInputs",
                    "uqFx",
                    "runUqBudgetUi",
                    "uqBudgetSyncThenRun",
                    "getLastUqBudget",
                    "getLastUserCompare",
                    "getLastRun",
                    "testRenderNullSafety",
                ):
                    if need not in hooks:
                        assertions.append(f"DZ.2 test hook missing: {need}")

                # (1)+(2) unknown setup stays empty; T_op unit read from the project; 200-400 K enforced
                setup_cases = page.evaluate(
                    """() => {
                      const f = window.__dfUi.ucmpComputeActiveSetup;
                      const mk = (params, bias) => ({ parameters: params, sensor: { bias_v: bias, temperature_k: "T_op" } });
                      return {
                        empty: f({}, []),
                        whitespace: f({ scintillator_component_id: "   ", sensor: { component_id: "  ", bias_v: " " } }, []),
                        kelvin: f(mk({ T_op: { expr: "298.15", unit: "K" } }, "55"), []),
                        celsius: f(mk({ T_op: { expr: "21", unit: "°C" } }, "55"), []),
                        unicodeC: f(mk({ T_op: { expr: "22", unit: "℃" } }, "55"), []),
                        elecTemp: f({ parameters: { T_amb: { expr: "300.15", unit: "K" } }, sensor: { bias_v: "55" }, electronics: { temperature_k: "T_amb" } }, []),
                        nounit: f(mk({ T_op: { expr: "298.15", unit: "" } }, "55"), []),
                        badunit: f(mk({ T_op: { expr: "70", unit: "F" } }, "55"), []),
                        mink: f(mk({ T_op: { expr: "200", unit: "K" } }, "55"), []),
                        maxk: f(mk({ T_op: { expr: "400", unit: "K" } }, "55"), []),
                        belowmin: f(mk({ T_op: { expr: "199.9", unit: "K" } }, "55"), []),
                        abovemax: f(mk({ T_op: { expr: "400.1", unit: "K" } }, "55"), []),
                        lowk: f(mk({ T_op: { expr: "20", unit: "K" } }, "55"), []),
                        highc: f(mk({ T_op: { expr: "500", unit: "C" } }, "55"), []),
                        badbias: f(mk({ T_op: { expr: "298.15", unit: "K" } }, "abc"), []),
                        biasV: f(mk({ T_op: { expr: "298.15", unit: "K" }, V_bias: { expr: "42", unit: "V" } }, "V_bias"), []),
                        biasKv: f(mk({ T_op: { expr: "298.15", unit: "K" }, V_bias: { expr: "1.2", unit: "kV" } }, "V_bias"), []),
                        biasMv: f(mk({ T_op: { expr: "298.15", unit: "K" }, V_bias: { expr: "55000", unit: "mV" } }, "V_bias"), []),
                        biasSubMv: f(mk({ T_op: { expr: "298.15", unit: "K" }, V_bias: { expr: "500", unit: "mV" } }, "V_bias"), []),
                        biasUv: f(mk({ T_op: { expr: "298.15", unit: "K" }, V_bias: { expr: "55000000", unit: "µV" } }, "V_bias"), []),
                        biasMegavolt: f(mk({ T_op: { expr: "298.15", unit: "K" }, V_bias: { expr: "1.2", unit: "MV" } }, "V_bias"), []),
                        biasNoUnit: f(mk({ T_op: { expr: "298.15", unit: "K" }, V_bias: { expr: "1.2", unit: "" } }, "V_bias"), []),
                        biasBadUnit: f(mk({ T_op: { expr: "298.15", unit: "K" }, V_bias: { expr: "1.2", unit: "mA" } }, "V_bias"), []),
                      };
                    }"""
                )
                e = setup_cases["empty"]
                if any(e[k] for k in ("crystal", "sensor", "bias", "temp")):
                    assertions.append(f"DZ.2 empty project must leave setup empty, got {e}")
                if sorted(e["missing"]) != ["bias", "crystal", "sensor", "temperature"]:
                    assertions.append(f"DZ.2 empty project must list all missing fields: {e['missing']}")
                ws = setup_cases["whitespace"]
                if any(ws[k] for k in ("crystal", "sensor", "bias", "temp")) or sorted(ws["missing"]) != ["bias", "crystal", "sensor", "temperature"]:
                    assertions.append(f"DY.2 whitespace setup fields must stay empty: {ws}")
                if setup_cases["kelvin"]["temp"] != "25" or setup_cases["kelvin"]["bias"] != "55":
                    assertions.append(f"DZ.2 Kelvin T_op / bias not read: {setup_cases['kelvin']}")
                if setup_cases["celsius"]["temp"] != "21":
                    assertions.append(f"DZ.2 Celsius T_op not read: {setup_cases['celsius']}")
                if setup_cases["unicodeC"]["temp"] != "22":
                    assertions.append(f"DY.2 Unicode ℃ T_op not read: {setup_cases['unicodeC']}")
                if setup_cases["elecTemp"]["temp"] != "27":
                    assertions.append(f"DY.2 electronics.temperature_k param not read: {setup_cases['elecTemp']}")
                if setup_cases["nounit"]["temp"] != "" or setup_cases["nounit"]["tempWarn"] != "unit":
                    assertions.append(f"DZ.2 ambiguous T_op unit must be empty + warn: {setup_cases['nounit']}")
                if setup_cases["badunit"]["temp"] != "" or setup_cases["badunit"]["tempWarn"] != "unit":
                    assertions.append(f"DY.2 unknown T_op unit ('F') must be empty + warn: {setup_cases['badunit']}")
                if setup_cases["mink"]["temp"] != "-73.15" or setup_cases["maxk"]["temp"] != "126.85":
                    assertions.append(f"DY.2 200 K / 400 K bounds must be accepted: {setup_cases['mink']} {setup_cases['maxk']}")
                if setup_cases["belowmin"]["temp"] != "" or setup_cases["belowmin"]["tempWarn"] != "range":
                    assertions.append(f"DY.2 199.9 K must be rejected: {setup_cases['belowmin']}")
                if setup_cases["abovemax"]["temp"] != "" or setup_cases["abovemax"]["tempWarn"] != "range":
                    assertions.append(f"DY.2 400.1 K must be rejected: {setup_cases['abovemax']}")
                if setup_cases["lowk"]["temp"] != "" or setup_cases["lowk"]["tempWarn"] != "range":
                    assertions.append(f"DZ.2 out-of-range T_op (20 K) must be rejected: {setup_cases['lowk']}")
                if setup_cases["highc"]["temp"] != "" or setup_cases["highc"]["tempWarn"] != "range":
                    assertions.append(f"DZ.2 out-of-range T_op (500 C) must be rejected: {setup_cases['highc']}")
                if setup_cases["badbias"]["bias"] != "":
                    assertions.append(f"DZ.2 unparsable bias must stay empty: {setup_cases['badbias']}")
                if setup_cases["biasV"]["bias"] != "42" or setup_cases["biasV"]["biasWarn"] is not None:
                    assertions.append(f"DZ.GD.0 V_bias in V must read 42: {setup_cases['biasV']}")
                if setup_cases["biasKv"]["bias"] != "1200" or setup_cases["biasKv"]["biasWarn"] is not None:
                    assertions.append(f"DZ.GD.0 V_bias in kV (1.2 kV) must convert to 1200 V: {setup_cases['biasKv']}")
                if setup_cases["biasMv"]["bias"] != "55" or setup_cases["biasMv"]["biasWarn"] is not None:
                    assertions.append(f"DZ.GD.0 V_bias in mV (55000 mV) must convert to 55 V: {setup_cases['biasMv']}")
                if setup_cases["biasSubMv"]["bias"] != "0.5" or setup_cases["biasSubMv"]["biasWarn"] is not None:
                    assertions.append(f"DZ.GD.0 V_bias in mV (500 mV) must convert to 0.5 V: {setup_cases['biasSubMv']}")
                if setup_cases["biasUv"]["bias"] != "55" or setup_cases["biasUv"]["biasWarn"] is not None:
                    assertions.append(f"DZ.GD.0 V_bias in µV (55e6 µV) must convert to 55 V: {setup_cases['biasUv']}")
                for bad_k in ("biasMegavolt", "biasNoUnit", "biasBadUnit"):
                    bc = setup_cases[bad_k]
                    if bc["bias"] != "" or bc["biasWarn"] != "unit" or "bias" not in bc["missing"]:
                        assertions.append(f"DZ.GD.0 unsupported/missing bias unit ({bad_k}) must be rejected: {bc}")

                # (7) uneven axis: nearest sample and bin edges follow x values, not index fractions
                axis = page.evaluate(
                    """() => {
                      const h = window.__dfUi; const xs = [0, 1, 2, 10, 100];
                      return { idx: h.ucmpNearestIndex(xs, 60), idx2: h.ucmpNearestIndex(xs, 1.4), edges: h.ucmpBinEdges(xs, 3) };
                    }"""
                )
                if axis["idx"] != 4 or axis["idx2"] != 1:
                    assertions.append(f"DZ.2 uneven-axis nearest index wrong: {axis}")
                if axis["edges"] != [6, 55]:
                    assertions.append(f"DZ.2 uneven-axis bin edges wrong: {axis['edges']}")

                # (4)+(6) payload source (run vs demo isolation), strict validation, null-safe formatting & rendering
                chk = page.evaluate(
                    """() => {
                      const h = window.__dfUi;
                      const rows = [
                        { name: "sensor_gain", unit: "", nominal: 2e6, unc: 1e5, dist: "normal", source: "user" },
                        { name: "mean_charge_pc", unit: "pC", nominal: 100, unc: 3, dist: "normal", source: "user" },
                      ];
                      const run = { report: { analysis: { baseline_noise_rms_mv: 0.5, mean_charge_pc: 999, mca: { fit: { resolution_pct: 7, mean_mv: 800 } } } } };
                      const p = h.buildUqBudgetPayload("energy_fwhm", rows, { sampling: "sobol", nSamples: 64, statCounts: 0, rho: 0, demo: false, run, sensorObj: { parameters: { gain: 1.7e6 }, category: "sipm" } });
                      const pDemo = h.buildUqBudgetPayload("energy_fwhm", rows, { sampling: "sobol", nSamples: 64, statCounts: 0, rho: 0, demo: true, run, sensorObj: { parameters: { gain: 1.7e6 }, category: "sipm" } });
                      const bad = (r, rho) => h.validateUqInputs(r, rho).errors.length;
                      const ok = { name: "a", nominal: 1, unc: 0.1 };
                      const nullRender = h.testRenderNullSafety();
                      const mkCtx = (q, nz) => ({
                        run: { report: { analysis: { mean_charge_pc: q, baseline_noise_rms_mv: nz, mca: { total_counts: 1000, fit: { resolution_pct: 7, mean_mv: 500 } } } } },
                        catalog: [{ id: "sen.test", category: "sipm", parameters: { gain: 1.7e6 } }],
                        project: { sensor: { component_id: "sen.test" } },
                        budget: null,
                      });
                      const namesOf = (res) => (res?.rows || []).map((x) => x.name);
                      const prevRows = h.readUqBudgetRowsFromTable();
                      let renderedNullInputs = null;
                      try {
                        h.renderUqBudgetParamRows("energy_fwhm", [
                          { name: "mean_charge_pc", unit: "pC", nominal: null, unc: null, dist: "normal", source: "user" },
                          { name: "baseline_noise_rms_mv", unit: "mV", nominal: "", unc: "   ", dist: "uniform", source: "user" },
                          { name: "sensor_gain", unit: "", nominal: 0, unc: 0, dist: "normal", source: "datasheet" },
                        ]);
                        renderedNullInputs = Array.from(document.querySelectorAll("#uqBudgetParamBody tr[data-uq-param]")).map((tr) => ({
                          name: tr.dataset.uqParam,
                          nom: tr.querySelector(".uq-inp-nom")?.value ?? null,
                          unc: tr.querySelector(".uq-inp-unc")?.value ?? null,
                        }));
                      } finally {
                        h.renderUqBudgetParamRows(document.getElementById("selUqBudgetObs")?.value || "energy_fwhm", prevRows);
                      }
                      return {
                        gain: p.resolution_budget.sensor_gain, charge: p.resolution_budget.mean_charge_pc,
                        noise: p.resolution_budget.baseline_noise_rms_mv, total: p.resolution_budget.total_resolution_pct,
                        demoGain: pDemo.resolution_budget.sensor_gain, demoCharge: pDemo.resolution_budget.mean_charge_pc,
                        demoNoise: pDemo.resolution_budget.baseline_noise_rms_mv, demoTotal: pDemo.resolution_budget.total_resolution_pct,
                        negNominal: bad([{ ...ok, nominal: -1 }], "0"), nanNominal: bad([{ ...ok, nominal: NaN }], "0"),
                        nullNominal: bad([{ ...ok, nominal: null }], "0"), emptyNominal: bad([{ ...ok, nominal: "" }], "0"),
                        nullUnc: bad([{ ...ok, unc: null }], "0"), emptyUnc: bad([{ ...ok, unc: "" }], "0"),
                        negUnc: bad([{ ...ok, unc: -1 }], "0"), rhoHigh: bad([ok], "2"), rhoNeg: bad([ok], "-0.1"),
                        rhoEmpty: bad([ok], ""), rhoNull: bad([ok], null), fine: bad([ok], "0.5"),
                        fxNull: h.uqFx(null), fxUndef: h.uqFx(undefined), fxNaN: h.uqFx(NaN), fxBlank: h.uqFx("   "), fxVal: h.uqFx(1.234, 1),
                        ucmpFxNull: h.ucmpFx(null), ucmpFxNaN: h.ucmpFx(NaN), ucmpFxBlank: h.ucmpFx("   "),
                        runNullNames: namesOf(h.uqRowsFromActiveRun("energy_fwhm", mkCtx(null, null))),
                        runEmptyNames: namesOf(h.uqRowsFromActiveRun("energy_fwhm", mkCtx("", "   "))),
                        runZeroRows: h.uqRowsFromActiveRun("energy_fwhm", mkCtx(0, 0))?.rows || [],
                        runValidRows: h.uqRowsFromActiveRun("energy_fwhm", mkCtx(120.5, 0.25))?.rows || [],
                        renderedNullInputs,
                        nullRender,
                      };
                    }"""
                )
                if chk["gain"] != 2e6 or chk["charge"] != 100:
                    assertions.append(f"DZ.2 resolution_budget must follow the parameter rows: {chk}")
                if chk["noise"] != 0.5 or chk["total"] != 7:
                    assertions.append(f"DZ.2 resolution_budget run values wrong: {chk}")
                if chk["demoGain"] != 2e6 or chk["demoCharge"] != 100 or chk["demoNoise"] == 0.5 or chk["demoTotal"] == 7:
                    assertions.append(f"DY.2 demo resolution_budget must isolate from active run: {chk}")
                for k in ("negNominal", "nanNominal", "nullNominal", "emptyNominal", "nullUnc", "emptyUnc", "negUnc", "rhoHigh", "rhoNeg", "rhoEmpty", "rhoNull"):
                    if chk[k] < 1:
                        assertions.append(f"DZ.2 validation must reject {k}: {chk}")
                if chk["fine"] != 0:
                    assertions.append(f"DZ.2 valid input must pass validation: {chk}")
                if (chk["fxNull"], chk["fxUndef"], chk["fxNaN"], chk["fxBlank"], chk["fxVal"], chk["ucmpFxNull"], chk["ucmpFxNaN"], chk["ucmpFxBlank"]) != ("—", "—", "—", "—", "1.2", "—", "—", "—"):
                    assertions.append(f"DZ.2 null-safe formatting wrong: {chk}")
                for bad_field in ("mean_charge_pc", "baseline_noise_rms_mv"):
                    if bad_field in chk["runNullNames"] or bad_field in chk["runEmptyNames"]:
                        assertions.append(
                            f"DZ.GD.0 missing/blank {bad_field} must not fabricate 0 row: null={chk['runNullNames']} empty={chk['runEmptyNames']}"
                        )
                zero_map = {r["name"]: r["nominal"] for r in chk["runZeroRows"]}
                if zero_map.get("mean_charge_pc") != 0 or zero_map.get("baseline_noise_rms_mv") != 0:
                    assertions.append(f"DZ.GD.0 genuine numeric 0 must still be kept in uqRowsFromActiveRun: {zero_map}")
                valid_map = {r["name"]: r["nominal"] for r in chk["runValidRows"]}
                if valid_map.get("mean_charge_pc") != 120.5 or valid_map.get("baseline_noise_rms_mv") != 0.25:
                    assertions.append(f"DZ.GD.0 valid charge/noise missing in uqRowsFromActiveRun: {valid_map}")
                rni = {r["name"]: (r["nom"], r["unc"]) for r in (chk["renderedNullInputs"] or [])}
                if rni.get("mean_charge_pc") != ("", "") or rni.get("baseline_noise_rms_mv") != ("", ""):
                    assertions.append(f"DZ.GD.0 renderUqBudgetParamRows fabricated 0 for null/blank inputs: {rni}")
                if rni.get("sensor_gain") != ("0", "0"):
                    assertions.append(f"DZ.GD.0 renderUqBudgetParamRows must still render genuine numeric 0: {rni}")
                nr = chk["nullRender"]
                if "NaN" in nr["uqMetrics"] or "NaN" in nr["ucmpMetrics"] or "NaN" in nr["mcaUqHeadline"] or "—" not in nr["mcaUqHeadline"]:
                    assertions.append(f"DY.2 null render safety failed: {nr}")

                # (3) no run/fit and no explicit demo => nothing computed (no request)
                uq_reqs: list[str] = []
                uq_payloads: list[dict] = []

                def _on_uq_req(r):
                    if "/api/uncertainty-budget" in r.url:
                        uq_reqs.append(r.url)
                        try:
                            uq_payloads.append(r.post_data_json or {})
                        except Exception:
                            uq_payloads.append({})

                page.on("request", _on_uq_req)
                page.locator("#chkUqBudgetDemo").uncheck()
                page.locator("#selUqBudgetObs").select_option("efficiency")
                page.locator("#btnRunUqBudget").click()
                page.wait_for_timeout(400)
                if uq_reqs:
                    assertions.append(f"DZ.2 UQ computed without run/fit or explicit demo: {uq_reqs}")
                if "demo" not in (page.locator("#uqBudgetStatus").inner_text() or "").lower():
                    assertions.append("DZ.2 UQ status must explain that a run or explicit demo is needed")

                # (6) bad rho / negative nominal are shown as errors, not clipped, and nothing is sent
                page.locator("#chkUqBudgetDemo").check()
                page.fill("#numUqBudgetRho", "2")
                page.locator("#btnRunUqBudget").click()
                page.wait_for_timeout(300)
                st_rho = page.locator("#uqBudgetStatus").inner_text() or ""
                if "rho" not in st_rho.lower() or uq_reqs:
                    assertions.append(f"DZ.2 rho=2 must be an error, not clipped: {st_rho!r} reqs={uq_reqs}")
                page.fill("#numUqBudgetRho", "0")
                page.locator(".uq-inp-nom").first.fill("-5")
                page.locator("#btnRunUqBudget").click()
                page.wait_for_timeout(300)
                st_nom = page.locator("#uqBudgetStatus").inner_text() or ""
                if "nominal" not in st_nom.lower() or uq_reqs:
                    assertions.append(f"DZ.2 negative nominal must be an error: {st_nom!r} reqs={uq_reqs}")

                # (3)+(5) explicit demo is labelled in result, chart, JSON & PNG exports; latest overlapping request wins
                page.locator("#btnUqBudgetReset").click()
                n_before = len(uq_reqs)
                page.evaluate(
                    """() => {
                      document.getElementById('numUqBudgetSamples').value = '64';
                      window.__dfUi.runUqBudgetUi();
                      document.getElementById('numUqBudgetSamples').value = '128';
                      window.__dfUi.runUqBudgetUi();
                    }"""
                )
                page.wait_for_function(
                    "() => window.__dfUi.getLastUqBudget()?.n_samples === 128 && (document.getElementById('uqBudgetMetrics')?.innerText || '').includes('demo input, not a measurement')",
                    timeout=20000,
                )
                page.wait_for_timeout(400)
                if len(uq_reqs) - n_before != 2:
                    assertions.append(f"DZ.2 overlapping UQ request lost: {len(uq_reqs) - n_before} requests (expected 2)")
                demo_ban = page.locator("#uqBudgetDemoBanner")
                if "hidden" in (demo_ban.get_attribute("class") or "") or "NOT A MEASUREMENT" not in (demo_ban.inner_text() or ""):
                    assertions.append("DZ.2 demo banner missing on demo result")
                if page.locator("#canvasUqBudgetBars").get_attribute("data-demo") != "1":
                    assertions.append("DY.2 demo bar chart missing data-demo='1' label")
                with page.expect_download(timeout=10000) as dl_uq:
                    page.locator("#btnUqBudgetExportJson").click()
                if "_DEMO.json" not in (dl_uq.value.suggested_filename or ""):
                    assertions.append(f"DY.2 demo JSON filename must carry _DEMO: {dl_uq.value.suggested_filename!r}")
                uq_json = json.loads(open(dl_uq.value.path(), encoding="utf-8").read())
                if uq_json.get("demo_input") is not True or "not a measurement" not in str(uq_json.get("demo_note", "")):
                    assertions.append(f"DZ.2 demo export JSON not labelled: {list(uq_json)[:12]}")
                if page.locator("#btnUqBudgetExportPng").is_disabled():
                    assertions.append("DZ.2 PNG export must be enabled after a result")
                with page.expect_download(timeout=10000) as dl_uq_png:
                    page.locator("#btnUqBudgetExportPng").click()
                if "_DEMO.png" not in (dl_uq_png.value.suggested_filename or ""):
                    assertions.append(f"DY.2 demo PNG filename must carry _DEMO: {dl_uq_png.value.suggested_filename!r}")

                # DZ.DY.2 (2): #btnMcaOpenUqBudget shortcut must use uqBudgetSyncThenRun queue
                # (never bypass pending/in-flight logic) and await sync before computing.
                n_before_mca_jump = len(uq_payloads)
                page.locator("#selUqBudgetObs").select_option("lce")
                page.locator("#chkUqBudgetDemo").check()
                page.evaluate(
                    """() => {
                      document.getElementById('numUqBudgetSamples').value = '64';
                      window.__dfUi.runUqBudgetUi();
                      document.getElementById('btnMcaOpenUqBudget').click();
                    }"""
                )
                page.wait_for_function(
                    "() => window.__dfUi.getLastUqBudget()?.observable === 'energy_fwhm' && window.__dfUi.getLastUqBudget()?.demo_input === false",
                    timeout=20000,
                )
                page.wait_for_timeout(300)
                jump_payloads = uq_payloads[n_before_mca_jump:]
                if len(jump_payloads) != 2:
                    assertions.append(
                        f"DZ.DY.2 btnMcaOpenUqBudget overlapping queue expected 2 requests, got {len(jump_payloads)}: {[p.get('observable') for p in jump_payloads]}"
                    )
                else:
                    if jump_payloads[0].get("observable") != "lce" or jump_payloads[1].get("observable") != "energy_fwhm":
                        assertions.append(
                            f"DZ.DY.2 btnMcaOpenUqBudget overlapping order mismatch: {[p.get('observable') for p in jump_payloads]}"
                        )
                    active_fit_res = page.evaluate(
                        "() => window.__dfUi.getLastRun()?.report?.analysis?.mca?.fit?.resolution_pct ?? null"
                    )
                    sent_res = (jump_payloads[1].get("resolution_budget") or {}).get("total_resolution_pct")
                    if active_fit_res is None or sent_res is None or abs(float(sent_res) - float(active_fit_res)) > 1e-6:
                        assertions.append(
                            f"DZ.DY.2 btnMcaOpenUqBudget queued request did not sync active fit before compute: sent={sent_res!r}, active={active_fit_res!r}"
                        )
                if page.locator("#chkUqBudgetDemo").is_checked():
                    assertions.append("DZ.DY.2 btnMcaOpenUqBudget must uncheck demo mode after syncing active fit")

                # Verify async sync ordering on #btnMcaOpenUqBudget: sync resolves before fetch fires.
                async_sync_order = page.evaluate(
                    """async () => {
                      const events = [];
                      const origSync = window.syncUqBudgetFromActiveRun;
                      const origFetch = window.fetch;
                      const prevUq = window.__dfUi.getLastUqBudget();
                      window.syncUqBudgetFromActiveRun = () => new Promise((resolve) => {
                        events.push('sync_start');
                        setTimeout(() => {
                          const ok = origSync();
                          events.push('sync_end');
                          resolve(ok);
                        }, 50);
                      });
                      window.fetch = async (url, init) => {
                        if (String(url).includes('/api/uncertainty-budget')) {
                          events.push('fetch_start');
                        }
                        return origFetch(url, init);
                      };
                      try {
                        document.getElementById('selUqBudgetObs').value = 'lce';
                        document.getElementById('chkUqBudgetDemo').checked = true;
                        document.getElementById('numUqBudgetSamples').value = '64';
                        document.getElementById('btnMcaOpenUqBudget').click();
                        const deadline = Date.now() + 15000;
                        while (window.__dfUi.getLastUqBudget() === prevUq && Date.now() < deadline) {
                          await new Promise((r) => setTimeout(r, 20));
                        }
                        return {
                          events,
                          obs: window.__dfUi.getLastUqBudget()?.observable,
                          demo: window.__dfUi.getLastUqBudget()?.demo_input,
                        };
                      } finally {
                        window.syncUqBudgetFromActiveRun = origSync;
                        window.fetch = origFetch;
                      }
                    }"""
                )
                if async_sync_order.get("events") != ["sync_start", "sync_end", "fetch_start"]:
                    assertions.append(
                        f"DZ.DY.2 async sync ordering violated on btnMcaOpenUqBudget: {async_sync_order}"
                    )
                if async_sync_order.get("obs") != "energy_fwhm" or async_sync_order.get("demo") is not False:
                    assertions.append(
                        f"DZ.DY.2 async sync final result mismatch on btnMcaOpenUqBudget: {async_sync_order}"
                    )

                # Restore sample count & uncheck demo
                page.fill("#numUqBudgetSamples", "2048")
                page.locator("#chkUqBudgetDemo").uncheck()

                # DZ.DY.2 (1): Verify backend d_fwhm sign (Meas - Sim) and rendered UI sign with
                # synthetic broader (meas > sim => +) and narrower (meas < sim => -) CSV spectra.
                with tempfile.TemporaryDirectory(prefix="detforge_fwhm_sign_") as fwhm_tmp:
                    page.locator('.tab[data-tab="calib"]').click()
                    page.wait_for_selector("#userCompareCard", state="visible", timeout=10000)
                    page.locator("#selUcmpPreset").select_option("lyso_sipm")
                    page.locator("#selUcmpRole").select_option("sınama")
                    if not page.locator("#chkUcmpAlign").is_checked():
                        page.locator("#chkUcmpAlign").check()

                    for fname, sigma_kev, expect_pos in (
                        ("broad_fwhm_synthetic.csv", 42.0, True),
                        ("narrow_fwhm_synthetic.csv", 8.0, False),
                    ):
                        fpath = os.path.join(fwhm_tmp, fname)
                        with open(fpath, "w", encoding="utf-8") as sf:
                            sf.write(make_synthetic_fwhm_csv(sigma_kev))
                        page.locator("#inpUcmpFile").set_input_files(fpath)
                        page.wait_for_function(
                            f"() => (document.getElementById('ucmpFileInfo')?.textContent || '').includes({fname!r})",
                            timeout=10000,
                        )
                        page.locator("#btnUcmpRun").click()
                        page.wait_for_function(
                            f"() => (document.getElementById('ucmpStatus')?.textContent || '').includes({fname!r})",
                            timeout=25000,
                        )
                        cmp_obj = page.evaluate("() => window.__dfUi.getLastUserCompare()?.comparison || null")
                        met_txt = (page.locator("#ucmpMetrics").inner_text() or "").strip()
                        if not cmp_obj or cmp_obj.get("d_fwhm") is None:
                            assertions.append(f"DZ.DY.2 missing comparison/d_fwhm for {fname}: {cmp_obj}")
                        else:
                            mp_fwhm = (cmp_obj.get("measured_peak") or {}).get("fwhm")
                            sp_fwhm = (cmp_obj.get("simulated_peak") or {}).get("fwhm")
                            d_fwhm = float(cmp_obj["d_fwhm"])
                            if mp_fwhm is None or sp_fwhm is None:
                                assertions.append(f"DZ.DY.2 missing peak FWHM for {fname}: mp={mp_fwhm}, sp={sp_fwhm}")
                            else:
                                diff_exact = float(mp_fwhm) - float(sp_fwhm)
                                if abs(d_fwhm - diff_exact) > 1e-6:
                                    assertions.append(
                                        f"DZ.DY.2 d_fwhm != meas - sim for {fname}: d_fwhm={d_fwhm}, meas-sim={diff_exact}"
                                    )
                                if expect_pos and not (mp_fwhm > sp_fwhm and d_fwhm > 0):
                                    assertions.append(
                                        f"DZ.DY.2 broad synthetic expected meas>sim and d_fwhm>0: mp={mp_fwhm}, sp={sp_fwhm}, d_fwhm={d_fwhm}"
                                    )
                                if not expect_pos and not (mp_fwhm < sp_fwhm and d_fwhm < 0):
                                    assertions.append(
                                        f"DZ.DY.2 narrow synthetic expected meas<sim and d_fwhm<0: mp={mp_fwhm}, sp={sp_fwhm}, d_fwhm={d_fwhm}"
                                    )
                                expected_tok = f"+{d_fwhm:.2f}" if expect_pos else f"{d_fwhm:.2f}"
                                if expected_tok not in met_txt or "Meas − Sim" not in met_txt:
                                    assertions.append(
                                        f"DZ.DY.2 rendered FWHM card sign mismatch for {fname}: expected {expected_tok!r} in {met_txt!r}"
                                    )

                # (1)+(7) Live UI gate test: clearing setup fields keeps gate closed & plots empty
                if os.path.isfile(synth_csv):
                    page.locator('.tab[data-tab="calib"]').click()
                    page.wait_for_selector("#userCompareCard", state="visible", timeout=10000)
                    page.fill("#inpUcmpCrystal", "")
                    page.fill("#inpUcmpSensor", "")
                    page.fill("#inpUcmpBias", "")
                    page.fill("#inpUcmpTemp", "")
                    page.locator("#btnUcmpRun").click()
                    page.wait_for_function(
                        "() => !document.getElementById('ucmpGateBanner')?.classList.contains('hidden')",
                        timeout=15000,
                    )
                    if (page.locator("#ucmpMetrics").inner_text() or "").strip() != "":
                        assertions.append("DY.2 closed gate must leave #ucmpMetrics empty")
                    if not page.locator("#btnUcmpExportJson").is_disabled():
                        assertions.append("DY.2 closed gate must disable report export")
                    if page.locator("#canvasUcmpOverlay").get_attribute("data-empty") != "1":
                        assertions.append("DY.2 closed gate must render empty overlay chart (data-empty='1')")

                print("[FLOW] DZ.2 / DY.2 (no invented defaults, T_op units, strict inputs, demo labels, uneven axes, closed gate) OK")

            # 2j) YN.3 Validation Status View (read-only JSON inside Calibration tab — no new tab)
            if page.locator("#validationStatusCard").count() == 1:
                page.locator('.tab[data-tab="calib"]').click()
                page.wait_for_selector("#validationStatusCard", state="visible", timeout=10000)
                page.wait_for_function(
                    "() => document.querySelectorAll('#valStatusBody tr[data-verdict]').length >= 5",
                    timeout=15000,
                )
                val_data = page.evaluate("() => window.__dfUi.getLastValidationStatus()")
                if not isinstance(val_data, dict) or val_data.get("read_only") is not True:
                    assertions.append(f"YN.3 /api/validation-status payload not read_only: {val_data!r}")
                else:
                    raw_val_json = json.dumps(val_data).lower()
                    for bad_k in ("pass_pct", "pass_rate", "success_pct", "success_rate"):
                        if bad_k in raw_val_json:
                            assertions.append(f"YN.3 payload must not include {bad_k}")

                sum_txt = (page.locator("#valStatusSummary").inner_text() or "").strip()
                if "%" in sum_txt:
                    assertions.append(f"YN.3 summary must NOT display a pass percentage: {sum_txt!r}")
                for tok in ("FAIL:", "NOT_EVALUATED:", "PASS:"):
                    if tok not in sum_txt:
                        assertions.append(f"YN.3 summary missing {tok!r}: {sum_txt!r}")

                row_info = page.evaluate(
                    """() => Array.from(document.querySelectorAll('#valStatusBody tr[data-verdict]')).map((tr) => ({
                      verdict: tr.getAttribute('data-verdict'),
                      split: tr.getAttribute('data-split'),
                      id: tr.getAttribute('data-id'),
                    }))"""
                )
                verdicts = [r["verdict"] for r in row_info]
                if "FAIL" not in verdicts or "NOT_EVALUATED" not in verdicts or "PASS" not in verdicts:
                    assertions.append(f"YN.3 expected FAIL, NOT_EVALUATED, and PASS rows; got {set(verdicts)}")
                else:
                    first_pass_idx = verdicts.index("PASS")
                    last_fail_idx = max(i for i, v in enumerate(verdicts) if v == "FAIL")
                    last_ne_idx = max(i for i, v in enumerate(verdicts) if v == "NOT_EVALUATED")
                    if last_fail_idx > first_pass_idx or last_ne_idx > first_pass_idx:
                        assertions.append(
                            f"YN.3 default sort must place FAIL & NOT_EVALUATED above PASS: {verdicts[:12]}"
                        )

                if page.locator("#valStatusBody a.valst-doi-link[href^='https://doi.org/']").count() < 1:
                    assertions.append("YN.3 expected at least one clickable DOI link in #valStatusBody")

                body_en = page.locator("#valStatusBody").inner_text() or ""
                if "Independent test" not in body_en or "Calibration data" not in body_en:
                    assertions.append(
                        "YN.3 EN table must separate Independent test and Calibration data"
                    )

                # Split filter buttons separate calibration data vs independent validation
                total_rows = len(row_info)
                page.locator("#btnValSplitCalib").click()
                calib_splits = page.evaluate(
                    "() => Array.from(document.querySelectorAll('#valStatusBody tr[data-split]')).map((tr) => tr.getAttribute('data-split'))"
                )
                if not calib_splits or any(s not in ("calibration_data", "mixed_calib_and_holdout", "unreadable") for s in calib_splits):
                    assertions.append(f"YN.3 calibration filter leaked non-calib splits: {calib_splits}")

                page.locator("#btnValSplitIndep").click()
                indep_splits = page.evaluate(
                    "() => Array.from(document.querySelectorAll('#valStatusBody tr[data-split]')).map((tr) => tr.getAttribute('data-split'))"
                )
                if not indep_splits or any(s not in ("independent_validation", "mixed_calib_and_holdout", "unreadable") for s in indep_splits):
                    assertions.append(f"YN.3 independent filter leaked non-indep splits: {indep_splits}")

                page.locator("#btnValSplitAll").click()
                restored_rows = page.locator("#valStatusBody tr[data-verdict]").count()
                if restored_rows != total_rows:
                    assertions.append(f"YN.3 All filter did not restore rows ({restored_rows} != {total_rows})")

                # TR localization + corrupt-file unreadable rendering (never counted as PASS)
                page.locator("#btnLangTr").click()
                page.wait_for_timeout(120)
                tr_title = (page.locator("#valStatusTitle").inner_text() or "").strip()
                tr_body = page.locator("#valStatusBody").inner_text() or ""
                if "Doğrulama Durumu" not in tr_title:
                    assertions.append(f"YN.3 TR title mismatch: {tr_title!r}")
                if "Bağımsız sınama" not in tr_body or "Ayar verisi" not in tr_body:
                    assertions.append("YN.3 TR table must separate Bağımsız sınama and Ayar verisi")

                page.evaluate(
                    """() => window.__dfUi.renderValidationStatusFromData({
                      schema: 'detforge.validation_status/v1',
                      read_only: true,
                      source_files: [{ path: 'validation/results/broken.json', readable: false, error: 'invalid JSON' }],
                      entries: [{
                        id: 'broken_smoke_entry',
                        name: 'Broken JSON test',
                        verdict: 'UNREADABLE',
                        readable: false,
                        dois: [],
                        source_ref: 'validation/results/broken.json',
                        criterion: '',
                        result: 'okunamadı: invalid JSON',
                        blind_status: 'unreadable',
                        blind_note: '',
                        data_split: 'unreadable',
                        source_file: 'validation/results/broken.json',
                        error: 'invalid JSON',
                      }],
                    })"""
                )
                corrupt_tr_sum = page.locator("#valStatusSummary").inner_text() or ""
                corrupt_tr_body = page.locator("#valStatusBody").inner_text() or ""
                corrupt_tr_ban = page.locator("#valStatusFileBanner").inner_text() or ""
                if "okunamadı" not in corrupt_tr_body or "Okunamadı: 1" not in corrupt_tr_sum or "PASS: 0" not in corrupt_tr_sum:
                    assertions.append(
                        f"YN.3 TR corrupt file must render okunamadı and PASS: 0: sum={corrupt_tr_sum!r}, body={corrupt_tr_body!r}"
                    )
                if "okunamadı" not in corrupt_tr_ban:
                    assertions.append(f"YN.3 TR corrupt banner missing okunamadı: {corrupt_tr_ban!r}")

                page.locator("#btnLangEn").click()
                page.wait_for_timeout(120)
                corrupt_en_sum = page.locator("#valStatusSummary").inner_text() or ""
                corrupt_en_body = page.locator("#valStatusBody").inner_text() or ""
                if "unreadable" not in corrupt_en_body or "Unreadable: 1" not in corrupt_en_sum or "PASS: 0" not in corrupt_en_sum:
                    assertions.append(
                        f"YN.3 EN corrupt file must render unreadable and PASS: 0: sum={corrupt_en_sum!r}, body={corrupt_en_body!r}"
                    )

                # Restore live data from /api/validation-status
                page.evaluate("() => window.__dfUi.loadValidationStatus()")
                page.wait_for_function(
                    "() => document.querySelectorAll('#valStatusBody tr[data-verdict]').length >= 5",
                    timeout=15000,
                )
                print(f"[FLOW] YN.3 Validation Status View (TR/EN, sort, split, no pass %, corrupt unreadable; {total_rows} rows) OK")

            # 2k) AV.4 (bb6f1d2bff) + DZ.AV.4 (K6): non-finite/invalid bias, geometry params, and sweep lists
            if run_workflows and not page_errors:
                av4_unit = page.evaluate(
                    """() => {
                      const h = window.__dfUi || {};
                      const sipm = { id: "hamamatsu.s14160_3015ps", part_number: "S14160-3015PS", category: "sipm", parameters: { breakdown_v: 38, nominal_overvoltage_v: 4 } };
                      const pmt = { id: "hamamatsu.r9880u_110", part_number: "R9880U-110", category: "pmt", parameters: { nominal_hv_v: 1000 } };
                      const mkProj = (expr, unit = "V", ref = "V_bias") => ({
                        parameters: { V_bias: { expr, unit }, L_scint: { expr, unit: "mm" } },
                        sensor: { bias_v: ref },
                        geometry: [{ id: "lyso_crystal", role: "scintillator", shape: { kind: "box", x_mm: "3.0", y_mm: "3.0", z_mm: "L_scint" } }],
                      });
                      const msgs = {};
                      for (const [k, expr, unit, sen] of [
                        ["sipm_1e400", "1e400", "V", sipm],
                        ["sipm_neg1e400", "-1e400", "V", sipm],
                        ["sipm_inf", "Infinity", "V", sipm],
                        ["sipm_nan", "NaN", "V", sipm],
                        ["sipm_kv_ovf", "1e308", "kV", sipm],
                        ["sipm_1e308", "1e308", "V", sipm],
                        ["sipm_1e_300", "1e-300", "V", sipm],
                        ["sipm_empty", "", "V", sipm],
                        ["sipm_expr", "38 + 4", "V", sipm],
                        ["sipm_bad_unit", "42", "mA", sipm],
                        ["sipm_mv_unit", "42", "MV", sipm],
                        ["sipm_nan_unit", "42", "NaN", sipm],
                        ["sipm_ok", "42", "V", sipm],
                        ["sipm_hv", "1000", "V", sipm],
                        ["pmt_1e400", "1e400", "V", pmt],
                        ["pmt_zero", "0", "V", pmt],
                        ["pmt_empty", "", "V", pmt],
                        ["pmt_ok_kv", "1.0", "kV", pmt],
                        ["pmt_over", "3000", "V", pmt],
                      ]) {
                        const p = mkProj(expr, unit);
                        msgs[k] = {
                          en: h.getSensorBiasMismatchMsg?.(p, sen, "en") ?? null,
                          tr: h.getSensorBiasMismatchMsg?.(p, sen, "tr") ?? null,
                        };
                      }
                      const geoMsgs = {
                        ok: {
                          en: h.getInvalidGeometryParamMsg?.(mkProj("20", "mm"), "en") ?? null,
                          tr: h.getInvalidGeometryParamMsg?.(mkProj("20", "mm"), "tr") ?? null,
                        },
                        inf: {
                          en: h.getInvalidGeometryParamMsg?.(mkProj("1e400", "mm"), "en") ?? null,
                          tr: h.getInvalidGeometryParamMsg?.(mkProj("1e400", "mm"), "tr") ?? null,
                        },
                        zero: {
                          en: h.getInvalidGeometryParamMsg?.(mkProj("0", "mm"), "en") ?? null,
                          tr: h.getInvalidGeometryParamMsg?.(mkProj("0", "mm"), "tr") ?? null,
                        },
                        bad: {
                          en: h.getInvalidGeometryParamMsg?.(mkProj("abc", "mm"), "en") ?? null,
                          tr: h.getInvalidGeometryParamMsg?.(mkProj("abc", "mm"), "tr") ?? null,
                        },
                      };
                      return {
                        evalInf: h.evalSimpleParam?.("L_scint", { L_scint: { expr: "1e400", unit: "mm" } }),
                        evalHuge: h.evalSimpleParam?.("L_scint", { L_scint: { expr: "1e308", unit: "mm" } }),
                        evalZero: h.evalSimpleParam?.("L_scint", { L_scint: { expr: "0", unit: "mm" } }),
                        evalEmpty: h.evalSimpleParam?.("L_scint", { L_scint: { expr: "", unit: "mm" } }),
                        evalBad: h.evalSimpleParam?.("L_scint", { L_scint: { expr: "12abc", unit: "mm" } }),
                        evalOk: h.evalSimpleParam?.("L_scint", { L_scint: { expr: "20", unit: "mm" } }),
                        msgs,
                        geoMsgs,
                      };
                    }"""
                )
                # DZ.AV.4 (2): evalSimpleParam returns null (never invented 10) and geometry warns invalid value in TR/EN
                for key, expected in (
                    ("evalInf", None),
                    ("evalHuge", None),
                    ("evalZero", None),
                    ("evalEmpty", None),
                    ("evalBad", None),
                    ("evalOk", 20),
                ):
                    if av4_unit.get(key) != expected:
                        assertions.append(f"DZ.AV.4 evalSimpleParam {key} expected {expected!r}, got {av4_unit.get(key)!r}")
                geo_msgs = av4_unit.get("geoMsgs") or {}
                if (geo_msgs.get("ok") or {}).get("en") is not None or (geo_msgs.get("ok") or {}).get("tr") is not None:
                    assertions.append(f"DZ.AV.4 valid geometry must not warn: {geo_msgs.get('ok')}")
                for gk in ("inf", "zero", "bad"):
                    gp = geo_msgs.get(gk) or {}
                    g_en, g_tr = gp.get("en") or "", gp.get("tr") or ""
                    if "invalid value" not in g_en.lower() or "L_scint" not in g_en or "Infinity" in g_en or "NaN" in g_en:
                        assertions.append(f"DZ.AV.4 geoMsgs {gk} EN unexpected: {g_en!r}")
                    if "geçersiz değer" not in g_tr.lower() or "L_scint" not in g_tr or "Infinity" in g_tr or "NaN" in g_tr:
                        assertions.append(f"DZ.AV.4 geoMsgs {gk} TR unexpected: {g_tr!r}")

                msgs = av4_unit.get("msgs") or {}
                for k, pair in msgs.items():
                    for lang_k in ("en", "tr"):
                        txt = pair.get(lang_k) or ""
                        if "Infinity" in txt or "NaN" in txt:
                            assertions.append(f"AV.4 {k} ({lang_k}) leaked Infinity/NaN: {txt!r}")
                for must_warn in ("sipm_1e400", "sipm_neg1e400", "sipm_inf", "sipm_nan", "sipm_kv_ovf", "pmt_1e400"):
                    en_txt = (msgs.get(must_warn) or {}).get("en") or ""
                    if "Invalid Bias" not in en_txt:
                        assertions.append(f"AV.4 {must_warn} expected Invalid Bias warning, got {en_txt!r}")
                # DZ.AV.4 (3): unresolved expressions/units report "Besleme doğrulanamadı" / "Bias could not be verified"
                for must_unverified in ("sipm_empty", "sipm_expr", "sipm_bad_unit", "sipm_mv_unit", "sipm_nan_unit", "pmt_empty"):
                    pair = msgs.get(must_unverified) or {}
                    en_txt, tr_txt = pair.get("en") or "", pair.get("tr") or ""
                    if "Bias could not be verified" not in en_txt:
                        assertions.append(f"DZ.AV.4 {must_unverified} EN expected unverified bias notice, got {en_txt!r}")
                    if "Besleme doğrulanamadı" not in tr_txt:
                        assertions.append(f"DZ.AV.4 {must_unverified} TR expected unverified bias notice, got {tr_txt!r}")
                for must_null in ("sipm_ok", "pmt_ok_kv"):
                    if (msgs.get(must_null) or {}).get("en") is not None or (msgs.get(must_null) or {}).get("tr") is not None:
                        assertions.append(f"AV.4 {must_null} expected null warning, got {msgs.get(must_null)!r}")
                pmt_zero_en = (msgs.get("pmt_zero") or {}).get("en") or ""
                if "0.0 V" not in pmt_zero_en:
                    assertions.append(f"AV.4 pmt_zero must report 0.0 V (not fabricated 10.0 V): {pmt_zero_en!r}")

                # Live DOM check on the sweep tab (2D mode) and 3D tab:
                # V_bias='1e400', V_bias='38 + 4' (TR/EN), and L_scint='1e400' (#geo3dWarn TR/EN)
                page.locator('.tab[data-tab="sweep"]').click()
                page.locator("#btnSweepMode2d").click()
                page.wait_for_selector("#sweep2dPane", state="visible", timeout=10000)
                vb_inp = page.locator('#inspectorBody input[data-param="V_bias"]')
                if vb_inp.count() != 1:
                    page.locator("#modelTree .tree-node").first.click()
                    page.wait_for_selector('#inspectorBody input[data-param="V_bias"]', timeout=5000)
                expect_validate_422["on"] = True
                try:
                    if vb_inp.count() != 1:
                        assertions.append(f"AV.4 expected V_bias input in inspector, found {vb_inp.count()}")
                    else:
                        vb_inp.fill("1e400")
                        page.wait_for_selector("#sweepBiasWarn:not(.hidden)", timeout=5000)
                        warn_txt = (page.locator("#sweepBiasWarn").inner_text() or "").strip()
                        if "Infinity" in warn_txt or "NaN" in warn_txt or "Invalid Bias" not in warn_txt:
                            assertions.append(f"AV.4 live #sweepBiasWarn unexpected text: {warn_txt!r}")

                        # DZ.AV.4 (3) live DOM: unresolved bias expression shows TR/EN "besleme doğrulanamadı"
                        vb_inp.fill("38 + 4")
                        page.wait_for_selector("#sweepBiasWarn:not(.hidden)", timeout=5000)
                        unv_en = (page.locator("#sweepBiasWarn").inner_text() or "").strip()
                        if "Bias could not be verified" not in unv_en or "Infinity" in unv_en or "NaN" in unv_en:
                            assertions.append(f"DZ.AV.4 live EN #sweepBiasWarn unverified text mismatch: {unv_en!r}")
                        page.locator("#btnLangTr").click()
                        page.wait_for_timeout(150)
                        unv_tr = (page.locator("#sweepBiasWarn").inner_text() or "").strip()
                        if "Besleme doğrulanamadı" not in unv_tr or "Infinity" in unv_tr or "NaN" in unv_tr:
                            assertions.append(f"DZ.AV.4 live TR #sweepBiasWarn unverified text mismatch: {unv_tr!r}")
                        page.locator("#btnLangEn").click()
                        page.wait_for_timeout(150)

                        page.locator('#sweepBiasWarn button[data-fixbias="1"]').click()
                        page.wait_for_function(
                            "() => document.getElementById('sweepBiasWarn')?.classList.contains('hidden')",
                            timeout=5000,
                        )

                    # DZ.AV.4 (2) live DOM: invalid L_scint shows #geo3dWarn ("invalid value" / "geçersiz değer")
                    page.locator('.tab[data-tab="3d"]').click()
                    ls_inp = page.locator('#inspectorBody input[data-param="L_scint"]')
                    if ls_inp.count() != 1:
                        assertions.append(f"DZ.AV.4 expected L_scint input in inspector, found {ls_inp.count()}")
                    else:
                        prev_lscint = ls_inp.input_value()
                        ls_inp.fill("1e400")
                        page.wait_for_selector("#geo3dWarn:not(.hidden)", timeout=5000)
                        geo_en = (page.locator("#geo3dWarn").inner_text() or "").strip()
                        if "invalid value" not in geo_en.lower() or "Infinity" in geo_en or "NaN" in geo_en:
                            assertions.append(f"DZ.AV.4 live EN #geo3dWarn mismatch: {geo_en!r}")
                        page.locator("#btnLangTr").click()
                        page.wait_for_timeout(150)
                        geo_tr = (page.locator("#geo3dWarn").inner_text() or "").strip()
                        if "geçersiz değer" not in geo_tr.lower() or "Infinity" in geo_tr or "NaN" in geo_tr:
                            assertions.append(f"DZ.AV.4 live TR #geo3dWarn mismatch: {geo_tr!r}")
                        page.locator("#btnLangEn").click()
                        page.wait_for_timeout(150)
                        page.locator('#inspectorBody input[data-param="L_scint"]').fill(prev_lscint or "20.0")
                        page.wait_for_function(
                            "() => document.getElementById('geo3dWarn')?.classList.contains('hidden')",
                            timeout=5000,
                        )
                        page.wait_for_timeout(500)
                    page.locator('.tab[data-tab="sweep"]').click()
                    page.locator("#btnSweepMode2d").click()
                    page.wait_for_selector("#sweep2dPane", state="visible", timeout=10000)
                finally:
                    expect_validate_422["on"] = False

                # DZ.AV.4 (1): Sweep 1D/2D value lists must reject invalid/non-finite entries with
                # field-named errors instead of silently dropping them via .filter((v) => v != null).
                sweep_list_chk = page.evaluate(
                    """() => {
                      const parse = window.__dfUi?.parseSweepValueList;
                      const tryParse = (raw, field, minC, lang) => {
                        try {
                          return { ok: true, values: parse(raw, field, minC, lang) };
                        } catch (e) {
                          return { ok: false, error: String(e?.message || e) };
                        }
                      };
                      return {
                        ok1d: tryParse("50, 100, 150", "values", 1, "en"),
                        okZero: tryParse("0, 1.5", "values_y", 2, "en"),
                        ovfX: tryParse("1.5, 1e400, 2.5", "values_x", 2, "en"),
                        ovfXTr: tryParse("1.5, 1e400, 2.5", "values_x", 2, "tr"),
                        infY: tryParse("273.15, Infinity, 293.15", "values_y", 2, "en"),
                        nan1d: tryParse("50, NaN, 100", "values", 1, "tr"),
                        blankMid: tryParse("1.5, , 2.5", "values_x", 2, "en"),
                        badTok: tryParse("50, abc, 100", "values", 1, "en"),
                        empty: tryParse("   ", "values", 1, "en"),
                        tooFew: tryParse("1.5", "values_x", 2, "en"),
                      };
                    }"""
                )
                if sweep_list_chk.get("ok1d") != {"ok": True, "values": [50, 100, 150]}:
                    assertions.append(f"DZ.AV.4 parseSweepValueList ok1d failed: {sweep_list_chk.get('ok1d')}")
                if sweep_list_chk.get("okZero") != {"ok": True, "values": [0, 1.5]}:
                    assertions.append(f"DZ.AV.4 parseSweepValueList okZero failed: {sweep_list_chk.get('okZero')}")
                for k, field_tok in (
                    ("ovfX", "values_x[1]"),
                    ("ovfXTr", "values_x[1]"),
                    ("infY", "values_y[1]"),
                    ("nan1d", "values[1]"),
                    ("blankMid", "values_x[1]"),
                    ("badTok", "values[1]"),
                    ("empty", "values"),
                    ("tooFew", "values_x"),
                ):
                    res = sweep_list_chk.get(k) or {}
                    err_txt = res.get("error") or ""
                    if res.get("ok") is not False or field_tok not in err_txt:
                        assertions.append(f"DZ.AV.4 parseSweepValueList {k} expected error naming {field_tok!r}, got {res}")
                    if "Infinity" in err_txt or "NaN" in err_txt:
                        assertions.append(f"DZ.AV.4 parseSweepValueList {k} leaked Infinity/NaN: {err_txt!r}")

                sweep_reqs: list[str] = []

                def _on_sweep_req(r):
                    if r.url.endswith("/api/sweep") or r.url.endswith("/api/sweep-2d"):
                        sweep_reqs.append(r.url)

                page.on("request", _on_sweep_req)
                prev_2d_x = page.locator("#inpSweep2dXVals").input_value()
                page.fill("#inpSweep2dXVals", "1.5, 1e400, 2.5")
                page.locator("#btnRunSweep2d").click()
                page.wait_for_timeout(300)
                adv_2d = (page.locator("#advisoryBar").inner_text() or "").strip()
                if sweep_reqs or "values_x[1]" not in adv_2d or "Infinity" in adv_2d or "NaN" in adv_2d:
                    assertions.append(
                        f"DZ.AV.4 2D sweep must reject '1.5, 1e400, 2.5' without fetching: reqs={sweep_reqs}, advisory={adv_2d!r}"
                    )
                page.fill("#inpSweep2dXVals", prev_2d_x)

                page.locator("#btnSweepMode1d").click()
                page.wait_for_selector("#sweep1dPane", state="visible", timeout=5000)
                prev_1d = page.locator("#inpSweepVals").input_value()
                page.fill("#inpSweepVals", "50, 1e400, 100")
                page.locator("#btnRunSweep").click()
                page.wait_for_timeout(300)
                adv_1d = (page.locator("#advisoryBar").inner_text() or "").strip()
                if sweep_reqs or "values[1]" not in adv_1d or "Infinity" in adv_1d or "NaN" in adv_1d:
                    assertions.append(
                        f"DZ.AV.4 1D sweep must reject '50, 1e400, 100' without fetching: reqs={sweep_reqs}, advisory={adv_1d!r}"
                    )
                page.fill("#inpSweepVals", prev_1d)
                print("[FLOW] AV.4 Non-finite bias / evalSimpleParam / sweep list guard (unit + live sweep DOM) OK")

            # 2l) PC.3 component search & add panel (own server: temporary root, sample provider, no network)
            if run_workflows:
                parts_failures = run_parts_step(browser, server_bin, port + 1)
                assertions.extend(parts_failures)
                if not parts_failures:
                    print("[FLOW] PC.3 Component Search & Add panel (offline, sample provider) OK")

            # 2m) PC.5 from the component panel to the board (own server, no network)
            if run_workflows:
                shot_dir = os.path.join(repo_root, ".agent", "pcb_eda", "ekran")
                place_failures = run_place_step(browser, server_bin, port + 2, shot_dir)
                assertions.extend(place_failures)
                if not place_failures:
                    print("[FLOW] PC.5 library part -> board (search, place, rotate, undo, BOM, save/open; offline) OK")

            # 2n) PE.8 realistic 2D and interactive 3D board preview (own server, no network)
            if run_workflows:
                preview_info = {}
                preview_failures = run_preview_step(browser, server_bin, port + 3, shot_dir, preview_info)
                assertions.extend(preview_failures)
                if not preview_failures:
                    print(f"[FLOW] PE.8 board preview (2D/3D, mask, finish, OBJ, no WebGL) OK, large board: {preview_info.get('frame_ms')}")

            # 2n2) PE.7 schematic editor and schematic <-> board update (own server, no network)
            if run_workflows:
                sch_failures = run_sch_step(browser, server_bin, port + 4, shot_dir)
                assertions.extend(sch_failures)
                if not sch_failures:
                    print("[FLOW] PE.7 schematic (symbols, wires, labels, power, annotate, approved sync both ways, cross-probe) OK")

            # 2n8) UR.2 end-to-end TLV3501 fast comparator flow (schematic -> layout -> route -> DRC=0 -> fab ZIP -> KiCad)
            if run_workflows:
                ur2_failures = run_ur2_step(browser, server_bin, port + 9, shot_dir)
                assertions.extend(ur2_failures)
                if not ur2_failures:
                    print("[FLOW] UR.2 TLV3501 fast comparator end-to-end (schematic, placement, route, pour, DRC=0, fab ZIP, KiCad) OK")

            # 2n3) PE.11 whole PCB flow: parts, nets, two-layer route, pour, DRC violation and repair, exported files
            if run_workflows:
                e2e_failures = run_e2e_step(browser, server_bin, port + 5, shot_dir)
                assertions.extend(e2e_failures)
                if not e2e_failures:
                    print("[FLOW] PE.11 PCB end to end (library, ratsnest, route+via, pour, DRC, Gerber/Excellon/KiCad contents) OK")

            # 2n4) SM.5 board simulation: maps in 2D and 3D, SiPM effect, power tree, advice (own server, no network)
            if run_workflows:
                sim_failures = run_sim_step(browser, server_bin, port + 6, os.path.join(repo_root, ".agent", "pcb_sim", "ekran"))
                assertions.extend(sim_failures)
                if not sim_failures:
                    print("[FLOW] SM.5 board simulation (maps 2D/3D, value at pointer, stale, SiPM, power tree, advice apply/undo) OK")

            # 2n4b) README examples run with one click on a fresh page (own server, no network)
            if run_workflows:
                gallery_failures = run_gallery_step(browser, server_bin, port + 10)
                assertions.extend(gallery_failures)
                if not gallery_failures:
                    print("[FLOW] gallery: LYSO + SiPM, heated SiPM board and muon telescope run with one click OK")

            # 2n5) SM.6 SiPM + TIA end-to-end acceptance + independent Python solver verification (own server, no network)
            if run_workflows:
                sim_e2e_failures = run_sim_e2e_step(browser, server_bin, port + 7, os.path.join(repo_root, ".agent", "pcb_sim", "ekran"))
                assertions.extend(sim_e2e_failures)
                if not sim_e2e_failures:
                    print("[FLOW] SM.6 board simulation acceptance (thin rail + hot LDO -> advice -> drop/hotspot/gain/CTR all improve; independent Python match) OK")

            # 2n6) MT.2 detector assembly in 3D: collision made, found in the list and put right (own server, no network)
            if run_workflows:
                asm_failures = run_assembly_step(browser, server_bin, port + 8, os.path.join(repo_root, ".agent", "pcb_sim", "ekran"))
                assertions.extend(asm_failures)
                if not asm_failures:
                    print("[FLOW] MT.2 detector assembly (hide/fade/explode/section/measure, collision -> list -> fix, closed STL, heat map, no WebGL) OK")

            # 2o) KL.1 usability: guided tour (<=5 steps, storage-safe), Basic/All/recent/Ctrl+K tabs, optional dark theme
            if run_workflows:
                kl1_shots = os.path.join(repo_root, ".agent", "kl1", "ekran")
                kl1_failures = run_kl1_step(browser, base_url, kl1_shots)
                assertions.extend(kl1_failures)
                if not kl1_failures:
                    print("[FLOW] KL.1 usability (5-step tour + no-storage, Basic/All/recent/Ctrl+K tabs, light/dark CSS-var theme) OK")

            # 2p) RK.1 text contrast of all tabs and windows in TR and EN (both light and dark themes, no exception list)
            if run_workflows:
                contrast_light_failures = run_contrast_step(browser, base_url, shot_dir, theme="light")
                assertions.extend(contrast_light_failures)
                if not contrast_light_failures:
                    print("[FLOW] RK.1 text contrast (light theme) >= 4.5:1 (large 3:1) in all tabs and windows, TR + EN OK")
                contrast_dark_failures = run_contrast_step(browser, base_url, kl1_shots, theme="dark")
                assertions.extend(contrast_dark_failures)
                if not contrast_dark_failures:
                    print("[FLOW] RK.1 text contrast (dark theme) >= 4.5:1 (large 3:1) in all tabs and windows, TR + EN OK")

            # 2q) ZN.2 detector-to-board single flow UI (4-step strip, stale on trace edit, widen direction, TR/EN, contrast)
            if run_workflows:
                zn2_shots = os.path.join(repo_root, ".agent", "zn2", "ekran")
                zn2_failures = run_chain_flow_step(browser, base_url, zn2_shots)
                assertions.extend(zn2_failures)
                if not zn2_failures:
                    print("[FLOW] ZN.2 detector-to-board flow (4-step strip, provenance, trace widen -> stale -> refresh direction, TR/EN, contrast) OK")

            browser.close()
    finally:
        proc.terminate()
        try:
            proc.wait(timeout=5)
        except Exception:
            proc.kill()

    print("--- SMOKE SUMMARY ---")
    print(f"page_errors={len(page_errors)}")
    for e in page_errors:
        print(f"  [PAGEERROR] {e}")
    print(f"console_errors={len(console_errors)}")
    for e in console_errors:
        print(f"  [CONSOLE_ERROR] {e}")
    print(f"http_4xx_5xx={len(bad_responses)}")
    for r in bad_responses:
        print(f"  [HTTP_ERR] {r}")
    print(f"assertions_failed={len(assertions)}")
    for a in assertions:
        print(f"  [ASSERT] {a}")

    if page_errors or console_errors or bad_responses or assertions:
        print("PLAYWRIGHT_SMOKE_RESULT=FAIL")
        return 1
    print("PLAYWRIGHT_SMOKE_RESULT=PASS")
    return 0


def main() -> int:
    ap = argparse.ArgumentParser()
    ap.add_argument("--server", default=None, help="Path to df-server binary")
    ap.add_argument("--port", type=int, default=8793, help="Loopback port")
    ap.add_argument("--no-workflows", action="store_true", help="Skip workflow steps")
    args = ap.parse_args()

    repo_root = os.path.abspath(os.path.join(os.path.dirname(__file__), ".."))
    server_bin = find_server_binary(repo_root, args.server)
    return run_smoke(server_bin, repo_root, args.port, run_workflows=not args.no_workflows)


if __name__ == "__main__":
    sys.exit(main())
