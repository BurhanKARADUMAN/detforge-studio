#!/usr/bin/env python3
"""End-to-end acceptance of the PCB editor (PE.11), driven only with mouse and keyboard.

New board -> two parts from the local library -> schematic nets -> ratsnest -> a net routed on two
layers with vias -> GND pour -> a deliberate clearance violation that DRC and the export window must
catch -> repair -> Gerber/Excellon ZIP and KiCad file, whose contents are compared with the document
-> the KiCad file is opened again. Document data is only read, never written, by this test.

Own `df-server` like `playwright_place.py`: temporary root, hand-written sample parts, no network.
Called by `playwright_smoke.py`; also runs alone: `python tools/playwright_pcb_e2e.py [--shots DIR]`.
"""

import argparse
import csv
import hashlib
import io
import json
import math
import os
import re
import shutil
import sys
import tempfile
import zipfile

from playwright_parts import REPO, _start

# Gap left between a 0.25 mm track and a pad edge; the board rule asks for 0.15 mm. On the 0.1 mm grid.
BAD_GAP_MM = 0.075

LAYOUT_JS = r"""() => {
  const root = document.getElementById('pcbEditorHost');
  const shown = (e) => e.checkVisibility({ opacityProperty: true, visibilityProperty: true }) && e.getBoundingClientRect().width > 0;
  const name = (e) => `${e.id || e.className} "${e.textContent.trim().slice(0, 30)}"`;
  const out = [];
  for (const e of root.querySelectorAll('button, label, strong, select, .pcb-ed-io-drc, .pcb-ed-io-status, .pcb-ed-io-note, .pcb-ed-hud')) {
    if (shown(e) && e.scrollWidth > e.clientWidth + 1 && getComputedStyle(e).display !== 'inline') out.push(`cut: ${name(e)}`);
  }
  const host = root.getBoundingClientRect();
  for (const e of root.querySelectorAll('#pcbEdTopbar > *, .pcb-ed-help-card, .pcb-ed-form, .pcb-drc-head > *, #pcbEdStatusbar > *')) {
    if (!shown(e)) continue;
    const r = e.getBoundingClientRect();
    if (r.right > host.right + 1 || r.left < host.left - 1 || r.bottom > host.bottom + 1) out.push(`outside: ${name(e)}`);
  }
  for (const id of ['btnTabSearch', 'catBtnAll']) {
    const r = document.getElementById(id).getBoundingClientRect();
    if (r.right > innerWidth + 1) out.push(`outside: ${id}`);
  }
  const gap = document.getElementById('catBtnAll').getBoundingClientRect().left - document.getElementById('btnTabSearch').getBoundingClientRect().right;
  if (gap < 0) out.push(`overlap: tab search / All by ${-gap}`);
  const bar = [...root.querySelectorAll('#pcbEdTopbar > *, #pcbEdStatusbar > *')].filter(shown).map((e) => [e, e.getBoundingClientRect()]);
  bar.forEach(([a, r], i) => bar.slice(i + 1).forEach(([b, q]) => {
    if (r.left < q.right - 1 && q.left < r.right - 1 && r.top < q.bottom - 1 && q.top < r.bottom - 1) out.push(`overlap: ${name(a)} / ${name(b)}`);
  }));
  return out;
}"""


# ---------------------------------------------------------------------------
# Independent readers of the exported files (nothing here uses DetForge code)
# ---------------------------------------------------------------------------

def read_gerber(text):
    """RS-274X subset -> units, apertures, flashes, straight draws and regions, in mm."""
    fmt = re.search(r"%FSLAX(\d)(\d)Y(\d)(\d)\*%", text)
    scale = 10 ** int(fmt.group(2)) if fmt else None
    out = {
        "mm": "%MOMM*%" in text, "format": bool(fmt), "end": text.rstrip().endswith("M02*"),
        "apertures": {},
        "flashes": [], "draws": [], "regions": [],
    }
    # DetForge writes a rounded rectangle as a macro: two crossed rectangles (code 21) and four corner circles
    macros = {}
    for name, body in re.findall(r"%AM([^*%]+)\*([^%]*)%", text):
        rects = [[float(v) for v in part.strip().split(",")[2:4]] for part in body.split("*") if part.strip().startswith("21,")]
        macros[name] = [max(q[0] for q in rects), max(q[1] for q in rects)]
    for d, kind, dims in re.findall(r"%ADD(\d+)([A-Za-z_]\w*)(?:,([\d.X]+))?\*%", text):
        out["apertures"][int(d)] = macros[kind] if kind in macros else [float(v) for v in dims.split("X")]
    pos, tool, region = [0.0, 0.0], None, None
    for block in re.sub(r"%[^%]*%", "", text).replace("\n", "").replace("\r", "").split("*"):
        if block.startswith("G04"):
            continue
        if block in ("G36", "G37"):
            if block == "G37" and region:
                out["regions"].append(region)
            region = [] if block == "G36" else None
            continue
        pick = re.fullmatch(r"(?:G54)?D(\d{2,})", block)
        if pick:
            tool = int(pick.group(1))
            continue
        code = re.search(r"D0?([123])$", block)
        if not code:
            continue
        new = [int(m.group(1)) / scale if (m := re.search(axis + r"([+-]?\d+)", block)) else pos[i] for i, axis in enumerate("XY")]
        if region is not None:
            if code.group(1) == "2" and region:
                out["regions"].append(region)
                region = []
            region.append(new)
        elif code.group(1) == "1":
            out["draws"].append((tool, pos, new))
        elif code.group(1) == "3":
            out["flashes"].append((tool, new))
        pos = new
    return out


def read_excellon(text):
    """Hits as (diameter, x, y) in mm."""
    tools = {int(t): float(d) for t, d in re.findall(r"^T(\d+)C([\d.]+)", text, re.M)}
    hits, tool = [], None
    for line in text.splitlines():
        if m := re.fullmatch(r"T(\d+)", line.strip()):
            tool = int(m.group(1))
        elif m := re.fullmatch(r"X([+-]?[\d.]+)Y([+-]?[\d.]+)", line.strip()):
            hits.append((tools.get(tool), float(m.group(1)), float(m.group(2))))
    return {"metric": "METRIC" in text, "end": "M30" in text, "hits": hits}


def read_sexpr(text):
    """KiCad file as nested lists; quoted strings lose their quotes."""
    stack = [[]]
    for tok in re.findall(r'"(?:\\.|[^"\\])*"|[()]|[^\s()"]+', text):
        if tok == "(":
            stack.append([])
        elif tok == ")":
            done = stack.pop()
            stack[-1].append(done)
        else:
            stack[-1].append(re.sub(r"\\(.)", r"\1", tok[1:-1]) if tok.startswith('"') else tok)
    if len(stack) != 1:
        raise ValueError("unbalanced parentheses")
    return stack[0][0]


def kids(node, tag):
    return [c for c in node if isinstance(c, list) and c and c[0] == tag]


def kid(node, tag):
    return next(iter(kids(node, tag)), [tag])


def near(a, b, tol=2e-3):
    return len(a) == len(b) and all(abs(x - y) <= tol for x, y in zip(a, b))


def same_points(got, want, tol=2e-3):
    """Every wanted point is matched by exactly one point, and nothing is left over."""
    left = list(got)
    for w in want:
        hit = next((g for g in left if near(g, w, tol)), None)
        if hit is None:
            return False
        left.remove(hit)
    return not left


def inside(pt, poly):
    odd = False
    for (x0, y0), (x1, y1) in zip(poly, poly[1:] + poly[:1]):
        if (y0 > pt[1]) != (y1 > pt[1]) and pt[0] < (x1 - x0) * (pt[1] - y0) / (y1 - y0) + x0:
            odd = not odd
    return odd


def area_of(poly):
    return abs(sum(a[0] * b[1] - b[0] * a[1] for a, b in zip(poly, poly[1:] + poly[:1]))) / 2


def to_segment(p, a, b):
    dx, dy = b[0] - a[0], b[1] - a[1]
    t = 0 if dx == dy == 0 else max(0, min(1, ((p[0] - a[0]) * dx + (p[1] - a[1]) * dy) / (dx * dx + dy * dy)))
    return math.dist(p, (a[0] + t * dx, a[1] + t * dy))


def board_size(doc):
    """The board of this test is a rectangle with one corner at the origin."""
    return [max(e[k][i] for e in doc["board"]["outline"] for k in "ab") for i in (0, 1)]


def board_pads(doc):
    """Pads of the document in board coordinates; the parts of this test are not rotated and on top."""
    return [
        {"refdes": q["refdes"], "num": d["num"], "net": q["pad_nets"][d["num"]], "at": [q["x"] + d["x"], q["y"] + d["y"]], "w": d["w"], "h": d["h"], "r": d["roundrect_ratio"] * min(d["w"], d["h"])}
        for q in doc["parts"] for d in doc["footprints"][q["footprint_ref"]]["pads"]
    ]


def pour_gap(regions, doc, net, layer):
    """Smallest distance from the outline of the pour to copper of any other net on this layer."""
    best = math.inf
    for poly in regions:
        for a, b in zip(poly, poly[1:] + poly[:1]):
            n = max(1, math.ceil(math.dist(a, b) / 0.02))
            for k in range(n):
                p = [a[0] + (b[0] - a[0]) * k / n, a[1] + (b[1] - a[1]) * k / n]
                for t in doc["tracks"]:
                    if t["net"] != net and t["layer"] == layer:
                        best = min(best, to_segment(p, t["a"], t["b"]) - t["width"] / 2)
                for v in doc["vias"]:
                    if v["net"] != net:
                        best = min(best, math.dist(p, (v["x"], v["y"])) - v["dia"] / 2)
                for q in board_pads(doc):
                    if q["net"] != net:
                        out = [max(abs(p[i] - q["at"][i]) - (q["wh"[i]] / 2 - q["r"]), 0) for i in (0, 1)]
                        best = min(best, math.hypot(*out) - q["r"])
    return best


def check_zip(path, doc, check):
    """The fabrication ZIP against the document: hashes, copper, mask, outline, drill, lists."""
    with zipfile.ZipFile(path) as z:
        check("ZIP is sound", z.testzip() is None)
        data = {n: z.read(n) for n in z.namelist()}
    text = {n: b.decode("utf-8") for n, b in data.items()}
    listed = dict(reversed(m) for m in re.findall(r"^  ([0-9a-f]{64})  (\S+)$", text["MANIFEST_SHA256.txt"], re.M))
    real = {n: hashlib.sha256(b).hexdigest() for n, b in data.items() if n != "MANIFEST_SHA256.txt"}
    check("manifest lists every file with its hash", listed == real, set(listed.items()) ^ set(real.items()))
    ger = {n.split("/")[1].split(".")[0]: read_gerber(t) for n, t in text.items() if n.startswith("gerber/") and not n.endswith(".drl")}
    check("Gerber layers", set(ger) == {"F_Cu", "B_Cu", "F_Mask", "B_Mask", "F_Paste", "B_Paste", "F_SilkS", "B_SilkS", "Edge_Cuts"}, sorted(ger))
    check("Gerber headers", all(g["mm"] and g["format"] and g["end"] for g in ger.values()), {n: (g["mm"], g["format"], g["end"]) for n, g in ger.items()})

    pads = board_pads(doc)
    vias = [[v["x"], v["y"], v["dia"]] for v in doc["vias"]]

    def flashed(g):
        return [[*pt, *g["apertures"][tool]] for tool, pt in g["flashes"]]

    want = {"F_Cu": [[*p["at"], p["w"], p["h"]] for p in pads] + vias, "B_Cu": vias}
    for name, layer in (("F_Cu", "F.Cu"), ("B_Cu", "B.Cu")):
        g = ger[name]
        check(f"{name} pads and vias", same_points(flashed(g), want[name]), flashed(g))
        draws = [[*sorted([a, b])[0], *sorted([a, b])[1], *g["apertures"][tool]] for tool, a, b in g["draws"]]
        lines = [[*sorted([t["a"], t["b"]])[0], *sorted([t["a"], t["b"]])[1], t["width"]] for t in doc["tracks"] if t["layer"] == layer]
        check(f"{name} tracks", len(lines) > 0 and same_points(draws, lines), draws)
    zone = doc["zones"][0]
    pour = ger["F_Cu"]["regions"]
    check("pour only on the top copper", len(pour) == len(zone["fill"]) > 0 and not ger["B_Cu"]["regions"], len(pour))
    check("pour area", abs(sum(map(area_of, pour)) - sum(map(area_of, zone["fill"]))) < 0.01, sum(map(area_of, pour)))
    gap = pour_gap(pour, doc, "GND", "F.Cu")
    check("pour keeps the zone clearance", gap >= zone["clearance"] - 1e-3, gap)
    for p in pads:
        rim = [(p["at"][0] + sx * (p["w"] / 2 + 0.1), p["at"][1] + sy * (p["h"] / 2 + 0.1)) for sx, sy in ((1, 0), (-1, 0), (0, 1), (0, -1))]
        joined = any(inside(q, poly) for q in rim for poly in pour)
        check(f"pour at {p['refdes']}.{p['num']} ({p['net']})", joined == (p["net"] == "GND"), joined)
    mask, paste = flashed(ger["F_Mask"]), flashed(ger["F_Paste"])
    centres = [p["at"] for p in pads]
    check("mask opens every pad, not smaller than the pad", same_points([m[:2] for m in mask], centres) and all(any(near(m[:2], p["at"]) and m[2] >= p["w"] - 1e-6 and m[3] >= p["h"] - 1e-6 for m in mask) for p in pads), mask)
    check("paste on every pad", same_points([m[:2] for m in paste], centres), paste)
    check("bottom mask and paste are empty", not ger["B_Mask"]["flashes"] and not ger["B_Paste"]["flashes"])
    w, h = board_size(doc)
    edge = [[*sorted([a, b])[0], *sorted([a, b])[1]] for _, a, b in ger["Edge_Cuts"]["draws"]]
    check("board outline", same_points(edge, [[0, 0, w, 0], [w, 0, w, h], [0, h, w, h], [0, 0, 0, h]]), edge)
    drill = read_excellon(text["gerber/drill.drl"])
    check("drill file", drill["metric"] and drill["end"] and same_points([list(q) for q in drill["hits"]], [[v["drill"], v["x"], v["y"]] for v in doc["vias"]]), drill)

    cpl = {q["Designator"]: q for q in csv.DictReader(io.StringIO(text["assembly/CPL.csv"]))}
    check("CPL", set(cpl) == {"U1", "R1"} and all(near([float(cpl[q["refdes"]][k].removesuffix("mm")) for k in ("Mid X", "Mid Y", "Rotation")], [q["x"], q["y"], q["rot"]]) and cpl[q["refdes"]]["Layer"] == "top" for q in doc["parts"]), cpl)
    bom = {q["Designators"]: (q["Quantity"], q["Value"], q["Footprint"], q["MPN"]) for q in csv.DictReader(io.StringIO(text["assembly/BOM.csv"]))}
    check("BOM", bom == {q["refdes"]: ("1", q["value"], q["footprint_ref"], q.get("mpn") or "") for q in doc["parts"]}, bom)
    sch = read_sexpr(text["kicad/schematic.kicad_sch"])
    refs = {q[2] for sym in kids(sch, "symbol") for q in kids(sym, "property") if q[1] == "Reference"}
    check("KiCad schematic has both parts", {"U1", "R1"} <= refs, refs)
    for q in doc["footprints"]:
        mod = read_sexpr(text[f"kicad/footprints/{q}.kicad_mod"])
        check(f"KiCad footprint {q}", mod[0] == "footprint" and len(kids(mod, "pad")) == len(doc["footprints"][q]["pads"]), mod[:2])
    return text


def check_kicad_pcb(text, doc, check):
    """The KiCad board against the document; KiCad counts y downwards from the top edge."""
    k = read_sexpr(text)
    w, h = board_size(doc)
    num = lambda node: [float(v) for v in node[1:3]]
    up = lambda pt: [pt[0], h - pt[1]]
    nets = {q[1]: q[2] for q in kids(k, "net")}
    check("KiCad nets", sorted(nets.values()) == ["", "FB", "GND", "OUT", "VCC"], nets)
    pads = []
    for f in kids(k, "footprint"):
        org = num(kid(f, "at"))
        ref = next(q[2] for q in kids(f, "property") if q[1] == "Reference")
        for q in kids(f, "pad"):
            off = num(kid(q, "at"))
            pads.append((ref, q[1], kid(q, "net")[2], nets[kid(q, "net")[1]], *up([org[0] + off[0], org[1] + off[1]]), *num(kid(q, "size"))))
    want = [(p["refdes"], p["num"], p["net"], p["net"], *p["at"], p["w"], p["h"]) for p in board_pads(doc)]
    check("KiCad pads", len(pads) == len(want) and all(any(g[:4] == q[:4] and near(g[4:], q[4:]) for g in pads) for q in want), pads)
    segs = [[kid(q, "layer")[1], nets[kid(q, "net")[1]], *up(num(kid(q, "start"))), *up(num(kid(q, "end"))), float(kid(q, "width")[1])] for q in kids(k, "segment")]
    lines = [[t["layer"], t["net"], *t["a"], *t["b"], t["width"]] for t in doc["tracks"]]
    check("KiCad tracks", len(segs) == len(lines) and all(any(g[:2] == q[:2] and near(g[2:], q[2:]) for g in segs) for q in lines), segs)
    vias = [[*up(num(kid(q, "at"))), float(kid(q, "size")[1]), float(kid(q, "drill")[1])] for q in kids(k, "via")]
    check("KiCad vias", same_points(vias, [[v["x"], v["y"], v["dia"], v["drill"]] for v in doc["vias"]]), vias)
    zones = kids(k, "zone")
    pts = lambda node: [up(num(q)) for q in kids(kid(node, "pts"), "xy")]
    ok = len(zones) == 1 and kid(zones[0], "net_name")[1] == "GND" and kid(zones[0], "layer")[1] == "F.Cu"
    if check("KiCad zone", ok, zones and zones[0][:4]):
        check("KiCad zone corners", same_points(pts(kid(zones[0], "polygon")), doc["zones"][0]["poly"]), pts(kid(zones[0], "polygon")))
        fill = sum(area_of(pts(q)) for q in kids(zones[0], "filled_polygon"))
        check("KiCad zone fill", abs(fill - sum(map(area_of, doc["zones"][0]["fill"]))) < 0.01, fill)
    edge = [up(num(kid(q, e))) for q in kids(k, "gr_line") if kid(q, "layer")[1] == "Edge.Cuts" for e in ("start", "end")]
    check("KiCad outline is closed", same_points(edge, [c for c in ([0, 0], [w, 0], [w, h], [0, h]) for _ in "ab"]), edge)


def run_e2e_step(browser, server_bin, port, shots=None):
    """Runs the whole flow; returns the list of failures (empty = pass)."""
    failures = []
    tmp = tempfile.mkdtemp(prefix="df_pcb_e2e_")
    root = os.path.join(tmp, "root")
    os.makedirs(root)
    for d in ("examples", "library", "calibration", "validation"):
        shutil.copytree(os.path.join(REPO, d), os.path.join(root, d), ignore=shutil.ignore_patterns("user_parts", "user_projects"))
    proc, port = _start(server_bin, port, root, os.path.join(tmp, "settings", "parts_settings.json"))
    context = page = None

    def check(name, ok, detail=""):
        if not ok:
            failures.append(f"PE.11 {name}: {detail}")
        return bool(ok)

    try:
        base = f"http://127.0.0.1:{port}"
        context = browser.new_context(viewport={"width": 1440, "height": 900}, accept_downloads=True)
        page = context.new_page()
        outside = []
        page.on("request", lambda r: outside.append(r.url) if r.url.startswith("http") and not r.url.startswith(base) else None)
        page.on("pageerror", lambda e: failures.append(f"PE.11 page error: {e}"))
        page.on("console", lambda m: failures.append(f"PE.11 console: {m.text}") if m.type == "error" else None)
        page.on("response", lambda r: failures.append(f"PE.11 HTTP {r.status} {r.url}") if r.status >= 400 else None)

        def shot(name):
            page.wait_for_timeout(150)
            if shots:
                os.makedirs(shots, exist_ok=True)
                page.screenshot(path=os.path.join(shots, f"PE.11_{name}.png"))

        def ed(expr, arg=None):
            return page.evaluate(
                "(arg) => { const e = window.__dfPcbEditor, d = e.getDoc(), v = e.getView(), t = e.getTools(), r = e.getRouter(), s = e.getSchematic(), q = e.getDrcPanel();"
                f" return ({expr}); }}",
                arg,
            )

        def raw():
            return json.loads(ed("JSON.stringify(d.raw)"))

        def at(x, y):
            return ed("(() => { const b = v.canvas.getBoundingClientRect(), p = v.worldToScreen(...arg); return [b.left + p[0], b.top + p[1]]; })()", [x, y])

        def key(k, canvas="pcbEdCanvas"):
            page.locator(f"#{canvas}").focus()
            page.keyboard.press(k)

        def click(x, y):
            page.mouse.move(*at(x, y), steps=4)
            page.mouse.click(*at(x, y))

        def pad(refdes, num):
            return ed("d.pads.filter((p) => p.refdes === arg[0] && p.num === arg[1]).map((p) => [p.x, p.y])[0]", [refdes, num])

        def layout(name):
            bad = page.evaluate(LAYOUT_JS)
            check(f"layout {name}", not bad, bad)

        def from_library(text, source, part_id):
            """Open component search, find the part and press its add button."""
            page.wait_for_selector("#dlgPartsDialog", state="visible", timeout=5000)
            page.wait_for_selector(f'#dlgPartsSource option[value="{source}"]', state="attached", timeout=5000)
            page.select_option("#dlgPartsSource", source)
            page.fill("#dlgPartsQuery", text)
            page.press("#dlgPartsQuery", "Enter")
            page.wait_for_function("() => !document.getElementById('btnPartsSearch').disabled", timeout=30000)
            page.click(f'#dlgPartsList .parts-hit[data-id="{part_id}"]')
            page.click("#btnPartsAdd", timeout=15000)
            page.wait_for_selector("#dlgPartsDialog", state="hidden", timeout=15000)

        def drc():
            """Full audit from the panel: active errors and their codes."""
            if not page.locator("#pcbEdDrcDrawer").is_visible():
                page.click("#pcbEdDrcBtn")
            page.click("#pcbDrcRunBtn")
            page.wait_for_timeout(50)
            page.wait_for_function("() => { const q = window.__dfPcbEditor.getDrcPanel(); return !q.busy && !!q.audit; }", timeout=20000)
            return ed("({ drc: (q.audit.drc?.violations || []).map((x) => ({ severity: x.severity, code: x.code, actual: x.actual_value, required: x.required_value, at: x.position_mm })),"
                      " erc: (q.audit.erc?.violations || []).map((x) => [x.severity, x.code, x.message]) })")

        # 1) new board; the two parts are first stored in the local library
        page.goto(f"{base}/?lang=tr", wait_until="networkidle", timeout=30000)
        page.click("#btnLangTr")
        page.click("#catBtnAll")
        if page.locator("#btnTourSkip").is_visible():
            page.click("#btnTourSkip")
        page.click('.tab[data-tab="pcb"]')
        page.wait_for_function("() => (window.__dfPcbEditor?.getDoc()?.parts?.length || 0) >= 4", timeout=30000)
        page.select_option("#pcbEdExampleSel", "empty")
        page.wait_for_function("() => window.__dfPcbEditor.getDoc().parts.length === 0", timeout=15000)
        new = raw()
        check("new board is empty", not any(new.get(k) for k in ("parts", "tracks", "vias", "zones", "footprints")), {k: len(new.get(k) or []) for k in new})
        for part_id in ("syn-opamp5", "syn-r"):
            key("a")
            from_library("syn", "ornek", part_id)
            page.keyboard.press("Escape")
        check("storing parts does not touch the board", raw() == new)

        # 2) schematic: both parts from the LOCAL library, nets by wire, label and power symbol
        page.click("#pcbSchView_sch")
        sch = "pcbSchCanvas"
        for text, part_id, x, y in (("opamp5", "ornek/syn-opamp5", 50.8, 50.8), ("syn-r", "ornek/syn-r", 101.6, 50.8)):
            page.click("#pcbSchActParts")
            from_library(text, "local", part_id)
            page.mouse.move(*ed("s.clientPoint(...arg)", [x, y]), steps=3)
            page.mouse.click(*ed("s.clientPoint(...arg)", [x, y]))
            page.keyboard.press("Escape")
        def pin(refdes, num):
            return ed("(() => { const x = d.raw.schematic.symbols.find((q) => q.refdes === arg[0]), p = x.pins.find((q) => q.num === arg[1]); return [x.x + p.x, x.y + p.y]; })()", [refdes, num])

        def sch_click(point):
            pt = ed("s.clientPoint(...arg)", point)
            page.mouse.move(*pt, steps=3)
            page.mouse.click(*pt)

        page.click("#pcbSchAnnotate")
        page.wait_for_function("() => window.__dfPcbEditor.getDoc().raw.schematic.symbols.every((x) => !x.refdes.includes('?'))", timeout=10000)
        key("w", sch)
        sch_click(pin("U1", "4"))
        sch_click(pin("R1", "1"))
        key("s", sch)
        # both ground pins on one wire that ends in a single ground symbol
        gx, gy = pin("U1", "2")
        bend = [gx - 5.08, gy + 7.62]
        key("w", sch)
        for point in ([gx, gy], [bend[0], gy], bend):
            sch_click(point)
        page.keyboard.press("Enter")
        key("w", sch)
        sch_click(pin("U1", "3"))
        sch_click([bend[0], pin("U1", "3")[1]])
        for tool, point, name in (("l", pin("U1", "4"), "FB"), ("l", pin("U1", "1"), "OUT"), ("l", pin("R1", "2"), "OUT"),
                                  ("p", bend, "GND"), ("p", pin("U1", "5"), "VCC")):
            key(tool, sch)
            sch_click(point)
            page.fill("#pcbSchName", name)
            page.keyboard.press("Enter")
        key("s", sch)
        key("Home", sch)
        shot("1_sema_tr")
        layout("schematic")
        page.click("#pcbSchToPcb")
        page.wait_for_function("() => !!window.__dfPcbEditor.getSchematic()._sync?.report", timeout=10000)
        adds = page.eval_on_selector_all("#pcbSchSyncBody .pcb-sch-change", "els => els.map((e) => [e.classList[1], e.querySelector('b').textContent])")
        check("schematic proposes both parts", adds == [["add", "U1"], ["add", "R1"]], adds)
        page.click("#pcbSchSyncApply")
        page.wait_for_selector("#pcbSchSyncModal", state="hidden", timeout=10000)

        # 3) board: parts moved to their places with the mouse; the ratsnest shows what is still open
        page.click("#pcbSchView_board")
        page.wait_for_timeout(200)
        for refdes, x, y in (("U1", 18, 20), ("R1", 38, 20)):
            now = ed("(() => { const p = d.parts.find((q) => q.refdes === arg); return [p.x, p.y]; })()", refdes)
            click(*now)
            key("m")
            click(x, y)
        key("Escape")
        doc = raw()
        got = {p["refdes"]: (p["x"], p["y"], p["pad_nets"]) for p in doc["parts"]}
        want = {"U1": (18, 20, {"1": "OUT", "2": "GND", "3": "GND", "4": "FB", "5": "VCC"}), "R1": (38, 20, {"1": "FB", "2": "OUT"})}
        check("parts and nets on the board", got == want, got)
        rats = ed("d.ratsnest.map((r) => r.net).sort()")
        check("ratsnest", rats == ["FB", "GND", "OUT"], rats)
        page.click("#pcbEdFitBtn")
        layout("ratsnest")
        shot("2_ratsnest_tr")

        # 4) OUT: pad -> via -> bottom copper -> via -> pad; FB stays on the top layer
        key("x")
        click(*pad("U1", "1"))
        click(pad("U1", "1")[0], 25)
        key("v")
        check("V changes to the bottom layer", ed("v.activeLayer") == "B.Cu", ed("v.activeLayer"))
        click(39, 25)
        key("v")
        check("V changes back to the top layer", ed("v.activeLayer") == "F.Cu", ed("v.activeLayer"))
        click(*pad("R1", "2"))
        check("OUT is finished", not ed("r.isRouting") and ed("d.ratsnest.map((r) => r.net).sort()") == ["FB", "GND"], ed("d.ratsnest.map((r) => r.net)"))
        click(*pad("U1", "4"))
        click(*pad("R1", "1"))
        key("Escape")
        doc = raw()
        layers = {(k["net"], k["layer"]) for k in doc["tracks"]}
        check("two layers", layers == {("OUT", "F.Cu"), ("OUT", "B.Cu"), ("FB", "F.Cu")}, layers)
        vias = [[round(x["x"], 3), round(x["y"], 3), x["net"], x["from"], x["to"]] for x in doc["vias"]]
        check("two vias", len(vias) == 2 and all(x[2:] == ["OUT", "F.Cu", "B.Cu"] for x in vias), vias)
        check("only GND is open", ed("d.ratsnest.map((r) => r.net)") == ["GND"], ed("d.ratsnest.map((r) => r.net)"))
        shot("3_yol_via_tr")

        # 5) GND pour closes the last connection; the finished board passes the full audit
        key("z")
        for corner in ((3, 3), (57, 3), (57, 37), (3, 37)):
            click(*corner)
        key("Enter")
        page.wait_for_selector("#pcbEdZoneForm:not(.hidden)", timeout=5000)
        page.select_option("#pcbEdZoneNet", "GND")
        page.select_option("#pcbEdZoneLayer", "F.Cu")
        layout("zone form")
        page.click("#pcbEdZoneOk")
        filled = "() => (window.__dfPcbEditor.getDoc().zones[0]?.islandCount || 0) >= 1"
        page.wait_for_function(filled, timeout=15000)
        key("Escape")
        check("pour closes the ratsnest", ed("d.ratsnest.length") == 0, ed("d.ratsnest.map((r) => r.net)"))
        res = drc()
        check("finished board has no DRC finding", res["drc"] == [], res)
        # the supply has no second pin on a board of two parts, and the audit has to say so
        check("ERC names the open supply pin", len(res["erc"]) == 1 and res["erc"][0][1] == "ERC-UNCONN-PIN" and "U1.5" in res["erc"][0][2], res["erc"])
        layout("DRC panel")
        page.click("#pcbDrcCloseBtn")
        shot("4_gnd_dolgu_tr")
        clean = raw()
        area = ed("d.zones[0].fillAreaMm2")

        # 6) a VCC track drawn in "free" mode too close to R1.1 (FB): the audit and the export window stop it
        page.select_option("#pcbStGridSel", "0.1")
        key("x")
        for _ in range(3):
            if ed("r.drcMode") != "free":
                page.click("#pcbRtDrcBtn")
        fb = pad("R1", "1")
        click(*pad("U1", "5"))
        click(fb[0], fb[1] + 0.7 + 0.125 + BAD_GAP_MM)
        page.click("#pcbRtFinishBtn")
        for _ in range(3):
            if ed("r.drcMode") != "shove":
                page.click("#pcbRtDrcBtn")
        key("Escape")
        key("Escape")
        key("b")
        page.wait_for_function("(n) => { const d = window.__dfPcbEditor.getDoc(); return d.tracks.length > n && (d.zones[0]?.islandCount || 0) >= 1; }", arg=len(clean["tracks"]), timeout=15000)
        page.wait_for_timeout(300)
        res = drc()
        hit = res["drc"][0] if res["drc"] else {}
        check("the violation is found", [x["code"] for x in res["drc"]] == ["DRC-CLR-TP"] and hit["severity"] == "error", res["drc"])
        check("it is at the pad, with the real distance", hit and math.dist(hit["at"], fb) < 1.5 and abs(hit["actual"] - BAD_GAP_MM) < 1e-6 and hit["required"] > BAD_GAP_MM, hit)
        text = page.locator('#pcbDrcBody [data-drc-row="0"]').inner_text()
        check("it is described in Turkish", "İz–pad boşluğu yetersiz" in text and "VCC ↔ FB" in text and "clearance" not in text, text)
        page.click('#pcbDrcBody [data-drc-goto="0"]')
        layout("DRC finding")
        shot("5_drc_ihlal_tr")
        page.click("#pcbDrcCloseBtn")
        page.click("#pcbEdFitBtn")
        page.click("#pcbEdExportBtn")
        page.wait_for_selector("#pcbEdExportDrcBox.error", timeout=15000)
        off = [page.locator(f"#{b}").is_disabled() for b in ("pcbEdExpZip", "pcbEdExpKicadPcb", "pcbEdExpCpl", "pcbEdExpBom")]
        check("export is locked by the violation", all(off) and "DRC-CLR-TP" in page.locator("#pcbEdExportDrcBox").inner_text(), off)
        layout("locked export")
        page.click("#pcbEdExportClose")

        # 7) repair: click the bad track, select all of it, delete, refill
        bad = next(k for k in raw()["tracks"] if k["net"] == "VCC")
        click(0.5 * (bad["a"][0] + bad["b"][0]), 0.5 * (bad["a"][1] + bad["b"][1]))
        key("u")
        key("Delete")
        check("bad track is gone, the others stay", raw()["tracks"] == clean["tracks"], [k["net"] for k in raw()["tracks"]])
        check("parts stay", raw()["parts"] == clean["parts"], raw()["parts"])
        key("b")
        page.wait_for_function("(a) => Math.abs((window.__dfPcbEditor.getDoc().zones[0]?.fillAreaMm2 || 0) - a) < 1e-3", arg=area, timeout=15000)
        res = drc()
        check("repaired board passes", res["drc"] == [], res["drc"])
        page.click("#pcbDrcCloseBtn")

        # the preview shows the board also when it is opened from the schematic, and gives way to it again
        page.click("#pcbSchView_sch")
        page.click("#pcbEdPreviewBtn")
        page.wait_for_selector("#pcbEdPreview canvas:not(.hidden)", state="visible", timeout=10000)
        box = page.locator("#pcbEdPreview canvas:not(.hidden)").bounding_box()
        check("preview fills the board area", box["width"] > 300 and box["height"] > 200, box)
        page.click("#pcbSchView_sch")
        check("schematic closes the preview", page.locator("#pcbSchCanvas").is_visible() and not page.locator("#pcbEdPreview").is_visible())
        page.click("#pcbSchView_board")
        check("looking does not change the document", raw()["tracks"] == clean["tracks"] and raw()["parts"] == clean["parts"])

        # 8) export through the window, in English
        page.click("#btnLangEn")
        final = raw()
        page.click("#pcbEdExportBtn")
        page.wait_for_selector("#pcbEdExportDrcBox.ok", timeout=15000)
        files = {}
        for button in ("pcbEdExpZip", "pcbEdExpKicadPcb"):
            with page.expect_download(timeout=20000) as dl:
                page.click(f"#{button}")
            path = os.path.join(tmp, dl.value.suggested_filename)
            dl.value.save_as(path)
            files[button] = path
        page.wait_for_function("() => document.getElementById('pcbEdExportStatus').textContent.includes('.kicad_pcb')", timeout=10000)
        layout("export window")
        shot("6_disa_aktar_en")
        page.click("#pcbEdExportClose")
        check("export does not change the document", raw() == final)
        text = check_zip(files["pcbEdExpZip"], final, check)
        with open(files["pcbEdExpKicadPcb"], encoding="utf-8") as fh:
            board = fh.read()
        check("single KiCad file equals the one in the ZIP", board == text["kicad/board.kicad_pcb"])
        check_kicad_pcb(board, final, check)

        # 9) the KiCad file is opened again on an empty board: same copper, nothing open, audit still clean
        asked = []
        for answer in ("dismiss", "accept"):
            page.once("dialog", lambda d: (asked.append(d.message), getattr(d, answer)()))
            page.select_option("#pcbEdExampleSel", "empty")
            page.wait_for_timeout(200)
            if answer == "dismiss":
                check("unsaved board stays unless the user agrees", len(asked) == 1 and raw() == final, asked)
        page.wait_for_function("() => window.__dfPcbEditor.getDoc().parts.length === 0", timeout=15000)
        page.set_input_files("#pcbEdImportInput", files["pcbEdExpKicadPcb"])
        page.wait_for_function("() => window.__dfPcbEditor.getDoc().parts.length === 2", timeout=15000)
        back = raw()
        copper = lambda d: sorted([t["layer"], t["net"], *(round(c, 3) for c in (*t["a"], *t["b"])), t["width"]] for t in d["tracks"])
        check("tracks survive the round trip", copper(back) == copper(final), copper(back))
        check("vias survive the round trip", same_points([[v["x"], v["y"], v["dia"], v["drill"]] for v in back["vias"]], [[v["x"], v["y"], v["dia"], v["drill"]] for v in final["vias"]]), back["vias"])
        place = lambda d: sorted((q["refdes"], round(q["x"], 3), round(q["y"], 3), q["rot"], q["side"], q["value"], sorted(q["pad_nets"].items())) for q in d["parts"])
        check("parts survive the round trip", place(back) == place(final), place(back))
        check("zone survives the round trip", len(back["zones"]) == 1 and back["zones"][0]["net"] == "GND" and same_points(back["zones"][0]["poly"], final["zones"][0]["poly"]), len(back["zones"]))
        if page.locator("#pcbEdIoReportModal").is_visible():
            page.click("#pcbEdIoReportClose")
        key("b")
        page.wait_for_function(filled, timeout=15000)
        res = drc()
        check("board from the KiCad file passes", res["drc"] == [] and ed("d.ratsnest.length") == 0, res["drc"])

        # 10) nothing is cut off or on top of something else, in both languages and three window sizes
        for w, h in ((1366, 768), (1440, 900), (1920, 1080)):
            page.set_viewport_size({"width": w, "height": h})
            for lang in ("Tr", "En"):
                page.click(f"#btnLang{lang}")
                page.wait_for_timeout(250)
                layout(f"{w}x{h} {lang}")
        check("no request left this computer", not outside, outside)
    except Exception as exc:  # a step that cannot go on is a failure, the server still gets closed
        failures.append(f"PE.11 stopped: {exc}")
        if page and shots:
            page.screenshot(path=os.path.join(shots, "PE.11_hata.png"))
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
        failures = run_e2e_step(browser, find_server_binary(REPO, a.server), a.port, a.shots)
        browser.close()
    for f in failures:
        print(f"  [ASSERT] {f}")
    print(f"PLAYWRIGHT_PCB_E2E_RESULT={'FAIL' if failures else 'PASS'}")
    return 1 if failures else 0


if __name__ == "__main__":
    sys.stdout.reconfigure(encoding="utf-8", errors="replace")
    sys.exit(main())
