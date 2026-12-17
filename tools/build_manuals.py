#!/usr/bin/env python3
"""Reproducible TR/EN screenshot and PDF manual builder for DetForge Studio.

Uses only Python 3 standard library and built-in Microsoft Edge headless
(`msedge.exe --headless=new`) — zero third-party installs required.

Workflow (/ DOC.E3 / DOC.E7 / DOC.E8 / DOC.E9 / DOC.E10 / DOC.2):
1. Starts `df-server` on a local loopback port (or uses `--server-url`).
2. Captures all 22 tabs of `ui/index.html` plus the 3D CAD Feature Tree view in TR and EN (46 PNGs):
      docs/pdf/screenshots/tr/tab_<shot>.png
      docs/pdf/screenshots/en/tab_<shot>.png
3. Renders the verified HTML+CSS `@page` manual sources to PDF via Edge headless:
      docs/pdf/src/DetForge_Kilavuz_TR.html -> docs/pdf/DetForge_Kilavuz_TR.pdf
      docs/pdf/src/DetForge_Manual_EN.html  -> docs/pdf/DetForge_Manual_EN.pdf
4. Verifies PNG magic headers, PDF headers, and source image references.

Examples:
    py tools/build_manuals.py
    py tools/build_manuals.py --skip-build --port 8790
    py tools/build_manuals.py --server-url http://127.0.0.1:8790
    py tools/build_manuals.py --skip-screenshots
    py tools/build_manuals.py --verify-sources
"""

from __future__ import annotations

import argparse
import json
import os
import re
import shutil
import subprocess
import sys
import tempfile
import time
import urllib.error
import urllib.request
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
SRC_DIR = ROOT / "docs" / "pdf" / "src"
SHOT_DIR = ROOT / "docs" / "pdf" / "screenshots"
OUT_DIR = ROOT / "docs" / "pdf"

# Exact 22 tabs in ui/index.html (+ DOC.ML + DOC.E4/ + + DOC.E6 + DOC.E8/ + DOC.E7/ + DOC.E9/ + DOC.E10/)
TABS: list[str] = [
    "3d",
    "spice",
    "mca",
    "field",
    "sweep",
    "coinc",
    "chain",
    "suite",
    "calib",
    "hw",
    "fem",
    "optics",
    "daq",
    "optuq",
    "bench",
    "history",
    "analysis",
    "assistant",
    "imaging",
    "radiation",
    "neutron",
    "spectro",
]

# Supplemental live UI panel views captured alongside the 22 tabs (DOC.E3):
# shot_id -> (data_tab, extra_query_params, virtual_time_budget_ms)
EXTRA_SHOT_SPECS: dict[str, tuple[str, str, int]] = {
    "3d-feature-tree": ("3d", "&cad=1", 12000),
}

# Ordered list of all 23 screenshots per language (46 PNGs total: 22 tabs + 3D Feature Tree)
SHOTS: list[str] = [
    "3d",
    "3d-feature-tree",
    "spice",
    "mca",
    "field",
    "sweep",
    "coinc",
    "chain",
    "suite",
    "calib",
    "hw",
    "fem",
    "optics",
    "daq",
    "optuq",
    "bench",
    "history",
    "analysis",
    "assistant",
    "imaging",
    "radiation",
    "neutron",
    "spectro",
]

LANGS: list[str] = ["tr", "en"]

MANUALS: list[tuple[str, Path, Path]] = [
    ("tr", SRC_DIR / "DetForge_Kilavuz_TR.html", OUT_DIR / "DetForge_Kilavuz_TR.pdf"),
    ("en", SRC_DIR / "DetForge_Manual_EN.html", OUT_DIR / "DetForge_Manual_EN.pdf"),
]

# Virtual time budget (ms) per tab so async fetches, canvases, and jobs finish cleanly
TAB_BUDGET_MS: dict[str, int] = {
    "3d": 8000,
    "spice": 8000,
    "mca": 9000,
    "field": 10000,
    "sweep": 14000,
    "coinc": 12000,
    "chain": 10000,
    "suite": 12000,
    "calib": 10000,
    "hw": 10000,
    "fem": 15000,
    "optics": 12000,
    "daq": 10000,
    "optuq": 12000,
    "bench": 9000,
    "history": 9000,
    "analysis": 10000,
    "assistant": 9000,
    "imaging": 15000,
    "radiation": 10000,
    "neutron": 12000,
    "spectro": 12000,
}


def find_msedge(explicit: str | None = None) -> Path:
    """Locate Microsoft Edge executable on Windows (or Chromium/Edge on PATH)."""
    candidates: list[Path] = []
    if explicit:
        candidates.append(Path(explicit))
    for name in ("msedge.exe", "msedge", "microsoft-edge"):
        hit = shutil.which(name)
        if hit:
            candidates.append(Path(hit))
    program_files_x86 = os.environ.get("ProgramFiles(x86)", r"C:\Program Files (x86)")
    program_files = os.environ.get("ProgramFiles", r"C:\Program Files")
    local_app_data = os.environ.get("LOCALAPPDATA", "")
    for base in (program_files_x86, program_files, local_app_data):
        if base:
            candidates.append(Path(base) / "Microsoft" / "Edge" / "Application" / "msedge.exe")

    for cand in candidates:
        if cand.is_file():
            return cand
    raise FileNotFoundError(
        "Microsoft Edge (msedge.exe) not found. Pass --edge <path-to-msedge.exe>."
    )


def find_df_server(skip_build: bool) -> Path:
    """Return path to an up-to-date df-server executable, building it unless --skip-build is set."""
    target_dir = Path(os.environ.get("CARGO_TARGET_DIR", ROOT / "target"))
    exe_name = "df-server.exe" if os.name == "nt" else "df-server"
    if not skip_build:
        print("[build] Ensuring df-server is up to date (cargo build -j 2 -p df-server)...")
        subprocess.run(
            ["cargo", "build", "-j", "2", "-p", "df-server"],
            cwd=ROOT,
            check=True,
        )
        cand = target_dir / "debug" / exe_name
        if cand.is_file():
            return cand
    cands = [
        target_dir / profile / exe_name
        for profile in ("debug", "release")
        if (target_dir / profile / exe_name).is_file()
    ]
    if cands:
        return max(cands, key=lambda p: p.stat().st_mtime)
    raise FileNotFoundError(
        f"df-server binary not found under {target_dir}"
        + (" and --skip-build was set." if skip_build else ".")
    )


def wait_for_server(base_url: str, timeout_s: float = 30.0) -> None:
    """Poll /api/state until the server responds HTTP 200."""
    deadline = time.monotonic() + timeout_s
    url = f"{base_url.rstrip('/')}/api/state"
    last_err: Exception | None = None
    while time.monotonic() < deadline:
        try:
            with urllib.request.urlopen(url, timeout=2.0) as resp:
                if resp.status == 200:
                    return
        except (OSError, urllib.error.URLError) as exc:
            last_err = exc
        time.sleep(0.15)
    raise RuntimeError(f"df-server did not become ready at {url} within {timeout_s}s: {last_err}")


def run_edge(
    edge: Path,
    extra_args: list[str],
    url_or_file: str,
    timeout_s: int = 90,
) -> None:
    """Invoke msedge.exe --headless=new with an isolated temporary user-data-dir."""
    profile_dir = Path(tempfile.mkdtemp(prefix="detforge_edge_"))
    try:
        cmd = [
            str(edge),
            "--headless=new",
            "--disable-gpu",
            "--no-first-run",
            "--no-default-browser-check",
            "--disable-extensions",
            "--disable-background-networking",
            "--hide-scrollbars",
            f"--user-data-dir={profile_dir}",
            *extra_args,
            url_or_file,
        ]
        res = subprocess.run(
            cmd,
            cwd=ROOT,
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
            timeout=timeout_s,
            text=True,
            encoding="utf-8",
            errors="replace",
        )
        if res.returncode != 0:
            raise RuntimeError(
                f"Edge headless failed (rc={res.returncode}) for {url_or_file}\n"
                f"STDERR:\n{res.stderr.strip()}"
            )
    finally:
        shutil.rmtree(profile_dir, ignore_errors=True)


def capture_screenshots(
    edge: Path,
    base_url: str,
    window_size: str,
    budget_scale: float,
    only_langs: list[str],
    only_tabs: list[str],
) -> list[Path]:
    """Capture all requested tab and panel screenshots in TR and EN."""
    captured: list[Path] = []
    base = base_url.rstrip("/")
    for lang in only_langs:
        lang_dir = SHOT_DIR / lang
        lang_dir.mkdir(parents=True, exist_ok=True)
        for shot in only_tabs:
            out_png = lang_dir / f"tab_{shot}.png"
            if shot in EXTRA_SHOT_SPECS:
                tab, extra_q, base_budget = EXTRA_SHOT_SPECS[shot]
            else:
                tab, extra_q, base_budget = shot, "", TAB_BUDGET_MS.get(shot, 10000)
            budget = int(base_budget * budget_scale)
            url = f"{base}/?lang={lang}&tab={tab}{extra_q}&capture=1"
            print(f"[shot] {lang.upper()} shot={shot:<16} -> {out_png.relative_to(ROOT)} (budget={budget}ms)")
            run_edge(
                edge,
                [
                    f"--window-size={window_size}",
                    "--force-device-scale-factor=1",
                    f"--virtual-time-budget={budget}",
                    f"--screenshot={out_png}",
                ],
                url,
                timeout_s=120,
            )
            verify_png(out_png)
            captured.append(out_png)
        if len(only_tabs) == len(SHOTS):
            import hashlib
            by_hash: dict[str, list[str]] = {}
            for p in captured[-len(only_tabs):]:
                h = hashlib.sha256(p.read_bytes()).hexdigest()
                by_hash.setdefault(h, []).append(p.name)
            dups = [names for names in by_hash.values() if len(names) > 1]
            if dups:
                raise RuntimeError(f"Duplicate {lang.upper()} screenshots (tabs did not switch): {dups}")
    return captured


def render_pdfs(
    edge: Path,
    only_langs: list[str],
    allow_missing_screenshots: bool = False,
) -> list[Path]:
    """Compile TR and EN HTML manuals to PDF via Edge headless --print-to-pdf."""
    OUT_DIR.mkdir(parents=True, exist_ok=True)
    built: list[Path] = []
    for lang, src_html, out_pdf in MANUALS:
        if lang not in only_langs:
            continue
        if not src_html.is_file():
            raise FileNotFoundError(f"Manual source missing: {src_html}")
        if not allow_missing_screenshots:
            for shot in SHOTS:
                shot_path = SHOT_DIR / lang / f"tab_{shot}.png"
                verify_png(shot_path)
        file_uri = src_html.resolve().as_uri()
        print(f"[pdf ] {lang.upper()} {src_html.relative_to(ROOT)} -> {out_pdf.relative_to(ROOT)}")
        run_edge(
            edge,
            [
                "--no-pdf-header-footer",
                "--print-to-pdf-no-header",
                f"--print-to-pdf={out_pdf.resolve()}",
            ],
            file_uri,
            timeout_s=120,
        )
        verify_pdf(out_pdf)
        built.append(out_pdf)
    return built


def verify_png(path: Path) -> None:
    if not path.is_file():
        raise RuntimeError(f"Expected screenshot not created: {path}")
    data = path.read_bytes()
    if len(data) < 2048 or not data.startswith(b"\x89PNG\r\n\x1a\n"):
        raise RuntimeError(f"Invalid or tiny PNG ({len(data)} bytes): {path}")


def verify_pdf(path: Path) -> None:
    if not path.is_file():
        raise RuntimeError(f"Expected PDF not created: {path}")
    data = path.read_bytes()
    if len(data) < 8192 or not data.startswith(b"%PDF-"):
        raise RuntimeError(f"Invalid or tiny PDF ({len(data)} bytes): {path}")


def _strip_tags(fragment: str) -> str:
    return re.sub(r"\s+", " ", re.sub(r"<[^>]+>", " ", fragment)).strip()


def _table_row_counts(html_text: str) -> list[int]:
    tables = re.findall(r"<table\b[^>]*>(.*?)</table>", html_text, flags=re.DOTALL)
    return [len(re.findall(r"<tr\b", tbl)) for tbl in tables]


def verify_sources() -> None:
    """Static verification of TR/EN HTML sources, captions, version/DOC.2 stamp, TR/EN parity, and 23-figure refs."""
    css_path = SRC_DIR / "manual.css"
    if not css_path.is_file():
        raise FileNotFoundError(f"Missing stylesheet: {css_path}")
    ui_html = (ROOT / "ui" / "index.html").read_text(encoding="utf-8")
    ui_tabs = re.findall(r'data-tab="([a-z0-9-]+)"', ui_html)
    if ui_tabs != TABS:
        raise RuntimeError(f"Tab list mismatch vs ui/index.html: script={TABS} ui={ui_tabs}")
    expected_shot_order = [TABS[0], "3d-feature-tree", *TABS[1:]]
    if SHOTS != expected_shot_order:
        raise RuntimeError(f"SHOTS mismatch vs expected order: script={SHOTS} expected={expected_shot_order}")

    cargo_toml = (ROOT / "Cargo.toml").read_text(encoding="utf-8")
    ver_m = re.search(r'^version\s*=\s*"([^"]+)"', cargo_toml, flags=re.MULTILINE)
    if not ver_m:
        raise RuntimeError("Could not parse workspace version from Cargo.toml")
    workspace_version = ver_m.group(1)

    bench_y_path = ROOT / "validation" / "benchmarks" / "y_neutron_psd" / "result.json"
    if not bench_y_path.is_file():
        raise FileNotFoundError(f"Missing DOC.E9 benchmark result: {bench_y_path}")
    bench_y = json.loads(bench_y_path.read_text(encoding="utf-8"))
    y_bonner_status = bench_y["acceptance_checks"]["y1_bonner_sphere_response"]["status"]
    if y_bonner_status not in ("PASS", "ÖLÇÜLMEDİ (blocked)"):
        raise RuntimeError(f"Unexpected y1 Bonner status: {y_bonner_status!r}")
    y_tokens = (
        f"{bench_y['y1_moderator_thermalization']['max_rel_err']:.5f}",
        f"{bench_y['y2_psd_fom_and_leakage']['fom_min']:.3f}",
        f"{bench_y['y2_psd_fom_and_leakage']['fom_batch_rel_std']:.5f}",
        f"{bench_y['y3_tof_energy_recovery']['recovered_rel_fwhm']:.6f}",
        f"{bench_y['y3_tof_energy_recovery']['mean_recovery_rel_err']:.6f}",
        f"{bench_y['y3_tof_energy_recovery']['recovered_mean_mev']:.4f}",
        f"{bench_y['y3_tof_energy_recovery']['true_flight_time_ns']:.2f}",
        str(bench_y["determinism"]["seed_base"]),
    )

    bench_z_path = ROOT / "validation" / "benchmarks" / "z_spectro_nuclide_id" / "result.json"
    if not bench_z_path.is_file():
        raise FileNotFoundError(f"Missing DOC.E10 benchmark result: {bench_z_path}")
    bench_z = json.loads(bench_z_path.read_text(encoding="utf-8"))
    if bench_z.get("all_pass") is not True:
        raise RuntimeError(f"Unexpected z_spectro_nuclide_id all_pass: {bench_z.get('all_pass')!r}")
    z_checks = bench_z["acceptance_checks"]
    z_peaks = bench_z["z2_overlapping_peak_areas"]["per_peak"]
    z_tokens = (
        f"{z_checks['z1_sensitivity']['measured']:.4f}",
        f"{z_checks['z1_false_positive_rate']['measured']:.4f}",
        f"{z_checks['z2_peak_area_max_rel_err']['measured']:.5f}",
        f"{z_peaks[0]['rel_err']:.5f}",
        f"{z_peaks[1]['rel_err']:.5f}",
        str(bench_z["determinism"]["seed_base"]),
    )

    perf_path = ROOT / "validation" / "benchmarks" / "perf_regression.json"
    if not perf_path.is_file():
        raise FileNotFoundError(f"Missing E11.3 perf regression artifact: {perf_path}")
    perf_json = json.loads(perf_path.read_text(encoding="utf-8"))
    if perf_json.get("gate", {}).get("fail") is not False:
        raise RuntimeError(f"Unexpected perf_regression.json gate.fail: {perf_json.get('gate')!r}")
    e11_tokens = (
        "G1",
        "E11.1",
        "E11.2",
        "E11.3",
        "E11.4",
        "df-studio batch",
        "perf_regression.json",
        f"{perf_json['crates']['df-engine-lod0']['wall_s']:.3f}",
        f"{perf_json['crates']['df-cli']['wall_s']:.3f}",
        f"{perf_json['crates']['df-cli']['peak_rss_mb']:.1f}",
    )

    structures: dict[str, dict[str, object]] = {}
    caption_prefix = {"tr": "Şekil", "en": "Figure"}

    for lang, src_html, _ in MANUALS:
        text = src_html.read_text(encoding="utf-8")
        if 'href="manual.css"' not in text:
            raise RuntimeError(f"{src_html.name} does not link manual.css")
        if f"v{workspace_version}" not in text:
            raise RuntimeError(f"{src_html.name} does not mention workspace version v{workspace_version}")
        if "DOC.2" not in text:
            raise RuntimeError(f"{src_html.name} does not carry the DOC.2 final edition stamp")
        if "DOC.E8" not in text:
            raise RuntimeError(f"{src_html.name} does not carry the DOC.E8 imaging edition stamp")
        if "DOC.E9" not in text:
            raise RuntimeError(f"{src_html.name} does not carry the DOC.E9 neutron & PSD edition stamp")
        if "DOC.E10" not in text:
            raise RuntimeError(f"{src_html.name} does not carry the DOC.E10 spectroscopy & N42.42 edition stamp")

        imgs = re.findall(r'src="\.\./screenshots/([a-z]+)/tab_([a-z0-9-]+)\.png"', text)
        expected = [(lang, s) for s in SHOTS]
        if imgs != expected:
            raise RuntimeError(
                f"{src_html.name} screenshot refs mismatch.\n"
                f"  expected ({len(expected)}): {expected}\n"
                f"  found    ({len(imgs)}): {imgs}"
            )

        figures = re.findall(
            r'<figure class="shot-card">(.*?)</figure>',
            text,
            flags=re.DOTALL,
        )
        if len(figures) != len(SHOTS):
            raise RuntimeError(
                f"{src_html.name} expected {len(SHOTS)} <figure class=\"shot-card\"> blocks, found {len(figures)}"
            )
        prefix = caption_prefix[lang]
        for idx, (shot, fig_html) in enumerate(zip(SHOTS, figures), start=1):
            img_m = re.search(
                r'<img\s+src="\.\./screenshots/' + re.escape(lang) + r"/tab_" + re.escape(shot) + r'\.png"\s+alt="([^"]+)"',
                fig_html,
            )
            if not img_m or not img_m.group(1).strip():
                raise RuntimeError(f"{src_html.name} figure {idx} (shot={shot}) missing valid img/alt")
            cap_m = re.search(
                r'<figcaption class="shot-caption">(.*?)</figcaption>',
                fig_html,
                flags=re.DOTALL,
            )
            if not cap_m:
                raise RuntimeError(f"{src_html.name} figure {idx} (shot={shot}) missing <figcaption class=\"shot-caption\">")
            cap_text = _strip_tags(cap_m.group(1))
            if not cap_text.startswith(f"{prefix} {idx}") or len(cap_text) < 40:
                raise RuntimeError(
                    f"{src_html.name} figure {idx} (shot={shot}) invalid caption: {cap_text!r}"
                )

        for bad_marker in ("TODO-KAYNAK", "TBD", "LOREM IPSUM"):
            if bad_marker in text.upper():
                raise RuntimeError(f"{src_html.name} contains placeholder marker: {bad_marker}")

        # DOC.E9: the "Nötron & PSD" / "Neutron & PSD" tab figure must cite its live API, modes, benchmark and manual.
        neutron_fig = figures[SHOTS.index("neutron")]
        for needle in (
            'data-tab="neutron"',
            "POST /api/neutron",
            "psd_density",
            "<code>fom</code>",
            "moderator_scan",
            "y_neutron_psd",
            "docs/manual/notron-psd.md",
            "DOC.E9",
        ):
            if needle not in neutron_fig:
                raise RuntimeError(f"{src_html.name} neutron figure missing {needle!r}")
        for needle in (
            "validation/benchmarks/y_neutron_psd/benchmark.json",
            "y_neutron_psd/result.json",
            "ej309_psd_fom",
            "df-neutron",
            "E9.1",
            "E9.2",
            "E9.3",
            "E9.4",
            *y_tokens,
        ):
            if needle not in text:
                raise RuntimeError(f"{src_html.name} missing DOC.E9 reference {needle!r}")

        # DOC.E10: the "İleri Spektroskopi & N42.42" / "Adv. Spectroscopy & N42.42" tab figure must cite its live API, modes, benchmark and manual.
        spectro_fig = figures[SHOTS.index("spectro")]
        for needle in (
            'data-tab="spectro"',
            "POST /api/spectro",
            "<code>analyze</code>",
            "<code>n42_import</code>",
            "<code>n42_export</code>",
            "<code>currie_mda</code>",
            "n42_nuclide_id",
            "z_spectro_nuclide_id",
            "docs/manual/ileri-spektroskopi.md",
            "DOC.E10",
        ):
            if needle not in spectro_fig:
                raise RuntimeError(f"{src_html.name} spectro figure missing {needle!r}")
        for needle in (
            "validation/benchmarks/z_spectro_nuclide_id/benchmark.json",
            "z_spectro_nuclide_id/result.json",
            "n42_nuclide_id",
            "df-spectro",
            "E10.1",
            "E10.2",
            "E10.3",
            "E10.4",
            *z_tokens,
            *e11_tokens,
        ):
            if needle not in text:
                raise RuntimeError(f"{src_html.name} missing DOC.E10/G1 reference {needle!r}")

        structures[lang] = {
            "chapters": len(re.findall(r'<h1\b[^>]*class="[^"]*\bchapter\b', text)),
            "h2": len(re.findall(r"<h2\b", text)),
            "kpis": len(re.findall(r'<div class="kpi">', text)),
            "tables": _table_row_counts(text),
            "figures": len(figures),
        }

    if structures["tr"] != structures["en"]:
        raise RuntimeError(
            f"TR/EN structural parity mismatch:\n  tr={structures['tr']}\n  en={structures['en']}"
        )
    print(
        f"[OK] Verified TR & EN sources ({len(SHOTS)} captioned figures x 2 langs = {len(SHOTS) * 2}, "
        f"parity={structures['tr']}, v{workspace_version})"
    )


def parse_args() -> argparse.Namespace:
    p = argparse.ArgumentParser(
        description="Build DetForge Studio TR/EN UI screenshots (46 PNG) and PDF manuals via Edge headless."
    )
    p.add_argument("--edge", default=None, help="Explicit path to msedge.exe")
    p.add_argument("--server-url", default=None, help="Use an already-running df-server URL (e.g. http://127.0.0.1:8790)")
    p.add_argument("--port", type=int, default=8790, help="Port when starting df-server automatically (default: 8790)")
    p.add_argument("--skip-build", action="store_true", help="Do not run `cargo build -p df-server` if binary is missing")
    p.add_argument("--skip-screenshots", action="store_true", help="Skip capturing the 46 PNG screenshots")
    p.add_argument(
        "--allow-missing-screenshots",
        action="store_true",
        help="Allow PDF compilation even when some tab PNGs are missing (draft mode)",
    )
    p.add_argument("--skip-pdf", action="store_true", help="Skip generating the TR/EN PDFs")
    p.add_argument("--verify-sources", action="store_true", help="Only validate HTML sources & 23-figure references and exit")
    p.add_argument("--window-size", default="1440,920", help="Screenshot viewport W,H (default: 1440,920)")
    p.add_argument("--budget-scale", type=float, default=1.0, help="Multiply virtual-time-budget on slower machines (e.g. 1.5)")
    p.add_argument("--langs", default="tr,en", help="Comma-separated languages to build (default: tr,en)")
    p.add_argument("--tabs", default=",".join(SHOTS), help="Comma-separated shot IDs to capture (default: all 23)")
    return p.parse_args()


def main() -> int:
    args = parse_args()
    verify_sources()
    if args.verify_sources:
        return 0

    only_langs = [x.strip().lower() for x in args.langs.split(",") if x.strip()]
    only_tabs = [x.strip() for x in args.tabs.split(",") if x.strip()]
    for lang in only_langs:
        if lang not in LANGS:
            raise ValueError(f"Unknown language: {lang} (expected tr, en)")
    for tab in only_tabs:
        if tab not in SHOTS:
            raise ValueError(f"Unknown shot: {tab} (expected one of {SHOTS})")

    edge = find_msedge(args.edge)
    print(f"[env ] Microsoft Edge: {edge}")

    server_proc: subprocess.Popen[bytes] | None = None
    try:
        if not args.skip_screenshots:
            if args.server_url:
                base_url = args.server_url
                wait_for_server(base_url, timeout_s=15.0)
            else:
                exe = find_df_server(skip_build=args.skip_build)
                base_url = f"http://127.0.0.1:{args.port}"
                print(f"[srv ] Starting {exe.name} on {base_url} ...")
                server_proc = subprocess.Popen(
                    [str(exe), "--port", str(args.port), "--root", str(ROOT)],
                    cwd=ROOT,
                    stdout=subprocess.DEVNULL,
                    stderr=subprocess.DEVNULL,
                )
                wait_for_server(base_url, timeout_s=30.0)
            captured = capture_screenshots(
                edge=edge,
                base_url=base_url,
                window_size=args.window_size,
                budget_scale=args.budget_scale,
                only_langs=only_langs,
                only_tabs=only_tabs,
            )
            print(f"[OK  ] Captured {len(captured)} screenshot(s).")

        if not args.skip_pdf:
            pdfs = render_pdfs(
                edge=edge,
                only_langs=only_langs,
                allow_missing_screenshots=args.allow_missing_screenshots,
            )
            for pdf in pdfs:
                size_kib = pdf.stat().st_size / 1024.0
                print(f"[OK  ] Built {pdf.relative_to(ROOT)} ({size_kib:.1f} KiB)")
    finally:
        if server_proc is not None:
            server_proc.terminate()
            try:
                server_proc.wait(timeout=5)
            except subprocess.TimeoutExpired:
                server_proc.kill()
                server_proc.wait()
            print("[srv ] Stopped df-server.")

    return 0


if __name__ == "__main__":
    try:
        sys.exit(main())
    except Exception as exc:
        print(f"[FAIL] {exc}", file=sys.stderr)
        sys.exit(1)
