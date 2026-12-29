#!/usr/bin/env python3
"""End-to-end Playwright workflow for the generic TLV3501 fast comparator board (UR.2).

Generic single-supply use of the Texas Instruments TLV3501 (public datasheet SBOS321;
SMA input with 49.9 Ohm termination, 10 kOhm threshold trimmer + bypass, bulk + local supply
decoupling, series output damping, bottom GND copper pour).

Runs in one browser session against an isolated offline `df-server`:
1. Verifies the built-in `tlv3501_comparator` example in TR and EN at 1366x768 and 1920x1080
   (no overflow/clipping, EDA_THEME colors, full DRC/ERC = 0 errors & 0 warnings).
2. Builds the complete TLV3501 fast comparator board from an empty document end-to-end:
   Schematic (10 symbols, NC pin marks, wires, labels, power symbols, annotate, sync to board)
   -> Layout/Placement -> Interactive Routing (`X` + `V` stitching vias) + `B.Cu` GND pour (`Z`)
   -> Full DRC/ERC Audit (0 errors, 0 warnings)
   -> One-click Manufacturing Package ZIP (Gerber X2, PTH/NPTH drills, IPC-D-356, BOM, CPL, summary)
   -> KiCad export (`.kicad_pcb` + `.kicad_sch`) and lossless round-trip check
   -> Optional `kicad-cli` DRC & Gerber cross-check (prints `ÖLÇÜLMEDİ` when absent).

Called by `playwright_smoke.py`; also runs standalone:
    python tools/playwright_ur2.py [--shots DIR]
"""

import argparse
import glob
import json
import os
import re
import shutil
import subprocess
import sys
import tempfile
import zipfile

from playwright_parts import REPO, _start

LAYOUT_BOARD_JS = r"""() => {
  const host = document.getElementById('pcbEditorHost');
  const tab = document.getElementById('tab-pcb').getBoundingClientRect();
  const top = document.querySelector('.pcb-ed-topbar');
  const bar = document.getElementById('pcbEdLeftbar');
  const st = document.getElementById('pcbEdStatusbar').getBoundingClientRect();
  const insp = document.getElementById('pcbEdInspBody');
  const hRect = host.getBoundingClientRect();
  const clipped = [...host.querySelectorAll('.pcb-ed-topbar button, .pcb-ed-topbar select')]
    .filter((el) => el.offsetParent && el.getBoundingClientRect().right > hRect.right + 1)
    .map((el) => el.id || el.className);
  return {
    bg: getComputedStyle(host).backgroundColor,
    height: Math.round(hRect.height),
    statusCut: Math.round(st.bottom - tab.bottom),
    toolsHidden: bar.scrollHeight - bar.clientHeight,
    inspCut: insp.scrollWidth - insp.clientWidth,
    topCut: top.scrollWidth - top.clientWidth,
    clipped,
  };
}"""

LAYOUT_SCH_JS = r"""() => {
  const host = document.getElementById('pcbEditorHost');
  const hRect = host.getBoundingClientRect();
  const out = [];
  const shown = (e) => e.checkVisibility({ opacityProperty: true, visibilityProperty: true });
  for (const e of host.querySelectorAll('#pcbSchMain button, #pcbSchMain label, #pcbEdTopbar button')) {
    if (!shown(e) || e.id === 'pcbSchHud') continue;
    if (e.scrollWidth > e.clientWidth + 1 && getComputedStyle(e).display !== 'inline') {
      out.push(`cut:${e.id || e.className}`);
    }
  }
  for (const e of host.querySelectorAll('#pcbEdTopbar > *, #pcbSchMain .pcb-ed-info *')) {
    if (!shown(e)) continue;
    const r = e.getBoundingClientRect();
    if (r.right > hRect.right + 1 || r.left < hRect.left - 1 || r.bottom > hRect.bottom + 1) {
      out.push(`outside:${e.id || e.className}`);
    }
  }
  for (const bar of host.querySelectorAll('.pcb-ed-leftbar')) {
    if (shown(bar) && bar.scrollHeight > bar.clientHeight + 1) out.push('toolbar_scroll');
  }
  return out;
}"""

# Controls of the DRC drawer header that are cut off at its edges
LAYOUT_DRC_JS = r"""() => {
  const box = document.getElementById('pcbEdDrcDrawer').getBoundingClientRect();
  return [...document.querySelectorAll('.pcb-drc-head *')].filter((e) => {
    const r = e.getBoundingClientRect();
    return r.width && (r.right > box.right + 1 || r.left < box.left - 1 || r.bottom > box.bottom + 1);
  }).map((e) => e.id || e.className || e.tagName);
}"""


def find_kicad_cli() -> str | None:
    found = shutil.which("kicad-cli")
    if found:
        return found
    if os.name == "nt":
        for pattern in (
            r"C:\Program Files\KiCad\*\bin\kicad-cli.exe",
            r"C:\Program Files\KiCad\bin\kicad-cli.exe",
        ):
            matches = sorted(glob.glob(pattern), reverse=True)
            if matches:
                return matches[0]
    return None


def _gerber_bbox_mm(text: str) -> tuple[float, float, float, float] | None:
    """Parse X/Y coordinates from a metric RS-274X Gerber file and return (min_x, min_y, max_x, max_y)."""
    fmt = re.search(r"%FS[LT][AI]X(\d)(\d)Y(\d)(\d)\*%", text)
    if not fmt:
        return None
    x_dec, y_dec = int(fmt.group(2)), int(fmt.group(4))
    scale = 25.4 if "%MOIN*%" in text else 1.0
    xs, ys = [], []
    cx, cy = 0.0, 0.0
    for line in text.splitlines():
        s = line.strip()
        if not s or s.startswith("%") or s.startswith("G04"):
            continue
        mx = re.search(r"X([+-]?\d+)", s)
        my = re.search(r"Y([+-]?\d+)", s)
        if not mx and not my:
            continue
        if mx:
            cx = int(mx.group(1)) / (10**x_dec) * scale
        if my:
            cy = int(my.group(1)) / (10**y_dec) * scale
        if "D01" in s or "D02" in s or "D03" in s:
            xs.append(cx)
            ys.append(cy)
    if not xs:
        return None
    return (min(xs), min(ys), max(xs), max(ys))


def _excellon_holes(text: str) -> list[tuple[float, float, float]]:
    """Return (diameter, x, y) in mm for every hole of a metric Excellon file with decimal points."""
    tools, holes, dia, in_body = {}, [], None, False
    for line in text.splitlines():
        s = line.strip()
        if s == "%":
            in_body = True
        elif not in_body:
            m = re.fullmatch(r"T(\d+)C([\d.]+)", s)
            if m:
                tools[int(m.group(1))] = float(m.group(2))
        elif re.fullmatch(r"T\d+", s):
            dia = tools.get(int(s[1:]))
        elif s.startswith("X"):
            m = re.fullmatch(r"X([-+]?[\d.]+)Y([-+]?[\d.]+)", s)
            if not m or "." not in m.group(1) or "." not in m.group(2) or dia is None:
                raise ValueError(f"unsupported Excellon line: {s!r}")
            holes.append((dia, float(m.group(1)), float(m.group(2))))
    return holes


def _aperture_size(template: str, params: list[float], macros: dict[str, str]) -> tuple[float, float]:
    """Bounding width and height of a circle, rectangle, obround or rounded-rectangle aperture."""
    if template == "C":
        return params[0], params[0]
    if template in ("R", "O"):
        return params[0], params[1]
    if template == "RoundRect":  # KiCad macro: radius, then four corner circle centres
        r, xs, ys = params[0], params[1:9:2], params[2:9:2]
        return 2 * (max(map(abs, xs)) + r), 2 * (max(map(abs, ys)) + r)
    # DetForge macro: the four corner circles "1,1,diameter,x,y" set the outer size
    circles = [[float(v) for v in m.split(",")] for m in re.findall(r"(?m)^1,1,([^*]+)\*", macros.get(template, ""))]
    if not circles:
        raise ValueError(f"unsupported aperture {template!r}")
    return 2 * max(abs(c[1]) + c[0] / 2 for c in circles), 2 * max(abs(c[2]) + c[0] / 2 for c in circles)


def _gerber_copper(text: str, origin: tuple[float, float]) -> dict:
    """Flashes (w, h, x, y), draws (width, x1, y1, x2, y2) and region area of a copper Gerber in mm."""
    if "%MOMM*%" not in text or "%FSLAX46Y46*%" not in text:
        raise ValueError("expected a metric 4.6 Gerber file")
    macros = dict(re.findall(r"%AM(\w+)\*\n(.*?)%", text, re.S))
    sizes = {}
    for code, template, params in re.findall(r"%ADD(\d+)(\w+?)(?:,([^*]*))?\*%", text):
        sizes[int(code)] = _aperture_size(template, [float(v) for v in params.split("X")] if params else [], macros)
    out = {"flashes": [], "draws": [], "region_mm2": 0.0}
    size, x, y, ring, in_region = None, 0.0, 0.0, [], False

    def close_ring():
        area = sum(a[0] * b[1] - b[0] * a[1] for a, b in zip(ring, ring[1:] + ring[:1]))
        out["region_mm2"] += abs(area) / 2

    for line in re.sub(r"%.*?%", "", text, flags=re.S).splitlines():
        s = line.strip()
        if s.startswith(("G02", "G03")):
            raise ValueError("arc draws are not compared")
        if s == "G36*":
            in_region, ring = True, []
        elif s == "G37*":
            close_ring()
            in_region = False
        elif re.fullmatch(r"(?:G54)?D[1-9]\d+\*", s):
            size = sizes[int(re.search(r"D(\d+)", s).group(1))]
        else:
            m = re.fullmatch(r"(?:G01)?(?:X([-+]?\d+))?(?:Y([-+]?\d+))?D0([123])\*", s)
            if not m:
                continue
            nx = int(m.group(1)) / 1e6 - origin[0] if m.group(1) else x
            ny = int(m.group(2)) / 1e6 - origin[1] if m.group(2) else y
            op = m.group(3)
            if in_region:
                if op == "2":
                    close_ring()
                    ring = []
                ring.append((nx, ny))
            elif op == "3":
                out["flashes"].append((*size, nx, ny))
            elif op == "1":
                ends = sorted([(round(x, 4), round(y, 4)), (round(nx, 4), round(ny, 4))])
                out["draws"].append((size[0], *ends[0], *ends[1]))
            x, y = nx, ny
    return out


def _unmatched(a: list[tuple], b: list[tuple], tol: float = 0.002) -> list[tuple]:
    """Items of `a` or `b` without a one-to-one partner whose every value agrees within `tol` mm."""
    rest, missing = list(b), []
    for item in a:
        k = next((k for k, o in enumerate(rest) if all(abs(p - q) <= tol for p, q in zip(item, o))), None)
        if k is None:
            missing.append(item)
        else:
            rest.pop(k)
    return missing + rest


def run_kicad_cli_comparison(kicad_pcb_path: str, detforge_zip_path: str, work_dir: str, check) -> str:
    """If kicad-cli is installed, compare KiCad DRC & Gerber/Drill outputs with DetForge's."""
    cli = find_kicad_cli()
    if not cli:
        msg = "ÖLÇÜLMEDİ: kicad-cli makinede bulunamadı"
        print(f"[UR.2][KICAD-CLI] {msg}")
        return msg

    def run(*args):
        # KiCad writes messages in the system code page, so undecodable bytes are replaced
        return subprocess.run(
            [cli, *args],
            stdin=subprocess.DEVNULL,
            capture_output=True,
            encoding="utf-8",
            errors="replace",
            timeout=300,
        )

    def read(path):
        with open(path, encoding="utf-8", errors="replace") as f:
            return f.read()

    ver_str = run("version").stdout.strip() or "unknown"

    drc_json_path = os.path.join(work_dir, "kicad_drc.json")
    drc_res = run("pcb", "drc", "--format", "json", "--severity-all", "--output", drc_json_path, kicad_pcb_path)
    if not os.path.isfile(drc_json_path):
        check("kicad-cli drc output", False, f"rc={drc_res.returncode} stderr={drc_res.stderr[:300]}")
        return f"kicad-cli ({ver_str}) drc failed"

    kdrc = json.loads(read(drc_json_path))
    k_errors = [v for v in kdrc["violations"] if v.get("severity") == "error"]
    k_warns = [v for v in kdrc["violations"] if v.get("severity") == "warning"]
    k_unconn = kdrc["unconnected_items"]
    check("kicad-cli DRC errors", not k_errors, f"KiCad DRC reported {len(k_errors)} error(s): {k_errors[:5]}")
    check("kicad-cli DRC unconnected", not k_unconn, f"KiCad DRC reported {len(k_unconn)} item(s): {k_unconn[:5]}")

    gbr_dir = os.path.join(work_dir, "kicad_gerbers")
    os.makedirs(gbr_dir, exist_ok=True)
    gbr_out = gbr_dir + os.sep
    g_res = run("pcb", "export", "gerbers", "--output", gbr_out, "--layers", "F.Cu,B.Cu,Edge.Cuts", kicad_pcb_path)
    check("kicad-cli export gerbers", g_res.returncode == 0, g_res.stderr[:300])
    d_res = run("pcb", "export", "drill", "--excellon-separate-th", "--output", gbr_out, kicad_pcb_path)
    check("kicad-cli export drill", d_res.returncode == 0, d_res.stderr[:300])

    stem = os.path.join(gbr_dir, os.path.splitext(os.path.basename(kicad_pcb_path))[0])
    with zipfile.ZipFile(detforge_zip_path, "r") as zf:
        own = {n: zf.read(f"gerber/{n}").decode("utf-8") for n in (
            "F_Cu.gtl", "B_Cu.gbl", "Edge_Cuts.gm1", "drill-PTH.drl", "drill-NPTH.drl")}
    kb, db = _gerber_bbox_mm(read(f"{stem}-Edge_Cuts.gm1")), _gerber_bbox_mm(own["Edge_Cuts.gm1"])
    k_w, k_h, df_w, df_h = kb[2] - kb[0], kb[3] - kb[1], db[2] - db[0], db[3] - db[1]
    check(
        "kicad-cli Edge.Cuts dimensions match DetForge",
        abs(k_w - df_w) < 0.05 and abs(k_h - df_h) < 0.05,
        f"KiCad={k_w:.3f}x{k_h:.3f} mm vs DetForge={df_w:.3f}x{df_h:.3f} mm",
    )

    # The two tools use different page origins, so positions are taken from the board corner
    parts = []
    for kind in ("PTH", "NPTH"):
        k_holes = [(d, x - kb[0], y - kb[1]) for d, x, y in _excellon_holes(read(f"{stem}-{kind}.drl"))]
        df_holes = [(d, x - db[0], y - db[1]) for d, x, y in _excellon_holes(own[f"drill-{kind}.drl"])]
        diff = _unmatched(k_holes, df_holes)
        check(f"kicad-cli {kind} holes match DetForge", not diff, f"unmatched (dia, x, y): {diff[:5]}")
        parts.append(f"{kind.lower()}_holes={len(k_holes)} (DetForge {len(df_holes)}, unmatched {len(diff)})")
    for name in ("F_Cu.gtl", "B_Cu.gbl"):
        k_cu, df_cu = _gerber_copper(read(f"{stem}-{name}"), kb[:2]), _gerber_copper(own[name], db[:2])
        check(f"kicad-cli {name} has pads", bool(k_cu["flashes"]), "no flashes")
        for what in ("flashes", "draws"):
            diff = _unmatched(k_cu[what], df_cu[what])
            check(f"kicad-cli {name} {what} match DetForge", not diff, f"{len(diff)} unmatched: {diff[:4]}")
            parts.append(f"{name} {what}={len(k_cu[what])} (DetForge {len(df_cu[what])}, unmatched {len(diff)})")
        k_area, df_area = k_cu["region_mm2"], df_cu["region_mm2"]
        # Same 0.5 % limit as the package read-back check
        check(
            f"kicad-cli {name} pour area matches DetForge",
            abs(k_area - df_area) <= 0.005 * max(k_area, df_area),
            f"KiCad={k_area:.3f} mm2 vs DetForge={df_area:.3f} mm2",
        )
        parts.append(f"{name} pour={k_area:.3f} mm2 (DetForge {df_area:.3f})")

    summary = (
        f"kicad-cli {ver_str}: drc_errors={len(k_errors)}, drc_warnings={len(k_warns)}, "
        f"unconnected={len(k_unconn)}, edge={k_w:.2f}x{k_h:.2f} mm (DetForge {df_w:.2f}x{df_h:.2f}), " + ", ".join(parts)
    )
    print(f"[UR.2][KICAD-CLI] {summary}")
    if k_warns:
        print(f"[UR.2][KICAD-CLI] warnings: {sorted({v.get('type') for v in k_warns})}")
    return summary


def run_ur2_step(browser, server_bin, port, shots=None):
    """Runs the UR.2 TLV3501 end-to-end flow; returns list of failures (empty = pass)."""
    failures = []
    tmp = tempfile.mkdtemp(prefix="df_ur2_ui_")
    root = os.path.join(tmp, "root")
    os.makedirs(root)
    for d in ("examples", "library", "calibration", "validation"):
        shutil.copytree(
            os.path.join(REPO, d),
            os.path.join(root, d),
            ignore=shutil.ignore_patterns("user_parts", "user_projects"),
        )
    proc, port = _start(server_bin, port, root, os.path.join(tmp, "settings", "parts_settings.json"))
    context = None
    page = None

    def check(name, ok, detail=""):
        if not ok:
            failures.append(f"UR.2 {name}: {detail}")

    try:
        base = f"http://127.0.0.1:{port}"
        context = browser.new_context(viewport={"width": 1440, "height": 900}, accept_downloads=True)
        page = context.new_page()
        page.on("pageerror", lambda e: failures.append(f"UR.2 page error: {e}"))
        page.on("console", lambda m: failures.append(f"UR.2 console: {m.text}") if m.type == "error" else None)
        page.on("response", lambda r: failures.append(f"UR.2 HTTP {r.status} {r.url}") if r.status >= 400 else None)

        def shot(name):
            page.wait_for_timeout(120)
            if shots:
                os.makedirs(shots, exist_ok=True)
                page.screenshot(path=os.path.join(shots, f"UR.2_{name}.png"))

        def ed(expr, arg=None):
            return page.evaluate(
                "(arg) => { const e = window.__dfPcbEditor, d = e.getDoc(), v = e.getView(), t = e.getTools(), r = e.getRouter(), s = e.getSchematic();"
                f" return ({expr}); }}",
                arg,
            )

        def raw():
            return json.loads(ed("JSON.stringify(d.raw)"))

        def board_pt(x, y):
            p = ed(
                "(() => { const b = v.canvas.getBoundingClientRect(), q = v.worldToScreen(...arg);"
                " return [b.left + q[0], b.top + q[1]]; })()",
                [x, y],
            )
            return p[0], p[1]

        def sch_pt(x, y):
            p = ed("s.clientPoint(...arg)", [x, y])
            return p[0], p[1]

        def bkey(k):
            page.locator("#pcbEdCanvas").focus()
            page.keyboard.press(k)

        def skey(k):
            page.locator("#pcbSchCanvas").focus()
            page.keyboard.press(k)

        def sclick(x, y):
            p = sch_pt(x, y)
            page.mouse.move(*p, steps=2)
            page.mouse.click(*p)

        def bclick(x, y):
            p = board_pt(x, y)
            page.mouse.move(*p, steps=2)
            page.mouse.click(*p)

        # Open workbench & PCB tab
        page.goto(f"{base}/?lang=en", wait_until="networkidle", timeout=30000)
        page.click("#btnLangEn")
        page.click("#catBtnAll")
        page.click('.tab[data-tab="pcb"]')
        page.wait_for_function("() => (window.__dfPcbEditor?.getDoc()?.parts?.length || 0) >= 4", timeout=30000)

        # =====================================================================
        # Part 1: Built-in TLV3501 Fast Comparator Example (TR/EN, 1366x768, EDA_THEME, DRC=0)
        # =====================================================================
        page.select_option("#pcbEdExampleSel", "tlv3501_comparator")
        page.wait_for_function(
            "() => window.__dfPcbEditor.getDoc().name === 'TLV3501 Fast Comparator' && window.__dfPcbEditor.getDoc().parts.length === 10",
            timeout=15000,
        )
        check("example airwires == 0", ed("d.ratsnest.length") == 0, ed("d.ratsnest.length"))

        # Open DRC drawer and verify 0 DRC errors, 0 warnings, 0 ERC errors, 0 warnings
        page.click("#pcbEdDrcBtn")
        page.wait_for_selector("#pcbEdDrcDrawer:not(.hidden)", timeout=5000)
        page.click("#pcbDrcRunBtn")
        page.wait_for_function(
            "() => { const p = window.__dfPcbEditor?.getDrcPanel(); return Boolean(p && !p.busy && p.isAuditCurrent()); }",
            timeout=20000,
        )
        ex_aud = ed("e.getDrcPanel().audit.summary")
        check(
            "built-in TLV3501 example audit clean",
            ex_aud["passed"] is True
            and ex_aud["drc_errors"] == 0
            and ex_aud["drc_warnings"] == 0
            and ex_aud["erc_errors"] == 0
            and ex_aud["erc_warnings"] == 0,
            ex_aud,
        )
        page.click("#pcbDrcCloseBtn")
        page.wait_for_selector("#pcbEdDrcDrawer", state="hidden", timeout=5000)

        # Verify TR/EN labels and 1366x768 & 1920x1080 layouts in Board, Schematic, and Split views
        for vw, vh in ((1366, 768), (1920, 1080)):
            page.set_viewport_size({"width": vw, "height": vh})
            for lang_btn, expected_opt in (
                ("#btnLangTr", "Hızlı Karşılaştırıcı (TLV3501)"),
                ("#btnLangEn", "Fast Comparator (TLV3501)"),
            ):
                page.click(lang_btn)
                page.wait_for_timeout(140)
                opt_txt = page.locator('#pcbEdExampleSel option[value="tlv3501_comparator"]').inner_text()
                check(f"example label {lang_btn}", opt_txt == expected_opt, opt_txt)

                page.click("#pcbSchView_board")
                page.evaluate("() => { document.getElementById('tab-pcb').scrollTop = 0; }")
                page.click("#pcbEdFitBtn")
                page.wait_for_timeout(120)
                bchk = page.evaluate(LAYOUT_BOARD_JS)
                check(
                    f"board layout {vw}x{vh} {lang_btn}",
                    bchk["bg"] == "rgb(11, 15, 20)"
                    and bchk["height"] >= 480
                    and bchk["statusCut"] <= 0
                    and bchk["toolsHidden"] <= 0
                    and bchk["inspCut"] <= 1
                    and bchk["topCut"] <= 1
                    and not bchk["clipped"],
                    bchk,
                )
                if vw == 1366 and lang_btn == "#btnLangTr":
                    shot("example_board_tr_1366")

                page.click("#pcbEdDrcBtn")
                page.wait_for_selector("#pcbEdDrcDrawer:not(.hidden)", timeout=5000)
                drc_cut = page.evaluate(LAYOUT_DRC_JS)
                check(f"DRC drawer layout {vw}x{vh} {lang_btn}", not drc_cut, drc_cut)
                if vw == 1366 and lang_btn == "#btnLangTr":
                    shot("example_drc_tr_1366")
                page.click("#pcbDrcCloseBtn")
                page.wait_for_selector("#pcbEdDrcDrawer", state="hidden", timeout=5000)

                page.click("#pcbSchView_sch")
                page.wait_for_timeout(160)
                skey("Home")
                sch_bad = page.evaluate(LAYOUT_SCH_JS)
                check(f"schematic layout {vw}x{vh} {lang_btn}", not sch_bad, sch_bad)
                if vw == 1366 and lang_btn == "#btnLangTr":
                    shot("example_sch_tr_1366")

                if vw == 1366 and lang_btn == "#btnLangEn":
                    page.click("#pcbSchView_split")
                    page.wait_for_timeout(160)
                    split_bad = page.evaluate(LAYOUT_SCH_JS)
                    check("split layout 1366x768 EN", not split_bad, split_bad)
                    shot("example_split_en_1366")

        page.click("#pcbSchView_board")
        page.click("#btnLangEn")
        page.set_viewport_size({"width": 1440, "height": 900})
        page.wait_for_timeout(150)

        # =====================================================================
        # Part 2: Complete End-to-End Flow from Empty Board
        # Schematic -> Placement -> Routing + GND Pour -> DRC=0 -> Fab ZIP -> KiCad
        # =====================================================================
        page.select_option("#pcbEdExampleSel", "empty")
        page.wait_for_function("() => window.__dfPcbEditor.getDoc().parts.length === 0", timeout=15000)

        # --- Stage A: Schematic Capture ---
        page.click("#pcbSchView_sch")
        page.wait_for_selector("#pcbSchCanvas", state="visible", timeout=5000)
        page.wait_for_timeout(120)

        def place_sym(fp_name, prefix, value, x, y):
            before_n = ed("(d.raw.schematic?.symbols || []).length")
            skey("n")
            page.wait_for_selector("#pcbEdLibForm:not(.hidden)", timeout=5000)
            page.fill("#pcbEdLibSearch", fp_name)
            page.click(f'#pcbEdLibList [data-fp="{fp_name}"]')
            page.fill("#pcbEdLibRef", prefix)
            page.fill("#pcbEdLibVal", value)
            page.click("#pcbEdLibOk")
            sclick(x, y)
            page.keyboard.press("Escape")
            after_syms = raw()["schematic"]["symbols"]
            check(f"placed symbol {prefix} ({value})", len(after_syms) == before_n + 1, len(after_syms))
            return after_syms[-1]["id"]

        def sym_pin_xy(sym_id, pin_num):
            return ed(
                """(() => {
                  const sym = d.raw.schematic.symbols.find((q) => q.id === arg[0]);
                  const pin = sym.pins.find((p) => p.num === arg[1]);
                  const r = (((Number(sym.rot) || 0) % 360) + 360) % 360;
                  const trig = { 0: [0, 1], 90: [1, 0], 180: [0, -1], 270: [-1, 0] }[r] || [Math.sin(r * Math.PI / 180), Math.cos(r * Math.PI / 180)];
                  return [sym.x + pin.x * trig[1] + pin.y * trig[0], sym.y - pin.x * trig[0] + pin.y * trig[1]];
                })()""",
                [sym_id, pin_num],
            )

        def put_name(tool_key, pt, text):
            skey(tool_key)
            sclick(pt[0], pt[1])
            page.wait_for_selector("#pcbSchNameForm:not(.hidden)", timeout=5000)
            page.fill("#pcbSchName", text)
            page.keyboard.press("Enter")
            page.wait_for_selector("#pcbSchNameForm", state="hidden", timeout=5000)

        def draw_wire(pt_a, pt_b):
            skey("w")
            sclick(pt_a[0], pt_a[1])
            sclick(pt_b[0], pt_b[1])
            skey("s")

        # Place all 10 generic TLV3501 comparator symbols on clean grid rows
        sym_ids = {
            "RV_TH": place_sym("Trimmer_3Pin_P2.54mm", "RV", "10k", 25.40, 17.78),
            "C_TH": place_sym("R_0603_1608Metric", "C", "100nF", 50.80, 17.78),
            "J_PWR": place_sym("PinHeader_1x02_P2.54mm", "J", "PWR_5V", 81.28, 17.78),
            "J_SMA": place_sym("SMA_EdgeLaunch_50Ohm", "J", "SMA_IN", 25.40, 38.10),
            "U_CMP": place_sym("SOIC-8_3.9x4.9mm_P1.27mm", "U", "TLV3501", 55.88, 38.10),
            "R_OUT": place_sym("R_0603_1608Metric", "R", "49.9R", 81.28, 39.37),
            "J_OUT": place_sym("PinHeader_1x02_P2.54mm", "J", "OUT", 101.60, 39.37),
            "R_IN": place_sym("R_0603_1608Metric", "R", "49.9R", 25.40, 58.42),
            "C_BULK": place_sym("R_0805_2012Metric", "C", "10uF", 55.88, 58.42),
            "C_LOC": place_sym("R_0603_1608Metric", "C", "100nF", 86.36, 58.42),
        }
        skey("Home")
        page.wait_for_timeout(100)

        # Mark U? pins 1 and 5 as NC (no_connect per TLV3501 SOIC-8 datasheet) via inspector
        sclick(55.88, 38.10)
        page.wait_for_selector('#pcbSchInspBody [data-pin-num="1"]', timeout=5000)
        page.click('#pcbSchInspBody [data-pin-num="1"]')
        page.click('#pcbSchInspBody [data-pin-num="5"]')

        # Draw orthogonal wires along the output path (U_CMP.6 -> R_OUT.1, R_OUT.2 -> J_OUT.1)
        u6, ro1 = sym_pin_xy(sym_ids["U_CMP"], "6"), sym_pin_xy(sym_ids["R_OUT"], "1")
        ro2, jo1 = sym_pin_xy(sym_ids["R_OUT"], "2"), sym_pin_xy(sym_ids["J_OUT"], "1")
        draw_wire(u6, ro1)
        draw_wire(ro2, jo1)

        # Attach signal net labels
        put_name("l", sym_pin_xy(sym_ids["J_SMA"], "SIG"), "SIG_IN")
        put_name("l", sym_pin_xy(sym_ids["R_IN"], "1"), "SIG_IN")
        put_name("l", sym_pin_xy(sym_ids["U_CMP"], "3"), "SIG_IN")

        put_name("l", sym_pin_xy(sym_ids["RV_TH"], "2"), "V_TH")
        put_name("l", sym_pin_xy(sym_ids["C_TH"], "1"), "V_TH")
        put_name("l", sym_pin_xy(sym_ids["U_CMP"], "2"), "V_TH")

        put_name("l", [(u6[0] + ro1[0]) / 2.0, u6[1]], "COMP_OUT")
        put_name("l", [(ro2[0] + jo1[0]) / 2.0, ro2[1]], "OUT_CONN")

        # Attach power symbols (+5V supply & GND)
        for key_name, pin_num in (
            ("J_PWR", "1"),
            ("C_BULK", "1"),
            ("C_LOC", "1"),
            ("RV_TH", "1"),
            ("U_CMP", "7"),
        ):
            put_name("p", sym_pin_xy(sym_ids[key_name], pin_num), "VCC_5V")

        for key_name, pin_num in (
            ("J_SMA", "GND"),
            ("R_IN", "2"),
            ("U_CMP", "4"),
            ("U_CMP", "8"),
            ("RV_TH", "3"),
            ("C_TH", "2"),
            ("C_BULK", "2"),
            ("C_LOC", "2"),
            ("J_PWR", "2"),
            ("J_OUT", "2"),
        ):
            put_name("p", sym_pin_xy(sym_ids[key_name], pin_num), "GND")

        # Annotate schematic symbols
        page.click("#pcbSchAnnotate")
        page.wait_for_function(
            "() => window.__dfPcbEditor.getDoc().raw.schematic.symbols.every((s) => !s.refdes.includes('?'))",
            timeout=10000,
        )

        # Verify browser and Rust server resolve identical nets on the drawn schematic
        sch_agree = page.evaluate(
            """async () => {
              const doc = window.__dfPcbEditor.getDoc().raw;
              const r = await fetch('/api/pcb-doc/convert', {
                method: 'POST', headers: { 'Content-Type': 'application/json' },
                body: JSON.stringify({ mode: 'sch_prepare', doc }),
              });
              const j = await r.json();
              const pick = (s) => JSON.stringify(s.symbols.map((x) => [x.refdes, x.pins.map((p) => p.net || '')]));
              return [j.redrawn, pick(j.schematic) === pick(doc.schematic)];
            }"""
        )
        check("schematic nets agree between browser and server", sch_agree == [False, True], sch_agree)
        shot("e2e_schematic")

        # Update Board from Schematic (approve all 10 additions)
        page.click("#pcbSchToPcb")
        page.wait_for_function("() => !!window.__dfPcbEditor.getSchematic()._sync?.report", timeout=10000)
        add_count = page.locator("#pcbSchSyncBody .pcb-sch-change.add").count()
        check("update board proposes 10 parts", add_count == 10, add_count)
        page.click("#pcbSchSyncApply")
        page.wait_for_selector("#pcbSchSyncModal", state="hidden", timeout=10000)
        check("board now has 10 parts", ed("d.parts.length") == 10, ed("d.parts.length"))

        # --- Stage B: Board Placement (60 x 40 mm board) ---
        page.click("#pcbSchView_board")
        page.wait_for_selector("#pcbEdCanvas", state="visible", timeout=5000)
        page.wait_for_timeout(120)
        check("unrouted board has airwires", ed("d.ratsnest.length") >= 10, ed("d.ratsnest.length"))

        # Resolve each annotated refdes via its schematic link `sch_id`
        ref_by_role = {}
        for p in raw()["parts"]:
            for role, sid in sym_ids.items():
                if p.get("sch_id") == sid:
                    ref_by_role[role] = p["refdes"]
        check("all 10 parts linked to schematic", len(ref_by_role) == 10, ref_by_role)

        # Clean DRC-verified placement shifted (+5, +5) inside the 60 x 40 mm board
        placements = {
            "J_SMA": (9.50, 20.00, 180),
            "R_IN": (17.00, 18.54, 270),
            "U_CMP": (30.00, 20.00, 0),
            "RV_TH": (20.00, 28.00, 0),
            "C_TH": (22.00, 23.00, 90),
            "C_BULK": (38.00, 28.00, 180),
            "C_LOC": (38.00, 23.00, 90),
            "R_OUT": (39.00, 17.50, 0),
            "J_PWR": (46.00, 28.00, 0),
            "J_OUT": (47.00, 17.50, 90),
        }
        for role, (px, py, prot) in placements.items():
            refdes = ref_by_role[role]
            ed("(e.selectPartByRefdes(arg), 0)", refdes)
            page.locator("#pcbInsp_x").fill(str(px))
            page.locator("#pcbInsp_x").dispatch_event("change")
            page.locator("#pcbInsp_y").fill(str(py))
            page.locator("#pcbInsp_y").dispatch_event("change")
            if prot:
                page.locator("#pcbInsp_rot").fill(str(prot))
                page.locator("#pcbInsp_rot").dispatch_event("change")
            placed = ed("(() => { const p = d.parts.find((q) => q.refdes === arg); return [p.x, p.y, p.rot]; })()", refdes)
            check(
                f"placed {refdes} ({role})",
                abs(placed[0] - px) < 1e-3 and abs(placed[1] - py) < 1e-3 and abs((placed[2] % 360) - (prot % 360)) < 1e-3,
                f"got={placed} want={[px, py, prot]}",
            )

        page.click("#pcbEdFitBtn")
        page.wait_for_timeout(120)
        shot("e2e_placed")

        # --- Stage C: Interactive Routing (`X` + `V` vias) & `B.Cu` GND Copper Pour (`Z`) ---
        # Use fine 0.25 mm grid so waypoints hit exact coordinates cleanly
        page.select_option("#pcbStGridSel", "0.25")
        ed("v.setActiveLayer('F.Cu')")

        def pad_xy(role, pin_num):
            refdes = ref_by_role[role]
            return ed(
                "(() => { const p = d.pads.find((q) => q.refdes === arg[0] && q.num === arg[1]); return [p.x, p.y]; })()",
                [refdes, pin_num],
            )

        def route_path(start_pt, end_pt, waypoints=()):
            ed("v.setActiveLayer('F.Cu')")
            if ed("v.tool") != "route":
                bkey("x")
            bclick(*start_pt)
            for wx, wy in waypoints:
                bclick(wx, wy)
            bclick(*end_pt)
            if ed("r.isRouting"):
                bkey("Enter")
            check(f"route committed {start_pt}->{end_pt}", not ed("r.isRouting"), "still routing")

        def route_gnd_via(start_pt, via_pt, waypoints=()):
            ed("v.setActiveLayer('F.Cu')")
            if ed("v.tool") != "route":
                bkey("x")
            bclick(*start_pt)
            for wx, wy in waypoints:
                bclick(wx, wy)
            page.mouse.move(*board_pt(*via_pt), steps=3)
            bkey("v")
            check(f"via placed at {via_pt}", ed("v.activeLayer") == "B.Cu", ed("v.activeLayer"))
            bkey("Enter")
            check(f"via trace committed {via_pt}", not ed("r.isRouting"), "still routing")

        # 1. SIG_IN: J_SMA.SIG -> R_IN.1 -> U_CMP.3
        route_path(pad_xy("J_SMA", "SIG"), pad_xy("R_IN", "1"))
        route_path(pad_xy("R_IN", "1"), pad_xy("U_CMP", "3"))

        # 2. V_TH: RV_TH.2 -> C_TH.1 -> U_CMP.2 (waypoint clears U_CMP pin 1 NC pad)
        route_path(pad_xy("RV_TH", "2"), pad_xy("C_TH", "1"), waypoints=[(20.0, 22.25)])
        route_path(pad_xy("C_TH", "1"), pad_xy("U_CMP", "2"), waypoints=[(23.5, 20.75)])

        # 3. COMP_OUT: U_CMP.6 -> R_OUT.1
        route_path(pad_xy("U_CMP", "6"), pad_xy("R_OUT", "1"))

        # 4. OUT_CONN: R_OUT.2 -> J_OUT.1
        route_path(pad_xy("R_OUT", "2"), pad_xy("J_OUT", "1"), waypoints=[(43.0, 17.5)])

        # 5. VCC_5V: U_CMP.7 -> C_LOC.1 -> J_PWR.1, C_BULK.1 -> trunk, RV_TH.1 -> top rail -> trunk
        route_path(pad_xy("U_CMP", "7"), pad_xy("C_LOC", "1"), waypoints=[(36.5, 20.75)])
        route_path(pad_xy("C_LOC", "1"), pad_xy("J_PWR", "1"), waypoints=[(41.5, 22.25), (41.5, 28.0)])
        route_path(pad_xy("C_BULK", "1"), (41.5, 28.0))
        route_path(pad_xy("RV_TH", "1"), (41.5, 28.0), waypoints=[(17.5, 31.5), (41.5, 31.5)])

        # 6. Short GND SMD traces + stitching vias to B.Cu ground plane
        route_gnd_via(pad_xy("J_SMA", "GND"), (7.5, 16.5))
        route_gnd_via(pad_xy("R_IN", "2"), (17.0, 15.5))
        route_gnd_via(pad_xy("U_CMP", "4"), (25.0, 16.0), waypoints=[(25.0, 18.0)])
        route_gnd_via(pad_xy("U_CMP", "8"), (34.75, 24.25), waypoints=[(34.75, 22.0)])
        route_gnd_via(pad_xy("C_TH", "2"), (24.5, 23.75))
        route_path(pad_xy("C_LOC", "2"), pad_xy("C_BULK", "2"), waypoints=[(37.0, 25.0)])
        route_gnd_via(pad_xy("C_BULK", "2"), (35.0, 28.0))

        bkey("Escape")
        check("routed vias >= 6", ed("d.raw.vias.length") >= 6, ed("d.raw.vias.length"))

        # 7. Draw B.Cu GND Copper Pour Zone (`Z`) and fill via Rust engine
        ed("v.setActiveLayer('B.Cu')")
        bkey("z")
        for zx, zy in ((2.0, 2.0), (58.0, 2.0), (58.0, 38.0), (2.0, 38.0)):
            bclick(zx, zy)
        bkey("Enter")
        page.wait_for_selector("#pcbEdZoneForm:not(.hidden)", timeout=5000)
        page.select_option("#pcbEdZoneNet", "GND")
        page.select_option("#pcbEdZoneLayer", "B.Cu")
        page.fill("#pcbEdZoneClr", "0.30")
        page.fill("#pcbEdZoneMw", "0.25")
        page.fill("#pcbEdZoneGap", "0.25")
        page.fill("#pcbEdZoneSpoke", "0.35")
        page.click("#pcbEdZoneOk")
        page.wait_for_function(
            "() => (window.__dfPcbEditor.getDoc().raw.zones?.[0]?.fill?.length || 0) >= 1",
            timeout=20000,
        )
        bkey("Escape")

        check("all nets routed (0 airwires)", ed("d.ratsnest.length") == 0, ed("d.ratsnest"))
        shot("e2e_routed")

        # --- Stage D: Full DRC + ERC Zero-Error Audit ---
        page.click("#pcbEdDrcBtn")
        page.wait_for_selector("#pcbEdDrcDrawer:not(.hidden)", timeout=5000)
        page.click("#pcbDrcRunBtn")
        page.wait_for_function(
            "() => { const p = window.__dfPcbEditor?.getDrcPanel(); return Boolean(p && !p.busy && p.isAuditCurrent()); }",
            timeout=20000,
        )
        aud = ed("e.getDrcPanel().audit")
        aud_sum = aud["summary"]
        check(
            "end-to-end DRC zero errors & zero warnings",
            aud_sum["drc_errors"] == 0 and aud_sum["drc_warnings"] == 0,
            {"summary": aud_sum, "drc": aud["drc"].get("violations", [])[:8]},
        )
        check(
            "end-to-end ERC zero errors & zero warnings",
            aud_sum["erc_errors"] == 0 and aud_sum["erc_warnings"] == 0,
            {"summary": aud_sum, "erc": aud["erc"].get("violations", [])[:8]},
        )
        shot("e2e_drc_clean")
        page.click("#pcbDrcCloseBtn")
        page.wait_for_selector("#pcbEdDrcDrawer", state="hidden", timeout=5000)

        # --- Stage E: One-Click Manufacturing Package ZIP ---
        with page.expect_download(timeout=20000) as dl_zip_info:
            page.click("#pcbEdFabZipBtn")
        fab_zip_path = os.path.join(tmp, "tlv3501_e2e_fab_package.zip")
        dl_zip_info.value.save_as(fab_zip_path)

        with zipfile.ZipFile(fab_zip_path, "r") as zf:
            znames = set(zf.namelist())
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
                "netlist/ipc356.ipc",
                "assembly/BOM.csv",
                "assembly/CPL.csv",
                "SUMMARY.md",
                "drc_report.json",
                "MANIFEST_SHA256.txt",
                "kicad/board.kicad_pcb",
                "kicad/schematic.kicad_sch",
                "kicad/symbols.kicad_sym",
            ):
                check(f"fab ZIP contains {need}", need in znames, sorted(znames))
            fcu_txt = zf.read("gerber/F_Cu.gtl").decode("utf-8", errors="replace")
            ipc_txt = zf.read("netlist/ipc356.ipc").decode("utf-8", errors="replace")
            bom_txt = zf.read("assembly/BOM.csv").decode("utf-8", errors="replace")
            cpl_txt = zf.read("assembly/CPL.csv").decode("utf-8", errors="replace")
            sum_txt = zf.read("SUMMARY.md").decode("utf-8", errors="replace")
            drc_rep = json.loads(zf.read("drc_report.json").decode("utf-8"))
        check("Gerber X2 attributes on F_Cu", "%TF.FileFunction,Copper,L1,Top*%" in fcu_txt and "%TA.AperFunction," in fcu_txt)
        check("SUMMARY.md read-back PASS", "Read-back check / Geri okuma denetimi:** PASS" in sum_txt, sum_txt[:240])
        check("drc_report.json passed with 0 errors", drc_rep["summary"]["passed"] is True and drc_rep["summary"]["error_count"] == 0, drc_rep["summary"])
        check("BOM includes TLV3501", "TLV3501" in bom_txt, bom_txt)
        check("CPL has 10 parts", len(cpl_txt.strip().splitlines()) == 11, cpl_txt)
        for net_name in ("GND", "VCC_5V", "SIG_IN", "V_TH", "COMP_OUT", "OUT_CONN"):
            check(f"IPC-D-356 includes {net_name}", net_name in ipc_txt, net_name)

        # --- Stage F: KiCad Export (.kicad_pcb & .kicad_sch) + Round-Trip Import ---
        page.click("#pcbEdExportBtn")
        page.wait_for_selector("#pcbEdExportModal:not(.hidden)", timeout=10000)
        page.wait_for_function(
            "() => document.getElementById('pcbEdExportDrcBox')?.classList.contains('ok')",
            timeout=20000,
        )
        with page.expect_download(timeout=20000) as dl_kpcb_info:
            page.click("#pcbEdExpKicadPcb")
        kpcb_path = os.path.join(tmp, "tlv3501_e2e.kicad_pcb")
        dl_kpcb_info.value.save_as(kpcb_path)
        with open(kpcb_path, encoding="utf-8") as kf:
            kpcb_txt = kf.read()
        check(".kicad_pcb header", kpcb_txt.startswith("(kicad_pcb "), kpcb_txt[:80])

        with page.expect_download(timeout=20000) as dl_ksch_info:
            page.click("#pcbEdExpKicadSch")
        ksch_path = os.path.join(tmp, "tlv3501_e2e.kicad_sch")
        dl_ksch_info.value.save_as(ksch_path)
        with open(ksch_path, encoding="utf-8") as kf:
            ksch_txt = kf.read()
        check(".kicad_sch header", ksch_txt.startswith("(kicad_sch "), ksch_txt[:80])

        page.click("#pcbEdExportClose")
        page.wait_for_selector("#pcbEdExportModal", state="hidden", timeout=5000)

        # Round-trip import check via server API (0 unsupported items, all parts/zones kept)
        rt = page.evaluate(
            """async (content) => {
              const r = await fetch('/api/pcb-io/import', {
                method: 'POST', headers: { 'Content-Type': 'application/json' },
                body: JSON.stringify({ format: 'kicad_pcb', filename: 'tlv3501_e2e.kicad_pcb', content }),
              });
              const j = await r.json();
              return { ok: r.ok, unsup: j.unsupported?.length ?? -1, parts: j.summary?.parts, zones: j.summary?.zones };
            }""",
            kpcb_txt,
        )
        check("KiCad PCB round-trip import", rt == {"ok": True, "unsup": 0, "parts": 10, "zones": 1}, rt)

        # --- Stage G: Optional kicad-cli DRC & Gerber cross-check (or ÖLÇÜLMEDİ) ---
        run_kicad_cli_comparison(kpcb_path, fab_zip_path, tmp, check)

    except Exception as exc:
        failures.append(f"UR.2 stopped: {exc}")
        if page and shots:
            try:
                os.makedirs(shots, exist_ok=True)
                page.screenshot(path=os.path.join(shots, "UR.2_hata.png"))
            except Exception as shot_exc:
                failures.append(f"UR.2 failure screenshot error: {shot_exc}")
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
    ap.add_argument("--port", type=int, default=8811)
    ap.add_argument("--shots", help="folder for screenshots")
    a = ap.parse_args()
    with sync_playwright() as p:
        browser = launch_browser(p)
        failures = run_ur2_step(browser, find_server_binary(REPO, a.server), a.port, a.shots)
        browser.close()
    for f in failures:
        print(f"  [ASSERT] {f}")
    print(f"PLAYWRIGHT_UR2_RESULT={'FAIL' if failures else 'PASS'}")
    return 1 if failures else 0


if __name__ == "__main__":
    sys.stdout.reconfigure(encoding="utf-8", errors="replace")
    sys.exit(main())
