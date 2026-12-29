#!/usr/bin/env python3
"""Parça motoru canlı ağ denemesi (PC.1 + PC.2).

PC.1: KiCad resmî kütüphanesinden SOT-23-5 ve R_0805_2012Metric.
PC.2: JLCSearch ile TLV3501 ve 0805 100 nF araması; sonra (yalnız --accept-easyeda-terms ile)
      bulunan C numaralarıyla EasyEDA sembol + kılıf + 3B + datasheet bağlantısı.

Gerçek `df-server` ikilisini açar (yalnız 127.0.0.1), /api/parts/* uçlarını GERÇEK ağ (curl
katmanı) ile çağırır, indirileni yerel kütüphaneye yazar, sonra ağı kapatıp (kullanılamaz
vekil) yerel kütüphaneden yeniden açar. PE.11: aynı çevrimdışı sunucuda PCB Editörü tarayıcıyla
açılır, indirilen her parça fareyle karta yerleştirilir ve kart, diskteki `.kicad_mod` ile karşılaştırılır
(Playwright ister; `--skip-ui` ile atlanırsa yerleştirme ÖLÇÜLMEDİ yazılır).

CI/kapı testleri ağ istemez; bu betik elle çalıştırılır:
    python tools/parts_live_check.py [--port 8811] [--bin target/debug/df-server.exe]
                                     [--accept-easyeda-terms]

İndirilenler geçici bir kök altına yazılır, depoya GİRMEZ (betik sonunda git'te library/ altında
iz olmadığını da denetler). EasyEDA onayı geçici ayar dosyasına yazılır (kullanıcı profiline değil).
`--accept-easyeda-terms`: EasyEDA koşullarını bu bilgisayarda yerel, kişisel, ticari olmayan
kullanım için kabul ettiğiniz anlamına gelir (PLAN.md bölüm 6). Bayrak yoksa EasyEDA adımları
çalışmaz ve sağlayıcının varsayılan olarak kapalı olduğu doğrulanır. Çıktı JSON'u --out ile kaydedilir.
"""
import argparse
import json
import math
import os
import shutil
import subprocess
import sys
import tempfile
import time
import urllib.error
import urllib.request
from pathlib import Path

REPO = Path(__file__).resolve().parent.parent
RESULTS = []


def check(name, ok, detail=""):
    RESULTS.append({"name": name, "ok": bool(ok), "detail": detail})
    print(("PASS " if ok else "FAIL ") + name + (f": {detail}" if detail else ""), flush=True)
    return bool(ok)


def call(port, path, body, timeout=1200):
    req = urllib.request.Request(
        f"http://127.0.0.1:{port}{path}",
        data=json.dumps(body).encode(),
        headers={"Content-Type": "application/json"},
        method="POST",
    )
    try:
        with urllib.request.urlopen(req, timeout=timeout) as r:
            return r.status, json.loads(r.read())
    except urllib.error.HTTPError as e:
        raw = e.read()
        try:
            return e.code, json.loads(raw)
        except Exception:
            return e.code, {"raw": raw.decode("utf-8", "replace")[:500]}


def start_server(binary, port, root, env_extra=None):
    env = dict(os.environ)
    if env_extra:
        env.update(env_extra)
    proc = subprocess.Popen(
        [str(binary), "--port", str(port), "--root", str(root)],
        stdout=subprocess.DEVNULL,
        stderr=subprocess.DEVNULL,
        env=env,
    )
    deadline = time.time() + 60
    while time.time() < deadline:
        try:
            urllib.request.urlopen(f"http://127.0.0.1:{port}/favicon.ico", timeout=2).read()
            return proc
        except Exception:
            if proc.poll() is not None:
                raise SystemExit("sunucu açılamadı (port dolu olabilir)")
            time.sleep(0.5)
    proc.kill()
    raise SystemExit("sunucu 60 s içinde hazır olmadı")


def find_binary(arg):
    if arg:
        return Path(arg)
    for name in ("df-server.exe", "df-server"):
        p = REPO / "target" / "debug" / name
        if p.exists():
            return p
    raise SystemExit("df-server ikilisi yok: önce `cargo build -p df-server -j 2` çalıştırın")


def error_text(resp):
    # sunucu iletisi şema uyuşmazlığında gelen anahtarları ve kısa örneği taşır: kesme sınırı geniş
    return json.dumps(resp, ensure_ascii=False)[:2500]


def show_schema(tag, notes):
    """Kaynağın gerçekte ne gönderdiğini (sunucu notları) ekrana ve son denetimin rapor kaydına yazar."""
    text = " | ".join(str(n) for n in notes or [])[:4000]
    RESULTS[-1]["gelen_sema"] = text
    print(f"   GELEN ŞEMA {tag}: {text or 'sunucu notu yok'}", flush=True)


def verify_part(port, label, part_id, want_pins, want_pads, accept=False):
    st, pv = call(port, "/api/parts/preview", {"provider": "kicad", "id": part_id})
    if not check(f"{label}: önizleme (ağdan indir+dönüştür)", st == 200, error_text(pv) if st != 200 else ""):
        return None
    c = pv["consistency"]
    pads = sorted({p["number"] for p in pv["footprint"]["pads"] if p["number"]})
    pins = sorted(p["number"] for p in (pv["symbol"] or {}).get("pins", []))
    check(f"{label}: sembol pinleri {want_pins}", pins == want_pins, f"bulunan={pins}")
    check(f"{label}: kılıf padleri {want_pads}", pads == want_pads, f"bulunan={pads}")
    check(f"{label}: tutarlılık ok", c["ok"], f"eksik_pad={c['missing_pads']} fazla_pad={c['extra_pads']} sorunlar={[i['code'] for i in c['issues']]}")
    check(f"{label}: courtyard kaynakta var", pv["footprint"]["courtyard_in_source"] is True)
    check(f"{label}: kaynak sha256 (64 hane)", all(len(s["source_sha256"]) == 64 for s in pv["sources"]), str([s["url"] for s in pv["sources"]]))
    st, inst = call(port, "/api/parts/install", {"provider": "kicad", "id": part_id, "accept_mismatch": accept})
    if not check(f"{label}: yerel kütüphaneye ekle", st == 200, error_text(inst) if st != 200 else ""):
        return None
    return inst["installed"]


def datasheet_state(pv):
    """KARARLAR K3(2): kaynakta bağlantı yoksa zorunlu değil, ama yokluğu AÇIKÇA bildirilmeli
    (missing_fields + not). Sessiz boşluk ya da https olmayan bağlantı KALIR."""
    url = pv.get("datasheet_url")
    if url:
        return url.startswith("https://"), url
    told = "datasheet" in pv["missing_fields"] and any("datasheet bağlantısı kaynakta yok" in n for n in pv["notes"])
    return told, "KAYNAKTA YOK (bildirildi)" if told else "yok ve bildirilmedi"


def is_offline(st, r):
    """503 + kind=offline + yerel kütüphanenin çalıştığını söyleyen ileti."""
    return st == 503 and r.get("kind") == "offline" and "yerel kütüphane" in json.dumps(r, ensure_ascii=False)


def pick_hit(hits, mpn_prefix=None, package=None, desc_any=()):
    for h in hits:
        e = h.get("extra") or {}
        if mpn_prefix and not str(e.get("mpn") or "").upper().startswith(mpn_prefix.upper()):
            continue
        if package and package.lower() not in str(e.get("package") or "").lower():
            continue
        d = str(e.get("description") or "").lower().replace(" ", "")
        if desc_any and not any(x in d for x in desc_any):
            continue
        return h
    return None


def jlc_step(port, found):
    """JLCSearch: TLV3501 ve 0805 100 nF."""
    for label, query, kw in (
        ("TLV3501", "TLV3501", {"mpn_prefix": "TLV3501"}),
        ("0805 100 nF", "0805 100nF", {"package": "0805", "desc_any": ("100nf", "0.1uf")}),
    ):
        t = time.time()
        st, r = call(port, "/api/parts/search", {"provider": "jlcsearch", "query": query, "limit": 20}, timeout=60)
        hits = r.get("hits", []) if st == 200 else []
        check(f"jlcsearch '{label}': yanıt 200 ve sonuç var", st == 200 and len(hits) > 0, f"durum={st} sonuç={len(hits)} süre={time.time()-t:.1f}s {error_text(r) if st != 200 or not hits else ''}")
        if not hits:
            continue
        e0 = hits[0].get("extra") or {}
        fields = ("lcsc", "mpn", "manufacturer", "package", "stock", "price", "description")
        missing = [k for k in fields if e0.get(k) is None]
        check(f"jlcsearch '{label}': alanlar (kaynakta olmayan null kalır)", e0.get("lcsc") is not None, f"ilk={ {k: e0.get(k) for k in fields} } null={missing}")
        if missing:
            show_schema(f"jlcsearch '{label}' null alanlar {missing}", r.get("notes"))
        h = pick_hit(hits, **kw)
        check(f"jlcsearch '{label}': beklenen parça bulundu {kw}", h is not None, f"ilk 5 mpn/paket={[((x.get('extra') or {}).get('mpn'), (x.get('extra') or {}).get('package')) for x in hits[:5]]}")
        if h:
            found[label] = h
            e = h["extra"]
            check(f"jlcsearch '{label}': C numarası biçimi", str(e["lcsc"]).startswith("C") and str(e["lcsc"])[1:].isdigit(), str(e["lcsc"]))
    # JLCSearch yalnız arama: kurulum reddedilir
    if found:
        any_c = next(iter(found.values()))["id"]
        st, r = call(port, "/api/parts/install", {"provider": "jlcsearch", "id": any_c})
        check("jlcsearch: kurulum reddedilir (yalnız arama)", st == 400, error_text(r))


def easyeda_step(port, a, found, installs):
    """EasyEDA: varsayılan kapalı; bayrakla onay + sembol/kılıf/3B/datasheet."""
    c0 = next(iter(found.values()))["id"] if found else "C1"
    st, r = call(port, "/api/parts/preview", {"provider": "easyeda", "id": c0})
    check("easyeda: onaysız varsayılan kapalı (403, onay iletisi)", st == 403 and "easyeda_onay_gerekli" in json.dumps(r, ensure_ascii=False), error_text(r))
    st, r = call(port, "/api/parts/terms", {})
    check("easyeda: koşullar bildirimi döner, onay yok", st == 200 and r.get("accepted") is False and "ticari olmayan" in r.get("terms_tr", ""), error_text(r))
    if not a.accept_easyeda_terms:
        print("EasyEDA adımları ATLANDI: --accept-easyeda-terms verilmedi (ÖLÇÜLMEDİ)")
        return
    st, r = call(port, "/api/parts/terms", {"action": "accept"})
    check("easyeda: onay kaydı yazıldı", st == 200 and r.get("accepted") is True, error_text(r))
    for label, h in found.items():
        c = h["id"]
        tag = f"easyeda {label} ({c})"
        st, pv = call(port, "/api/parts/preview", {"provider": "easyeda", "id": c}, timeout=120)
        if not check(f"{tag}: önizleme (indir+dönüştür)", st == 200, error_text(pv) if st != 200 else ""):
            continue
        before = len(RESULTS)
        pads = sorted({p["number"] for p in (pv["footprint"] or {}).get("pads", []) if p["number"]})
        pins = sorted(p["number"] for p in (pv["symbol"] or {}).get("pins", []))
        cons = pv["consistency"]
        check(f"{tag}: sembol ve kılıf var", bool(pv["symbol"]) and bool(pv["footprint"]), f"eksik={pv['missing_fields']}")
        check(f"{tag}: pin numaraları = pad numaraları", bool(pins) and pins == pads, f"pin={pins} pad={pads} eksik_pad={cons['missing_pads']} fazla_pad={cons['extra_pads']}")
        codes = sorted({i["code"] for i in cons["issues"] if i["severity"] == "hata"})
        check(f"{tag}: tutarlılık hataları yalnız courtyard_yok olabilir (kaynakta courtyard yok, uydurulmaz)", codes in ([], ["courtyard_yok"]), f"hatalar={codes}")
        ds_ok, ds_detail = datasheet_state(pv)
        check(f"{tag}: datasheet bağlantısı var ya da 'kaynakta yok' diye bildirildi", ds_ok, ds_detail)
        check(f"{tag}: 3B model başvurusu", bool(pv.get("model3d")) and pv["model3d"]["url"].startswith("https://"), str(pv.get("model3d")))
        check(f"{tag}: kaynak sha256", all(len(s["source_sha256"]) == 64 for s in pv["sources"]))
        if any(not x["ok"] for x in RESULTS[before:]) or pv["missing_fields"]:
            show_schema(tag, pv["notes"])
        print(f"   {tag}: pin={len(pins)} pad={len(pads)} notlar={len(pv['notes'])} eksik={pv['missing_fields']}")
        st, inst = call(port, "/api/parts/install", {"provider": "easyeda", "id": c, "accept_mismatch": bool(codes)}, timeout=180)
        if not check(f"{tag}: yerel kütüphaneye ekle (+3B dosyası)", st == 200, error_text(inst) if st != 200 else ""):
            continue
        files = {f["file"] for f in inst["installed"]["files"]}
        check(f"{tag}: symbol/footprint/model dosyaları yazıldı", {"symbol.kicad_sym", "footprint.kicad_mod", "model.obj"} <= files, str(sorted(files)))
        installs["ee_" + label] = {**inst["installed"], "accepted_mismatch": bool(codes), "datasheet_url": pv.get("datasheet_url")}


def _pad_sdf(at, rot_deg, size, shape, rratio):
    """KiCad .kicad_mod koordinatlarında (Y aşağı, açı CCW) pad'e kesin Öklid imzalı uzaklık (mm)."""
    cx, cy = at
    hw, hh = size[0] / 2.0, size[1] / 2.0
    rad = math.radians(rot_deg)
    c, s = math.cos(rad), math.sin(rad)
    kind = shape.lower()
    if kind == "circle" and abs(size[0] - size[1]) < 1e-9:
        def sdf(x, y):
            return math.hypot(x - cx, cy - y) - hw
        return sdf
    if kind in ("oval", "circle"):
        r = min(hw, hh)
        if hw >= hh:
            e = hw - r

            def sdf(x, y):
                dx, dy = x - cx, cy - y
                lx, ly = dx * c + dy * s, -dx * s + dy * c
                return math.hypot(lx - max(-e, min(e, lx)), ly) - r
            return sdf
        e = hh - r

        def sdf(x, y):
            dx, dy = x - cx, cy - y
            lx, ly = dx * c + dy * s, -dx * s + dy * c
            return math.hypot(lx, ly - max(-e, min(e, ly))) - r
        return sdf
    rc = min(size) * max(0.0, min(0.5, rratio)) if kind == "roundrect" else 0.0
    bx, by = max(hw - rc, 0.0), max(hh - rc, 0.0)

    def sdf(x, y):
        dx, dy = x - cx, cy - y
        lx, ly = dx * c + dy * s, -dx * s + dy * c
        qx, qy = abs(lx) - bx, abs(ly) - by
        return math.hypot(max(qx, 0.0), max(qy, 0.0)) + min(max(qx, qy), 0.0) - rc
    return sdf


def _line_to_pad_min(a, b, sdf):
    """Doğru parçası [a, b] boyunca konveks pad SDF'sinin kesin minimumu (altın kesit, <= 1e-6 mm)."""
    length = math.dist(a, b)
    if length <= 1e-12:
        return sdf(a[0], a[1])
    dx, dy = b[0] - a[0], b[1] - a[1]
    inv_phi = (math.sqrt(5.0) - 1.0) / 2.0
    lo, hi = 0.0, 1.0
    c = hi - (hi - lo) * inv_phi
    d = lo + (hi - lo) * inv_phi
    fc = sdf(a[0] + c * dx, a[1] + c * dy)
    fd = sdf(a[0] + d * dx, a[1] + d * dy)
    for _ in range(120):
        if (hi - lo) * length <= 1e-6:
            break
        if fc <= fd:
            hi, d, fd = d, c, fc
            c = hi - (hi - lo) * inv_phi
            fc = sdf(a[0] + c * dx, a[1] + c * dy)
        else:
            lo, c, fc = c, d, fd
            d = lo + (hi - lo) * inv_phi
            fd = sdf(a[0] + d * dx, a[1] + d * dy)
    mid = 0.5 * (lo + hi)
    return min(sdf(a[0], a[1]), sdf(b[0], b[1]), fc, fd, sdf(a[0] + mid * dx, a[1] + mid * dy))


def _circle_to_pad_min(center, rad, sdf, fine_step=1e-3):
    """Çember (center, rad) boyunca pad SDF'sinin minimumu (dışta analitik, içte/kesişimde <= fine_step)."""
    cx, cy = center
    if rad <= 1e-12:
        return sdf(cx, cy)
    dc = sdf(cx, cy)
    if dc >= rad:
        return dc - rad
    n_fine = max(720, math.ceil(math.tau * rad / fine_step))
    if n_fine <= 4096:
        step_a = math.tau / n_fine
        return min(sdf(cx + rad * math.cos(i * step_a), cy + rad * math.sin(i * step_a)) for i in range(n_fine))
    n_coarse = min(n_fine, max(720, math.ceil(math.tau * rad / 0.1)))
    coarse_a = math.tau / n_coarse
    coarse_arc = rad * coarse_a
    vals = [sdf(cx + rad * math.cos(i * coarse_a), cy + rad * math.sin(i * coarse_a)) for i in range(n_coarse)]
    best = min(vals)
    sub = max(2, math.ceil(coarse_arc / fine_step))
    sub_a = coarse_a / sub
    for i in range(n_coarse):
        v0 = vals[i]
        v1 = vals[(i + 1) % n_coarse]
        if 0.5 * (v0 + v1 - coarse_arc) >= best + 1e-12:
            continue
        base_a = i * coarse_a
        for k in range(1, sub):
            ang = base_a + k * sub_a
            val = sdf(cx + rad * math.cos(ang), cy + rad * math.sin(ang))
            if val < best:
                best = val
    return best


def silk_gap(mod, kid, kids):
    """Kaynak .kicad_mod içinde F.SilkS çizgisi/dairesi ile pad arasındaki en küçük boşluk (mm); DetForge kodu kullanmaz."""
    num = lambda node, tag: [float(v) for v in kid(node, tag)[1:3]]

    def stroke_width(g):
        sw = kid(kid(g, "stroke"), "width")
        if len(sw) > 1:
            return float(sw[1])
        w = kid(g, "width")
        return float(w[1]) if len(w) > 1 else 0.12

    def on_top_silk(g):
        layer = kid(g, "layer")
        return len(layer) > 1 and layer[1] in ("F.SilkS", "F.Silkscreen")

    lines = []
    for g in kids(mod, "fp_line"):
        if on_top_silk(g):
            lines.append((num(g, "start"), num(g, "end"), stroke_width(g)))
    circles = []
    for g in kids(mod, "fp_circle"):
        if on_top_silk(g):
            c = num(g, "center")
            end = kid(g, "end")
            if len(end) >= 3:
                rad = math.dist(c, [float(end[1]), float(end[2])])
            else:
                rad = float(kid(g, "radius")[1])
            circles.append((c, rad, stroke_width(g)))
    if not lines and not circles:
        return math.inf

    best = math.inf
    for q in kids(mod, "pad"):
        pad_kind = q[2].lower() if len(q) > 2 else "smd"
        if pad_kind == "np_thru_hole":
            continue
        layers_node = kid(q, "layers")
        if len(layers_node) > 1 and not ({"F.Cu", "*.Cu"} & set(layers_node[1:])):
            continue
        at_node = kid(q, "at")
        at = [float(at_node[1]), float(at_node[2])]
        try:
            rot = float(at_node[3]) if len(at_node) > 3 else 0.0
        except ValueError:
            rot = 0.0
        size = num(q, "size")
        shape = q[3].lower() if len(q) > 3 else "rect"
        rr_node = kid(q, "roundrect_rratio")
        rratio = float(rr_node[1]) if len(rr_node) > 1 else (0.25 if shape == "roundrect" else 0.0)
        sdf = _pad_sdf(at, rot, size, shape, rratio)
        for a, b, w in lines:
            gap = _line_to_pad_min(a, b, sdf) - w / 2.0
            if gap < best:
                best = gap
        for c, rad, w in circles:
            gap = _circle_to_pad_min(c, rad, sdf) - w / 2.0
            if gap < best:
                best = gap
    return best


def place_step(port, root, installs, shot):
    """Yerel kütüphanedeki her parçayı PCB Editöründe karta bırakır; pad'leri diskteki .kicad_mod ile karşılaştırır."""
    try:
        from playwright.sync_api import sync_playwright

        from playwright_pcb_e2e import kid, kids, near, read_sexpr
        from playwright_smoke import launch_browser
    except ImportError as exc:
        check("yerleştirme: Playwright kurulu (yoksa --skip-ui ile atlayın)", False, str(exc))
        return
    with sync_playwright() as p:
        browser = launch_browser(p)
        try:
            page = browser.new_page(viewport={"width": 1440, "height": 900})
            errors = []
            page.on("pageerror", lambda e: errors.append(str(e)))
            page.on("console", lambda m: errors.append(m.text) if m.type == "error" else None)

            def raw():
                return json.loads(page.evaluate("() => JSON.stringify(window.__dfPcbEditor.getDoc().raw)"))

            page.goto(f"http://127.0.0.1:{port}/?lang=tr", wait_until="networkidle", timeout=60000)
            page.click("#btnLangTr")
            page.click("#catBtnAll")
            if page.locator("#btnTourSkip").is_visible():
                page.click("#btnTourSkip")
            page.click('.tab[data-tab="pcb"]')
            page.wait_for_function("() => (window.__dfPcbEditor?.getDoc()?.parts?.length || 0) >= 4", timeout=30000)
            page.select_option("#pcbEdExampleSel", "empty")
            page.wait_for_function("() => window.__dfPcbEditor.getDoc().parts.length === 0", timeout=15000)
            mods = {}
            for i, (k, ins) in enumerate(installs.items()):
                spot = [10 + 13 * i, 20]
                page.locator("#pcbEdCanvas").focus()
                page.keyboard.press("a")
                page.wait_for_selector('#dlgPartsSource option[value="local"]', state="attached", timeout=10000)
                page.select_option("#dlgPartsSource", "local")
                page.fill("#dlgPartsQuery", "")
                page.press("#dlgPartsQuery", "Enter")
                page.wait_for_function("() => !document.getElementById('btnPartsSearch').disabled", timeout=30000)
                page.locator("#dlgPartsList .parts-hit").and_(page.locator(f"[data-id={json.dumps(ins['local_id'])}]")).click()
                page.wait_for_selector("#btnPartsAdd", timeout=30000)
                if page.locator("#chkPartsAccept").is_visible():
                    page.check("#chkPartsAccept")
                page.click("#btnPartsAdd")
                page.wait_for_selector("#dlgPartsDialog", state="hidden", timeout=30000)
                at = page.evaluate("(q) => { const v = window.__dfPcbEditor.getView(), b = v.canvas.getBoundingClientRect(), s = v.worldToScreen(...q); return [b.left + s[0], b.top + s[1]]; }", spot)
                page.mouse.move(*at, steps=4)
                page.mouse.click(*at)
                page.keyboard.press("Escape")
                doc = raw()
                if not check(f"yerleştirme: {k} karta bırakıldı", len(doc["parts"]) == i + 1, f"parça={len(doc['parts'])}"):
                    continue
                part = doc["parts"][-1]
                check(f"yerleştirme: {k} doğru parça, doğru yer", part["library"]["id"] == ins["local_id"] and near([part["x"], part["y"]], spot), f"{part['library'].get('id')} ({part['x']}, {part['y']})")
                prov, did = ins["local_id"].split("/", 1)
                mod = read_sexpr((root / "library" / "user_parts" / prov / did / "footprint.kicad_mod").read_text(encoding="utf-8"))
                mods[part["refdes"]] = mod
                # KiCad'de y aşağı, kart belgesinde yukarı
                want = [(q[1], [float(kid(q, "at")[1]), -float(kid(q, "at")[2]), *map(float, kid(q, "size")[1:3])]) for q in kids(mod, "pad")]
                got = [(q["num"], [q["x"], q["y"], q["w"], q["h"]]) for q in doc["footprints"][part["footprint_ref"]]["pads"]]
                same = len(want) == len(got) > 0 and all(any(g[0] == w[0] and near(g[1], w[1]) for g in got) for w in want)
                check(f"yerleştirme: {k} pad numarası/yeri/boyutu diskteki .kicad_mod ile aynı", same, f"pad={len(got)}")
                world = page.evaluate("(r) => window.__dfPcbEditor.getDoc().pads.filter((q) => q.refdes === r).map((q) => [q.num, q.x, q.y])", part["refdes"])
                check(f"yerleştirme: {k} padleri kartta doğru yerde", len(world) == len(got) and all(any(q[0] == n and near(q[1:], [spot[0] + g[0], spot[1] + g[1]]) for q in world) for n, g in got))
            doc = raw()
            st, r = call(port, "/api/pcb-doc/validate", {"doc": doc})
            check("yerleştirme: kart belgesi geçerli", st == 200, error_text(r) if st != 200 else f"parça={len(doc['parts'])}")
            page.click("#pcbEdDrcBtn")
            page.click("#pcbDrcRunBtn")
            page.wait_for_timeout(50)
            page.wait_for_function("() => { const q = window.__dfPcbEditor.getDrcPanel(); return !q.busy && !!q.audit; }", timeout=30000)
            found = page.evaluate("() => (window.__dfPcbEditor.getDrcPanel().audit.drc?.violations || []).filter((v) => v.severity === 'error').map((v) => ({ code: v.code, refdes: v.refdes, is: v.actual_value, limit: v.required_value }))")
            other = [f for f in found if f["code"] != "DRC-SILK-PAD"]
            check("yerleştirme: DRC'de bakır, delik, kenar ya da parça çakışması hatası yok", not other, f"hatalar={other}")
            # Serigrafi-pad bulgusu indirilen çizimin kendi özelliği olabilir: gizlenmez, dosyadan ayrıca hesaplanır
            for ref, mod in mods.items():
                told = [f for f in found if f["code"] == "DRC-SILK-PAD" and f["refdes"] == ref]
                gap, limit = silk_gap(mod, kid, kids), doc["rules"]["silkscreen_clearance_mm"]
                ok = bool(told) == (gap < limit) and (not told or abs(min(f["is"] for f in told) - gap) < 2e-3)
                check(f"yerleştirme: {ref} serigrafi-pad bulgusu dosyadaki çizimle uyuşuyor", ok, f"dosyadan {gap:.4f} mm, sınır {limit} mm, DRC={[f['is'] for f in told] or 'bulgu yok'}")
            page.click("#pcbDrcCloseBtn")
            page.click("#pcbEdFitBtn")
            page.wait_for_timeout(300)
            page.screenshot(path=str(shot))
            check("yerleştirme: sayfada hata yok", not errors, str(errors[:3]))
        except Exception as exc:  # tarayıcı adımı yarıda kalırsa denetim KALIR, rapor yine yazılır
            check("yerleştirme: akış tamamlandı", False, str(exc)[:600])
        finally:
            browser.close()


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--port", type=int, default=8811)
    ap.add_argument("--accept-easyeda-terms", action="store_true", help="EasyEDA koşullarını yerel/kişisel/ticari olmayan kullanım için kabul et")
    ap.add_argument("--skip-kicad", action="store_true", help="PC.1 KiCad adımlarını (yüzlerce istek) atla")
    ap.add_argument("--skip-ui", action="store_true", help="tarayıcıyla karta yerleştirme adımını atla (ÖLÇÜLMEDİ yazılır)")
    ap.add_argument("--bin")
    ap.add_argument("--out", default=str(REPO / ".agent" / "pcb_eda" / "canli" / "parts_live_check.json"))
    ap.add_argument("--budget-s", type=int, default=600, help="dizin oluşturma süre bütçesi")
    ap.add_argument("--keep", action="store_true", help="geçici kökü silme")
    a = ap.parse_args()
    binary = find_binary(a.bin)
    root = Path(tempfile.mkdtemp(prefix="df_parts_live_"))
    lib_root = root / "library" / "user_parts"
    t0 = time.time()
    # onay kaydı kullanıcı profiline değil, geçici kökteki ayar dosyasına yazılır
    envx = {"DETFORGE_PARTS_SETTINGS": str(root / "settings" / "parts_settings.json")}
    proc = start_server(binary, a.port, root, envx)
    installed = {}
    installs = {}
    try:
        # 0) PC.2: JLCSearch (TLV3501, 0805 100 nF) ve EasyEDA
        found = {}
        jlc_step(a.port, found)
        easyeda_step(a.port, a, found, installs)
        # 1) Arama (gerçek ağ; dizin ilk kez kurulur)
        for q, want in (() if a.skip_kicad else (("SOT-23-5", "SOT-23-5"), ("R_0805_2012Metric", "R_0805_2012Metric"))):
            t = time.time()
            st, r = call(a.port, "/api/parts/search", {"provider": "kicad", "kind": "footprint", "query": q, "limit": 10, "budget_s": a.budget_s})
            names = [h["name"] for h in r.get("hits", [])] if st == 200 else []
            idx = r.get("index") or {}
            check(
                f"arama '{q}' tam eşleşme",
                st == 200 and want in names,
                f"durum={st} süre={time.time()-t:.1f}s ilk={names[:3]} dizin={idx.get('libraries_indexed')}/{idx.get('libraries_total')} {error_text(r) if st != 200 else ''}",
            )
            if st == 200 and want in names:
                h = next(h for h in r["hits"] if h["name"] == want)
                installed[want] = h
                check(f"arama '{q}' kütüphane adı", bool(h["library"]), h["library"])
        # 2) Sembol eşleşmesi: kaynaktaki Footprint özelliği ile (uydurma yok)
        sot_fp = installed.get("SOT-23-5")
        sym_sot = None
        if sot_fp:
            want_fp = f"{sot_fp['library']}:SOT-23-5"
            st, r = call(a.port, "/api/parts/search", {"provider": "kicad", "kind": "symbol", "query": "AP2112K", "symbol_lib": "Regulator_Linear", "limit": 50})
            cand = [h for h in r.get("hits", []) if h.get("footprint") == want_fp] if st == 200 else []
            check("SOT-23-5 kılıfını kullanan sembol bulundu (kaynaktaki Footprint özelliği)", bool(cand), f"durum={st} aday={[h['id'] for h in cand][:3]}" + ("" if cand else f" gelen={error_text(r)}"))
            if cand:
                sym_sot = cand[0]["id"]
        # 3) İndir + dönüştür + pin/pad doğrula + ekle
        if sym_sot:
            sym_name = sym_sot.split("|")[0].split(":", 1)[1]
            sot = verify_part(a.port, f"SOT-23-5 ({sym_name})", sym_sot, ["1", "2", "3", "4", "5"], ["1", "2", "3", "4", "5"])
            if sot:
                installs["sot"] = sot
        res = installed.get("R_0805_2012Metric")
        if res:
            rid = f"Device:R|{res['library']}:R_0805_2012Metric"
            r = verify_part(a.port, "R_0805_2012Metric (Device:R)", rid, ["1", "2"], ["1", "2"])
            if r:
                installs["res"] = r
        # 4) Dosyalar diskte, KAYNAK.json alanları
        for k, ins in installs.items():
            prov, did = ins["local_id"].split("/", 1)
            d = lib_root / prov / did
            kay = json.loads((d / "KAYNAK.json").read_text(encoding="utf-8"))
            check(f"{k}: KAYNAK.json url/tarih/lisans/sha256", all(kay.get(f) for f in ("url", "tarih", "lisans", "sha256")), str(kay.get("url")))
            check(f"{k}: footprint.kicad_mod ve part.json yazıldı", (d / "footprint.kicad_mod").is_file() and (d / "part.json").is_file())
            if prov == "easyeda":
                check(f"{k}: KAYNAK.json 3B model sha256 + lisans notu yeniden dağıtımı yasaklar", "model.obj" in kay["sha256"] and "yeniden dağıtım yasak" in kay["lisans"], str(sorted(kay["sha256"])))
    finally:
        proc.terminate()
        try:
            proc.wait(timeout=10)
        except Exception:
            proc.kill()

    # 5) Çevrimdışı: ağ kullanılamaz vekille yeniden aç
    dead = {"HTTPS_PROXY": "http://127.0.0.1:9", "https_proxy": "http://127.0.0.1:9", "ALL_PROXY": "http://127.0.0.1:9", "NO_PROXY": "", "no_proxy": ""}
    out = Path(a.out)
    out.parent.mkdir(parents=True, exist_ok=True)
    if not a.skip_ui:  # arayüzün açılışta istediği depo dosyaları
        for d in ("examples", "library", "calibration", "validation"):
            shutil.copytree(REPO / d, root / d, dirs_exist_ok=True, ignore=shutil.ignore_patterns("user_parts", "user_projects"))
    proc = start_server(binary, a.port, root, {**dead, **envx})
    try:
        if found:
            st, r = call(a.port, "/api/parts/search", {"provider": "jlcsearch", "query": "TLV3501"})
            check("çevrimdışı: jlcsearch 503 + açık ileti", is_offline(st, r), error_text(r))
        if any(k.startswith("ee_") for k in installs):
            st, r = call(a.port, "/api/parts/preview", {"provider": "easyeda", "id": next(iter(found.values()))["id"]})
            check("çevrimdışı: easyeda 503 + açık ileti (onay kayıtlı)", is_offline(st, r), error_text(r))
        st, r = call(a.port, "/api/parts/search", {"provider": "kicad", "kind": "footprint", "query": "zzz_cevrimdisi_denemesi", "refresh": True, "budget_s": 5})
        check("çevrimdışı: ağ gerçekten kapalı (kicad araması 503 + açık ileti)", is_offline(st, r), error_text(r))
        st, r = call(a.port, "/api/parts/search", {"provider": "local", "query": ""})
        check("çevrimdışı: yerel kütüphane listesi", st == 200 and len(r["hits"]) == len(installs), f"parça={len(r.get('hits', []))}")
        for k, ins in installs.items():
            st, pv = call(a.port, "/api/parts/preview", {"provider": "local", "id": ins["local_id"]})
            ok = st == 200 and (pv["consistency"]["ok"] or ins.get("accepted_mismatch")) and not pv["notes"]
            if ok and k.startswith("ee_"):
                # datasheet: indirildiği andaki değerin aynısı; yoksa yine eksik diye bildirilmeli
                ds = pv.get("datasheet_url")
                same_ds = ds == ins["datasheet_url"] and (bool(ds) or "datasheet" in pv["missing_fields"])
                ok = same_ds and ((pv.get("model3d") or {}).get("downloaded_bytes") or 0) > 0
            check(f"çevrimdışı: {k} yerelden yeniden açıldı (sha256 uyuşuyor, tutarlı, 3B/datasheet korunmuş)", ok, error_text(pv) if st != 200 else f"pad={len(pv['footprint']['pads'])} pin={len((pv['symbol'] or {}).get('pins', []))} notlar={pv['notes']}")
        if a.skip_ui:
            print("Karta yerleştirme ATLANDI: --skip-ui verildi (ÖLÇÜLMEDİ)")
        elif check("yerleştirme: yerel kütüphanede parça var", bool(installs)):
            place_step(a.port, root, installs, out.with_suffix(".png"))
    finally:
        proc.terminate()
        try:
            proc.wait(timeout=10)
        except Exception:
            proc.kill()

    # 6) İndirilenler depoda iz bırakmamalı: depo içinde library/user_parts yok, git kirlenmedi
    check("indirilenler geçici kökte, depoda library/user_parts yeni dosya yok", not any((REPO / "library" / "user_parts").rglob("*")) if (REPO / "library" / "user_parts").exists() else True)
    sp = subprocess.run(["git", "-C", str(REPO), "status", "--porcelain", "--", "library"], capture_output=True, text=True)
    check("git status library/ temiz (indirilen dosya depoya girmedi)", sp.returncode == 0 and sp.stdout.strip() == "", sp.stdout.strip()[:200])
    failed = [r for r in RESULTS if not r["ok"]]
    out.write_text(json.dumps({"seconds": round(time.time() - t0, 1), "failed": len(failed), "results": RESULTS}, ensure_ascii=False, indent=1), encoding="utf-8")
    if not a.keep:
        shutil.rmtree(root, ignore_errors=True)
    print(f"\n{len(RESULTS) - len(failed)}/{len(RESULTS)} geçti, {time.time()-t0:.0f} s; rapor: {out}")
    return 1 if failed else 0


if __name__ == "__main__":
    sys.exit(main())
