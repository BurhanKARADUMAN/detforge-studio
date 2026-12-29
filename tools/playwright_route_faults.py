"""RK.1 faults seen on screen, driven with the real mouse and keyboard; called by `playwright_smoke.py`.

Routes start only on the board, the readout never covers the canvas, copper that joins unconnected
pads or different nets counts as a short circuit, and floating tracks are named (TR and EN).
"""

import json
import math
import os

CORNERS = [[0, 0], [30, 0], [30, 20], [0, 20]]

LAYOUT_JS = """(() => {
  const box = (id) => document.getElementById(id).getBoundingClientRect();
  const cv = v.canvas.getBoundingClientRect(), hud = document.getElementById('pcbEdHud');
  const covered = [];
  const probe = (what, x, y) => {
    const [sx, sy] = v.worldToScreen(x, y);
    const top = document.elementFromPoint(cv.left + sx, cv.top + sy);
    if (top !== v.canvas) covered.push(`${what}: ${top?.id || top?.className || 'off screen'}`);
  };
  for (const [x, y] of d.outlinePoly) probe('outline', x, y);
  const b = d.bounds;
  for (let i = 1; i < 40; i++) probe('top edge', b.minX + (b.width * i) / 40, b.maxY - 0.3);
  for (const p of d.parts) for (const [x, y] of [...p.hullPoly, [p.x, p.y]]) probe(p.refdes, x, y);
  const above = (r) => r.height > 10 && r.bottom <= cv.top + 0.5;
  return {
    covered,
    hudAbove: above(box('pcbEdHud')),
    barAbove: above(box('pcbEdRouteBar')),
    hudCut: hud.scrollWidth - hud.clientWidth,
    canvasH: Math.round(cv.height),
  };
})()"""

SERVER_SHORTS_JS = """async () => {
  const r = await fetch('/api/pcb-doc/convert', { method: 'POST', headers: { 'Content-Type': 'application/json' },
    body: JSON.stringify({ mode: 'drc', doc: window.__dfPcbEditor.getDoc().raw }) });
  return (await r.json()).drc?.summary?.short_circuit_violations ?? -1;
}"""


def two_pads(pid, refdes, x, y, nets):
    return {"id": pid, "refdes": refdes, "value": "", "footprint_ref": "R_TWO", "x": x, "y": y, "rot": 0,
            "side": "top", "locked": False, "pad_nets": nets}


def track(tid, a, b, net="", layer="F.Cu"):
    return {"id": tid, "net": net, "layer": layer, "width": 0.25, "a": a, "b": b}


def make_fixture(keep):
    pads = [
        {"num": n, "kind": "smd", "shape": "rect", "x": x, "y": 0, "rot": 0, "w": 0.9, "h": 1.2,
         "layers": ["F.Cu", "F.Mask", "F.Paste"]}
        for n, x in (("1", -1.2), ("2", 1.2))
    ]
    return {
        "schema": "detforge.pcb/v2",
        "name": "RK.1 Routing Faults Fixture",
        "board": {
            "outline": [{"kind": "line", "a": CORNERS[i], "b": CORNERS[(i + 1) % 4]} for i in range(4)],
            "cutouts": [{"id": "mh-1", "kind": "hole", "center": [26, 4], "dia": 3.0, "plated": False}],
            "thickness_mm": keep["board"]["thickness_mm"],
            "stackup": keep["board"]["stackup"],
        },
        "rules": keep["rules"],
        "nets": [{"id": "net-1", "name": "A", "class": "default"}, {"id": "net-2", "name": "B", "class": "default"}],
        "footprints": {"R_TWO": {"name": "R_TWO", "description": "two test pads", "pads": pads}},
        "parts": [
            two_pads("p-1", "R_IN", 10, 15, {}),
            two_pads("p-2", "R_AB", 20, 15, {"1": "A", "2": "B"}),
            two_pads("p-3", "R_AA", 10, 8, {"1": "A", "2": "A"}),
        ],
        "tracks": [], "vias": [], "zones": [], "texts": [], "dims": [],
        "schematic": {"symbols": [], "wires": [], "labels": []},
    }


def check_pcb_route_faults(page, repo_root: str, assertions: list) -> None:
    before = len(assertions)
    shot_dir = os.path.join(repo_root, ".agent", "pcb_eda", "ekran")
    os.makedirs(shot_dir, exist_ok=True)

    def want(ok, msg):
        if not ok:
            assertions.append(f"RK.1 {msg}")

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

    def click(x, y):
        page.mouse.move(*at(x, y), steps=3)
        page.mouse.click(*at(x, y))

    def key(k):
        page.locator("#pcbEdCanvas").focus()
        page.keyboard.press(k)

    def toast():
        el = page.locator("#pcbEdToast")
        return el.inner_text() if el.is_visible() else ""

    def inspector():
        return page.locator("#pcbEdInspBody").inner_text()

    def language(lang):
        page.locator(f"#btnLang{lang}").click()
        page.wait_for_timeout(150)

    def shot(name):
        page.wait_for_timeout(80)
        page.screenshot(path=os.path.join(shot_dir, f"RK.1_{name}.png"))

    keep = json.loads(ed("JSON.stringify(d.raw)"))
    fixture = make_fixture(keep)

    def load(tracks=()):
        ed("(v.setTool('select'), e.loadDoc(arg), e.fit(), v.setActiveLayer('F.Cu'), 0)", {**fixture, "tracks": list(tracks)})
        page.wait_for_timeout(80)

    def issues():
        return ed("e.getCopperIssues()")

    clean = {"shorts": [], "dangling": []}

    # (2) A route starts neither outside the board nor inside the edge or cutout clearance; TR and EN say why
    load()
    grid = ed("v.gridStepMm")
    ed("(v.setGridStepMm(0.1), 0)")
    said = {
        "Tr": {"outside": "kartın dışında", "edge": "kart kenarına", "cutout": "kart kesiğine"},
        "En": {"outside": "outside the board", "edge": "board edge", "cutout": "board cutout"},
    }
    for lang in ("Tr", "En"):
        language(lang)
        for mode in ("walk", "free"):
            key("x")
            ed(f"(r.setDrcMode('{mode}'), 0)")
            for why, pt in (("outside", (-1, 10)), ("edge", (0.2, 10)), ("cutout", (24.4, 4))):
                click(*pt)
                want(not ed("r.isRouting"), f"{lang}/{mode}: a route started at {pt} ({why})")
                want(said[lang][why] in toast(), f"{lang}/{mode}: reason for {why} missing: {toast()!r}")
                if mode == "walk" and why == "outside":
                    shot(f"start_outside_{lang.lower()}")
                key("x")  # the keyboard start obeys the same rule
                want(not ed("r.isRouting"), f"{lang}/{mode}: X started a route at {pt} ({why})")
            click(3, 10)
            want(ed("r.isRouting"), f"{lang}/{mode}: a route could not start on the board")
            key("Escape")
            key("Escape")
    ed("(r.setDrcMode('walk'), v.setGridStepMm(arg), 0)", grid)

    # (3) Buttons and readout have rows of their own: nothing lies over the board or a part name
    ed("e.loadExample('tia_carrier')")
    for w, h in ((1366, 768), (1920, 1080)):
        page.set_viewport_size({"width": w, "height": h})
        for lang in ("Tr", "En"):
            language(lang)
            page.evaluate("() => { document.getElementById('tab-pcb').scrollTop = 0; }")
            page.locator("#pcbEdFitBtn").click()
            start = ed("(() => { const p = d.pads.find((q) => q.net && q.layers.includes('F.Cu')); return [p.x, p.y]; })()")
            spot = at(*start)
            page.mouse.move(*spot)
            key("x")
            under = ed(
                "(() => { const b = v.canvas.getBoundingClientRect(); return v.screenToWorld(arg[0] - b.left, arg[1] - b.top); })()",
                list(spot),
            )
            cur = ed("t.cursor")
            want(math.dist(under, cur) < 0.05, f"{w}x{h} {lang}: pointer position is stale after X: {cur} != {under}")
            click(*start)
            want(ed("r.isRouting"), f"{w}x{h} {lang}: route did not start on a pad")
            page.mouse.move(*at(start[0] + 2, start[1] + 1), steps=3)
            page.wait_for_function("() => window.__dfPcbEditor.getRouter().liveMetrics().z0Ohm !== null", timeout=10000)
            chk = ed(LAYOUT_JS)
            want(
                not chk["covered"] and chk["hudAbove"] and chk["barAbove"] and chk["hudCut"] <= 0 and chk["canvasH"] >= 220,
                f"routing layout at {w}x{h} {lang}: {chk}",
            )
            shot(f"routebar_{w}x{h}_{lang.lower()}")
            key("Escape")
            for tool in ("select", "pan", "highlight", "route", "diffpair", "tune", "zone", "measure", "text", "edge"):
                ed("(v.setTool(arg), 0)", tool)
                cut = page.evaluate(
                    "() => { const h = document.getElementById('pcbEdHud'); return h.innerText ? h.scrollWidth - h.clientWidth : -1; }"
                )
                want(cut == 0, f"readout of tool {tool} at {w}x{h} {lang} is empty (-1) or cut: {cut} px")
            ed("(v.setTool('select'), 0)")
    page.set_viewport_size({"width": 1440, "height": 900})
    page.wait_for_timeout(150)

    # (4) Joining two pads of one part is a short: unconnected pads as well as pads of different nets
    names = {"Tr": ("Kısa devre", "1 kısa devre"), "En": ("Short circuit", "1 short(s)")}
    for lang in ("Tr", "En"):
        language(lang)
        title, count = names[lang]
        load()
        want(issues() == clean, f"clean board reports copper issues: {issues()}")
        key("x")
        click(8.8, 15)
        page.mouse.move(*at(11.2, 15), steps=3)
        want(ed("r.liveMetrics().shorts") == 1, f"{lang}: preview from pad to pad of R_IN: {ed('r.liveMetrics().shorts')} shorts")
        hud = page.locator("#pcbEdHud").inner_text()
        want(count in hud, f"{lang}: readout does not name the short: {hud!r}")
        click(11.2, 15)
        want(ed("d.raw.tracks.length") == 0 and title in toast() and "R_IN.2" in toast(), f"{lang}: short was not refused: {toast()!r}")
        key("Escape")

        # Drawn over both pads from outside, without a net, in free mode: it is kept, counted and shown
        ed("(r.setDrcMode('free'), 0)")
        click(6, 15)
        page.mouse.move(*at(14, 15), steps=3)
        want(ed("r.liveMetrics().shorts") == 2, f"{lang}: preview over both pads: {ed('r.liveMetrics().shorts')} shorts")
        click(14, 15)
        key("Enter")
        got = issues()["shorts"]
        want(len(got) == 1 and sorted(got[0]["labels"]) == ["R_IN.1", "R_IN.2"], f"{lang}: track over both pads: {got}")
        want(title in toast() and "R_IN.1" in toast(), f"{lang}: no notice about the short: {toast()!r}")
        ed("(r.setDrcMode('walk'), v.setTool('select'), v.setSelection([d.tracks[0]]), 0)")
        insp = inspector()
        want(title in insp and "R_IN.1" in insp and "R_IN.2" in insp, f"{lang}: inspector does not show the short: {insp!r}")
        shot(f"short_{lang.lower()}")
        ed("(v.setSelection([]), 0)")
        want(title in inspector(), f"{lang}: board summary does not count the short")

    cases = [
        ("different nets", [track("k1", [18.8, 15], [21.2, 15], "A")], 1),
        ("different nets, track without net", [track("k1", [18.8, 15], [21.2, 15])], 1),
        ("two tracks that meet between the pads", [track("k1", [8.8, 15], [10, 15]), track("k2", [10, 15], [11.2, 15])], 1),
        ("only the pad edges are touched", [track("k1", [7, 14.35], [13, 14.35])], 1),
        ("one unconnected pad", [track("k1", [8.8, 15], [8.8, 11])], 0),
        ("two pads of the same net", [track("k1", [8.8, 8], [11.2, 8], "A")], 0),
        ("other copper layer", [track("k1", [7, 15], [13, 15], "", "B.Cu")], 0),
    ]
    for name, tracks, n in cases:
        load(tracks)
        got = issues()["shorts"]
        want(len(got) == n, f"short count for {name}: {got}, expected {n}")
        if n:
            drc = page.evaluate(SERVER_SHORTS_JS)
            want(drc > 0, f"server DRC for {name}: {drc} short circuits")

    # (5) A track without a net and with two free ends is named in the inspector
    floating = {"Tr": "Boşta iz", "En": "Floating track"}
    for lang in ("Tr", "En"):
        language(lang)
        load([
            track("free", [3, 4], [8, 4]),
            track("chain1", [14, 4], [17, 4]), track("chain2", [17, 4], [17, 7]),
            track("onpad", [8.8, 15], [8.8, 11]),
            track("netted", [2, 18], [6, 18], "A"),
        ])
        got = sorted(issues()["dangling"])
        want(got == ["track:chain1", "track:chain2", "track:free"], f"floating tracks: {got}")
        for tid, on in (("onpad", False), ("netted", False), ("chain1", True), ("free", True)):
            ed("(v.setSelection([d.find(arg)]), 0)", f"track:{tid}")
            want((floating[lang] in inspector()) == on, f"{lang}: inspector of track {tid} says {inspector()!r}")
        shot(f"floating_{lang.lower()}")
        ed("(v.setSelection([]), 0)")
        want(floating[lang] in inspector(), f"{lang}: board summary does not count floating tracks")

    language("En")
    for kind in ("tia_carrier_4layer", "tia_carrier"):
        ed("(v.setTool('select'), e.loadExample(arg))", kind)
        want(ed("d.tracks.length") > 0 and issues() == clean, f"example {kind} reports copper issues: {issues()}")
    ed("(e.loadDoc(arg), e.fit(), 0)", keep)
    page.wait_for_timeout(150)
    if len(assertions) == before:
        print("[FLOW] RK.1 route start on the board only, readout above the canvas, shorts, floating tracks (TR/EN) OK")
