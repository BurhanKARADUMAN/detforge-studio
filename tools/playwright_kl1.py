#!/usr/bin/env python3
"""KL.1 Playwright verification: guided tour, Basic/All/recent/Ctrl+K tabs, and optional dark theme.

Runs standalone or from `tools/playwright_smoke.py`. Captures screenshots for every KL.1 item
at 1366x768 and checks TR/EN text, zero horizontal overflow, storage-blocked resilience,
light-theme color preservation, CSS-variable-only dark theme, and PCB EDA_THEME compliance.
"""

import argparse
import os
import subprocess
import sys


def _check_no_overflow(page, label: str, failures: list[str]) -> None:
    ov = page.evaluate(
        """() => ({
          sw: document.documentElement.scrollWidth,
          iw: window.innerWidth,
          bodySw: document.body.scrollWidth,
        })"""
    )
    if ov["sw"] > ov["iw"] + 1 or ov["bodySw"] > ov["iw"] + 1:
        failures.append(f"KL.1 overflow at 1366x768 ({label}): {ov}")


def run_kl1_step(browser, base_url: str, shots: str | None = None) -> list[str]:
    failures: list[str] = []
    if shots:
        os.makedirs(shots, exist_ok=True)

    def shot(page, filename: str) -> None:
        if shots:
            page.screenshot(path=os.path.join(shots, filename))

    # ------------------------------------------------------------------
    # (1) First-open guided tour (<= 5 steps, skippable, reopenable from Help)
    # ------------------------------------------------------------------
    ctx1 = browser.new_context(viewport={"width": 1366, "height": 768})
    try:
        page = ctx1.new_page()
        errs: list[str] = []
        page.on("pageerror", lambda e: errs.append(f"pageerror: {e}"))
        page.on("console", lambda m: errs.append(f"console.{m.type}: {m.text}") if m.type == "error" else None)

        page.goto(f"{base_url}/?lang=tr", wait_until="networkidle", timeout=30000)
        page.wait_for_selector("#tourCard:not(.hidden)", timeout=10000)
        step_count = page.evaluate("() => window.__dfUi?.TOUR_STEPS?.length || 0")
        if not (1 <= step_count <= 5):
            failures.append(f"KL.1 tour step count must be 1..5, got {step_count}")
        badge_1 = (page.locator("#tourStepBadge").inner_text() or "").strip()
        if badge_1 != f"1 / {step_count}":
            failures.append(f"KL.1 tour initial badge expected '1 / {step_count}', got {badge_1!r}")
        title_tr = (page.locator("#tourStepTitle").inner_text() or "").strip()
        if not title_tr:
            failures.append("KL.1 tour TR step 1 title is empty")
        _check_no_overflow(page, "tour_tr", failures)
        shot(page, "KL.1_tour_tr.png")

        # Step forward and backward
        page.locator("#btnTourNext").click()
        badge_2 = (page.locator("#tourStepBadge").inner_text() or "").strip()
        if badge_2 != f"2 / {step_count}":
            failures.append(f"KL.1 tour step 2 badge expected '2 / {step_count}', got {badge_2!r}")
        page.locator("#btnTourPrev").click()
        if (page.locator("#tourStepBadge").inner_text() or "").strip() != f"1 / {step_count}":
            failures.append("KL.1 tour Back button did not return to step 1")

        # Switch language to EN while tour is open
        page.locator("#btnLangEn").click()
        page.wait_for_timeout(150)
        title_en = (page.locator("#tourStepTitle").inner_text() or "").strip()
        if not title_en or title_en == title_tr:
            failures.append(f"KL.1 tour EN title did not translate: tr={title_tr!r}, en={title_en!r}")
        _check_no_overflow(page, "tour_en", failures)
        shot(page, "KL.1_tour_en.png")

        # Skip tour -> stays closed after reload
        page.locator("#btnTourSkip").click()
        page.wait_for_function("() => document.getElementById('tourCard')?.classList.contains('hidden')", timeout=5000)
        page.reload(wait_until="networkidle", timeout=30000)
        page.wait_for_timeout(300)
        if page.locator("#tourCard").is_visible():
            failures.append("KL.1 tour reopened automatically after being skipped")

        # Reopen tour from Help menu and complete all steps
        page.locator("#btnHelpMenu").click()
        page.wait_for_selector("#helpPopover:not(.hidden)", timeout=5000)
        page.locator("#btnStartTour").click()
        page.wait_for_selector("#tourCard:not(.hidden)", timeout=5000)
        for idx in range(step_count):
            expected_badge = f"{idx + 1} / {step_count}"
            got_badge = (page.locator("#tourStepBadge").inner_text() or "").strip()
            if got_badge != expected_badge:
                failures.append(f"KL.1 tour step {idx + 1} badge mismatch: {got_badge!r}")
            page.locator("#btnTourNext").click()
        page.wait_for_function("() => document.getElementById('tourCard')?.classList.contains('hidden')", timeout=5000)

        if errs:
            failures.append(f"KL.1 tour errors: {errs}")
    finally:
        ctx1.close()

    # (1b) Storage unavailable / blocked must throw zero errors
    ctx_nostore = browser.new_context(viewport={"width": 1366, "height": 768})
    try:
        # Playwright Python executes add_init_script as a raw JS program (not an invoked callback),
        # so wrap in an IIFE to actually install the throwing localStorage getter before page load.
        ctx_nostore.add_init_script(
            """(() => {
              Object.defineProperty(window, 'localStorage', {
                configurable: true,
                get() { throw new DOMException('Storage disabled for test', 'SecurityError'); }
              });
            })();"""
        )
        page = ctx_nostore.new_page()
        errs = []
        page.on("pageerror", lambda e: errs.append(f"pageerror: {e}"))
        page.on("console", lambda m: errs.append(f"console.{m.type}: {m.text}") if m.type == "error" else None)

        page.goto(f"{base_url}/?lang=tr", wait_until="networkidle", timeout=30000)
        storage_probe = page.evaluate(
            """() => {
              try {
                window.localStorage.getItem('df_studio_tour_done');
                return { threw: false, name: null, message: null };
              } catch (e) {
                return { threw: true, name: e?.name || null, message: String(e?.message || e) };
              }
            }"""
        )
        if not storage_probe.get("threw") or storage_probe.get("name") != "SecurityError":
            failures.append(
                f"KL.1 (1b) expected window.localStorage access to throw SecurityError, got {storage_probe}"
            )
        page.wait_for_selector("#tourCard:not(.hidden)", timeout=10000)
        page.locator("#btnTourNext").click()
        page.locator("#btnTourSkip").click()
        page.wait_for_function("() => document.getElementById('tourCard')?.classList.contains('hidden')", timeout=5000)
        page.locator("#btnHelpMenu").click()
        page.locator("#btnStartTour").click()
        page.wait_for_selector("#tourCard:not(.hidden)", timeout=5000)
        page.locator("#btnTourSkip").click()
        page.locator("#btnLangEn").click()
        page.locator("#btnThemeToggle").click()
        page.locator('.tab[data-tab="mca"]').click()
        page.wait_for_timeout(150)
        nostore_state = page.evaluate(
            """() => ({
              lang: document.documentElement.lang,
              theme: document.documentElement.dataset.theme || null,
              mcaActive: document.getElementById('tab-mca')?.classList.contains('active') || false,
              recent: window.__dfUi?.getRecentTabs?.() || [],
            })"""
        )
        if (
            nostore_state.get("lang") != "en"
            or nostore_state.get("theme") != "dark"
            or not nostore_state.get("mcaActive")
            or (nostore_state.get("recent") or [None])[0] != "mca"
        ):
            failures.append(f"KL.1 (1b) UI state degraded with blocked localStorage: {nostore_state}")
        if errs:
            failures.append(f"KL.1 blocked-localStorage errors: {errs}")
    finally:
        ctx_nostore.close()

    # ------------------------------------------------------------------
    # (2) Tabs: Basic & All view (no tabs deleted), recent on top, Ctrl+K search
    # ------------------------------------------------------------------
    ctx2 = browser.new_context(viewport={"width": 1366, "height": 768})
    try:
        page = ctx2.new_page()
        errs = []
        page.on("pageerror", lambda e: errs.append(f"pageerror: {e}"))
        page.on("console", lambda m: errs.append(f"console.{m.type}: {m.text}") if m.type == "error" else None)

        page.goto(f"{base_url}/?lang=tr&tour=0", wait_until="networkidle", timeout=30000)
        page.wait_for_timeout(300)

        basic_chk = page.evaluate(
            """() => {
              const allTabs = Array.from(document.querySelectorAll('.tabbar .tab[data-tab]'));
              const visTabs = allTabs.filter((el) => !el.classList.contains('tab-cat-hidden')).map((el) => el.dataset.tab);
              return {
                total: allTabs.length,
                visible: visTabs,
                basicActive: document.getElementById('catBtnBasic')?.classList.contains('active') || false,
              };
            }"""
        )
        if basic_chk["total"] != 22:
            failures.append(f"KL.1 expected all 22 tabs preserved in DOM, found {basic_chk['total']}")
        if not basic_chk["basicActive"] or len(basic_chk["visible"]) != 6:
            failures.append(f"KL.1 default Basic view unexpected: {basic_chk}")
        _check_no_overflow(page, "tabs_basic_init", failures)

        # Switch to All (22) view
        page.locator("#catBtnAll").click()
        page.wait_for_timeout(150)
        vis_all = page.evaluate(
            "() => Array.from(document.querySelectorAll('.tabbar .tab[data-tab]')).filter((el) => !el.classList.contains('tab-cat-hidden')).length"
        )
        if vis_all != 22:
            failures.append(f"KL.1 All view expected 22 visible tabs, got {vis_all}")
        _check_no_overflow(page, "tabs_all", failures)
        shot(page, "KL.1_tabs_all.png")

        # Return to Basic view and visit tabs to verify recent-on-top ordering
        page.locator("#catBtnBasic").click()
        page.wait_for_timeout(120)
        for tb in ("mca", "calib", "sweep"):
            page.locator(f'.tabbar .tab[data-tab="{tb}"]').click()
            page.wait_for_timeout(150)

        rec_chk = page.evaluate(
            """() => {
              const bar = document.getElementById('recentTabsBar');
              const chips = Array.from(document.querySelectorAll('#recentTabsList .recent-tab-chip')).map((el) => el.dataset.recentTab);
              const leftOf = (k) => document.querySelector(`.tabbar .tab[data-tab="${k}"]`)?.getBoundingClientRect().left ?? 99999;
              const ordOf = (k) => Number(document.querySelector(`.tabbar .tab[data-tab="${k}"]`)?.style.order || 0);
              return {
                barVisible: bar && !bar.classList.contains('hidden'),
                chips,
                ordSweep: ordOf('sweep'),
                ordCalib: ordOf('calib'),
                ordMca: ordOf('mca'),
                leftSweep: leftOf('sweep'),
                leftCalib: leftOf('calib'),
                leftMca: leftOf('mca'),
              };
            }"""
        )
        if not rec_chk["barVisible"] or rec_chk["chips"][:3] != ["sweep", "calib", "mca"]:
            failures.append(f"KL.1 recent tabs bar order mismatch: {rec_chk}")
        if not (rec_chk["ordSweep"] < rec_chk["ordCalib"] < rec_chk["ordMca"] and rec_chk["leftSweep"] < rec_chk["leftCalib"] < rec_chk["leftMca"]):
            failures.append(f"KL.1 recent tabs not placed first in tabbar: {rec_chk}")
        _check_no_overflow(page, "tabs_basic_recent", failures)
        shot(page, "KL.1_tabs_basic_recent.png")

        # Ctrl+K search palette: recent tabs on top, filter & jump to tab hidden in Basic view
        page.keyboard.press("Control+k")
        page.wait_for_selector("#tabSearchModal:not(.hidden)", timeout=5000)
        top_items = page.evaluate(
            "() => Array.from(document.querySelectorAll('#tabSearchList .tab-search-item')).slice(0, 3).map((el) => el.dataset.searchTab)"
        )
        if top_items != ["sweep", "calib", "mca"]:
            failures.append(f"KL.1 Ctrl+K empty search expected recent tabs on top, got {top_items}")

        page.fill("#inpTabSearch", "pcb")
        page.wait_for_timeout(100)
        shot(page, "KL.1_ctrl_k_search.png")
        page.keyboard.press("Enter")
        page.wait_for_function("() => document.getElementById('tabSearchModal')?.classList.contains('hidden')", timeout=5000)
        if not page.locator("#tab-pcb").is_visible():
            failures.append("KL.1 Ctrl+K Enter did not navigate to #tab-pcb")

        # Turkish search query -> Neutron tab
        page.keyboard.press("Control+k")
        page.wait_for_selector("#tabSearchModal:not(.hidden)", timeout=5000)
        page.fill("#inpTabSearch", "nötron")
        page.wait_for_timeout(100)
        page.keyboard.press("Enter")
        page.wait_for_timeout(150)
        if not page.locator("#tab-neutron").is_visible():
            failures.append("KL.1 Ctrl+K Turkish query 'nötron' did not navigate to #tab-neutron")

        # EN search query -> Optics tab
        page.locator("#btnLangEn").click()
        page.wait_for_timeout(150)
        page.keyboard.press("Control+k")
        page.wait_for_selector("#tabSearchModal:not(.hidden)", timeout=5000)
        page.fill("#inpTabSearch", "optics")
        page.wait_for_timeout(100)
        page.keyboard.press("Enter")
        page.wait_for_timeout(150)
        if not page.locator("#tab-optics").is_visible():
            failures.append("KL.1 Ctrl+K EN query 'optics' did not navigate to #tab-optics")
        _check_no_overflow(page, "tabs_after_ctrl_k", failures)

        if errs:
            failures.append(f"KL.1 tabs/Ctrl+K errors: {errs}")
    finally:
        ctx2.close()

    # ------------------------------------------------------------------
    # (3) Optional dark theme: CSS variables only, light default pixel-unchanged, EDA_THEME intact
    # ------------------------------------------------------------------
    ctx3 = browser.new_context(viewport={"width": 1366, "height": 768})
    try:
        page = ctx3.new_page()
        errs = []
        page.on("pageerror", lambda e: errs.append(f"pageerror: {e}"))
        page.on("console", lambda m: errs.append(f"console.{m.type}: {m.text}") if m.type == "error" else None)

        page.goto(f"{base_url}/?lang=tr&tour=0", wait_until="networkidle", timeout=30000)
        page.wait_for_timeout(300)

        light_snap = page.evaluate(
            """() => {
              const cs = (sel) => getComputedStyle(document.querySelector(sel));
              return {
                themeAttr: document.documentElement.dataset.theme || null,
                bodyBg: cs('body').backgroundColor,
                bodyFg: cs('body').color,
                ribbonBg: cs('.cat-ribbon').backgroundColor,
                activeCatBg: cs('.cat-btn.active').backgroundColor,
                tabbarBg: cs('.tabbar').backgroundColor,
                statusBg: cs('.statusbar').backgroundColor,
              };
            }"""
        )
        want_light = {
            "themeAttr": None,
            "bodyBg": "rgb(237, 241, 246)",
            "bodyFg": "rgb(15, 23, 42)",
            "ribbonBg": "rgb(255, 255, 255)",
            "activeCatBg": "rgb(15, 93, 168)",
            "tabbarBg": "rgb(244, 247, 251)",
            "statusBg": "rgb(226, 232, 240)",
        }
        if light_snap != want_light:
            failures.append(f"KL.1 default light theme colors changed: got={light_snap}, want={want_light}")
        _check_no_overflow(page, "light_1366x768", failures)
        shot(page, "KL.1_light_1366x768.png")

        # Verify dark theme rules in CSSOM only override CSS variables (--*)
        css_vars_only = page.evaluate(
            """() => {
              const bad = [];
              let foundDark = false;
              for (const sheet of Array.from(document.styleSheets)) {
                let rules;
                try { rules = sheet.cssRules; } catch { continue; }
                for (const r of Array.from(rules || [])) {
                  const sel = r.selectorText || '';
                  if (sel.includes('data-theme="dark"') || sel.includes("data-theme='dark'")) {
                    foundDark = true;
                    for (let i = 0; i < r.style.length; i++) {
                      const prop = r.style[i];
                      if (!prop.startsWith('--')) bad.push(`${sel}: ${prop}`);
                    }
                  }
                }
              }
              return { foundDark, bad };
            }"""
        )
        if not css_vars_only["foundDark"] or css_vars_only["bad"]:
            failures.append(f"KL.1 dark theme must use CSS variables only: {css_vars_only}")

        # Toggle to dark theme
        page.locator("#btnThemeToggle").click()
        page.wait_for_timeout(200)
        dark_snap = page.evaluate(
            """() => {
              const cs = (sel) => getComputedStyle(document.querySelector(sel));
              return {
                themeAttr: document.documentElement.dataset.theme || null,
                pressed: document.getElementById('btnThemeToggle')?.getAttribute('aria-pressed'),
                bodyBg: cs('body').backgroundColor,
                bodyFg: cs('body').color,
                ribbonBg: cs('.cat-ribbon').backgroundColor,
              };
            }"""
        )
        if (
            dark_snap["themeAttr"] != "dark"
            or dark_snap["pressed"] != "true"
            or dark_snap["bodyBg"] != "rgb(11, 17, 27)"
            or dark_snap["bodyFg"] != "rgb(241, 245, 249)"
            or dark_snap["ribbonBg"] != "rgb(19, 28, 43)"
        ):
            failures.append(f"KL.1 dark theme computed colors unexpected: {dark_snap}")
        _check_no_overflow(page, "dark_1366x768", failures)
        shot(page, "KL.1_dark_1366x768.png")

        # PCB EDA_THEME (#0b0f14) remains intact in dark theme
        page.keyboard.press("Control+k")
        page.wait_for_selector("#tabSearchModal:not(.hidden)", timeout=5000)
        page.fill("#inpTabSearch", "pcb")
        page.keyboard.press("Enter")
        page.wait_for_selector("#pcbEditorHost .pcb-ed-topbar", timeout=10000)
        pcb_bg = page.evaluate("() => getComputedStyle(document.getElementById('pcbEditorHost')).backgroundColor")
        if pcb_bg != "rgb(11, 15, 20)":
            failures.append(f"KL.1 PCB EDA_THEME background changed in dark theme: {pcb_bg}")
        _check_no_overflow(page, "dark_pcb_1366x768", failures)

        # Toggle back to light theme -> exact pixel-identical light colors restored
        page.locator("#btnThemeToggle").click()
        page.wait_for_timeout(150)
        restored = page.evaluate(
            """() => {
              const cs = (sel) => getComputedStyle(document.querySelector(sel));
              return {
                themeAttr: document.documentElement.dataset.theme || null,
                bodyBg: cs('body').backgroundColor,
                bodyFg: cs('body').color,
                ribbonBg: cs('.cat-ribbon').backgroundColor,
                tabbarBg: cs('.tabbar').backgroundColor,
                statusBg: cs('.statusbar').backgroundColor,
              };
            }"""
        )
        for k in ("themeAttr", "bodyBg", "bodyFg", "ribbonBg", "tabbarBg", "statusBg"):
            if restored[k] != want_light[k]:
                failures.append(f"KL.1 light restore mismatch on {k}: got={restored[k]!r}, want={want_light[k]!r}")

        if errs:
            failures.append(f"KL.1 theme errors: {errs}")
    finally:
        ctx3.close()

    return failures


def main() -> int:
    from playwright.sync_api import sync_playwright

    from playwright_contrast import run_contrast_step
    from playwright_smoke import find_server_binary, launch_browser, wait_for_server

    repo = os.path.abspath(os.path.join(os.path.dirname(__file__), ".."))
    ap = argparse.ArgumentParser()
    ap.add_argument("--server")
    ap.add_argument("--port", type=int, default=8823)
    ap.add_argument("--shots", default=os.path.join(repo, ".agent", "kl1", "ekran"))
    ap.add_argument("--skip-contrast", action="store_true")
    a = ap.parse_args()
    base = f"http://127.0.0.1:{a.port}"
    proc = subprocess.Popen(
        [find_server_binary(repo, a.server), "--port", str(a.port)],
        cwd=repo,
        stdout=subprocess.DEVNULL,
        stderr=subprocess.DEVNULL,
    )
    try:
        wait_for_server(base)
        with sync_playwright() as p:
            browser = launch_browser(p)
            failures = run_kl1_step(browser, base, a.shots)
            if not a.skip_contrast:
                failures += run_contrast_step(browser, base, a.shots, theme="light")
                failures += run_contrast_step(browser, base, a.shots, theme="dark")
            browser.close()
    finally:
        proc.terminate()
        proc.wait(timeout=10)
    for f in failures:
        print(f"  [ASSERT] {f}")
    print(f"PLAYWRIGHT_KL1_RESULT={'FAIL' if failures else 'PASS'}")
    return 1 if failures else 0


if __name__ == "__main__":
    sys.stdout.reconfigure(encoding="utf-8", errors="replace")
    sys.exit(main())
