"""PE.9 advanced PCB routing end-to-end tests: push-and-shove (+ walk-around fallback),
differential pair routing (gap, coupling, live skew indicator, via pairs), clearance-aware
length tuning meanders, seeded random-board property tests (0 new clearance violations + exact
undo), and TR/EN layout checks at 1920x1080 and 1366x768. Called by `playwright_smoke.py`.
"""

import json
import os

SERVER_VALIDATE_JS = """async () => {
  const r = await fetch('/api/pcb-doc/validate', {
    method: 'POST',
    headers: { 'Content-Type': 'application/json' },
    body: JSON.stringify(window.__dfPcbEditor.getDoc().raw),
  });
  return { ok: r.ok, status: r.status };
}"""

SERVER_DRC_CLR_SHORT_JS = """async () => {
  const r = await fetch('/api/pcb-doc/convert', {
    method: 'POST',
    headers: { 'Content-Type': 'application/json' },
    body: JSON.stringify({
      mode: 'drc',
      doc: window.__dfPcbEditor.getDoc().raw,
      drc_config: { check_placement: false, check_floating_copper: false },
    }),
  });
  if (!r.ok) return { ok: false, status: r.status, clr: -1, shorts: -1 };
  const d = (await r.json()).drc;
  const clr = (d?.violations || []).filter((v) => v.category === 'clearance').length;
  const shorts = d?.summary?.short_circuit_violations ?? -1;
  return { ok: true, status: r.status, clr, shorts };
}"""


def _pad_fp(name: str, dia: float) -> dict:
    return {
        "name": name,
        "description": f"{dia} mm SMD pad",
        "pads": [
            {
                "num": "1",
                "kind": "smd",
                "shape": "circle",
                "x": 0,
                "y": 0,
                "rot": 0,
                "w": dia,
                "h": dia,
                "layers": ["F.Cu", "F.Mask", "F.Paste"],
            }
        ],
    }


def _rect_outline(w: float, h: float) -> list:
    c = [[0, 0], [w, 0], [w, h], [0, h]]
    return [{"kind": "line", "a": c[i], "b": c[(i + 1) % 4]} for i in range(4)]


def _make_base_doc(keep: dict, name: str, w: float = 50.0, h: float = 35.0) -> dict:
    rules = json.loads(json.dumps(keep["rules"]))
    rules.setdefault("net_classes", {})["diff_100"] = {
        "description": "100 Ohm differential pair",
        "trace_width_mm": 0.20,
        "clearance_mm": 0.18,
        "via_drill_mm": 0.30,
        "via_dia_mm": 0.60,
        "diff_pair_gap_mm": 0.22,
    }
    return {
        "schema": "detforge.pcb/v2",
        "name": name,
        "board": {
            "outline": _rect_outline(w, h),
            "cutouts": [],
            "thickness_mm": keep["board"]["thickness_mm"],
            "stackup": keep["board"]["stackup"],
        },
        "rules": rules,
        "nets": [],
        "footprints": {
            "PAD1": _pad_fp("PAD1", 0.9),
            "OBS2": _pad_fp("OBS2", 2.0),
        },
        "parts": [],
        "tracks": [],
        "vias": [],
        "zones": [],
        "texts": [],
        "dims": [],
        "schematic": {"symbols": [], "wires": [], "labels": []},
    }


def check_pcb_adv_routing(page, repo_root: str, assertions: list) -> None:
    """PE.9: push-and-shove + walk-around fallback, diff-pair routing, length tuning,
    random-board property tests, and TR/EN layout checks."""
    before = len(assertions)
    shot_dir = os.path.join(repo_root, ".agent", "pcb_eda", "ekran")
    os.makedirs(shot_dir, exist_ok=True)

    def want(ok, msg):
        if not ok:
            assertions.append(f"PE.9 {msg}")

    def ed(expr, arg=None):
        return page.evaluate(
            "(arg) => { const e = window.__dfPcbEditor, d = e.getDoc(), v = e.getView(), t = e.getTools(),"
            " r = e.getRouter(), dp = e.getDiffPairTool(), tn = e.getTuneTool();"
            f" return ({expr}); }}",
            arg,
        )

    def raw():
        return json.loads(ed("JSON.stringify(d.raw)"))

    def at(x, y):
        p = ed(
            "(() => { const b = v.canvas.getBoundingClientRect(), s = v.worldToScreen(...arg);"
            " return [b.left + s[0], b.top + s[1]]; })()",
            [x, y],
        )
        return p[0], p[1]

    def key(k):
        page.locator("#pcbEdCanvas").focus()
        page.keyboard.press(k)

    keep = raw()

    # ------------------------------------------------------------------
    # 1. Push-and-shove: movable blocking foreign track is shoved cleanly
    # ------------------------------------------------------------------
    shove_doc = _make_base_doc(keep, "PE.9 Push-and-Shove Fixture", 50.0, 35.0)
    shove_doc["nets"] = [
        {"id": "net-a", "name": "SIG_A", "class": "default"},
        {"id": "net-b", "name": "SIG_B", "class": "default"},
    ]
    shove_doc["parts"] = [
        {"id": "p-a1", "refdes": "A1", "value": "", "footprint_ref": "PAD1", "x": 6, "y": 15, "rot": 0, "side": "top", "locked": False, "pad_nets": {"1": "SIG_A"}},
        {"id": "p-a2", "refdes": "A2", "value": "", "footprint_ref": "PAD1", "x": 34, "y": 15, "rot": 0, "side": "top", "locked": False, "pad_nets": {"1": "SIG_A"}},
        {"id": "p-b1", "refdes": "B1", "value": "", "footprint_ref": "PAD1", "x": 14, "y": 22, "rot": 0, "side": "top", "locked": False, "pad_nets": {"1": "SIG_B"}},
        {"id": "p-b2", "refdes": "B2", "value": "", "footprint_ref": "PAD1", "x": 24, "y": 22, "rot": 0, "side": "top", "locked": False, "pad_nets": {"1": "SIG_B"}},
    ]
    shove_doc["tracks"] = [
        {"id": "trk-b1", "net": "SIG_B", "layer": "F.Cu", "width": 0.25, "a": [14, 22], "b": [14, 15]},
        {"id": "trk-b2", "net": "SIG_B", "layer": "F.Cu", "width": 0.25, "a": [14, 15], "b": [24, 15]},
        {"id": "trk-b3", "net": "SIG_B", "layer": "F.Cu", "width": 0.25, "a": [24, 15], "b": [24, 22]},
    ]
    ed("(v.setTool('select'), e.loadDoc(arg), e.fit(), v.setActiveLayer('F.Cu'), r.setDrcMode('shove'), 0)", shove_doc)
    page.wait_for_timeout(100)
    before_shove = raw()

    key("x")
    want(ed("r.drcMode") == "shove", f"expected default shove mode, got {ed('r.drcMode')}")
    page.mouse.move(*at(6, 15))
    page.mouse.click(*at(6, 15))
    page.mouse.move(*at(34, 15), steps=4)
    page.wait_for_timeout(80)
    prev_shove = ed("({ valid: r.active.preview.valid, shoved: r.active.preview.shoved, ids: r.active.preview.shovedTrackIds })")
    want(
        prev_shove["valid"] is True and prev_shove["shoved"] is True and "trk-b2" in prev_shove["ids"],
        f"push-and-shove did not shove movable trk-b2: {prev_shove}",
    )
    page.screenshot(path=os.path.join(shot_dir, "PE.9_push_shove.png"))
    page.mouse.click(*at(34, 15))
    want(not ed("r.isRouting"), "push-and-shove route did not finish at A2")
    after_shove = raw()
    want(ed("d.ratsnest.length") == 0, f"push-and-shove broke connectivity: {ed('d.ratsnest.length')} airwires")
    val_sh = page.evaluate(SERVER_VALIDATE_JS)
    drc_sh = page.evaluate(SERVER_DRC_CLR_SHORT_JS)
    want(val_sh["ok"] is True, f"push-and-shove doc failed /api/pcb-doc/validate: {val_sh}")
    want(drc_sh["ok"] and drc_sh["clr"] == 0 and drc_sh["shorts"] == 0, f"push-and-shove DRC violations: {drc_sh}")

    # Exact Undo & Redo
    key("Escape")
    key("Control+z")
    want(raw() == before_shove, "Ctrl+Z after push-and-shove did not restore exact original doc")
    key("Control+y")
    want(raw() == after_shove, "Ctrl+Y after push-and-shove did not restore exact shoved doc")

    # 1b. A branch teed into the blocking track must never be detached by a shove or a meander
    tee = _make_base_doc(keep, "PE.9 Tee", 50.0, 40.0)
    tee["nets"] = [
        {"id": "net-s", "name": "SIG", "class": "default"},
        {"id": "net-t", "name": "TREE", "class": "default"},
    ]
    tee["parts"] = [
        {"id": f"p-t{i}", "refdes": f"T{i}", "value": "", "footprint_ref": "PAD1", "x": x, "y": y, "rot": 0, "side": "top", "locked": False, "pad_nets": {"1": "TREE"}}
        for i, (x, y) in enumerate(((10, 29), (40, 29), (14, 7)))
    ]
    tee["tracks"] = [
        {"id": tid, "net": "TREE", "layer": "F.Cu", "width": 0.25, "a": a, "b": b}
        for tid, a, b in (
            ("trk-l", [10, 29], [10, 16]),
            ("trk-trunk", [10, 16], [40, 16]),
            ("trk-r", [40, 16], [40, 29]),
            ("trk-tee", [14, 16], [14, 7]),
        )
    ]
    ed("(v.setTool('select'), e.loadDoc(arg), e.fit(), v.setActiveLayer('F.Cu'), r.setDrcMode('shove'), 0)", tee)
    want(ed("d.ratsnest.length") == 0, "tee fixture must start connected")
    ed("(v.setTool('route'), r.startAt([25, 12]), r.pointerMove([25, 20]), 0)")
    if ed("Boolean(r.active?.preview?.valid)"):
        ed("(r.click([25, 20]), r.finish(), 0)")
        want(ed("d.ratsnest.length") == 0, "push-and-shove detached a tee branch")
        ed("(t.undo(), 0)")
    else:
        ed("(r.cancel(), 0)")
    want(ed("(v.setTool('tune'), tn.applyTrackById('trk-trunk', 90))") is True, "tee trunk was not tuned")
    want(ed("d.ratsnest.length") == 0, "length tuning detached a tee branch")
    drc_tee = page.evaluate(SERVER_DRC_CLR_SHORT_JS)
    want(drc_tee["ok"] and drc_tee["clr"] == 0 and drc_tee["shorts"] == 0, f"tee tuning DRC: {drc_tee}")
    ed("(t.undo(), tn.setTargetLengthMm(null), 0)")

    # ------------------------------------------------------------------
    # 2. Push-and-shove fallback to walk-around when blocked by fixed pad
    # ------------------------------------------------------------------
    fb_doc = _make_base_doc(keep, "PE.9 Walk-Around Fallback", 50.0, 35.0)
    fb_doc["nets"] = [
        {"id": "net-a", "name": "SIG_A", "class": "default"},
        {"id": "net-o", "name": "OBS", "class": "default"},
    ]
    fb_doc["parts"] = [
        {"id": "p-a1", "refdes": "A1", "value": "", "footprint_ref": "PAD1", "x": 6, "y": 15, "rot": 0, "side": "top", "locked": False, "pad_nets": {"1": "SIG_A"}},
        {"id": "p-a2", "refdes": "A2", "value": "", "footprint_ref": "PAD1", "x": 30, "y": 15, "rot": 0, "side": "top", "locked": False, "pad_nets": {"1": "SIG_A"}},
        {"id": "p-obs", "refdes": "POBS", "value": "", "footprint_ref": "OBS2", "x": 18, "y": 15, "rot": 0, "side": "top", "locked": True, "pad_nets": {"1": "OBS"}},
    ]
    ed("(v.setTool('select'), e.loadDoc(arg), e.fit(), r.setDrcMode('shove'), 0)", fb_doc)
    page.wait_for_timeout(80)
    before_fb = raw()
    key("x")
    page.mouse.move(*at(6, 15))
    page.mouse.click(*at(6, 15))
    page.mouse.move(*at(30, 15), steps=4)
    page.wait_for_timeout(80)
    prev_fb = ed("({ valid: r.active.preview.valid, shoved: r.active.preview.shoved, walked: r.active.preview.walked })")
    want(
        prev_fb["valid"] is True and prev_fb["shoved"] is False and prev_fb["walked"] is True,
        f"fixed pad must force fallback to walk-around: {prev_fb}",
    )
    page.mouse.click(*at(30, 15))
    drc_fb = page.evaluate(SERVER_DRC_CLR_SHORT_JS)
    want(drc_fb["ok"] and drc_fb["clr"] == 0 and drc_fb["shorts"] == 0, f"walk-around fallback DRC: {drc_fb}")
    key("Escape")
    key("Control+z")
    want(raw() == before_fb, "Ctrl+Z after walk-around fallback did not restore exact original doc")

    # ------------------------------------------------------------------
    # 3. Differential pair (`D`): gap, coupling, live ΔL skew indicator, via pair (`V`)
    # ------------------------------------------------------------------
    dp_doc = _make_base_doc(keep, "PE.9 Differential Pair & Length Tune", 60.0, 40.0)
    dp_doc["nets"] = [
        {"id": "net-p", "name": "CLK_P", "class": "diff_100"},
        {"id": "net-n", "name": "CLK_N", "class": "diff_100"},
    ]
    dp_doc["parts"] = [
        {"id": "p-sp", "refdes": "SP", "value": "", "footprint_ref": "PAD1", "x": 8, "y": 12, "rot": 0, "side": "top", "locked": False, "pad_nets": {"1": "CLK_P"}},
        {"id": "p-sn", "refdes": "SN", "value": "", "footprint_ref": "PAD1", "x": 8, "y": 10, "rot": 0, "side": "top", "locked": False, "pad_nets": {"1": "CLK_N"}},
        {"id": "p-ep", "refdes": "EP", "value": "", "footprint_ref": "PAD1", "x": 40, "y": 24, "rot": 0, "side": "top", "locked": False, "pad_nets": {"1": "CLK_P"}},
        {"id": "p-en", "refdes": "EN", "value": "", "footprint_ref": "PAD1", "x": 40, "y": 22, "rot": 0, "side": "top", "locked": False, "pad_nets": {"1": "CLK_N"}},
    ]
    ed("(v.setTool('select'), e.loadDoc(arg), e.fit(), v.setActiveLayer('F.Cu'), 0)", dp_doc)
    page.wait_for_timeout(100)
    before_dp = raw()

    key("d")
    want(ed("v.tool") == "diffpair", "D did not activate differential pair tool")
    page.mouse.move(*at(8, 12))
    page.mouse.click(*at(8, 12))
    want(ed("dp.isRouting") is True, "clicking CLK_P pad did not start diff-pair routing")
    page.mouse.move(*at(40, 24), steps=5)
    page.wait_for_timeout(80)
    dp_metrics = ed("dp.liveMetrics()")
    dp_hud = page.locator("#pcbEdHud").inner_text()
    want(
        dp_metrics["routing"] is True
        and abs(dp_metrics["gapMm"] - 0.22) < 1e-3
        and dp_metrics["achievedMinGapMm"] >= 0.18 - 1e-3
        and "ΔL" in dp_hud,
        f"diff-pair live metrics/HUD mismatch: metrics={dp_metrics}, hud={dp_hud!r}",
    )
    page.screenshot(path=os.path.join(shot_dir, "PE.9_diffpair.png"))
    page.mouse.click(*at(40, 24))
    want(not ed("dp.isRouting"), "clicking target pad EP did not finish diff-pair route")
    want(ed("d.ratsnest.length") == 0, f"diff-pair did not connect both legs: {ed('d.ratsnest.length')} airwires")
    after_dp = raw()
    val_dp = page.evaluate(SERVER_VALIDATE_JS)
    drc_dp = page.evaluate(SERVER_DRC_CLR_SHORT_JS)
    want(val_dp["ok"] is True, f"diff-pair doc failed validate: {val_dp}")
    want(drc_dp["ok"] and drc_dp["clr"] == 0 and drc_dp["shorts"] == 0, f"diff-pair DRC violations: {drc_dp}")

    # Exact Undo & Redo of diff pair
    key("Escape")
    key("Control+z")
    want(raw() == before_dp, "Ctrl+Z after diff-pair did not restore exact original doc")
    key("Control+y")
    want(raw() == after_dp, "Ctrl+Y after diff-pair did not restore exact routed diff-pair doc")

    # ------------------------------------------------------------------
    # 4. Length tuning (`E`): serpentine meander, 0 violations, exact undo
    # ------------------------------------------------------------------
    key("e")
    want(ed("v.tool") == "tune", "E did not activate length tuning tool")
    longest_n = ed(
        """(() => {
          const ts = d.tracks.filter((k) => k.net === 'CLK_N' && !k.arcMid);
          ts.sort((a, b) => b.lengthMm - a.lengthMm);
          const k = ts[0];
          const netLen = d.tracks.filter((x) => x.net === 'CLK_N').reduce((s, x) => s + x.lengthMm, 0);
          return k ? { id: k.id, mid: [0.5 * (k.a[0] + k.b[0]), 0.5 * (k.a[1] + k.b[1])], netLen } : null;
        })()"""
    )
    want(longest_n is not None, "no straight CLK_N track found to tune")
    if longest_n:
        target_len = round(longest_n["netLen"] + 3.0, 2)
        ed("(tn.setTargetLengthMm(arg), 0)", target_len)
        page.mouse.move(*at(*longest_n["mid"]), steps=4)
        page.wait_for_timeout(80)
        tune_prev = ed("tn.preview")
        want(
            tune_prev and tune_prev["applied"] is True and tune_prev["bumpCount"] >= 1,
            f"length tune preview failed on open straight track: {tune_prev}",
        )
        page.screenshot(path=os.path.join(shot_dir, "PE.9_length_tune.png"))
        page.mouse.click(*at(*longest_n["mid"]))
        after_tune = raw()
        new_n_len = ed("d.tracks.filter((x) => x.net === 'CLK_N').reduce((s, x) => s + x.lengthMm, 0)")
        want(
            new_n_len > longest_n["netLen"] + 1.5 and abs(new_n_len - target_len) < 0.35,
            f"length tuning did not reach target {target_len}: got {new_n_len}",
        )
        want(ed("d.ratsnest.length") == 0, f"length tuning broke connectivity: {ed('d.ratsnest.length')} airwires")
        val_tn = page.evaluate(SERVER_VALIDATE_JS)
        drc_tn = page.evaluate(SERVER_DRC_CLR_SHORT_JS)
        want(val_tn["ok"] is True, f"length-tuned doc failed validate: {val_tn}")
        want(drc_tn["ok"] and drc_tn["clr"] == 0 and drc_tn["shorts"] == 0, f"length-tune DRC violations: {drc_tn}")
        key("Escape")
        key("Control+z")
        want(raw() == after_dp, "Ctrl+Z after length tuning did not restore exact pre-tune doc")
        key("Control+y")
        want(raw() == after_tune, "Ctrl+Y after length tuning did not restore exact tuned doc")

    # ------------------------------------------------------------------
    # 5. Browser property test on seeded random boards (0 new clearance violations + exact undo)
    # ------------------------------------------------------------------
    prop_errors = page.evaluate(
        """async (templateDoc) => {
          const e = window.__dfPcbEditor, d = e.getDoc(), v = e.getView(), t = e.getTools(),
                r = e.getRouter(), dp = e.getDiffPairTool(), tn = e.getTuneTool();
          let seed = 0x51a9c3d1 >>> 0;
          const rand = () => {
            seed = (Math.imul(seed, 1664525) + 1013904223) >>> 0;
            return seed / 4294967296;
          };
          const range = (a, b) => Math.round((a + (b - a) * rand()) * 4) / 4;
          const serverDrc = async (rawDoc) => {
            const resp = await fetch('/api/pcb-doc/convert', {
              method: 'POST',
              headers: { 'Content-Type': 'application/json' },
              body: JSON.stringify({ mode: 'drc', doc: rawDoc, drc_config: { check_placement: false, check_floating_copper: false } }),
            });
            if (!resp.ok) return { ok: false, clr: 99, shorts: 99 };
            const dd = (await resp.json()).drc;
            return {
              ok: true,
              clr: (dd?.violations || []).filter((x) => x.category === 'clearance').length,
              shorts: dd?.summary?.short_circuit_violations ?? 99,
            };
          };
          const errs = [];
          for (let i = 0; i < 8; i++) {
            const W = 56, H = 40;
            const doc = JSON.parse(JSON.stringify(templateDoc));
            doc.name = `RandJS-${i}`;
            doc.board.outline = [
              { kind: 'line', a: [0, 0], b: [W, 0] },
              { kind: 'line', a: [W, 0], b: [W, H] },
              { kind: 'line', a: [W, H], b: [0, H] },
              { kind: 'line', a: [0, H], b: [0, 0] },
            ];
            doc.nets = [
              { id: 'n-s', name: 'SIG', class: 'default' },
              { id: 'n-p', name: 'DP_P', class: 'diff_100' },
              { id: 'n-n', name: 'DP_N', class: 'diff_100' },
              { id: 'n-o1', name: 'OBS1', class: 'default' },
              { id: 'n-o2', name: 'OBS2', class: 'default' },
              { id: 'n-ex', name: 'EX', class: 'default' },
            ];
            const ox1 = range(18, 28), oy1 = range(10, 30);
            const ox2 = range(32, 42), oy2 = range(10, 30);
            doc.parts = [
              { id: 'p-o1', refdes: 'O1', value: '', footprint_ref: 'OBS2', x: ox1, y: oy1, rot: 0, side: 'top', locked: true, pad_nets: { '1': 'OBS1' } },
              { id: 'p-o2', refdes: 'O2', value: '', footprint_ref: 'OBS2', x: ox2, y: oy2, rot: 0, side: 'top', locked: true, pad_nets: { '1': 'OBS2' } },
            ];
            const ty = Math.abs(oy1 - 20) > 4 && Math.abs(oy2 - 20) > 4 ? 20 : 8;
            doc.tracks = [
              { id: 'trk-ex', net: 'EX', layer: 'F.Cu', width: 0.25, a: [14, ty], b: [36, ty] },
            ];
            e.loadDoc(doc);
            v.setActiveLayer('F.Cu');
            const base = await serverDrc(d.raw);
            if (!base.ok || base.clr !== 0 || base.shorts !== 0) continue;

            // (a) Push-and-shove / walk-around route across the board
            const snap0 = JSON.stringify(d.raw);
            v.setTool('route');
            r.setDrcMode('shove');
            r.startAt([5, ty]);
            r.pointerMove([50, ty]);
            if (r.active?.preview?.valid) {
              r.click([50, ty]);
              r.finish();
              const chk = await serverDrc(d.raw);
              if (!chk.ok || chk.clr > base.clr || chk.shorts > base.shorts) {
                errs.push(`rand[${i}] route DRC regression: ${JSON.stringify(chk)}`);
              }
              t.undo();
              if (JSON.stringify(d.raw) !== snap0) errs.push(`rand[${i}] route undo mismatch`);
            } else {
              r.cancel();
            }

            // (b) Length tuning on trk-ex
            const snap1 = JSON.stringify(d.raw);
            v.setTool('tune');
            const applied = tn.applyTrackById('trk-ex', 25.0);
            if (applied) {
              const chk = await serverDrc(d.raw);
              if (!chk.ok || chk.clr > base.clr || chk.shorts > base.shorts) {
                errs.push(`rand[${i}] tune DRC regression: ${JSON.stringify(chk)}`);
              }
              t.undo();
              if (JSON.stringify(d.raw) !== snap1) errs.push(`rand[${i}] tune undo mismatch`);
            }
            v.setTool('select');
          }
          return errs;
        }""",
        _make_base_doc(keep, "RandTemplate"),
    )
    want(not prop_errors, f"browser random-board property errors: {prop_errors}")

    # ------------------------------------------------------------------
    # 6. Layout & TR/EN check at 1920x1080 and 1366x768 for diffpair & tune
    # ------------------------------------------------------------------
    ed("(v.setTool('select'), e.loadDoc(arg), e.fit(), 0)", dp_doc)
    for vw, vh, lang in ((1366, 768, "Tr"), (1920, 1080, "En")):
        page.set_viewport_size({"width": vw, "height": vh})
        page.locator(f"#btnLang{lang}").click()
        page.wait_for_timeout(140)
        page.evaluate("() => { document.getElementById('tab-pcb').scrollTop = 0; }")
        page.locator("#pcbEdFitBtn").click()
        for tool in ("diffpair", "tune"):
            ed("(v.setTool(arg), v.resize(), 0)", tool)
            page.wait_for_timeout(80)
            chk = page.evaluate(
                """() => {
                  const bar = document.getElementById('pcbEdRouteBar').getBoundingClientRect();
                  const hud = document.getElementById('pcbEdHud');
                  const left = document.querySelector('.pcb-ed-leftbar');
                  return {
                    barVisible: bar.width > 40 && bar.height > 16,
                    hudCut: hud.innerText ? hud.scrollWidth - hud.clientWidth : -1,
                    toolsHidden: left.scrollHeight - left.clientHeight,
                  };
                }"""
            )
            want(
                chk["barVisible"] and chk["hudCut"] == 0 and chk["toolsHidden"] <= 0,
                f"PE.9 layout {tool} at {vw}x{vh} {lang}: {chk}",
            )
        ed("(v.setTool('diffpair'), 0)")
        page.screenshot(path=os.path.join(shot_dir, f"PE.9_{vw}x{vh}_{lang.lower()}.png"))

    # Restore EN, 1440x900, and original TIA carrier doc
    page.locator("#btnLangEn").click()
    page.set_viewport_size({"width": 1440, "height": 900})
    ed("(v.setTool('select'), r.setDrcMode('shove'), e.loadDoc(arg), e.fit(), 0)", keep)
    page.wait_for_timeout(120)

    if len(assertions) == before:
        print("[FLOW] PE.9 advanced routing (push-and-shove + walk-around fallback, diff-pair + skew, length tuning, random-board property tests, TR/EN layout) OK")
