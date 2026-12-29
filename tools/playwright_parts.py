#!/usr/bin/env python3
"""Offline Playwright test of the component search & add panel (ui/pcb/parts.js).

Starts its own `df-server` with a temporary root, a temporary consent file, the hand-written
sample provider (`tools/parts_ornek_sentetik`) and an unusable proxy, so no request can leave the
computer: the real KiCad / JLCSearch providers then answer with their genuine offline error.
Called by `playwright_smoke.py`; also runs alone: `python tools/playwright_parts.py [--shots DIR]`.
"""

import argparse
import json
import os
import shutil
import socket
import subprocess
import sys
import tempfile
import time
import urllib.request
import uuid

REPO = os.path.abspath(os.path.join(os.path.dirname(__file__), ".."))
SAMPLES = os.path.join(REPO, "tools", "parts_ornek_sentetik")
# Random per-run values, not credentials: they enable the key-based sources; the text must not show up anywhere.
FAKE_KEYS = {name: f"sentetik-{uuid.uuid4().hex}" for name in ("DETFORGE_MOUSER_API_KEY", "DETFORGE_DIGIKEY_CLIENT_ID", "DETFORGE_DIGIKEY_CLIENT_SECRET")}
DEAD_PROXY = "http://127.0.0.1:9"
# Hand-written catalogue row in the shape of the server's search answer (not real part data).
JLC_ROW = {
    "provider": "jlcsearch", "id": "C1", "kind": "part", "name": "SYN-JLC-ROW", "library": None, "category": None,
    "description": "synthetic catalogue row", "footprint": "SYN-5PAD",
    "extra": {"lcsc": "C1", "mpn": "SYN-JLC-ROW", "manufacturer": None, "package": "SYN-5PAD", "stock": 7, "price": 0.5},
}


def _usable_port(port):
    """`port` if nothing holds it, otherwise a free one chosen by the system."""
    for candidate in (port, 0):
        with socket.socket() as s:
            try:
                s.bind(("127.0.0.1", candidate))
            except OSError:
                continue
            return s.getsockname()[1]
    raise RuntimeError("no free loopback port")


def _start(server_bin, port, root, settings, log=subprocess.DEVNULL):
    """Starts the server and returns `(process, port)`; another program may hold the wanted port."""
    port = _usable_port(port)
    env = {k: v for k, v in os.environ.items() if not k.startswith(("DETFORGE_NEXAR", "DETFORGE_DIGIKEY", "DETFORGE_MOUSER"))}
    env.update(FAKE_KEYS)
    env.update({
        "DETFORGE_PARTS_SAMPLE_DIR": SAMPLES, "DETFORGE_PARTS_SETTINGS": settings,
        "HTTPS_PROXY": DEAD_PROXY, "https_proxy": DEAD_PROXY, "ALL_PROXY": DEAD_PROXY, "NO_PROXY": "", "no_proxy": "",
    })
    proc = subprocess.Popen([server_bin, "--port", str(port), "--root", root], stdout=log, stderr=subprocess.STDOUT, env=env)
    deadline = time.time() + 30
    while time.time() < deadline:
        if proc.poll() is not None:
            raise RuntimeError(f"df-server exited (port {port} busy?)")
        try:
            urllib.request.urlopen(f"http://127.0.0.1:{port}/api/state", timeout=2).read()
            return proc, port
        except Exception:
            time.sleep(0.2)
    proc.kill()
    raise RuntimeError("df-server did not become ready")


def run_parts_step(browser, server_bin, port, shots=None):
    """Runs every panel check; returns the list of failures (empty = pass)."""
    failures = []
    tmp = tempfile.mkdtemp(prefix="df_parts_ui_")
    root = os.path.join(tmp, "root")
    os.makedirs(root)
    # the workbench page reads these bundled folders at start-up; user_parts starts empty
    for d in ("examples", "library", "calibration", "validation"):
        shutil.copytree(os.path.join(REPO, d), os.path.join(root, d), ignore=shutil.ignore_patterns("user_parts", "user_projects"))
    settings = os.path.join(tmp, "settings", "parts_settings.json")
    log_path = os.path.join(tmp, "server.log")
    log = open(log_path, "wb")
    try:
        proc, port = _start(server_bin, port, root, settings, log)
    except Exception:
        log.close()
        raise
    context = None

    def check(name, ok, detail=""):
        if not ok:
            failures.append(f"PC.3 {name}: {detail}")
        return bool(ok)

    try:
        base = f"http://127.0.0.1:{port}"
        context = browser.new_context(viewport={"width": 1366, "height": 768}, accept_downloads=True)
        page = context.new_page()
        outside = []
        page.on("request", lambda r: outside.append(r.url) if r.url.startswith("http") and not r.url.startswith(base) else None)
        page.on("pageerror", lambda e: failures.append(f"PC.3 page error: {e}"))
        page.on("response", lambda r: failures.append(f"PC.3 HTTP {r.status} {r.url}") if r.status >= 400 and "/api/parts/" not in r.url else None)
        # error states are part of this test: only failed /api/parts/ requests may log an error
        page.on("console", lambda m: failures.append(f"PC.3 console: {m.text}") if m.type == "error" and "/api/parts/" not in str(m.location) else None)

        def shot(name):
            if shots:
                os.makedirs(shots, exist_ok=True)
                page.screenshot(path=os.path.join(shots, f"PC3_{name}.png"))

        def idle():
            page.wait_for_function("() => !document.getElementById('btnPartsSearch').disabled", timeout=60000)

        def search(text, source=None):
            if source:
                page.select_option("#dlgPartsSource", source)
            page.fill("#dlgPartsQuery", text)
            page.press("#dlgPartsQuery", "Enter")
            idle()

        def ids():
            return page.eval_on_selector_all("#dlgPartsList .parts-hit", "els => els.map((e) => e.dataset.id)")

        def pick(part_id):
            page.click(f'#dlgPartsList .parts-hit[data-id="{part_id}"]')
            page.wait_for_selector("#btnPartsAdd", timeout=15000)

        def state(source):
            el = page.locator(f'#dlgPartsStatus [data-source="{source}"]')
            return (el.get_attribute("data-state"), el.inner_text()) if el.count() else (None, "")

        def fact(name):
            return page.locator(f'#dlgPartsPreview [data-fact="{name}"]').inner_text()

        def fits(tag):
            bad = page.evaluate(
                """() => { const c = document.querySelector('.parts-card'); const r = c.getBoundingClientRect(); const out = [];
                  if (r.left < 0 || r.top < 0 || r.right > innerWidth || r.bottom > innerHeight) out.push('card outside window');
                  for (const e of [c, ...c.querySelectorAll('.parts-list, .parts-preview, .parts-form, .parts-action, .parts-hit, .btn, select, .parts-badge')])
                    if (e.offsetParent !== null && e.scrollWidth > e.clientWidth + 1) out.push(`${e.id || e.className}: ${e.scrollWidth} > ${e.clientWidth}`);
                  return out; }"""
            )
            check(f"layout {tag}", not bad, bad)

        def svg_text_overlap(view):
            return page.evaluate(
                """(v) => { const t = [...document.querySelectorAll(`svg[data-view="${v}"] text`)].map((e) => [e.textContent, e.getBoundingClientRect()]);
                  const out = []; const p = 1;
                  t.forEach(([a, r], i) => t.slice(i + 1).forEach(([b, q]) => {
                    if (r.left + p < q.right && q.left + p < r.right && r.top + p < q.bottom - p && q.top + p < r.bottom - p) out.push(`${a} / ${b}`); }));
                  return out; }""",
                view,
            )

        # 1) shortcut, Esc and toolbar button
        page.goto(f"{base}/?lang=en", wait_until="networkidle", timeout=30000)
        page.click("#btnLangEn")
        page.click("#catBtnAll")
        page.click('.tab[data-tab="pcb"]')
        page.focus("#pcbBoardView")
        page.keyboard.press("a")
        page.wait_for_selector("#dlgPartsDialog", state="visible", timeout=5000)
        page.keyboard.press("Escape")
        page.wait_for_selector("#dlgPartsDialog", state="hidden", timeout=5000)
        page.click("#btnPcbParts")
        page.wait_for_selector("#dlgPartsDialog", state="visible", timeout=5000)
        page.wait_for_selector('#dlgPartsSource option[value="ornek"]', state="attached", timeout=5000)

        # 2) search, badge, filters
        search("syn", "ornek")
        check("sample search", sorted(ids()) == ["syn-fp", "syn-mismatch", "syn-opamp5", "syn-r"], ids())
        badge = page.locator('#dlgPartsList [data-badge="ornek"]').first.inner_text()
        check("source badge", badge == "Synthetic sample", badge)
        page.fill("#dlgPartsPackageFilter", "2pad")
        check("package filter", sorted(ids()) == ["syn-fp", "syn-r"], ids())
        page.fill("#dlgPartsPackageFilter", "")
        page.select_option("#dlgPartsCategoryFilter", "Amplifier")
        check("category filter", sorted(ids()) == ["syn-mismatch", "syn-opamp5"], ids())
        page.select_option("#dlgPartsCategoryFilter", "")

        # 3) preview: symbol, dimensioned footprint, 3D, MPN, datasheet, consistency
        pick("syn-opamp5")
        pins = page.locator('svg[data-view="symbol"] line[data-pin]').count()
        pads = page.locator('svg[data-view="footprint"] g[data-pad]').count()
        check("symbol pins / footprint pads", (pins, pads) == (5, 5), (pins, pads))
        dims = page.eval_on_selector_all("svg [data-dim]", "els => Object.fromEntries(els.map((e) => [e.dataset.dim, e.textContent]))")
        # pads at x = +-1.2 (1.2 wide), y = -1, 0, 1 (0.6 high)
        check("footprint dimensions", dims == {"width": "3.6 mm", "height": "2.6 mm", "pitch": "1 mm"}, dims)
        check("MPN", fact("partsMpn") == "SYN-OPAMP5-T", fact("partsMpn"))
        href = page.locator('[data-fact="partsDatasheet"] a').get_attribute("href")
        check("datasheet link", href == "https://example.org/sentetik.pdf", href)
        check("3D state", page.locator('[data-model3d="ready"]').count() == 1, fact("parts3d"))
        check("consistency ok", page.locator('[data-consistency="ok"]').count() == 1)
        for view in ("symbol", "footprint"):
            check(f"{view} text overlap", not svg_text_overlap(view), svg_text_overlap(view))
        fits("preview EN")
        shot("onizleme_en")

        # 4) store in the local library, BOM row, repeated add raises the quantity
        page.click("#btnPartsAdd")
        page.wait_for_selector(".parts-msg.ok", timeout=15000)
        lib = os.path.join(root, "library", "user_parts", "ornek", "syn-opamp5")
        have = sorted(os.listdir(lib)) if os.path.isdir(lib) else []
        want = ["KAYNAK.json", "footprint.kicad_mod", "model.obj", "part.json", "symbol.kicad_sym"]
        check("library files", have == want, have)
        page.wait_for_selector("#btnPartsAdd:not([disabled])")
        page.click("#btnPartsAdd")
        page.wait_for_function("() => JSON.parse(localStorage.getItem('df_parts_bom') || '[]')[0]?.qty === 2", timeout=15000)

        # 5) mismatch: adding stays locked until the user accepts
        pick("syn-mismatch")
        issue = page.locator('[data-issue="pad_pinsiz"]').inner_text()
        check("mismatch lists pads", issue.endswith(": 2, 5"), issue)
        check("mismatch blocks adding", page.locator("#btnPartsAdd").is_disabled())
        fits("mismatch EN")
        shot("uyusmazlik_en")
        page.check("#chkPartsAccept")
        page.click("#btnPartsAdd")
        page.wait_for_selector(".parts-msg.ok", timeout=15000)
        with open(os.path.join(root, "library", "user_parts", "ornek", "syn-mismatch", "part.json"), encoding="utf-8") as f:
            check("acceptance is recorded", json.load(f)["mismatch_accepted"] is True)

        # 6) fields that the source lacks are said to be missing
        pick("syn-r")
        gaps = [fact(k) for k in ("partsMpn", "partsDatasheet", "partsDescription", "parts3d")]
        check("missing fields", gaps == ["not in source"] * 4, gaps)
        pick("syn-fp")
        check("footprint without symbol", page.locator('[data-issue="sembol_yok"]').count() == 1 and page.locator('svg[data-view="symbol"]').count() == 0)

        # 7) not found, offline, rate limit (sample provider), then the real providers without network
        search("zzz-none")
        check("not found", state("ornek")[0] == "empty" and "Not found" in page.locator("#dlgPartsList").inner_text(), state("ornek"))
        search("test-cevrimdisi")
        check("offline state", state("ornek")[0] == "503" and "offline" in state("ornek")[1], state("ornek"))
        check("offline actions", page.locator('#dlgPartsStatus [data-act="local"]').count() == 1)
        shot("cevrimdisi_en")
        search("test-hiz-siniri")
        check("rate limit state", state("ornek")[0] == "429" and "rate limited" in state("ornek")[1], state("ornek"))
        page.click('#dlgPartsStatus [data-act="local"]')
        idle()
        check("local search after failure", state("local")[0] == "empty", state("local"))
        search("syn", "all")
        got = {x: state(x)[0] for x in ("local", "ornek", "kicad", "jlcsearch")}
        check("all sources without network", got == {"local": "ok", "ornek": "ok", "kicad": "503", "jlcsearch": "503"}, got)

        # 8) local library offline; onPlace contract (what PC.5 connects to the canvas cursor)
        search("", "local")
        check("local list", sorted(ids()) == ["ornek/syn-mismatch", "ornek/syn-opamp5"], ids())
        page.evaluate(
            "async () => { const m = await import('/pcb/parts.js'); m.closeParts(); window.__placed = []; m.openParts({ onPlace: (p) => window.__placed.push(p) }); }"
        )
        pick("ornek/syn-opamp5")
        label = page.locator("#btnPartsAdd").inner_text()
        check("place label", label == "Add to Project", label)
        page.click("#btnPartsAdd")
        page.wait_for_function("() => window.__placed.length === 1", timeout=10000)
        placed = page.evaluate("() => window.__placed[0]")
        summary = (placed["local_id"], placed["mpn"], len(placed["footprint"]["pads"]), placed["bom"]["qty"], placed["mismatch_accepted"])
        check("placed part", summary == ("ornek/syn-opamp5", "SYN-OPAMP5-T", 5, 1, False), summary)
        check("dialog closes for placing", page.locator("#dlgPartsDialog").is_hidden())

        # 9) BOM table and CSV
        page.click("#btnPcbParts")
        page.click(".parts-bom summary")
        rows = page.eval_on_selector_all("#dlgPartsBom tbody tr", "els => els.map((e) => [e.dataset.key, e.querySelector('input').value])")
        check("BOM rows", rows == [["ornek/syn-opamp5", "3"], ["ornek/syn-mismatch", "1"]], rows)
        with page.expect_download() as dl:
            page.click("#btnPartsBomCsv")
        with open(dl.value.path(), encoding="utf-8") as f:
            lines = f.read().splitlines()
        check("BOM CSV", len(lines) == 3 and lines[1].startswith("3,SYN-OPAMP5,SYN-OPAMP5-T,Sentetik Ornek,SYN-5PAD,,ornek,"), lines)
        fits("BOM EN")

        # 10) JLCSearch row -> EasyEDA only after consent; the consent file is the temporary one
        def jlc(route):
            body = json.loads(route.request.post_data or "{}")
            if body.get("provider") == "jlcsearch":
                route.fulfill(status=200, content_type="application/json", body=json.dumps({"provider": "jlcsearch", "hits": [JLC_ROW], "notes": [], "index": None, "errors": []}))
            else:
                route.continue_()

        page.route("**/api/parts/search", jlc)
        search("row", "jlcsearch")
        page.click('#dlgPartsList .parts-hit[data-id="C1"]')
        page.wait_for_selector(".parts-consent", timeout=5000)
        check("no add before consent", page.locator("#btnPartsAdd").count() == 0 and page.locator('[data-act="consent"]').is_disabled())
        check("catalogue data shown", (fact("partsStock"), fact("partsManufacturer")) == ("7", "not in source"), fact("partsStock"))
        shot("onay_en")
        check("no consent file yet", not os.path.exists(settings))
        page.check("#dlgPartsConsentCheck")
        page.click('[data-act="consent"]')
        page.wait_for_selector(".parts-error", timeout=60000)
        with open(settings, encoding="utf-8") as f:
            check("consent stored", json.load(f)["easyeda_terms"]["accepted"] is True)
        check("EasyEDA offline", page.locator(".parts-error").get_attribute("data-status") == "503", page.locator(".parts-error").inner_text())
        page.unroute("**/api/parts/search")

        # 11) key-based sources (PC.4): on only with a key; the key is in no answer, page or log
        answers = []
        page.on("response", lambda r: answers.append(r) if "/api/parts/" in r.url else None)
        page.keyboard.press("Escape")
        page.click("#btnPcbParts")
        page.wait_for_selector('#dlgPartsSource option[value="mouser"]', state="attached", timeout=5000)
        options = page.eval_on_selector_all("#dlgPartsSource option", "els => els.map((e) => e.value)")
        check("keyed sources follow the keys", "digikey" in options and "nexar" not in options, options)
        off = page.locator("#dlgPartsKeyOff")
        check("disabled source is named", "Nexar" in off.inner_text() and "DETFORGE_NEXAR_CLIENT_ID" in off.get_attribute("title"), off.inner_text())
        for source in ("mouser", "digikey"):
            search("syn", source)
            check(f"{source} without network", state(source)[0] == "503", state(source))
        texts = [r.text() for r in answers] + [page.content()]
        check("answers captured", len(answers) >= 3, len(answers))
        check("key not in answers", not [1 for t in texts for k in FAKE_KEYS.values() if k in t])
        snap = page.locator("#lnkPartsSnapMagic").get_attribute("href")
        check("SnapMagic is a search link", snap == "https://www.snapeda.com/search/?q=syn", snap)

        def keyed(route):
            hit = {"provider": "mouser", "id": "000-SYN", "kind": "part", "name": "SYN-KEYED", "library": "Synth Co", "category": None, "description": "synthetic row", "footprint": None,
                   "extra": {"mpn": "SYN-KEYED", "manufacturer": "Synth Co", "package": None, "stock": 5, "price": "$0.50", "currency": "USD", "price_quantity": 1, "lifecycle": None,
                             "datasheet": "https://example.org/keyed.pdf", "product_url": "https://example.org/p", "parameters": [{"name": "Packaging", "value": "Reel"}]}}
            route.fulfill(status=200, content_type="application/json", body=json.dumps({"provider": "mouser", "hits": [hit], "notes": [], "index": None, "errors": []}))

        page.route("**/api/parts/search", keyed)
        search("keyed", "mouser")
        page.unroute("**/api/parts/search")
        page.click('#dlgPartsList .parts-hit[data-id="000-SYN"]')
        page.wait_for_selector('[data-search-only="mouser"]', timeout=5000)
        check("keyed facts", (fact("partsPrice"), fact("partsPackage")) == ("$0.50 USD (≥ 1)", "not in source"), fact("partsPrice"))
        check("keyed parameters", page.locator('[data-params="1"]').count() == 1)
        check("keyed part cannot be installed", page.locator("#btnPartsAdd").count() == 0)
        fits("keyed EN")
        shot("anahtarli_kaynak_en")

        # 12) hand-made part, prefilled from that row: pin table, dimensions, label, save
        page.click("#btnPartsManualFrom")
        filled = (page.input_value("#dlgManual_mpn"), page.input_value("#dlgManual_datasheet_url"))
        check("wizard prefill", filled == ("SYN-KEYED", "https://example.org/keyed.pdf"), filled)

        def wizard_fits(tag):
            bad = page.evaluate(
                """() => [...document.querySelectorAll('.parts-manual, .parts-manual-body, .parts-manual .btn, .parts-manual select, .parts-manual .parts-field, .parts-manual .parts-action')]
                  .filter((e) => e.offsetParent !== null && e.scrollWidth > e.clientWidth + 1).map((e) => `${e.id || e.className}: ${e.scrollWidth} > ${e.clientWidth}`)"""
            )
            check(f"wizard layout {tag}", not bad, bad)
            fits(f"wizard {tag}")

        wizard_fits("1 EN")
        page.fill("#dlgManual_name", "SYN-ELLE8")
        page.click("#btnManualNext")
        page.click(".parts-manual summary")
        page.fill("#dlgManualPaste", "1\tA\tinput\n2\tB\tno-such-type")
        page.click("#btnManualPaste")
        check("bad paste line is named", page.locator('.parts-manual [role="alert"]').inner_text().endswith(": 2"))
        page.fill("#dlgManualPaste", "\n".join(f"{i}\tP{i}\t{'power in' if i == 8 else 'passive'}" for i in range(1, 9)))
        page.click("#btnManualPaste")
        check("pasted pins", page.locator('[data-pin-count="8"]').count() == 1)
        wizard_fits("2 EN")
        shot("sihirbaz_pin_en")
        page.click("#btnManualNext")
        page.fill("#dlgManual_perSide", "4")
        page.fill("#dlgManual_pitch", "1,27")
        page.click("#btnManualNext")
        page.wait_for_selector(".parts-manual .parts-error", timeout=10000)
        check("missing dimension is refused", "span" in page.locator(".parts-manual .parts-error").inner_text() and page.locator("#btnManualSave").count() == 0)
        page.click("#btnManualBack")
        dims = {"spanMin": "5.8", "spanMax": "6.2", "lenMin": "0.4", "lenMax": "1.27", "widMin": "0.31", "widMax": "0.51", "bodyX": "4", "bodyY": "5"}
        for key, value in dims.items():
            page.fill(f"#dlgManual_{key}", value)
        wizard_fits("3 EN")
        shot("sihirbaz_kilif_en")
        page.click("#btnManualNext")
        page.wait_for_selector("#btnManualSave", timeout=10000)
        label = page.locator('.parts-manual [data-verify="manual"]').inner_text()
        # hand calculation in df-parts/src/manual.rs: Z = 6.92, G = 2.98, X = 0.6
        check("verify label and numbers", "Verify by hand" in label and "Z 6.92, G 2.98, X 0.6 mm" in label, label)
        drawn = (page.locator('.parts-manual line[data-pin]').count(), page.locator('.parts-manual g[data-pad]').count())
        check("wizard drawings", drawn == (8, 8) and not svg_text_overlap("symbol") and not svg_text_overlap("footprint"), drawn)
        wizard_fits("4 EN")
        shot("sihirbaz_denetim_en")
        page.click("#btnManualSave")
        page.wait_for_selector("#btnPartsAdd", timeout=15000)
        check("saved part selected with its label", page.locator('#dlgPartsPreview [data-verify="manual"]').count() == 1 and ids() == ["elle/SYN-ELLE8"], ids())
        made = os.path.join(root, "library", "user_parts", "elle", "SYN-ELLE8")
        check("hand-made files", sorted(os.listdir(made)) == ["KAYNAK.json", "footprint.kicad_mod", "part.json", "symbol.kicad_sym"], os.listdir(made))
        fits("saved manual EN")
        shot("elle_parca_en")
        # Esc in the wizard goes back to the search and keeps the form
        page.click("#btnPartsManual")
        page.fill("#dlgManual_name", "KEEP")
        page.keyboard.press("Escape")
        check("Esc closes only the wizard", page.locator("#dlgPartsDialog").is_visible() and page.locator("#btnManualNext").count() == 0)
        page.click("#btnPartsManual")
        check("form is kept", page.input_value("#dlgManual_name") == "KEEP")
        page.click("#btnManualCancel")

        # 13) Turkish, same window size
        page.keyboard.press("Escape")
        page.click("#btnLangTr")
        page.click("#btnPcbParts")
        search("syn", "ornek")
        pick("syn-opamp5")
        title = page.locator("#dlgPartsTitle").inner_text()
        check("TR title", title == "Komponent Ara ve Ekle", title)
        leak = page.evaluate("() => (document.getElementById('dlgPartsDialog').innerText.match(/\\b(parts|pcb)[A-Z0-9]\\w+/g) || [])")
        check("no raw keys", not leak, leak)
        fits("preview TR")
        page.click("#btnPartsManual")
        for i in range(3):
            page.click(f'.parts-steps [data-step="{i}"]')
            wizard_fits(f"{i + 1} TR")
        leak = page.evaluate("() => (document.getElementById('dlgPartsDialog').innerText.match(/\\b(parts|pcb)[A-Z0-9]\\w+/g) || [])")
        check("no raw keys in the wizard", not leak, leak)
        shot("sihirbaz_kilif_tr")
        page.click("#btnManualCancel")
        shot("onizleme_tr")
        page.set_viewport_size({"width": 1920, "height": 1080})
        fits("TR 1920x1080")
        page.set_viewport_size({"width": 800, "height": 700})
        fits("TR 800x700")
        check("no request left the computer", not outside, outside[:3])
        page.keyboard.press("Escape")
        page.set_viewport_size({"width": 1366, "height": 768})
        page.locator("#btnPcbParts").scroll_into_view_if_needed()
        shot("pcb_dugme_tr")

        # 12) AV.6: modal inerts background while open, closes on backdrop click & tab switch
        #     so PCB/DAQ controls (pcbEdFillZonesBtn, ⤢, btnRunDaq, btnDaqPng) are never stuck
        #     underneath #dlgPartsDialog after dismissing or changing tabs.
        page.set_viewport_size({"width": 1920, "height": 1000})
        page.click("#btnLangEn")
        page.locator("#btnPcbParts").scroll_into_view_if_needed()
        page.click("#btnPcbParts")
        page.wait_for_selector("#dlgPartsDialog", state="visible", timeout=5000)
        bg_open = page.evaluate(
            """() => {
              const m = document.querySelector('main.workbench');
              const d = document.getElementById('dlgPartsDialog');
              return {
                mainInert: Boolean(m?.inert),
                mainAriaHidden: m?.getAttribute('aria-hidden'),
                dlgHiddenAttr: Boolean(d?.hidden),
                dlgHiddenClass: Boolean(d?.classList.contains('hidden')),
              };
            }"""
        )
        check(
            "AV.6 modal inerts background while open",
            bg_open["mainInert"] and bg_open["mainAriaHidden"] == "true" and not bg_open["dlgHiddenAttr"] and not bg_open["dlgHiddenClass"],
            bg_open,
        )
        # Clicking the dark backdrop outside .parts-card dismisses the modal and restores #pcbEdFillZonesBtn
        page.mouse.click(6, 6)
        page.wait_for_selector("#dlgPartsDialog", state="hidden", timeout=5000)
        bg_closed = page.evaluate(
            """() => {
              const m = document.querySelector('main.workbench');
              const d = document.getElementById('dlgPartsDialog');
              return {
                mainInert: Boolean(m?.inert),
                mainAriaHidden: m?.getAttribute('aria-hidden'),
                dlgHiddenAttr: Boolean(d?.hidden),
                dlgHiddenClass: Boolean(d?.classList.contains('hidden')),
              };
            }"""
        )
        check(
            "AV.6 backdrop click closes modal & restores background",
            not bg_closed["mainInert"] and bg_closed["mainAriaHidden"] is None and bg_closed["dlgHiddenAttr"] and bg_closed["dlgHiddenClass"],
            bg_closed,
        )
        page.locator("#pcbEdFillZonesBtn").scroll_into_view_if_needed()
        page.locator("#pcbEdFillZonesBtn").click(timeout=3000)

        # Findings 1, 3, 4: opening #dlgPartsDialog on pcb then switching to daq must close #dlgPartsDialog
        page.locator("#btnPcbParts").scroll_into_view_if_needed()
        page.click("#btnPcbParts")
        page.wait_for_selector("#dlgPartsDialog", state="visible", timeout=5000)
        page.evaluate("() => window.dfActivateTab('daq')")
        page.wait_for_selector("#dlgPartsDialog", state="hidden", timeout=5000)
        check("AV.6 tab switch to daq closes #dlgPartsDialog", page.locator("#dlgPartsDialog").is_hidden())
        page.locator("#btnRunDaq").click(timeout=3000)
        page.wait_for_function("() => (document.getElementById('daqMetrics')?.children.length || 0) > 0", timeout=15000)
        with page.expect_download(timeout=10000):
            page.locator("#btnDaqPng").click(timeout=3000)
        daq_max = page.locator("#tab-daq .plot-box .df-max-btn").first
        daq_max.click(timeout=3000)
        page.wait_for_selector("#tab-daq .plot-box.df-max", timeout=5000)
        # Programmatic tab switch also closes an enlarged ⤢ plot panel
        page.evaluate("() => window.dfActivateTab('pcb')")
        page.wait_for_function("() => !document.querySelector('.plot-box.df-max')", timeout=5000)
        check("AV.6 no request left the computer", not outside, outside[:3])
    finally:
        if context:
            context.close()
        proc.terminate()
        try:
            proc.wait(timeout=5)
        except Exception:
            proc.kill()
        log.close()
        with open(log_path, "rb") as f:
            text = f.read().decode("utf-8", "replace")
        check("key not in the server log", not [k for k in FAKE_KEYS.values() if k in text])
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
        failures = run_parts_step(browser, find_server_binary(REPO, a.server), a.port, a.shots)
        browser.close()
    for f in failures:
        print(f"  [ASSERT] {f}")
    print(f"PLAYWRIGHT_PARTS_RESULT={'FAIL' if failures else 'PASS'}")
    return 1 if failures else 0


if __name__ == "__main__":
    sys.exit(main())
