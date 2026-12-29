#!/usr/bin/env python3
"""End-to-end acceptance of board simulation on a SiPM + TIA carrier (SM.6).

Places a deliberately thin supply trace (`V_SUP_THIN`, 0.15 mm) and a hot LDO regulator (`U_REG`,
5.0 V -> 1.8 V at 0.22 A, max 0.5 A, 0.729 W loss) beside `D_SIPM` on the built-in 2-layer SiPM +
TIA carrier board. Both the DC rail `V_SUP_THIN` (`U_REG.1` -> `TP_SUP.1`) and the `U_REG`
power-tree branch use the exact same 0.22 A / 1.8 V operating point.

Explicit scenario assumption: `V_SUP_THIN` terminates at isolated test pad `TP_SUP.1` and is NOT
electrically connected to the SiPM bias net on the carrier board; its copper drop is manually
mapped onto SiPM overvoltage (`V_ov`) via `role="supply"` to exercise the supply-drop coupling path.

Drives the live browser Simulation panel (`#pcbEdSim`) through Drop, Power tree, Heat, SiPM, and
Advice:
  1. Verifies the panel shows the voltage drop, thermal hotspot, and SiPM gain/CTR degradation.
  2. Compares DetForge's DC, power-tree, thermal, and SiPM operating-point outputs against
     independent pure-Python reference solvers (`tools/sim_independent_check.py`) within
     pre-registered tolerances. (Independent Python comparison of CTR and energy peak is NOT
     MEASURED; those are checked for post-advice improvement direction only.)
  3. Applies verified DC, Thermal, and Power-tree recommendations through the panel UI.
  4. Re-solves and verifies all three quantities (drop, hotspot & SiPM temperature, and SiPM
     gain/CTR) move in the right direction and still agree with the independent Python solver.

All board/load/thermal inputs below are illustrative, not physical measurements.
Called by `playwright_smoke.py`; also runs alone: `python tools/playwright_sim_e2e.py [--shots DIR]`.
"""

import argparse
import copy
import json
import os
import shutil
import subprocess
import sys
import tempfile

from playwright_parts import REPO, _start
from sim_independent_check import (
    TOL_DC_WIDEN_RATIO_REL,
    compare_dc,
    compare_power_tree,
    compare_sipm,
    compare_thermal,
    rel_err,
    run_self_tests,
    solve_dc_independent,
    solve_power_tree_independent,
    solve_sipm_independent,
    solve_thermal_independent,
)

# Illustrative inputs (not measurements).
# Single consistent operating point: U_REG (5.0 V -> 1.8 V, max 0.5 A) supplies the exact same
# 0.22 A drawn along V_SUP_THIN from U_REG.1 to TP_SUP.1 (LDO loss = 0.729 W, Buck loss = 0.059 W).
THIN_TRACE_W_MM = 0.15
LDO_VIN_V = 5.0
LDO_VOUT_V = 1.8
LDO_MAX_CURRENT_A = 0.5
LDO_LOAD_A = 0.22
RAIL_CURRENT_A = LDO_LOAD_A
RAIL_VOLTAGE_V = LDO_VOUT_V
COPPER_TEMP_DC_C = 55.0
VIA_PLATING_MM = 0.025

LDO_IQ_A = 0.005
LDO_DROPOUT_V = 1.0
LDO_THETA_JA = 50.0
BUCK_EFF = 0.88
BUCK_DROPOUT_V = 0.5
BUCK_IQ_A = 0.001

# Explicit scenario assumption: V_SUP_THIN terminates at isolated test pad TP_SUP.1 (not wired to
# the SiPM bias net on the carrier board); its copper voltage drop is manually mapped onto SiPM
# overvoltage via role="supply" to exercise the supply-drop coupling path.
SUPPLY_DROP_MAPPING_ASSUMPTION = (
    "Manual scenario mapping: V_SUP_THIN (U_REG.1 -> isolated test pad TP_SUP.1) is not "
    "electrically connected to the SiPM bias circuit; its drop is subtracted from V_ov via "
    "role='supply' as an explicit test assumption."
)

AMBIENT_C = 25.0
H_CONV_W_M2K = 15.0  # Inside Bergman/Incropera Table 1.1 free convection in gases [2, 25]
EMISSIVITY = 0.85
COPPER_K = 385.0
DIEL_K_XY = 0.8
DIEL_K_Z = 0.3
TIA_POWER_W = 0.12
PART_THETA_JB = 35.0
DCR_DOUBLING_K = 8.0


def build_faulty_sipm_tia_doc(base_doc):
    """Adds a hot regulator (`U_REG`) beside `D_SIPM` and a 0.15 mm supply trace (`V_SUP_THIN`)."""
    doc = copy.deepcopy(base_doc)
    doc["nets"].append({"id": "net-vsup-thin", "name": "V_SUP_THIN", "class": "default"})
    doc["footprints"]["LDO_REG"] = {
        "name": "LDO_REG",
        "description": "Illustrative SMD regulator package for SM.6 acceptance",
        "courtyard": {"min_x": -2.0, "min_y": -2.2, "max_x": 2.0, "max_y": 1.5},
        "pads": [{
            "num": "1",
            "kind": "smd",
            "shape": "rect",
            "x": 0.0,
            "y": -1.7,
            "rot": 0.0,
            "w": 0.6,
            "h": 0.6,
            "layers": ["F.Cu", "F.Mask", "F.Paste"],
        }],
    }
    doc["footprints"]["TP_SUP_PAD"] = {
        "name": "TP_SUP_PAD",
        "description": "Illustrative supply feed tap pad for SM.6 acceptance",
        "courtyard": {"min_x": -0.8, "min_y": -0.8, "max_x": 0.8, "max_y": 0.8},
        "pads": [{
            "num": "1",
            "kind": "smd",
            "shape": "rect",
            "x": 0.0,
            "y": 0.0,
            "rot": 0.0,
            "w": 0.6,
            "h": 0.6,
            "layers": ["F.Cu", "F.Mask", "F.Paste"],
        }],
    }
    doc["parts"].extend([
        {
            "id": "part-u-reg",
            "refdes": "U_REG",
            "value": "LDO 1.8V",
            "footprint_ref": "LDO_REG",
            "x": 10.5,
            "y": 6.5,
            "rot": 0.0,
            "side": "top",
            "locked": False,
            "pad_nets": {"1": "V_SUP_THIN"},
        },
        {
            "id": "part-tp-sup",
            "refdes": "TP_SUP",
            "value": "TP",
            "footprint_ref": "TP_SUP_PAD",
            "x": 26.5,
            "y": 2.0,
            "rot": 0.0,
            "side": "top",
            "locked": False,
            "pad_nets": {"1": "V_SUP_THIN"},
        },
    ])
    doc["tracks"].extend([
        {
            "id": "trk-vsup-1",
            "net": "V_SUP_THIN",
            "layer": "F.Cu",
            "width": THIN_TRACE_W_MM,
            "a": [10.5, 4.8],
            "b": [10.5, 2.0],
        },
        {
            "id": "trk-vsup-2",
            "net": "V_SUP_THIN",
            "layer": "F.Cu",
            "width": THIN_TRACE_W_MM,
            "a": [10.5, 2.0],
            "b": [26.5, 2.0],
        },
    ])
    return doc


def _sensor_manifest_params(component_id):
    sensors_root = os.path.join(REPO, "library", "sensors")
    for name in os.listdir(sensors_root):
        path = os.path.join(sensors_root, name, "component.json")
        if os.path.isfile(path):
            with open(path, encoding="utf-8") as fh:
                data = json.load(fh)
            if data.get("id") == component_id:
                return data["parameters"]
    raise FileNotFoundError(f"sensor '{component_id}' not found in library/sensors")


def _scenario_metrics(det_resp, scenario_id):
    sc = next(s for s in det_resp["scenarios"] if s["id"] == scenario_id)
    return {m["key"]: m["range"][0] for m in sc["metrics"] if m.get("range")}


def run_sim_e2e_step(browser, server_bin, port, shots=None):
    """Runs SM.6 end-to-end acceptance; returns the list of failures (empty = pass)."""
    failures = []
    # Run pure-Python independent solver self-tests (CG convergence, non-positive curvature,
    # residual & source-face current balance vs Galerkin orthogonality).
    failures.extend(run_self_tests())
    if RAIL_CURRENT_A != LDO_LOAD_A or RAIL_CURRENT_A > LDO_MAX_CURRENT_A or RAIL_VOLTAGE_V != LDO_VOUT_V:
        failures.append(
            f"SM.6 operating-point mismatch: rail=({RAIL_VOLTAGE_V}V, {RAIL_CURRENT_A}A) "
            f"vs LDO=({LDO_VOUT_V}V, {LDO_LOAD_A}A, max={LDO_MAX_CURRENT_A}A)"
        )
    tmp = tempfile.mkdtemp(prefix="df_sim_e2e_")
    root = os.path.join(tmp, "root")
    os.makedirs(root)
    for d in ("examples", "library", "calibration", "validation"):
        shutil.copytree(
            os.path.join(REPO, d),
            os.path.join(root, d),
            ignore=shutil.ignore_patterns("user_parts", "user_projects"),
        )
    proc, port = _start(server_bin, port, root, os.path.join(tmp, "settings", "parts_settings.json"))
    context = page = None

    def check(name, ok, detail=""):
        if not ok:
            failures.append(f"SM.6 {name}: {detail}")
        return bool(ok)

    try:
        base = f"http://127.0.0.1:{port}"
        context = browser.new_context(viewport={"width": 1366, "height": 768})
        page = context.new_page()
        page.set_default_timeout(20000)
        page.on("pageerror", lambda e: failures.append(f"SM.6 page error: {e}"))
        page.on("console", lambda m: failures.append(f"SM.6 console: {m.text}") if m.type == "error" else None)
        page.on("response", lambda r: failures.append(f"SM.6 HTTP {r.status} {r.url}") if r.status >= 400 else None)

        def shot(name):
            if shots:
                os.makedirs(shots, exist_ok=True)
                page.screenshot(path=os.path.join(shots, f"SM.6_{name}.png"))

        def js(expr, arg=None):
            return page.evaluate(
                "(arg) => { const e = window.__dfPcbEditor, d = e.getDoc(), v = e.getView(), s = e.getSim();"
                f" return ({expr}); }}",
                arg,
            )

        def raw():
            return json.loads(js("JSON.stringify(d.raw)"))

        def fill(values):
            for path, value in values.items():
                field = page.locator(f'#pcbSimBody [data-f="{path}"]')
                if field.evaluate("e => e.tagName") == "SELECT":
                    field.select_option(value)
                else:
                    field.fill(value)
                    field.press("Tab")

        def tab(name):
            page.click(f'#pcbEdSim [data-sim-tab="{name}"]')

        def solve():
            with page.expect_response(
                lambda r: "/api/pcb/sim/" in r.url and r.request.method == "POST",
                timeout=120000,
            ) as got:
                page.click("#pcbSimRun")
            answer = got.value.json()
            page.wait_for_function("() => !window.__dfPcbEditor.getSim().busy", timeout=120000)
            return answer

        def errors():
            return page.locator(".pcb-sim-errors").inner_text() if page.locator(".pcb-sim-errors").count() else ""

        def drc_error_count(doc_obj):
            clean = {k: v for k, v in doc_obj.items() if k != "simulation"}
            resp = page.request.post(
                f"{base}/api/pcb-doc/convert",
                data={"mode": "drc", "doc": clean},
            ).json()
            return resp["drc"]["summary"]["error_count"]

        def table_metric_row(metric_key):
            return page.eval_on_selector(
                f'#pcbSimMetrics tbody tr[data-metric="{metric_key}"]',
                "tr => [...tr.cells].map((c) => c.textContent)",
            )

        # 1) Open workbench, switch to PCB editor, inject thin trace + hot regulator on tia_carrier
        page.goto(f"{base}/?lang=en", wait_until="networkidle", timeout=30000)
        page.click("#btnLangEn")
        page.click("#catBtnAll")
        page.click('.tab[data-tab="pcb"]')
        page.wait_for_function("() => (window.__dfPcbEditor?.getDoc()?.parts?.length || 0) >= 4", timeout=30000)
        skip = page.get_by_role("button", name="Skip", exact=True)
        if skip.is_visible():
            skip.click()

        chain_req = page.evaluate("() => window.__dfChainFlow.detectorRequest()")
        sensor_params = _sensor_manifest_params(chain_req["sensor"]["component_id"])
        bias_v = float(chain_req["sensor"]["bias_v"])
        t0_c = float(chain_req["sensor"]["temperature_k"]) - 273.15

        faulty_doc = build_faulty_sipm_tia_doc(raw())
        js("(e.loadDoc(arg), e.fit(), 0)", faulty_doc)
        page.wait_for_function("() => window.__dfPcbEditor.getDoc().parts.some((p) => p.refdes === 'U_REG')", timeout=10000)
        n_drc_before = drc_error_count(raw())
        check("faulty board starts with 0 DRC errors", n_drc_before == 0, n_drc_before)

        # 2) BEFORE ADVICE: Drop tab
        page.click("#pcbEdSimBtn")
        page.wait_for_selector("#pcbEdSim", state="visible")
        fill({"rails.0.net": "V_SUP_THIN"})
        fill({
            "rails.0.sources.0.pad": "U_REG.1",
            "rails.0.sources.0.voltage_v": str(RAIL_VOLTAGE_V),
            "rails.0.loads.0.pad": "TP_SUP.1",
            "rails.0.loads.0.current_a": str(RAIL_CURRENT_A),
            "copper.temperature_c": str(COPPER_TEMP_DC_C),
            "copper.via_plating_mm": str(VIA_PLATING_MM),
        })
        dc_before = solve()
        check("before DC solved cleanly", errors() == "" and js("s.map?.kind") == "voltage", errors())
        drop_before_mv = dc_before["loads"][0]["drop_mv"][1]
        dc_cell_before = page.locator(".pcb-sim-table td").first.inner_text()
        check("panel displays before drop", "mV" in dc_cell_before and abs(float(dc_cell_before.split()[0]) - drop_before_mv) <= 1e-2 * drop_before_mv, (dc_cell_before, drop_before_mv))
        shot("before_dc")

        dc_cfg = {
            "net": "V_SUP_THIN",
            "sources": [{"pad": "U_REG.1", "voltage_v": RAIL_VOLTAGE_V}],
            "loads": [{"pad": "TP_SUP.1", "current_a": RAIL_CURRENT_A}],
            "temperature_c": COPPER_TEMP_DC_C,
        }
        doc_before = raw()
        py_dc_before = solve_dc_independent(doc_before, dc_cfg)
        f_dc_b, _ = compare_dc(dc_before, py_dc_before, "before")
        failures.extend(f_dc_b)

        # 3) BEFORE ADVICE: Power tree (hot LDO)
        tab("power")
        page.click('#pcbSimBody [data-sim-add="power.sources"]')
        fill({"power.sources.0.id": "J_IN", "power.sources.0.voltage_v": str(LDO_VIN_V), "power.sources.0.max_current_a": "1"})
        page.click('#pcbSimBody [data-sim-add="power.regulators"]')
        fill({"power.regulators.0.id": "U_REG", "power.regulators.0.upstream": "J_IN"})
        fill({"power.regulators.0.kind": "ldo"})
        fill({
            "power.regulators.0.vout_v": str(LDO_VOUT_V),
            "power.regulators.0.max_current_a": str(LDO_MAX_CURRENT_A),
            "power.regulators.0.quiescent_current_a": str(LDO_IQ_A),
            "power.regulators.0.dropout_v": str(LDO_DROPOUT_V),
            "power.regulators.0.theta_ja_k_w": str(LDO_THETA_JA),
        })
        page.click('#pcbSimBody [data-sim-add="power.loads"]')
        fill({
            "power.loads.0.id": "V_SUP_THIN_LOAD",
            "power.loads.0.upstream": "U_REG",
            "power.loads.0.current_a": str(LDO_LOAD_A),
        })
        fill({"power.ambient_c": str(AMBIENT_C)})
        pt_before = solve()
        check("before power tree solved cleanly", errors() == "" and not pt_before["violations"], (errors(), pt_before.get("violations")))
        reg_iout_a = pt_before["regulators"][0]["output_current_a"][1]
        check("U_REG output current matches V_SUP_THIN DC current", abs(reg_iout_a - RAIL_CURRENT_A) <= 1e-12, (reg_iout_a, RAIL_CURRENT_A))
        ldo_loss_w = pt_before["regulators"][0]["loss_w"][1]
        expected_ldo_loss_w = (LDO_VIN_V - LDO_VOUT_V) * LDO_LOAD_A + LDO_VIN_V * LDO_IQ_A
        check("U_REG LDO loss matches operating point", abs(ldo_loss_w - expected_ldo_loss_w) <= 1e-12, (ldo_loss_w, expected_ldo_loss_w))
        pt_cfg_before = {
            "sources": [{"id": "J_IN", "voltage_v": LDO_VIN_V, "max_current_a": 1.0}],
            "regulators": [{
                "id": "U_REG", "upstream": "J_IN", "kind": "ldo", "vout_v": LDO_VOUT_V,
                "max_current_a": LDO_MAX_CURRENT_A, "quiescent_current_a": LDO_IQ_A, "dropout_v": LDO_DROPOUT_V,
                "theta_ja_k_w": LDO_THETA_JA,
            }],
            "loads": [{"id": "V_SUP_THIN_LOAD", "upstream": "U_REG", "current_a": LDO_LOAD_A}],
            "ambient_c": AMBIENT_C,
        }
        py_pt_before = solve_power_tree_independent(pt_cfg_before)
        f_pt_b, _ = compare_power_tree(pt_before, py_pt_before, "before")
        failures.extend(f_pt_b)

        # 4) BEFORE ADVICE: Heat tab (hot LDO + TIA + coupled thin trace)
        tab("thermal")
        fill({
            "thermal.ambient_c": str(AMBIENT_C),
            "thermal.convection_top_w_m2k": str(H_CONV_W_M2K),
            "thermal.convection_bottom_w_m2k": str(H_CONV_W_M2K),
            "thermal.emissivity_top": str(EMISSIVITY),
            "thermal.emissivity_bottom": str(EMISSIVITY),
            "thermal.copper_k_w_mk": str(COPPER_K),
            "thermal.dielectric_k_in_plane_w_mk": str(DIEL_K_XY),
            "thermal.dielectric_k_through_w_mk": str(DIEL_K_Z),
        })
        page.click('#pcbSimBody [data-sim-add="thermal.parts"]')
        fill({
            "thermal.parts.0.refdes": "U_REG",
            "thermal.parts.0.power_w": f"{ldo_loss_w:.6f}",
            "thermal.parts.0.theta_jb_k_w": str(PART_THETA_JB),
        })
        page.click('#pcbSimBody [data-sim-add="thermal.parts"]')
        fill({
            "thermal.parts.1.refdes": "X_TIA",
            "thermal.parts.1.power_w": str(TIA_POWER_W),
            "thermal.parts.1.theta_jb_k_w": str(PART_THETA_JB),
        })
        page.check('[data-f="thermal.use_rails"]')
        th_before = solve()
        check("before thermal solved cleanly", errors() == "" and js("s.map?.kind") == "temperature", errors())
        tmax_before_c = th_before["max_temp_c"][1]
        th_cell_before = page.locator(".pcb-sim-table td").first.inner_text()
        check("panel displays before hotspot", "°C" in th_cell_before and abs(float(th_cell_before.split()[0]) - tmax_before_c) <= 0.5, (th_cell_before, tmax_before_c))
        check("hot regulator creates clear hotspot (> ambient + 35 K)", tmax_before_c > AMBIENT_C + 35.0, tmax_before_c)
        shot("before_thermal")

        # 5) BEFORE ADVICE: SiPM tab (coupled pad temp + manually mapped V_SUP_THIN drop + det_in parasitics)
        # See SUPPLY_DROP_MAPPING_ASSUMPTION: TP_SUP.1 is an isolated test pad not wired to D_SIPM.
        sipm_nets = {
            net
            for p in doc_before.get("parts", [])
            if p.get("refdes") == "D_SIPM"
            for net in p.get("pad_nets", {}).values()
        }
        check(
            "documented manual-mapping assumption: V_SUP_THIN is isolated from D_SIPM nets",
            bool(SUPPLY_DROP_MAPPING_ASSUMPTION) and "V_SUP_THIN" not in sipm_nets,
            sipm_nets,
        )
        tab("sipm")
        fill({"sipm.input_net": "det_in"})
        fill({"sipm.temp.kind": "pad"})
        fill({"sipm.temp.pad": "D_SIPM.K", "sipm.dcr": str(DCR_DOUBLING_K), "sipm.dcr_source": "illustrative"})
        page.click('#pcbSimBody [data-sim-add="sipm.drops"]')
        fill({"sipm.drops.0.kind": "thermal_net"})
        fill({"sipm.drops.0.rail": "0"})
        fill({"sipm.drops.0.load": "TP_SUP.1", "sipm.drops.0.role": "supply"})
        sipm_before = solve()
        check("before SiPM solved cleanly", errors() == "" and page.locator("#pcbSimMetrics").count() == 1, errors())
        check("timing blind-test warning visible", page.locator("#pcbSimTiming").is_visible())
        loss_origins = [t.get("origin", "") for t in sipm_before.get("board", {}).get("supply_loss_terms", [])]
        check(
            "SiPM supply loss records V_SUP_THIN TP_SUP.1 origin",
            any("V_SUP_THIN" in o and "TP_SUP.1" in o for o in loss_origins),
            loss_origins,
        )
        nom_m = _scenario_metrics(sipm_before, "nominal")
        before_m = _scenario_metrics(sipm_before, "all")
        t_sipm_before_c = sipm_before["board"]["sipm_temp_c"][1]
        loss_before_mv = sipm_before["board"]["supply_loss_mv"][1]
        check("before SiPM shows gain drop", before_m["gain"] < 0.85 * nom_m["gain"], (before_m["gain"], nom_m["gain"]))
        check("before SiPM shows CTR degradation", before_m["ctr_leading_edge_ps"] > nom_m["ctr_leading_edge_ps"] and before_m["ctr_cfd_ps"] > nom_m["ctr_cfd_ps"], (before_m["ctr_leading_edge_ps"], nom_m["ctr_leading_edge_ps"], before_m["ctr_cfd_ps"], nom_m["ctr_cfd_ps"]))
        check("panel renders before gain & CTR rows", bool(table_metric_row("gain")) and bool(table_metric_row("ctr_leading_edge_ps")))
        shot("before_sipm")

        # Independent Python thermal + SiPM comparison BEFORE advice
        def make_th_cfg(reg_power_w):
            return {
                "ambient_c": AMBIENT_C,
                "convection_top_w_m2k": H_CONV_W_M2K,
                "convection_bottom_w_m2k": H_CONV_W_M2K,
                "emissivity_top": EMISSIVITY,
                "emissivity_bottom": EMISSIVITY,
                "copper_k_w_mk": COPPER_K,
                "dielectric_k_in_plane_w_mk": DIEL_K_XY,
                "dielectric_k_through_w_mk": DIEL_K_Z,
                "via_plating_mm": VIA_PLATING_MM,
                "parts": [
                    {"refdes": "U_REG", "power_w": reg_power_w, "theta_jb_k_w": PART_THETA_JB},
                    {"refdes": "X_TIA", "power_w": TIA_POWER_W, "theta_jb_k_w": PART_THETA_JB},
                ],
                "dc_nets": [{
                    "net": "V_SUP_THIN",
                    "sources": [{"pad": "U_REG.1", "voltage_v": RAIL_VOLTAGE_V}],
                    "loads": [{"pad": "TP_SUP.1", "current_a": RAIL_CURRENT_A}],
                }],
                "probe_pads": ["D_SIPM.K"],
            }

        py_th_before = solve_thermal_independent(doc_before, make_th_cfg(ldo_loss_w), grid_pitch_mm=1.0)
        f_th_b, _ = compare_thermal(sipm_before["board"]["thermal"], py_th_before, "before")
        failures.extend(f_th_b)

        py_sipm_direct_b = solve_sipm_independent(sensor_params, bias_v, t0_c, t_sipm_before_c, loss_before_mv, DCR_DOUBLING_K)
        py_sipm_e2e_b = solve_sipm_independent(
            sensor_params,
            bias_v,
            t0_c,
            py_th_before["probes"]["D_SIPM.K"],
            py_th_before["dc_drops_mv"]["V_SUP_THIN"],
            DCR_DOUBLING_K,
        )
        f_sipm_b, _ = compare_sipm(sipm_before, py_sipm_direct_b, py_sipm_e2e_b, "before")
        failures.extend(f_sipm_b)

        # 6) APPLY ADVICE through the panel UI: DC widen + Thermal board + Power-tree LDO->Buck
        tab("advice")
        adv_dc = solve()
        widen_rec = next((r for r in adv_dc.get("recommendations", []) if r["action"]["kind"] == "widen_tracks"), None)
        if check("DC advice offers verified widen_tracks", widen_rec is not None and widen_rec["verified"] and widen_rec["drc_errors_after"] == 0, adv_dc.get("recommendations")):
            page.click(f'[data-sim-apply="{widen_rec["id"]}"]')

        page.uncheck('[data-f="advice.dc"]')
        page.check('[data-f="advice.thermal"]')
        adv_th = solve()
        th_rec = adv_th["recommendations"][0] if adv_th.get("recommendations") else None
        if check("Thermal advice offers verified board improvement", th_rec is not None and th_rec["verified"] and th_rec["drc_errors_after"] == 0, adv_th.get("recommendations")):
            page.click(f'[data-sim-apply="{th_rec["id"]}"]')

        page.uncheck('[data-f="advice.thermal"]')
        page.check('[data-f="advice.power"]')
        fill({
            "advice.buck.efficiency": str(BUCK_EFF),
            "advice.buck.dropout_v": str(BUCK_DROPOUT_V),
            "advice.buck.quiescent_current_a": str(BUCK_IQ_A),
            "advice.buck.source": "illustrative",
        })
        adv_pt = solve()
        buck_rec = next((r for r in adv_pt.get("recommendations", []) if r["action"]["kind"] == "replace_ldo_with_buck"), None)
        if check("Power-tree advice offers verified LDO->Buck", buck_rec is not None and buck_rec["verified"], adv_pt.get("recommendations")):
            page.click(f'[data-sim-apply="{buck_rec["id"]}"]')
        shot("advice_applied")

        doc_after = raw()
        n_drc_after = drc_error_count(doc_after)
        check("post-advice board still has 0 DRC errors", n_drc_after == 0, n_drc_after)

        # 7) AFTER ADVICE: Re-solve Power tree, Drop, Heat (with Buck loss), and SiPM
        tab("power")
        pt_after = solve()
        check("after power tree solved cleanly", errors() == "" and pt_after["regulators"][0]["kind"] == "buck", errors())
        buck_loss_w = pt_after["regulators"][0]["loss_w"][1]
        check("regulator loss dropped strongly (LDO -> Buck)", buck_loss_w < 0.2 * ldo_loss_w, (buck_loss_w, ldo_loss_w))
        pt_cfg_after = copy.deepcopy(pt_cfg_before)
        pt_cfg_after["regulators"][0].update({
            "kind": "buck",
            "efficiency": BUCK_EFF,
            "dropout_v": BUCK_DROPOUT_V,
            "quiescent_current_a": BUCK_IQ_A,
        })
        py_pt_after = solve_power_tree_independent(pt_cfg_after)
        f_pt_a, _ = compare_power_tree(pt_after, py_pt_after, "after")
        failures.extend(f_pt_a)

        tab("dc")
        dc_after = solve()
        check("after DC solved cleanly", errors() == "", errors())
        drop_after_mv = dc_after["loads"][0]["drop_mv"][1]
        dc_cell_after = page.locator(".pcb-sim-table td").first.inner_text()
        check("panel displays after drop", "mV" in dc_cell_after and abs(float(dc_cell_after.split()[0]) - drop_after_mv) <= 1e-2 * drop_after_mv, (dc_cell_after, drop_after_mv))
        shot("after_dc")

        py_dc_after = solve_dc_independent(doc_after, dc_cfg)
        f_dc_a, _ = compare_dc(dc_after, py_dc_after, "after")
        failures.extend(f_dc_a)
        df_ratio = drop_after_mv / drop_before_mv
        py_ratio = py_dc_after["drop_mv"] / py_dc_before["drop_mv"]
        check("DC widening ratio matches independent Python", rel_err(df_ratio, py_ratio) <= TOL_DC_WIDEN_RATIO_REL, (df_ratio, py_ratio))

        tab("thermal")
        fill({"thermal.parts.0.power_w": f"{buck_loss_w:.6f}"})
        th_after = solve()
        check("after thermal solved cleanly", errors() == "", errors())
        tmax_after_c = th_after["max_temp_c"][1]
        th_cell_after = page.locator(".pcb-sim-table td").first.inner_text()
        check("panel displays after hotspot", "°C" in th_cell_after and abs(float(th_cell_after.split()[0]) - tmax_after_c) <= 0.5, (th_cell_after, tmax_after_c))
        shot("after_thermal")

        tab("sipm")
        sipm_after = solve()
        check("after SiPM solved cleanly", errors() == "", errors())
        after_m = _scenario_metrics(sipm_after, "all")
        t_sipm_after_c = sipm_after["board"]["sipm_temp_c"][1]
        loss_after_mv = sipm_after["board"]["supply_loss_mv"][1]
        shot("after_sipm")

        py_th_after = solve_thermal_independent(doc_after, make_th_cfg(buck_loss_w), grid_pitch_mm=1.0)
        f_th_a, _ = compare_thermal(sipm_after["board"]["thermal"], py_th_after, "after")
        failures.extend(f_th_a)

        py_sipm_direct_a = solve_sipm_independent(sensor_params, bias_v, t0_c, t_sipm_after_c, loss_after_mv, DCR_DOUBLING_K)
        py_sipm_e2e_a = solve_sipm_independent(
            sensor_params,
            bias_v,
            t0_c,
            py_th_after["probes"]["D_SIPM.K"],
            py_th_after["dc_drops_mv"]["V_SUP_THIN"],
            DCR_DOUBLING_K,
        )
        f_sipm_a, _ = compare_sipm(sipm_after, py_sipm_direct_a, py_sipm_e2e_a, "after")
        failures.extend(f_sipm_a)

        # 8) ALL THREE quantities must move in the right direction after applying advice
        #    (1) Voltage drop reduced
        check("direction #1: DC voltage drop decreased >= 50%", drop_after_mv < 0.5 * drop_before_mv, (drop_before_mv, drop_after_mv))
        check("direction #1b: coupled supply loss decreased >= 50%", loss_after_mv < 0.5 * loss_before_mv, (loss_before_mv, loss_after_mv))
        #    (2) Hotspot & SiPM temperature reduced
        check("direction #2: board hotspot cooled >= 20 K", tmax_after_c < tmax_before_c - 20.0, (tmax_before_c, tmax_after_c))
        check("direction #2b: SiPM pad cooled >= 10 K", t_sipm_after_c < t_sipm_before_c - 10.0, (t_sipm_before_c, t_sipm_after_c))
        #    (3) SiPM overvoltage, gain, PDE, energy peak, DCR, and CTR improved
        check("direction #3a: overvoltage recovered", after_m["overvoltage_v"] > before_m["overvoltage_v"], (before_m["overvoltage_v"], after_m["overvoltage_v"]))
        check("direction #3b: gain recovered >= 10%", after_m["gain"] > 1.10 * before_m["gain"], (before_m["gain"], after_m["gain"]))
        check("direction #3c: PDE recovered", after_m["pde"] > before_m["pde"], (before_m["pde"], after_m["pde"]))
        check("direction #3d: energy peak recovered", after_m["energy_peak_mv"] > before_m["energy_peak_mv"], (before_m["energy_peak_mv"], after_m["energy_peak_mv"]))
        check("direction #3e: dark count rate decreased", after_m["dark_count_rate_kcps"] < before_m["dark_count_rate_kcps"], (before_m["dark_count_rate_kcps"], after_m["dark_count_rate_kcps"]))
        check("direction #3f: leading-edge CTR improved", after_m["ctr_leading_edge_ps"] < before_m["ctr_leading_edge_ps"], (before_m["ctr_leading_edge_ps"], after_m["ctr_leading_edge_ps"]))
        check("direction #3g: CFD CTR improved", after_m["ctr_cfd_ps"] < before_m["ctr_cfd_ps"], (before_m["ctr_cfd_ps"], after_m["ctr_cfd_ps"]))

    except Exception as exc:
        failures.append(f"SM.6 stopped: {exc}")
        if shots and page:
            try:
                os.makedirs(shots, exist_ok=True)
                page.screenshot(path=os.path.join(shots, "SM.6_stopped.png"))
            except Exception as shot_exc:
                failures.append(f"SM.6 no screenshot of the stop: {shot_exc}")
    finally:
        if context:
            context.close()
        proc.terminate()
        try:
            proc.wait(timeout=5)
        except subprocess.TimeoutExpired:
            proc.kill()
        shutil.rmtree(tmp, ignore_errors=True)
    return failures


def main():
    from playwright.sync_api import sync_playwright

    from playwright_smoke import find_server_binary, launch_browser

    ap = argparse.ArgumentParser()
    ap.add_argument("--server")
    ap.add_argument("--port", type=int, default=8822)
    ap.add_argument("--shots", help="folder for screenshots")
    a = ap.parse_args()
    with sync_playwright() as p:
        browser = launch_browser(p)
        failures = run_sim_e2e_step(browser, find_server_binary(REPO, a.server), a.port, a.shots)
        browser.close()
    for f in failures:
        print(f"  [ASSERT] {f}")
    print(f"PLAYWRIGHT_SIM_E2E_RESULT={'FAIL' if failures else 'PASS'}")
    return 1 if failures else 0


if __name__ == "__main__":
    sys.exit(main())
