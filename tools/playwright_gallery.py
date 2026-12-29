"""Gallery check: the three examples named in the README run with one click, on a fresh page each.

Used by `tools/playwright_smoke.py`. The first click on the board example must win over the board that the
PCB tab loads by itself when it opens for the first time.
"""

import os
import shutil
import tempfile

from playwright_parts import REPO, _start


def run_gallery_step(browser, server_bin, port):
    """Returns the list of failures (empty = pass)."""
    failures = []
    tmp = tempfile.mkdtemp(prefix="df_gallery_ui_")
    root = os.path.join(tmp, "root")
    os.makedirs(root)
    for d in ("examples", "library", "calibration", "validation"):
        shutil.copytree(os.path.join(REPO, d), os.path.join(root, d), ignore=shutil.ignore_patterns("user_parts", "user_projects"))
    proc, port = _start(server_bin, port, root, os.path.join(tmp, "settings", "parts_settings.json"))
    done = {
        "lyso_sipm_tia": "() => document.querySelector('.tab.active')?.dataset.tab === 'mca' && /keV/.test(document.querySelector('#tab-mca, [data-panel=mca], main')?.innerText || '')",
        "heated_sipm_board": "() => { const s = window.__dfPcbEditor.getSim(); return !s.busy && s.open && s.results.thermal && s.results.sipm; }",
        "muon_telescope": "() => document.querySelector('.tab.active')?.dataset.tab === 'coinc'",
    }
    try:
        for entry, ready in done.items():
            context = browser.new_context(viewport={"width": 1366, "height": 768})
            page = context.new_page()
            page.on("pageerror", lambda e, entry=entry: failures.append(f"gallery {entry} page error: {e}"))
            try:
                page.goto(f"http://127.0.0.1:{port}/")
                page.wait_for_selector(f'#selGallery option[value="{entry}"]', state="attached", timeout=15000)
                page.select_option("#selGallery", entry)
                page.click("#btnGalleryRun")
                page.wait_for_function(ready, timeout=120000)
                if entry == "heated_sipm_board":
                    text = page.locator("#pcbSimBody").inner_text()
                    if "illustrative" not in text:
                        failures.append("gallery heated_sipm_board: the illustrative inputs are not labelled")
                    if page.evaluate("() => Object.values(window.__dfPcbEditor.getSim().errors).flat().length"):
                        failures.append("gallery heated_sipm_board: the simulation reports errors")
                    page.locator(".df-max-btn:visible").first.click()
                    bar = page.evaluate("() => document.querySelector('#pcbSimLegend .pcb-sim-legend-bar').getBoundingClientRect().height")
                    if not 0 < bar <= 16:
                        failures.append(f"gallery heated_sipm_board: colour bar of the enlarged editor is {bar} px high")
                    page.evaluate("() => window.__dfPcbEditor.getPreview().open('3d')")
                    fit = page.evaluate("() => [document.querySelector('#pcbPvCanvas3d').clientHeight, document.querySelector('.pcb-pv-stage').clientHeight]")
                    if abs(fit[0] - fit[1]) > 1:
                        failures.append(f"gallery heated_sipm_board: enlarged 3D view does not fill its stage: {fit}")
            except Exception as e:  # noqa: BLE001 - reported as a failure of this entry
                failures.append(f"gallery {entry}: {str(e).splitlines()[0]}")
            finally:
                context.close()
    finally:
        proc.kill()
        shutil.rmtree(tmp, ignore_errors=True)
    return failures
