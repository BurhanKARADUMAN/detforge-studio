#!/usr/bin/env python3
"""ZN.2 Playwright end-to-end verification: detector-to-board single flow UI.

Checks without duplicating tabs:
- 4-step flow strip (Detector -> Preamplifier -> Board -> Result) in TR and EN,
- input provenance visible at every step,
- full flow computation via POST /api/chain/v1,
- bare vs board timing side-by-side with difference and statistical uncertainty,
- permanent blind-test warning beside the result,
- widening `det_in` traces in the PCB editor marks Result stale, one-click refresh updates it,
  and physical directions match (L down, R down, C up, rise time down, board delay down, CTR <= before),
- zero horizontal overflow at 1366x768, EDA_THEME (#0b0f14) preserved, and RK.1 >= 4.5:1 contrast
  in both light and dark themes.
"""

import argparse
import os
import subprocess
import sys

from playwright_contrast import AUDIT_JS


def _check_no_overflow(page, label: str, failures: list[str]) -> None:
    ov = page.evaluate(
        """() => ({
          sw: document.documentElement.scrollWidth,
          iw: window.innerWidth,
          bodySw: document.body.scrollWidth,
        })"""
    )
    if ov["sw"] > ov["iw"] + 1 or ov["bodySw"] > ov["iw"] + 1:
        failures.append(f"ZN.2 overflow at 1366x768 ({label}): {ov}")


def _check_table_fits(page, label: str, failures: list[str]) -> None:
    cut = page.evaluate("() => { const w = document.querySelector('.cf-table-wrap'); return w.scrollWidth - w.clientWidth; }")
    if cut > 1:
        failures.append(f"ZN.2 result table is cut by {cut}px at 1366x768 ({label})")


def _shorts(page) -> int:
    return page.evaluate(
        "async () => (await import('/pcb/checks.js')).copperIssues(window.__dfPcbEditor.getDoc()).shorts.length"
    )


def _check_contrast(page, label: str, root_sel: str, failures: list[str]) -> None:
    res = page.evaluate(AUDIT_JS, root_sel)
    for r in res.get("low", []):
        failures.append(
            f"ZN.2 contrast {r['ratio']}:1 < {r['need']}:1 at {label}: {r['sel']} {r['text']!r} {r['ink']} on {r['on']}"
        )


def run_chain_flow_step(browser, base_url: str, shots: str | None = None) -> list[str]:
    failures: list[str] = []
    if shots:
        os.makedirs(shots, exist_ok=True)

    def shot(page, name: str) -> None:
        if shots:
            page.screenshot(path=os.path.join(shots, name))

    ctx = browser.new_context(viewport={"width": 1366, "height": 768})
    try:
        page = ctx.new_page()
        errs: list[str] = []
        page.on("pageerror", lambda e: errs.append(f"pageerror: {e}"))
        page.on("console", lambda m: errs.append(f"console.{m.type}: {m.text}") if m.type == "error" else None)

        page.goto(f"{base_url}/?lang=tr&tour=0", wait_until="networkidle", timeout=30000)
        page.wait_for_selector("#chainFlowStrip", state="visible", timeout=10000)

        # 1. Exactly 22 tabs preserved (no new tab added), 4 steps visible in flow strip
        tab_count = page.locator(".tabbar .tab[data-tab]").count()
        if tab_count != 22:
            failures.append(f"ZN.2 expected 22 tabs without duplication, got {tab_count}")
        strip_txt = (page.locator("#chainFlowStrip").inner_text() or "").strip()
        for tok in ("Dedektör", "Ön yükselteç", "Kart", "Sonuç"):
            if tok not in strip_txt:
                failures.append(f"ZN.2 TR flow strip missing {tok!r}: {strip_txt!r}")
        _check_no_overflow(page, "strip_init_tr", failures)
        _check_contrast(page, "light/tr/strip", "#chainFlowStrip", failures)

        # 1b. Before /api/chain/v1 runs, blind-test status pill is hidden/empty (no hardcoded FAIL)
        init_pill = page.evaluate(
            """() => {
              const p = document.getElementById('cfBlindStatusPill');
              const m = document.getElementById('cfBlindWarningMsg');
              return {
                hidden: p ? p.classList.contains('hidden') : false,
                pillText: p ? p.textContent.trim() : null,
                msgText: m ? m.textContent.trim() : null,
              };
            }"""
        )
        if not init_pill["hidden"] or init_pill["pillText"] != "" or "FAIL" in (init_pill["msgText"] or ""):
            failures.append(f"ZN.2 blind-test warning hardcoded before data load: {init_pill}")

        # 2. Step 1: Detector — input provenance visible
        page.locator("#btnCfStepDetector").click()
        page.wait_for_selector("#cfViewDetector:not(.hidden)", timeout=5000)
        det_src = (page.locator("#cfDetSourceLine").inner_text() or "").strip()
        if not det_src or "Aktif proje" not in det_src:
            failures.append(f"ZN.2 Step 1 missing active project provenance: {det_src!r}")
        for tag_id in ("#cfSrcCrystal", "#cfSrcSensor", "#cfSrcCoupling"):
            if not (page.locator(tag_id).inner_text() or "").strip():
                failures.append(f"ZN.2 Step 1 empty provenance tag {tag_id}")
        _check_no_overflow(page, "step1_detector_tr", failures)
        _check_contrast(page, "light/tr/detector", "#chainFlowPanel", failures)

        # 3. Step 2: Preamplifier — upstream Detector inputs visible
        page.locator("#btnCfNextPreamp").click()
        page.wait_for_selector("#cfViewPreamp:not(.hidden)", timeout=5000)
        up_txt = (page.locator("#cfPreampUpstream").inner_text() or "").strip()
        if "df-engine-lod0" not in up_txt or "mm" not in up_txt:
            failures.append(f"ZN.2 Step 2 missing upstream Detector provenance: {up_txt!r}")
        _check_no_overflow(page, "step2_preamp_tr", failures)
        _check_contrast(page, "light/tr/preamp", "#chainFlowPanel", failures)

        # 4. Step 3: Board — opens existing PCB editor (EDA_THEME #0b0f14) + provenance bar
        page.locator("#btnCfNextBoard").click()
        page.wait_for_selector("#cfBoardBar:not(.hidden)", timeout=5000)
        page.wait_for_function("() => (window.__dfPcbEditor?.getDoc()?.tracks?.length || 0) > 0", timeout=15000)
        pcb_bg = page.evaluate("() => getComputedStyle(document.getElementById('pcbEditorHost')).backgroundColor")
        if pcb_bg != "rgb(11, 15, 20)":
            failures.append(f"ZN.2 Step 3 PCB EDA_THEME background changed: {pcb_bg}")
        net_val = page.locator("#selCfInputNet").input_value()
        if net_val != "det_in":
            failures.append(f"ZN.2 Step 3 expected default input net 'det_in', got {net_val!r}")
        doc_chip = (page.locator("#cfBoardDocChip").inner_text() or "").strip()
        if "PCB" not in doc_chip:
            failures.append(f"ZN.2 Step 3 missing PCB provenance chip: {doc_chip!r}")
        _check_no_overflow(page, "step3_board_tr", failures)
        _check_contrast(page, "light/tr/board_bar", "#cfBoardBar", failures)

        # 5. Step 4: Run full flow -> Result side-by-side + difference + uncertainty + blind-test warning
        page.locator("#btnCfBoardRefresh").click()
        page.wait_for_selector("#cfViewResult:not(.hidden)", timeout=20000)
        page.wait_for_selector("#cfResultData:not(.hidden)", timeout=20000)
        page.wait_for_function("() => window.__dfChainFlow?.getState()?.lastResponse !== null", timeout=20000)

        st0 = page.evaluate("() => window.__dfChainFlow.getState()")
        if st0.get("stale") is not False:
            failures.append(f"ZN.2 initial result should not be stale: {st0.get('stale')}")
        r0 = st0["lastResponse"]
        if not r0 or not r0.get("without_board") or not r0.get("board"):
            failures.append("ZN.2 initial chain response missing without_board or board block")
        else:
            tbl_txt = (page.locator("#cfCompareTable").inner_text() or "").strip()
            for tok in ("Kartsız", "Kartlı", "Fark", "±", "ps", "ns"):
                if tok not in tbl_txt:
                    failures.append(f"ZN.2 TR result table missing {tok!r}")

            warn_card = page.locator("#cfBlindWarningCard")
            warn_txt = (warn_card.inner_text() or "").strip()
            for tok in ("KS.1", "KS.4", "KS.6", "FAIL"):
                if tok not in warn_txt:
                    failures.append(f"ZN.2 blind-test warning missing {tok!r}: {warn_txt!r}")
            pill_txt = (page.locator("#cfBlindStatusPill").inner_text() or "").strip()
            expected_pill = " · ".join(
                f"{bt['id']} {bt['status']}" for bt in (r0["result"]["timing"]["warning"].get("blind_tests") or [])
            )
            if pill_txt != expected_pill:
                failures.append(f"ZN.2 blind-test pill {pill_txt!r} != derived {expected_pill!r}")
            dyn_pill = page.evaluate(
                """() => {
                  const cf = window.__dfChainFlow;
                  const orig = cf.getState().lastResponse;
                  cf.renderBlindWarning({
                    message: { tr: 'Test', en: 'Test' },
                    blind_tests: [
                      { id: 'KS.1', status: 'PASS', deviation_2x2x3_pct: [-1.0, 1.0], n_points_2x2x3: 10, source: 'test' },
                      { id: 'KS.6', status: 'FAIL', deviation_2x2x3_pct: [-5.0, -2.0], n_points_2x2x3: 4, source: 'test' },
                    ],
                  }, []);
                  const updated = document.getElementById('cfBlindStatusPill')?.textContent?.trim() || '';
                  cf.renderBlindWarning(orig.result.timing.warning, orig.notes || []);
                  const restored = document.getElementById('cfBlindStatusPill')?.textContent?.trim() || '';
                  return { updated, restored };
                }"""
            )
            if dyn_pill["updated"] != "KS.1 PASS · KS.6 FAIL" or dyn_pill["restored"] != expected_pill:
                failures.append(f"ZN.2 blind-test pill did not update dynamically: {dyn_pill}")
            # Confirm warning sits beside the main result at 1366x768
            layout_chk = page.evaluate(
                """() => {
                  const m = document.querySelector('.cf-result-main')?.getBoundingClientRect();
                  const w = document.getElementById('cfBlindWarningCard')?.getBoundingClientRect();
                  return m && w ? { mainRight: m.right, warnLeft: w.left, warnTop: w.top, mainTop: m.top } : null;
                }"""
            )
            if not layout_chk or layout_chk["warnLeft"] < layout_chk["mainRight"] - 2:
                failures.append(f"ZN.2 blind-test warning not beside result at 1366x768: {layout_chk}")

            _check_no_overflow(page, "step4_result_tr", failures)
            _check_table_fits(page, "tr", failures)
            _check_contrast(page, "light/tr/result", "#chainFlowPanel", failures)
            shot(page, "ZN.2_result_tr_1366x768.png")

            # 6. Return to Board, widen det_in traces through the PCB editor inspector -> Result becomes stale
            page.locator("#btnCfResultEditBoard").click()
            page.wait_for_selector("#cfBoardBar:not(.hidden)", timeout=5000)

            det_ids = page.evaluate(
                "() => window.__dfPcbEditor.getDoc().tracks.filter((k) => k.net === 'det_in').map((k) => k.id)"
            )
            shorts_before = _shorts(page)
            if not det_ids:
                failures.append("ZN.2 no det_in tracks found on PCB document")
            else:
                for tid in det_ids:
                    page.evaluate(
                        "(id) => { const e = window.__dfPcbEditor; const trk = e.getDoc().tracks.find((k) => k.id === id); e.getView().selectEntity(trk); }",
                        tid,
                    )
                    w_inp = page.locator("#pcbInsp_width")
                    w_inp.wait_for(state="visible", timeout=5000)
                    # 20 % wider: enough to change R, L and C, and the board must stay free of new shorts
                    w_inp.fill(f"{float(w_inp.input_value()) * 1.2:.4f}")
                    w_inp.dispatch_event("change")
                shorts_after = _shorts(page)
                if shorts_after > shorts_before:
                    failures.append(f"ZN.2 widened det_in shorts the board: {shorts_before} -> {shorts_after}")

                page.wait_for_function("() => window.__dfChainFlow?.getState()?.stale === true", timeout=5000)
                if page.locator("#cfStaleBadge").is_hidden():
                    failures.append("ZN.2 #cfStaleBadge stayed hidden after widening det_in trace")
                if page.locator("#cfBoardStaleNote").is_hidden():
                    failures.append("ZN.2 #cfBoardStaleNote stayed hidden after widening det_in trace")
                shot(page, "ZN.2_board_stale_1366x768.png")

                # One-click refresh from the board bar
                page.locator("#btnCfBoardRefresh").click()
                page.wait_for_function(
                    "() => window.__dfChainFlow?.getState()?.stale === false && window.__dfChainFlow?.getState()?.activeStep === 'result'",
                    timeout=20000,
                )
                if not page.locator("#cfStaleBadge").is_hidden():
                    failures.append("ZN.2 #cfStaleBadge did not clear after one-click refresh")

                r1 = page.evaluate("() => window.__dfChainFlow.getState().lastResponse")
                l0, l1 = r0["board"]["inductance"]["value"], r1["board"]["inductance"]["value"]
                res0, res1 = r0["board"]["resistance"]["value"], r1["board"]["resistance"]["value"]
                c0, c1 = r0["board"]["capacitance"]["value"], r1["board"]["capacitance"]["value"]
                tr0, tr1 = r0["result"]["rise_time_10_90"]["value"], r1["result"]["rise_time_10_90"]["value"]
                d0, d1 = r0["result"]["board_delay"]["value"], r1["result"]["board_delay"]["value"]
                le0 = r0["result"]["timing"]["ctr_leading_edge_fwhm"]["value"]
                le1 = r1["result"]["timing"]["ctr_leading_edge_fwhm"]["value"]
                cfd0 = r0["result"]["timing"]["ctr_cfd_fwhm"]["value"]
                cfd1 = r1["result"]["timing"]["ctr_cfd_fwhm"]["value"]

                if not (l1 < l0):
                    failures.append(f"ZN.2 widening det_in must lower inductance: {l0} -> {l1} nH")
                if not (res1 < res0):
                    failures.append(f"ZN.2 widening det_in must lower resistance: {res0} -> {res1} Ohm")
                if not (c1 > c0):
                    failures.append(f"ZN.2 widening det_in must raise capacitance: {c0} -> {c1} pF")
                if not (tr1 < tr0):
                    failures.append(f"ZN.2 widening det_in must shorten rise time: {tr0} -> {tr1} ns")
                if not (d1 < d0):
                    failures.append(f"ZN.2 widening det_in must shorten board delay: {d0} -> {d1} ps")
                if le0 is not None and le1 is not None and not (le1 <= le0 + 1e-6):
                    failures.append(f"ZN.2 widening det_in must not worsen LE CTR: {le0} -> {le1} ps")
                if cfd0 is not None and cfd1 is not None and not (cfd1 <= cfd0 + 1e-6):
                    failures.append(f"ZN.2 widening det_in must not worsen CFD CTR: {cfd0} -> {cfd1} ps")

                # Confirm updated rise time is reflected in DOM table
                tbl_after = page.locator("#cfCompareTable").inner_text() or ""
                if f"{tr1:.3f} ns" not in tbl_after:
                    failures.append(f"ZN.2 refreshed rise time {tr1:.3f} ns not shown in result table")

            # 7. Switch to EN + dark theme -> verify translation, 1366x768 no overflow, and contrast
            page.locator("#btnLangEn").click()
            page.wait_for_timeout(150)
            strip_en = (page.locator("#chainFlowStrip").inner_text() or "").strip()
            for tok in ("Detector", "Preamplifier", "Board", "Result"):
                if tok not in strip_en:
                    failures.append(f"ZN.2 EN flow strip missing {tok!r}: {strip_en!r}")
            tbl_en = page.locator("#cfCompareTable").inner_text() or ""
            for tok in ("Without Board", "With Board", "Difference"):
                if tok not in tbl_en:
                    failures.append(f"ZN.2 EN result table missing {tok!r}")
            _check_no_overflow(page, "step4_result_en_light", failures)
            _check_table_fits(page, "en", failures)
            _check_contrast(page, "light/en/strip", "#chainFlowStrip", failures)
            _check_contrast(page, "light/en/result", "#chainFlowPanel", failures)
            shot(page, "ZN.2_result_en_1366x768.png")

            page.locator("#btnThemeToggle").click()
            page.wait_for_timeout(150)
            _check_no_overflow(page, "step4_result_en_dark", failures)
            _check_contrast(page, "dark/en/strip", "#chainFlowStrip", failures)
            _check_contrast(page, "dark/en/result", "#chainFlowPanel", failures)
            shot(page, "ZN.2_result_en_dark_1366x768.png")

            # 8. A value the project does not give is marked as a default, not as project data (both languages)
            page.locator("#btnCfStepDetector").click()
            page.evaluate(
                "() => { const e = window.dfGetProject().electronics; window.__rail = e.rail_v; delete e.rail_v; window.__dfChainFlow.syncFromActiveProject(); }"
            )
            kind = page.evaluate("() => document.getElementById('cfSrcPreamp').dataset.srcKind")
            note_en = page.locator("#cfDetNotice").inner_text()
            page.locator("#btnLangTr").click()
            note_tr = page.locator("#cfDetNotice").inner_text()
            if kind != "default" or "V_cc (V) = 3.3" not in note_en or "defaults" not in note_en or "varsayılan" not in note_tr:
                failures.append(f"ZN.2 default value not shown as a default: {kind!r} {note_en!r} {note_tr!r}")
            _check_no_overflow(page, "step1_defaults_tr_dark", failures)
            _check_contrast(page, "dark/tr/detector", "#chainFlowPanel", failures)
            shot(page, "ZN.2_defaults_tr_dark_1366x768.png")
            page.evaluate(
                "() => { window.dfGetProject().electronics.rail_v = window.__rail; window.__dfChainFlow.syncFromActiveProject(); }"
            )

            # Restore light theme and close flow panel
            page.locator("#btnThemeToggle").click()
            page.locator("#btnCfClose").click()
            page.wait_for_function(
                "() => document.getElementById('chainFlowPanel')?.classList.contains('hidden')",
                timeout=5000,
            )

        if errs:
            failures.append(f"ZN.2 browser errors: {errs}")
    finally:
        ctx.close()

    return failures


def main() -> int:
    from playwright.sync_api import sync_playwright

    from playwright_smoke import find_server_binary, launch_browser, wait_for_server

    repo = os.path.abspath(os.path.join(os.path.dirname(__file__), ".."))
    ap = argparse.ArgumentParser()
    ap.add_argument("--server")
    ap.add_argument("--port", type=int, default=8827)
    ap.add_argument("--shots", default=os.path.join(repo, ".agent", "zn2", "ekran"))
    a = ap.parse_args()
    base = f"http://127.0.0.1:{a.port}"
    proc = subprocess.Popen(
        [find_server_binary(repo, a.server), "--root", repo, "--port", str(a.port), "--no-open"],
        stdout=subprocess.DEVNULL,
        stderr=subprocess.DEVNULL,
    )
    try:
        wait_for_server(base)
        with sync_playwright() as p:
            browser = launch_browser(p)
            failures = run_chain_flow_step(browser, base, a.shots)
            browser.close()
    finally:
        proc.terminate()
        try:
            proc.wait(timeout=5)
        except Exception:
            proc.kill()

    for f in failures:
        print(f"  [FAIL] {f}")
    print("ZN2_CHAIN_FLOW_RESULT=" + ("FAIL" if failures else "PASS"))
    return 1 if failures else 0


if __name__ == "__main__":
    sys.exit(main())
