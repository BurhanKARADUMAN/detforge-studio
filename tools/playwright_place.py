#!/usr/bin/env python3
"""Offline Playwright test: from the component panel to the board (PC.5).

Uses its own `df-server` like `playwright_parts.py` (temporary root, hand-written sample parts,
unusable proxy). A part is downloaded and added, found again in the local library, placed,
rotated, undone, saved and opened again; the BOM must follow the document at every step.
Called by `playwright_smoke.py`; also runs alone: `python tools/playwright_place.py [--shots DIR]`.
"""

import argparse
import json
import os
import shutil
import sys
import tempfile

from playwright_parts import REPO, _start


def run_place_step(browser, server_bin, port, shots=None):
    """Runs the whole flow; returns the list of failures (empty = pass)."""
    failures = []
    tmp = tempfile.mkdtemp(prefix="df_place_ui_")
    root = os.path.join(tmp, "root")
    os.makedirs(root)
    for d in ("examples", "library", "calibration", "validation"):
        shutil.copytree(os.path.join(REPO, d), os.path.join(root, d), ignore=shutil.ignore_patterns("user_parts", "user_projects"))
    proc, port = _start(server_bin, port, root, os.path.join(tmp, "settings", "parts_settings.json"))
    context = None

    def check(name, ok, detail=""):
        if not ok:
            failures.append(f"PC.5 {name}: {detail}")

    try:
        base = f"http://127.0.0.1:{port}"
        context = browser.new_context(viewport={"width": 1366, "height": 768}, accept_downloads=True)
        page = context.new_page()
        outside = []
        page.on("request", lambda r: outside.append(r.url) if r.url.startswith("http") and not r.url.startswith(base) else None)
        page.on("pageerror", lambda e: failures.append(f"PC.5 page error: {e}"))
        page.on("console", lambda m: failures.append(f"PC.5 console: {m.text}") if m.type == "error" else None)
        page.on("response", lambda r: failures.append(f"PC.5 HTTP {r.status} {r.url}") if r.status >= 400 else None)

        def shot(name):
            if shots:
                os.makedirs(shots, exist_ok=True)
                page.screenshot(path=os.path.join(shots, f"PC.5_{name}.png"))

        def ed(expr, arg=None):
            return page.evaluate(
                "(arg) => { const e = window.__dfPcbEditor, d = e.getDoc(), v = e.getView(), t = e.getTools();"
                f" return ({expr}); }}",
                arg,
            )

        def raw():
            return json.loads(ed("JSON.stringify(d.raw)"))

        def at(x, y):
            return ed("(() => { const r = v.canvas.getBoundingClientRect(), s = v.worldToScreen(...arg); return [r.left + s[0], r.top + s[1]]; })()", [x, y])

        def key(k):
            page.locator("#pcbEdCanvas").focus()
            page.keyboard.press(k)

        def search(text, source):
            page.wait_for_selector(f'#dlgPartsSource option[value="{source}"]', state="attached", timeout=5000)
            page.select_option("#dlgPartsSource", source)
            page.fill("#dlgPartsQuery", text)
            page.press("#dlgPartsQuery", "Enter")
            page.wait_for_function("() => !document.getElementById('btnPartsSearch').disabled", timeout=30000)

        def pick(part_id):
            page.click(f'#dlgPartsList .parts-hit[data-id="{part_id}"]')
            page.wait_for_selector("#btnPartsAdd", timeout=15000)

        def add():
            page.click("#btnPartsAdd")
            page.wait_for_selector("#dlgPartsDialog", state="hidden", timeout=15000)

        def drop(x, y):
            page.mouse.move(*at(x - 1, y - 1), steps=2)
            page.mouse.move(*at(x, y), steps=3)
            page.mouse.click(*at(x, y))

        def bom():
            """Rows shown by the panel, which is opened from the toolbar and closed again."""
            page.click("#pcbActParts")
            page.wait_for_selector("#dlgPartsDialog", state="visible", timeout=5000)
            rows = page.eval_on_selector_all(
                "#dlgPartsBom tbody tr", "els => els.filter((e) => e.dataset.key).map((e) => [e.dataset.key, e.cells[0].textContent, e.dataset.refs, e.cells[3].textContent])"
            )
            page.keyboard.press("Escape")
            page.wait_for_selector("#dlgPartsDialog", state="hidden", timeout=5000)
            return rows

        page.goto(f"{base}/?lang=en", wait_until="networkidle", timeout=30000)
        page.click("#btnLangEn")
        page.click("#catBtnAll")
        page.click('.tab[data-tab="pcb"]')
        page.wait_for_function("() => (window.__dfPcbEditor?.getDoc()?.parts?.length || 0) >= 4", timeout=30000)
        page.select_option("#pcbEdExampleSel", "empty")
        page.wait_for_function("() => window.__dfPcbEditor.getDoc().parts.length === 0", timeout=15000)
        empty = raw()
        check("empty document has no BOM", bom() == [], bom())

        # 1) shortcut A, download a part with a consistency problem: nothing without the clear yes
        key("a")
        page.wait_for_selector("#dlgPartsDialog", state="visible", timeout=5000)
        search("syn", "ornek")
        pick("syn-mismatch")
        label = page.locator("#btnPartsAdd").inner_text()
        check("button text", label == "Download and Add to Project", label)
        check("mismatch blocks adding", page.locator("#btnPartsAdd").is_disabled())
        page.check("#chkPartsAccept")
        add()
        check("part is on the pointer", ed("Boolean(t.session?.isNew)") and raw() == empty)
        check("canvas has the focus", page.evaluate("() => document.activeElement?.id") == "pcbEdCanvas")
        drop(15, 12)
        page.keyboard.press("Escape")
        p = raw()["parts"][0]
        check("acceptance is written to the document", p["library"].get("mismatch_accepted") is True, p)
        key("Control+z")
        check("undo removes part, footprint and BOM row", raw() == empty and bom() == [], raw()["parts"])

        # 2) download a good part, but cancel on the pointer: the library keeps it, the document does not
        page.click("#pcbActParts")
        search("syn", "ornek")
        pick("syn-opamp5")
        add()
        page.keyboard.press("Escape")
        check("Esc leaves the document alone", raw() == empty and not ed("Boolean(t.session)"))
        check("part is stored", os.path.isfile(os.path.join(root, "library", "user_parts", "ornek", "syn-opamp5", "footprint.kicad_mod")))

        # 3) find it in the local library, rotate on the pointer, place two
        key("a")
        search("opamp5", "local")
        pick("ornek/syn-opamp5")
        label = page.locator("#btnPartsAdd").inner_text()
        check("button text, local part", label == "Add to Project", label)
        shot("panel")
        add()
        page.mouse.move(*at(20, 20), steps=3)
        page.keyboard.press("r")
        page.wait_for_timeout(80)
        shot("pointer")
        drop(20, 20)
        drop(35, 20)
        page.keyboard.press("Escape")
        two = raw()
        parts = two["parts"]
        got = [(p["refdes"], p["value"], p["mpn"], p["datasheet"], p["rot"], p["footprint_ref"]) for p in parts]
        same = ("SYN-OPAMP5", "SYN-OPAMP5-T", "https://example.org/sentetik.pdf")
        check("part data", got == [("U1", *same, 90, "SYN-5PAD"), ("U2", *same, 0, "SYN-5PAD")], got)
        lib = parts[0]["library"]
        check("part origin", (lib["id"], lib["provider"], lib["manufacturer"]) == ("ornek/syn-opamp5", "ornek", "Sentetik Ornek"), lib)
        check("3D model reference", parts[0].get("model3d") == "library/user_parts/ornek/syn-opamp5/model.obj", parts[0].get("model3d"))
        body = two["footprints"]["SYN-5PAD"]
        # the source has pad 1 at (-1.2, -1) with y pointing down
        pad = body["pads"][0]
        check("footprint body", (len(body["pads"]), pad["num"], pad["x"], pad["y"], pad["roundrect_ratio"]) == (5, "1", -1.2, 1, 0.25), pad)
        check("courtyard and outline", body["courtyard"]["max_x"] == 2.1 and len(body["graphics"]) == 7, body["courtyard"])
        world = ed("d.pads.filter((p) => p.refdes === 'U1' && p.num === '1').map((p) => [p.x, p.y])[0]")
        # rotated by 90 degrees around (20, 20): (-1.2, 1) -> (-1, -1.2)
        check("rotated pad on the board", abs(world[0] - 19) < 1e-6 and abs(world[1] - 18.8) < 1e-6, world)
        want = [["ornek/syn-opamp5", "2", "U1 U2", "SYN-OPAMP5-T"]]
        check("BOM counts both", bom() == want, bom())

        # 4) rotate a placed part; undo and redo are exact and the BOM follows
        ed("(e.selectPartByRefdes('U2'), 0)")
        rot = parts[1]["rot"]
        key("r")
        check("R rotates the placed part", raw()["parts"][1]["rot"] == (rot + 90) % 360, raw()["parts"][1]["rot"])
        key("Control+z")
        check("undo rotation", raw() == two)
        key("Control+z")
        check("undo placement", len(raw()["parts"]) == 1 and bom() == [["ornek/syn-opamp5", "1", "U1", "SYN-OPAMP5-T"]], bom())
        key("Control+y")
        check("redo placement", raw() == two and bom() == want)
        ed("(e.selectPartByRefdes('U1'), 0)")
        link = page.locator("#pcbEdInspBody a").get_attribute("href")
        check("datasheet in the inspector", link == "https://example.org/sentetik.pdf", link)
        page.click("#pcbEdFitBtn")
        page.wait_for_timeout(80)
        shot("board")

        # 5) save, start over, open again: same document, same BOM, and the server accepts it
        with page.expect_download(timeout=10000) as dl:
            key("Control+s")
        saved = os.path.join(tmp, "board.dfpcb.json")
        dl.value.save_as(saved)
        with open(saved, encoding="utf-8") as f:
            check("saved file", json.load(f) == two)
        page.wait_for_function("() => document.getElementById('pcbEdToast').textContent.startsWith('Saved')", timeout=10000)
        toast = page.locator("#pcbEdToast").inner_text()
        check("server accepts the document", toast.startswith("Saved: "), toast)
        page.reload(wait_until="networkidle")
        page.click("#catBtnAll")
        page.click('.tab[data-tab="pcb"]')
        page.wait_for_function("() => (window.__dfPcbEditor?.getDoc()?.parts?.length || 0) >= 4", timeout=30000)
        page.set_input_files("#pcbEdOpenInput", saved)
        page.wait_for_function("() => document.getElementById('pcbEdExampleSel').value === 'file'", timeout=10000)
        check("opened document", raw() == two)
        check("BOM after opening", bom() == want, bom())
        check("the browser's own list is untouched", page.evaluate("() => localStorage.getItem('df_parts_bom')") is None)

        # 6) document BOM in the panel: CSV, both languages, nothing cut off
        for lang in ("Tr", "En"):
            page.click(f"#btnLang{lang}")
            page.click("#pcbActParts")
            if not page.locator("#dlgPartsBom").is_visible():
                page.click(".parts-bom summary")
            cut = page.evaluate(
                """() => { const c = document.querySelector('.parts-card'); const r = c.getBoundingClientRect();
                  const out = [...c.querySelectorAll('.parts-bom-table, .parts-bom-foot, .btn')].filter((e) => e.offsetParent && e.scrollWidth > e.clientWidth + 1).map((e) => e.id || e.className);
                  if (r.right > innerWidth || r.bottom > innerHeight) out.push('card outside window');
                  return out.concat(c.innerText.match(/\\bparts[A-Z]\\w+/g) || []); }"""
            )
            check(f"BOM layout {lang}", not cut, cut)
            shot(f"bom_{lang.lower()}")
            if lang == "En":
                with page.expect_download() as dl:
                    page.click("#btnPartsBomCsv")
                with open(dl.value.path(), encoding="utf-8") as f:
                    lines = f.read().splitlines()
                check("BOM CSV", len(lines) == 2 and lines[1].startswith("2,SYN-OPAMP5,SYN-OPAMP5-T,") and lines[1].endswith(",U1 U2"), lines)
            page.keyboard.press("Escape")
        tools = page.evaluate("() => { const b = document.getElementById('pcbEdLeftbar'); return b.scrollHeight - b.clientHeight; }")
        check("all tools visible at 1366x768", tools <= 0, tools)
        check("no request left the computer", not outside, outside[:3])
    except Exception as exc:  # a step that cannot go on is a failure, the server still gets closed
        failures.append(f"PC.5 stopped: {exc}")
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
        failures = run_place_step(browser, find_server_binary(REPO, a.server), a.port, a.shots)
        browser.close()
    for f in failures:
        print(f"  [ASSERT] {f}")
    print(f"PLAYWRIGHT_PLACE_RESULT={'FAIL' if failures else 'PASS'}")
    return 1 if failures else 0


if __name__ == "__main__":
    sys.exit(main())
