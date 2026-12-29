#!/usr/bin/env python3
"""Offline Playwright test of the schematic editor and the schematic <-> board update (PE.7).

Uses its own `df-server` (temporary root, no network). An RC circuit is drawn with mouse and keyboard
on an empty document, numbered, sent to the board with an approved difference list, changed on both
sides and brought back into agreement. The nets the browser shows are compared with the server.
Called by `playwright_smoke.py`; also runs alone: `python tools/playwright_sch.py [--shots DIR]`.
"""

import argparse
import json
import os
import shutil
import sys
import tempfile

from playwright_parts import REPO, _start

R0603 = "R_0603_1608Metric"
LAYOUT_JS = r"""() => {
  const root = document.getElementById('pcbEditorHost');
  const out = [];
  const shown = (e) => e.checkVisibility({ opacityProperty: true, visibilityProperty: true });
  for (const e of root.querySelectorAll('#pcbSchMain button, #pcbSchMain label, #pcbSchMain strong, #pcbSchMain span, #pcbEdTopbar button, .pcb-sch-note')) {
    if (!shown(e) || e.id === 'pcbSchHud') continue;
    if (e.scrollWidth > e.clientWidth + 1 && getComputedStyle(e).display !== 'inline') out.push(`cut: ${e.id || e.className} ${e.textContent.trim().slice(0, 30)}`);
  }
  const host = root.getBoundingClientRect();
  for (const e of root.querySelectorAll('#pcbEdTopbar > *, #pcbSchMain .pcb-ed-info *, .pcb-ed-help-card')) {
    if (!shown(e)) continue;
    const r = e.getBoundingClientRect();
    if (r.right > host.right + 1 || r.left < host.left - 1 || r.bottom > host.bottom + 1) out.push(`outside: ${e.id || e.className}`);
  }
  const box = (e) => e.getBoundingClientRect();
  const insp = document.getElementById('pcbSchInspBody');
  if (shown(insp) && insp.scrollHeight > insp.clientHeight + 1 && box(insp).bottom < box(insp.closest('.pcb-ed-right')).bottom - 2) out.push('properties cut above free space');
  const inputs = [...insp.querySelectorAll('.pcb-ed-insp-in')].filter(shown);
  if (new Set(inputs.map((e) => Math.round(box(e).left))).size > 1) out.push('property fields are not aligned');
  const zoom = ['pcbEdZoomOutBtn', 'pcbEdZoomInBtn', 'pcbEdFitBtn', 'pcbEdHelpBtn'].map((id) => box(document.getElementById(id)));
  if (zoom.some((r, i) => i && r.top === zoom[i - 1].top && r.left - zoom[i - 1].right > 20)) out.push('zoom buttons are scattered');
  for (const bar of root.querySelectorAll('.pcb-ed-leftbar')) {
    if (shown(bar) && bar.scrollHeight > bar.clientHeight + 1) out.push('toolbar needs scrolling');
  }
  return out.concat(root.innerText.match(/\bsch[A-Z]\w+/g) || []);
}"""


def run_sch_step(browser, server_bin, port, shots=None):
    """Runs the whole flow; returns the list of failures (empty = pass)."""
    failures = []
    tmp = tempfile.mkdtemp(prefix="df_sch_ui_")
    root = os.path.join(tmp, "root")
    os.makedirs(root)
    for d in ("examples", "library", "calibration", "validation"):
        shutil.copytree(os.path.join(REPO, d), os.path.join(root, d), ignore=shutil.ignore_patterns("user_parts", "user_projects"))
    proc, port = _start(server_bin, port, root, os.path.join(tmp, "settings", "parts_settings.json"))
    context = None

    def check(name, ok, detail=""):
        if not ok:
            failures.append(f"PE.7 {name}: {detail}")

    try:
        base = f"http://127.0.0.1:{port}"
        context = browser.new_context(viewport={"width": 1920, "height": 1080}, accept_downloads=True)
        page = context.new_page()
        page.on("pageerror", lambda e: failures.append(f"PE.7 page error: {e}"))
        page.on("console", lambda m: failures.append(f"PE.7 console: {m.text}") if m.type == "error" else None)
        page.on("response", lambda r: failures.append(f"PE.7 HTTP {r.status} {r.url}") if r.status >= 400 else None)

        def shot(name):
            page.wait_for_timeout(120)
            if shots:
                os.makedirs(shots, exist_ok=True)
                page.screenshot(path=os.path.join(shots, f"PE.7_{name}.png"))

        def ed(expr, arg=None):
            return page.evaluate(
                "(arg) => { const e = window.__dfPcbEditor, d = e.getDoc(), v = e.getView(), s = e.getSchematic();"
                f" return ({expr}); }}",
                arg,
            )

        def raw():
            return json.loads(ed("JSON.stringify(d.raw)"))

        def sch():
            return raw()["schematic"]

        def key(k):
            page.locator("#pcbSchCanvas").focus()
            page.keyboard.press(k)

        def click(x, y, **kw):
            p = ed("s.clientPoint(...arg)", [x, y])
            page.mouse.move(*p, steps=2)
            page.mouse.click(*p, **kw)

        def layout(name):
            bad = page.evaluate(LAYOUT_JS)
            check(f"layout {name}", not bad, bad)

        def example(kind):
            page.select_option("#pcbEdExampleSel", kind)
            page.wait_for_function("(n) => window.__dfPcbEditor.getDoc().name.startsWith(n)", arg="Empty" if kind == "empty" else "", timeout=15000)

        def place(prefix, value, points):
            key("n")
            page.wait_for_selector("#pcbEdLibForm:not(.hidden)", timeout=5000)
            page.click(f'#pcbEdLibList [data-fp="{R0603}"]')
            page.fill("#pcbEdLibRef", prefix)
            page.fill("#pcbEdLibVal", value)
            page.click("#pcbEdLibOk")
            for x, y in points:
                click(x, y)
            page.keyboard.press("Escape")

        def name(tool, x, y, text):
            key(tool)
            click(x, y)
            page.fill("#pcbSchName", text)
            page.keyboard.press("Enter")

        def wire(*points):
            key("w")
            for x, y in points:
                click(x, y)
            key("s")

        def sync(direction):
            page.click(f"#pcbSchTo{direction}")
            page.wait_for_function("() => !!window.__dfPcbEditor.getSchematic()._sync?.report", timeout=10000)
            return page.eval_on_selector_all(
                "#pcbSchSyncBody .pcb-sch-change",
                "els => els.map((e) => [e.classList[1], e.querySelector('b').textContent, e.querySelector('span').textContent, e.querySelector('input').checked])",
            )

        def apply():
            page.click("#pcbSchSyncApply")
            page.wait_for_selector("#pcbSchSyncModal", state="hidden", timeout=10000)

        def nets():
            """Pin nets by designator, from the document."""
            return {s["refdes"]: [p.get("net", "") for p in s["pins"]] for s in sch()["symbols"]}

        def server_agrees(what):
            """The server resolves the drawing itself: same names as the browser wrote."""
            got = page.evaluate(
                """async () => { const e = window.__dfPcbEditor.getDoc().raw;
                  const r = await fetch('/api/pcb-doc/convert', { method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify({ mode: 'sch_prepare', doc: e }) });
                  const j = await r.json(); const pick = (s) => JSON.stringify([s.symbols.map((x) => x.pins.map((p) => p.net || '')), s.wires.map((w) => w.net || '')]);
                  return [j.redrawn, pick(j.schematic), pick(e.schematic)]; }"""
            )
            check(f"browser and server see the same nets ({what})", got[0] is False and got[1] == got[2], got)

        page.goto(f"{base}/?lang=en", wait_until="networkidle", timeout=30000)
        page.click("#btnLangEn")
        page.click("#catBtnAll")
        page.click('.tab[data-tab="pcb"]')
        page.wait_for_function("() => (window.__dfPcbEditor?.getDoc()?.parts?.length || 0) >= 4", timeout=30000)
        example("empty")
        empty = raw()

        # 1) draw an RC filter by hand: R? and C? side by side, a power symbol on a branch
        page.click("#pcbSchView_sch")
        check("empty sheet says so", page.locator("#pcbSchEmpty").is_visible())
        check("board is hidden", not page.locator("#pcbEdCanvas").is_visible())
        place("R", "1k", [(25.4, 25.4)])
        place("C", "100n", [(50.8, 25.4)])
        got = [(s["refdes"], s["x"], s["y"], s["footprint_ref"], [p["num"] for p in s["pins"]]) for s in sch()["symbols"]]
        check("symbols", got == [("R?", 25.4, 25.4, R0603, ["1", "2"]), ("C?", 50.8, 25.4, R0603, ["1", "2"])], got)
        # R pin 2 is at x = 30.48, C pin 1 at x = 45.72
        wire((30.48, 25.4), (45.72, 25.4))
        name("l", 20.32, 25.4, "IN")
        name("p", 55.88, 25.4, "GND")
        name("l", 38.1, 25.4, "OUT")
        check("nets of the drawing", nets() == {"R?": ["IN", "OUT"], "C?": ["OUT", "GND"]}, nets())
        check("power symbol", [x.get("power") for x in sch()["labels"]] == [None, "gnd", None], sch()["labels"])
        server_agrees("drawing")

        # 2) not numbered yet: the list refuses; after numbering it proposes two parts
        check("no list before numbering", sync("Pcb") == [] and "R?, C?" in page.locator("#pcbSchSyncBody").inner_text())
        page.keyboard.press("Escape")
        page.click("#pcbSchAnnotate")
        page.wait_for_function("() => window.__dfPcbEditor.getDoc().raw.schematic.symbols.every((s) => !s.refdes.includes('?'))", timeout=10000)
        check("numbers", list(nets()) == ["R1", "C1"], nets())
        drawn = raw()
        rows = sync("Pcb")
        check("two parts to add", rows == [["add", "R1", R0603, True], ["add", "C1", R0603, True]], rows)
        layout("difference list")
        shot("fark_listesi_en")
        check("nothing changes before approval", raw() == drawn)
        page.uncheck("#pcbSchSyncBody .pcb-sch-change:nth-child(2) input")
        apply()
        check("only the ticked part is added", [p["refdes"] for p in raw()["parts"]] == ["R1"], raw()["parts"])
        rows = sync("Pcb")
        check("the other one is still listed", rows == [["add", "C1", R0603, True]], rows)
        apply()
        board = raw()
        got = {p["refdes"]: (p["value"], p["pad_nets"]) for p in board["parts"]}
        check("parts on the board", got == {"R1": ("1k", {"1": "IN", "2": "OUT"}), "C1": ("100n", {"1": "OUT", "2": "GND"})}, got)
        check("nets on the board", sorted(n["name"] for n in board["nets"]) == ["GND", "IN", "OUT"], board["nets"])
        check("airwire from the schematic", ed("d.ratsnest.map((r) => r.net)") == ["OUT"], ed("d.ratsnest.map((r) => r.net)"))
        check("in agreement", sync("Pcb") == [] and "nothing to change" in page.locator("#pcbSchSyncBody").inner_text())
        page.keyboard.press("Escape")
        key("Control+z")
        key("Control+z")
        check("undo takes the parts back exactly", raw() == drawn)
        key("Control+y")
        key("Control+y")
        check("redo", raw() == board)

        # 3) both views: cross highlighting in both directions
        page.click("#pcbSchView_split")
        page.wait_for_timeout(200)
        check("both canvases are visible", page.locator("#pcbSchCanvas").is_visible() and page.locator("#pcbEdCanvas").is_visible())
        key("Home")
        click(25.4, 25.4)
        check("symbol selects its part", ed("v.selection.map((x) => x.refdes)") == ["R1"], ed("v.selection.map((x) => x.uid)"))
        click(38.1, 25.4)
        check("wire highlights its net on the board", ed("v.highlightedNet") == "OUT", ed("v.highlightedNet"))
        ed("(e.selectPartByRefdes('C1'), 0)")
        c1 = next(s["id"] for s in sch()["symbols"] if s["refdes"] == "C1")
        check("part selects its symbol", ed("[...s.selected]") == [c1], ed("[...s.selected]"))
        page.select_option("#pcbEdNetSel", "GND")
        check("net of the board is highlighted in the schematic", ed("s.net") == "GND", ed("s.net"))
        layout("both views")
        shot("ikisi_en")

        # 4) moving keeps connections, turning keeps them too, undo is exact
        page.click("#pcbSchView_sch")
        page.wait_for_timeout(200)
        key("Home")
        before = nets()
        a, b = ed("[s.clientPoint(25.4, 25.4), s.clientPoint(25.4, 38.1)]")
        page.mouse.move(*a)
        page.mouse.down()
        page.mouse.move(*b, steps=6)
        page.mouse.up()
        r1 = sch()["symbols"][0]
        check("dragged symbol", (r1["x"], r1["y"]) == (25.4, 38.1), r1)
        check("connections follow", nets() == before, nets())
        check("wires stay right-angled", all(w["a"][0] == w["b"][0] or w["a"][1] == w["b"][1] for w in sch()["wires"]), sch()["wires"])
        key("r")
        check("turned symbol", sch()["symbols"][0]["rot"] == 90 and nets() == before, nets())
        server_agrees("moved and turned")
        key("Control+z")
        key("Control+z")
        check("undo of move and turn", raw() == board)

        # 5) change a value here and a net name; the board follows, tracks included
        click(25.4, 25.4)
        page.fill('#pcbSchInspBody [data-field="value"]', "2k2")
        page.keyboard.press("Enter")
        out = next(x["id"] for x in sch()["labels"] if x["text"] == "OUT")
        ed("(s.selected = new Set([arg]), s._changed(), 0)", out)
        key("e")
        page.fill("#pcbSchName", "FILTERED")
        page.keyboard.press("Enter")
        rows = sync("Pcb")
        check("value and net name", rows == [["value", "R1", "1k → 2k2", True], ["rename_net", "", "OUT → FILTERED", True]], rows)
        apply()
        got = {p["refdes"]: (p["value"], p["pad_nets"]) for p in raw()["parts"]}
        check("board follows", got == {"R1": ("2k2", {"1": "IN", "2": "FILTERED"}), "C1": ("100n", {"1": "FILTERED", "2": "GND"})}, got)

        # 6) back: value on the board changes, C1 is deleted there. Removing is never ticked by itself
        ed("(e.getTools().setFields('part', d.parts.find((p) => p.refdes === 'R1').id, { value: '3k3' }), 0)")
        ed("(e.selectPartByRefdes('C1'), e.getTools().remove(), 0)")
        check("C1 is off the board", [p["refdes"] for p in raw()["parts"]] == ["R1"])
        rows = sync("Sch")
        check("list for the schematic", rows == [["remove", "C1", "100n", False], ["value", "R1", "2k2 → 3k3", True]], rows)
        page.check("#pcbSchSyncAll")
        apply()
        got = [(s["refdes"], s["value"]) for s in sch()["symbols"]]
        check("schematic follows", got == [("R1", "3k3")], got)
        check("agreement after both directions", sync("Sch") == [])
        page.keyboard.press("Escape")

        # 7) save and open keep the drawing; KiCad export and import keep the nets
        two = raw()
        with page.expect_download(timeout=10000) as dl:
            key("Control+s")
        with open(dl.value.path(), encoding="utf-8") as f:
            check("saved file", json.load(f) == two)
        key("Control+z")
        have = nets()
        kicad = page.evaluate(
            """async () => { const doc = window.__dfPcbEditor.getDoc().raw;
              const r = await fetch('/api/pcb-io/export', { method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify({ doc, format: 'kicad_sch', ignore_drc_errors: true }) });
              const j = await r.json(); return j.content || j.text || j.file?.content || JSON.stringify(j).slice(0, 300); }"""
        )
        if not str(kicad).startswith("(kicad_sch"):
            check("KiCad export", False, kicad)
        else:
            ed("(e.importKiCadText(arg, 'a.kicad_sch', 'kicad_sch').then(() => 0))", kicad)
            page.keyboard.press("Escape")
            check("KiCad round trip", nets() == have, nets())
            check("links to the old drawing are dropped", all("sch_id" not in p for p in raw()["parts"]))

        # 7b) NC mark (DZ.UR.2): a second click gives every pin its own type back, saved files included
        ed("(d.markSaved(), window.__ncBefore = d.raw, 0)")
        example("empty")
        page.wait_for_function("() => window.__dfPcbEditor.getDoc().raw !== window.__ncBefore", timeout=15000)
        types = ["power_in", "input", "output", "bidirectional", "tri_state", "power_out", "open_collector", "passive", "unspecified", None]
        pins = [
            {"num": str(i + 1), "name": f"P{i + 1}", "x": -5.08, "y": round(2.54 * i, 2), **({"pin_type": t} if t else {})}
            for i, t in enumerate(types)
        ]
        ed(
            "(s._commit('schCmdEdit', { ...s.sch, symbols: [arg] }), s.selected = new Set([arg.id]), s._changed(), 0)",
            {"id": "sym-nc", "refdes": "U1", "kind": "NC_TEST", "x": 50.8, "y": 25.4, "rot": 0, "pins": pins},
        )
        audit_js = """async () => { const doc = window.__dfPcbEditor.getDoc().raw;
          const post = async (url, body) => { const r = await fetch(url, { method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify(body) }); return r.json(); };
          const a = await post('/api/pcb-doc/convert', { mode: 'audit', doc });
          const k = await post('/api/pcb-io/export', { doc, format: 'kicad_sch', ignore_drc_errors: true });
          return { open: (a.audit.erc.violations || []).filter((v) => v.code === 'ERC-UNCONN-PIN').map((v) => v.pin).sort(), kicad: k.content || k.text || k.file?.content || '' }; }"""

        def pin_types():
            return [p.get("pin_type") for p in sch()["symbols"][0]["pins"]]

        def click_pins():
            for p in pins:
                page.click(f'#pcbSchInspBody [data-pin-num="{p["num"]}"]')

        typed = raw()
        first = page.evaluate(audit_js)
        check("NC: open pins are reported before the mark", first["open"] == sorted(p["num"] for p in pins), first["open"])
        check("NC: types reach KiCad", all(f"(pin {t} " in first["kicad"] for t in types if t), first["kicad"][:300])
        click_pins()
        check("NC: all pins marked", pin_types() == ["no_connect"] * len(pins), pin_types())
        marked = page.evaluate(audit_js)
        check("NC: marked pins are not reported", marked["open"] == [], marked["open"])
        with page.expect_download(timeout=10000) as dl:
            key("Control+s")
        ed("(window.__ncBefore = d.raw, 0)")
        page.set_input_files("#pcbEdOpenInput", dl.value.path())
        page.wait_for_function("() => window.__dfPcbEditor.getDoc().raw !== window.__ncBefore", timeout=10000)
        ed("(s.selected = new Set(['sym-nc']), s._changed(), 0)")
        click_pins()
        check("NC: own types are back", pin_types() == types, pin_types())
        check("NC: nothing else is left on the pins", sch() == typed["schematic"], sch()["symbols"])
        last = page.evaluate(audit_js)
        check("NC: ERC and KiCad export as before the mark", last == first, last["open"])
        # a library NC pin has no other type, and a file with a wrong note must not make a wrong type
        ed(
            "(s._commit('schCmdEdit', { ...s.sch, symbols: [arg] }), s._changed(), 0)",
            {**typed["schematic"]["symbols"][0], "pins": [{**pins[0], "pin_type": "no_connect"}, {**pins[1], "pin_type": "no_connect", "pin_type_before_nc": "bogus"}]},
        )
        page.click('#pcbSchInspBody [data-pin-num="1"]')
        page.click('#pcbSchInspBody [data-pin-num="2"]')
        check("NC: no type is made up", all("pin_type" not in p and "pin_type_before_nc" not in p for p in sch()["symbols"][0]["pins"]), sch()["symbols"])

        # 8) the example board gets a schematic, in both languages and at the small window size
        ed("(d.markSaved(), 0)")
        example("tia_carrier")
        page.wait_for_function("() => window.__dfPcbEditor.getDoc().parts.length >= 4", timeout=15000)
        carrier = raw()
        page.click("#pcbSchEmpty button")
        page.wait_for_function("() => !!window.__dfPcbEditor.getSchematic()._sync?.report", timeout=10000)
        n = len(carrier["parts"])
        check("every part becomes a symbol", page.locator("#pcbSchSyncBody .pcb-sch-change.add").count() == n)
        apply()
        made = raw()
        strip = lambda ps: [{k: v for k, v in p.items() if k != "sch_id"} for p in ps]  # noqa: E731
        check("the board itself is untouched", strip(made["parts"]) == strip(carrier["parts"]) and made["tracks"] == carrier["tracks"])
        check("symbols", len(made["schematic"]["symbols"]) == n)
        server_agrees("carrier")
        check("in agreement", sync("Pcb") == [])
        page.keyboard.press("Escape")
        for w, h in ((1920, 1080), (1366, 768)):
            page.set_viewport_size({"width": w, "height": h})
            for lang in ("Tr", "En"):
                page.click(f"#btnLang{lang}")
                page.click("#pcbSchView_sch")
                page.wait_for_timeout(250)
                key("Home")
                sym = ed("(() => { const x = d.raw.schematic.symbols.find((q) => q.pins.length > 2); return [x.x, x.y]; })()")
                click(*sym)
                layout(f"{lang} {w}")
                shot(f"sema_{lang.lower()}_{w}")
                if lang == "Tr":
                    page.click("#pcbSchView_split")
                    page.wait_for_timeout(250)
                    layout(f"both {lang} {w}")
                    shot(f"ikisi_{lang.lower()}_{w}")
                    key("?")
                    check("schematic shortcuts", "Net etiketi" in page.locator("#pcbEdHelpList").inner_text())
                    layout(f"help {w}")
                    page.keyboard.press("Escape")
        page.click("#pcbSchView_board")
        page.wait_for_timeout(200)
        check("board view is back", page.locator("#pcbEdCanvas").is_visible() and not page.locator("#pcbSchCanvas").is_visible())
        check("board notices are back over the board", page.evaluate("() => !!document.querySelector('#pcbEdStage #pcbEdToast') && !!document.querySelector('#pcbEdStage #pcbEdHelpModal')"))
        check("the first document had no parts", empty["parts"] == [])

        # 9) the netlist page below is independent of the editor
        same = page.evaluate("() => document.querySelectorAll('#tab-pcb [id]').length === new Set([...document.querySelectorAll('#tab-pcb [id]')].map((e) => e.id)).size")
        check("no id is used twice in the tab", same)
    except Exception as exc:  # a step that cannot go on is a failure, the server still gets closed
        failures.append(f"PE.7 stopped: {exc}")
        if context and shots:
            page.screenshot(path=os.path.join(shots, "PE.7_hata.png"))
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
        failures = run_sch_step(browser, find_server_binary(REPO, a.server), a.port, a.shots)
        browser.close()
    for f in failures:
        print(f"  [ASSERT] {f}")
    print(f"PLAYWRIGHT_SCH_RESULT={'FAIL' if failures else 'PASS'}")
    return 1 if failures else 0


if __name__ == "__main__":
    sys.stdout.reconfigure(encoding="utf-8", errors="replace")
    sys.exit(main())
