#!/usr/bin/env python3
"""Zero-state portable release verification & live `/api/health` smoke test (REL.1).

Verifies `dist/detforge-<ver>-win64.zip` and `dist/SHA256SUMS.txt`:
1. If the release archive or `dist/SHA256SUMS.txt` is missing (and `--no-build` is not set),
   builds the portable distribution via `tools/package_win.py` first.
2. Verifies `dist/SHA256SUMS.txt` against `dist/detforge-<ver>-win64.zip`.
3. Audits archive structure: single root folder `DetForge-Studio-<ver>/`, no path traversal,
   no `ui/` directory (UI must be embedded), no build/cache/user artifacts, required binaries,
   examples, catalog, docs, TR/EN PDF manuals, and in-package `SHA256SUMS.txt`.
4. Extracts the ZIP into a clean, isolated temporary directory outside the repo.
5. Verifies every file listed in extracted `DetForge-Studio-<ver>/SHA256SUMS.txt` and validates
   both TR/EN PDF headers (`%PDF-`, >= 8 KiB).
6. Runs `df-studio.exe --version` and `df-studio.exe validate examples/lyso_sipm_tia.dfproj.json`
   from the extracted directory.
7. Launches `df-server.exe` from the extracted directory on an ephemeral loopback port and runs
   live HTTP smoke tests against `/api/health`, embedded UI assets (`/`, `/app.js`, `/cad3d.js`,
   `/styles.css`, `/analysis.js`, `/fem.js`, `/vendor/codemirror/codemirror.min.js`) with zero
   `ui/` directory on disk, plus `/api/version`, `/api/catalog`, `/api/examples`, `/api/gallery`,
   and `/api/state`.

Usage (repo root):
    py tools/verify_release_zip.py [--no-build | --rebuild] [--jobs 2]
"""

from __future__ import annotations

import argparse
import json
import os
import re
import shutil
import socket
import subprocess
import sys
import tempfile
import time
import urllib.error
import urllib.request
import zipfile
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
sys.path.insert(0, str(ROOT / "tools"))

import package_win as pkg  # noqa: E402

SHA256_LINE_RE = re.compile(r"^([0-9a-fA-F]{64})  (.+)$")

FORBIDDEN_TOP_OR_SUBPATHS: tuple[str, ...] = (
    "ui/",
    "target/",
    "cache/",
    "runs/",
    ".git/",
    "scratch_bq/",
    "calibration/cache/",
    "library/user/",
    "library/user_cad/",
    "library/user_fields/",
    "library/user_projects/",
    "library/user_files/",
)

EMBEDDED_UI_SMOKE_PATHS: tuple[tuple[str, str], ...] = (
    ("/", "text/html"),
    ("/styles.css", "text/css"),
    ("/app.js", "application/javascript"),
    ("/cad3d.js", "application/javascript"),
    ("/analysis.js", "application/javascript"),
    ("/fem.js", "application/javascript"),
    ("/vendor/codemirror/codemirror.min.js", "application/javascript"),
)

_NO_PROXY_OPENER = urllib.request.build_opener(urllib.request.ProxyHandler({}))


def parse_sha256sums(text: str) -> dict[str, str]:
    """Parse standard `sha256sum` (`<64-hex>  <path>`) content into `{path: digest}`."""
    result: dict[str, str] = {}
    for lineno, raw in enumerate(text.splitlines(), start=1):
        line = raw.strip("\r\n")
        if not line:
            continue
        m = SHA256_LINE_RE.match(line)
        if not m:
            raise ValueError(f"Malformed SHA256SUMS line {lineno}: {line!r}")
        digest = m.group(1).lower()
        rel = m.group(2)
        if rel in result:
            raise ValueError(f"Duplicate SHA256SUMS entry at line {lineno}: {rel!r}")
        if rel.startswith("/") or "\\" in rel or ".." in Path(rel).parts:
            raise ValueError(f"Unsafe path in SHA256SUMS line {lineno}: {rel!r}")
        result[rel] = digest
    if not result:
        raise ValueError("SHA256SUMS file is empty")
    return result


def verify_sha256sums_file(
    sums_path: Path,
    base_dir: Path,
    *,
    require_exact_tree: bool = False,
    required_entries: tuple[str, ...] = (),
) -> dict[str, str]:
    """Verify every digest in `sums_path` against files under `base_dir`."""
    if not sums_path.is_file():
        raise FileNotFoundError(f"Missing checksum manifest: {sums_path}")
    entries = parse_sha256sums(sums_path.read_text(encoding="utf-8"))
    for req in required_entries:
        if req not in entries:
            raise RuntimeError(f"{sums_path.name} missing required entry: {req}")

    for rel, expected in entries.items():
        target = base_dir / rel
        if not target.is_file():
            raise FileNotFoundError(f"Checksummed file missing: {target}")
        actual = pkg.sha256_file(target)
        if actual != expected:
            raise RuntimeError(
                f"SHA-256 mismatch for {rel}: expected {expected}, got {actual}"
            )

    if require_exact_tree:
        on_disk = {
            p.relative_to(base_dir).as_posix()
            for p in base_dir.rglob("*")
            if p.is_file() and p.resolve() != sums_path.resolve()
        }
        extra = sorted(on_disk - set(entries.keys()))
        if extra:
            raise RuntimeError(
                f"Unlisted files found outside {sums_path.name}: {extra[:10]}"
            )
    return entries


def required_package_files(ver: str) -> tuple[str, ...]:
    """Required relative paths inside `DetForge-Studio-<ver>/`."""
    ext = ".exe" if os.name == "nt" else ""
    return (
        f"df-server{ext}",
        f"df-studio{ext}",
        "DetForge-Studio.bat",
        "SHA256SUMS.txt",
        "docs/pdf/DetForge_Kilavuz_TR.pdf",
        "docs/pdf/DetForge_Manual_EN.pdf",
        "examples/lyso_sipm_tia.dfproj.json",
        "examples/gallery.json",
        "README.md",
        "LICENSE",
        "NOTICE",
        "THIRD_PARTY_LICENSES.md",
        "DATA_LICENSE.md",
        "CHANGELOG.md",
        "CITATION.cff",
    )


def inspect_zip_archive(zip_path: Path, expected_ver: str) -> dict[str, int]:
    """Audit zip archive hygiene, single root folder, forbidden paths, and required files."""
    if not zip_path.is_file():
        raise FileNotFoundError(f"Release zip not found: {zip_path}")
    expected_root = f"DetForge-Studio-{expected_ver}"

    with zipfile.ZipFile(zip_path, "r") as zf:
        bad = zf.testzip()
        if bad is not None:
            raise RuntimeError(f"Corrupt ZIP member: {bad}")
        infos = zf.infolist()
        if not infos:
            raise RuntimeError("Release ZIP is empty")

        rel_files: set[str] = set()
        for info in infos:
            name = info.filename
            if "\\" in name or name.startswith("/") or re.match(r"^[A-Za-z]:", name):
                raise RuntimeError(f"Unsafe ZIP entry path: {name!r}")
            parts = [p for p in name.split("/") if p]
            if not parts or ".." in parts:
                raise RuntimeError(f"Invalid or traversal ZIP entry: {name!r}")
            if parts[0] != expected_root:
                raise RuntimeError(
                    f"ZIP entry outside single root folder '{expected_root}/': {name!r}"
                )
            if info.is_dir():
                continue
            sub = "/".join(parts[1:])
            if not sub:
                continue
            for forbidden in FORBIDDEN_TOP_OR_SUBPATHS:
                if sub.startswith(forbidden) or f"/{forbidden}" in sub:
                    raise RuntimeError(
                        f"Forbidden path shipped in release ZIP ({forbidden}): {name}"
                    )
            if "__pycache__/" in sub or sub.endswith(".pyc"):
                raise RuntimeError(f"Python cache artifact shipped in release ZIP: {name}")
            rel_files.add(sub)

    missing = [req for req in required_package_files(expected_ver) if req not in rel_files]
    if missing:
        raise RuntimeError(f"Release ZIP missing required files: {missing}")

    lib_count = sum(1 for f in rel_files if f.startswith("library/"))
    ex_count = sum(1 for f in rel_files if f.startswith("examples/"))
    manual_count = sum(1 for f in rel_files if f.startswith("docs/manual/"))
    if lib_count == 0 or ex_count == 0 or manual_count == 0:
        raise RuntimeError(
            f"Incomplete portable contents: library={lib_count}, examples={ex_count}, docs/manual={manual_count}"
        )

    return {
        "total_files": len(rel_files),
        "library_files": lib_count,
        "example_files": ex_count,
        "manual_files": manual_count,
    }


def safe_extract_zip(zip_path: Path, dest_dir: Path) -> None:
    """Safely extract zip entries after checking each destination stays within `dest_dir`."""
    dest_resolved = dest_dir.resolve()
    with zipfile.ZipFile(zip_path, "r") as zf:
        for info in zf.infolist():
            target = (dest_resolved / info.filename).resolve()
            if dest_resolved not in target.parents and target != dest_resolved:
                raise RuntimeError(f"Zip slip blocked for entry: {info.filename!r}")
        zf.extractall(dest_resolved)


def _norm_path(p: Path) -> str:
    return os.path.normcase(str(p.resolve()))


def _pick_free_port() -> int:
    with socket.socket(socket.AF_INET, socket.SOCK_STREAM) as sock:
        sock.bind(("127.0.0.1", 0))
        return int(sock.getsockname()[1])


def _http_get(url: str, timeout: float = 10.0) -> tuple[int, str, bytes]:
    req = urllib.request.Request(url, method="GET")
    with _NO_PROXY_OPENER.open(req, timeout=timeout) as resp:
        ctype = resp.headers.get("Content-Type", "")
        return int(resp.status), ctype, resp.read()


def _http_get_json(url: str, timeout: float = 15.0) -> tuple[int, dict]:
    status, _ctype, body = _http_get(url, timeout=timeout)
    data = json.loads(body.decode("utf-8"))
    if not isinstance(data, dict):
        raise RuntimeError(f"Expected JSON object from {url}, got {type(data).__name__}")
    return status, data


def run_cli_smoke(pkg_root: Path, expected_ver: str) -> str:
    """Run `df-studio --version` and `df-studio validate` from the extracted portable folder."""
    ext = ".exe" if os.name == "nt" else ""
    cli = pkg_root / f"df-studio{ext}"

    ver_res = subprocess.run(
        [str(cli), "--version"],
        cwd=str(pkg_root),
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
        text=True,
        encoding="utf-8",
        errors="replace",
        timeout=30,
    )
    if ver_res.returncode != 0 or f"v{expected_ver}" not in ver_res.stdout:
        raise RuntimeError(
            f"df-studio --version failed (rc={ver_res.returncode}): "
            f"stdout={ver_res.stdout.strip()!r}, stderr={ver_res.stderr.strip()!r}"
        )

    val_res = subprocess.run(
        [str(cli), "validate", "examples/lyso_sipm_tia.dfproj.json"],
        cwd=str(pkg_root),
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
        text=True,
        encoding="utf-8",
        errors="replace",
        timeout=30,
    )
    if val_res.returncode != 0:
        raise RuntimeError(
            f"df-studio validate failed (rc={val_res.returncode}): "
            f"stdout={val_res.stdout.strip()!r}, stderr={val_res.stderr.strip()!r}"
        )
    return ver_res.stdout.strip()


def run_live_server_smoke(
    pkg_root: Path,
    expected_ver: str,
    timeout_s: float = 30.0,
) -> dict[str, object]:
    """Cold-start `df-server` from extracted `pkg_root` and verify `/api/health`, embedded UI, and APIs."""
    if (pkg_root / "ui").exists():
        raise RuntimeError(f"Extracted package unexpectedly contains ui/: {pkg_root / 'ui'}")

    ext = ".exe" if os.name == "nt" else ""
    server_exe = pkg_root / f"df-server{ext}"
    port = _pick_free_port()
    base = f"http://127.0.0.1:{port}"

    t0 = time.perf_counter()
    proc = subprocess.Popen(
        [str(server_exe), "--port", str(port), "--root", str(pkg_root)],
        cwd=str(pkg_root),
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
        text=True,
        encoding="utf-8",
        errors="replace",
    )
    try:
        # 1. Poll live `/api/health`
        deadline = time.monotonic() + timeout_s
        health: dict | None = None
        last_err: Exception | None = None
        while time.monotonic() < deadline:
            if proc.poll() is not None:
                out, err = proc.communicate(timeout=5)
                raise RuntimeError(
                    f"df-server exited early (rc={proc.returncode})\n"
                    f"STDOUT:\n{out}\nSTDERR:\n{err}"
                )
            try:
                status, payload = _http_get_json(f"{base}/api/health", timeout=2.0)
                if status == 200 and payload.get("ok") is True:
                    health = payload
                    break
            except (OSError, urllib.error.URLError, ValueError) as exc:
                last_err = exc
            time.sleep(0.05)

        if health is None:
            raise RuntimeError(
                f"df-server did not answer {base}/api/health within {timeout_s}s: {last_err}"
            )
        health_ms = round((time.perf_counter() - t0) * 1000)

        reported_root = health.get("root")
        if not isinstance(reported_root, str) or _norm_path(Path(reported_root)) != _norm_path(pkg_root):
            raise RuntimeError(
                f"/api/health root mismatch: expected {pkg_root}, got {reported_root!r}"
            )

        # 2. Verify embedded UI assets with NO `ui/` directory on disk
        for path, expected_ct in EMBEDDED_UI_SMOKE_PATHS:
            status, ctype, body = _http_get(f"{base}{path}", timeout=10.0)
            if status != 200:
                raise RuntimeError(f"Embedded UI {path} returned HTTP {status}")
            if expected_ct not in ctype.lower():
                raise RuntimeError(
                    f"Embedded UI {path} unexpected Content-Type {ctype!r} (want {expected_ct!r})"
                )
            if len(body) < 64:
                raise RuntimeError(f"Embedded UI {path} body suspiciously small ({len(body)} B)")
            if path == "/":
                html = body.decode("utf-8", "replace")
                if "<html" not in html.lower() or f"v{expected_ver}" not in html:
                    raise RuntimeError(
                        f"Embedded UI / missing expected HTML or version badge v{expected_ver}"
                    )

        # 3. Verify core live APIs against shipped catalog, examples, gallery, and changelog
        st_ver, ver_json = _http_get_json(f"{base}/api/version", timeout=10.0)
        if st_ver != 200 or ver_json.get("version") != expected_ver:
            raise RuntimeError(f"/api/version mismatch: {ver_json}")
        if ver_json.get("changelog_available") is not True:
            raise RuntimeError(f"/api/version did not load shipped CHANGELOG.md: {ver_json}")

        st_cat, cat_json = _http_get_json(f"{base}/api/catalog", timeout=10.0)
        comp_ids = [c.get("id") for c in cat_json.get("components", []) if isinstance(c, dict)]
        if st_cat != 200 or "scint.lyso_ce" not in comp_ids:
            raise RuntimeError(f"/api/catalog missing scint.lyso_ce (count={len(comp_ids)})")

        st_ex, ex_json = _http_get_json(f"{base}/api/examples", timeout=10.0)
        examples = ex_json.get("examples", [])
        if st_ex != 200 or "lyso_sipm_tia.dfproj.json" not in examples:
            raise RuntimeError(f"/api/examples missing lyso_sipm_tia.dfproj.json: {examples}")

        st_gal, gal_json = _http_get_json(f"{base}/api/gallery", timeout=10.0)
        gal_entries = gal_json.get("entries", [])
        if st_gal != 200 or len(gal_entries) < 2:
            raise RuntimeError(f"/api/gallery unexpected payload: {gal_json}")

        st_state, state_json = _http_get_json(f"{base}/api/state", timeout=25.0)
        if st_state != 200 or state_json.get("studio_version") != expected_ver:
            raise RuntimeError(f"/api/state mismatch: studio_version={state_json.get('studio_version')!r}")

        return {
            "health_ms": health_ms,
            "port": port,
            "build": ver_json.get("build", ""),
            "catalog_count": len(comp_ids),
            "example_count": len(examples),
            "gallery_count": len(gal_entries),
            "ui_assets_checked": len(EMBEDDED_UI_SMOKE_PATHS),
        }
    finally:
        proc.terminate()
        try:
            proc.wait(timeout=5)
        except subprocess.TimeoutExpired:
            proc.kill()
            proc.wait(timeout=10)
        for pipe in (proc.stdout, proc.stderr):
            if pipe is not None:
                try:
                    pipe.close()
                except OSError:
                    pass


def _rmtree_with_retry(path: Path, retries: int = 8, delay_s: float = 0.25) -> None:
    """Clean up temp directory cleanly even if Windows Defender momentarily scans the extracted exe."""
    for attempt in range(retries):
        try:
            shutil.rmtree(path)
            return
        except PermissionError:
            if attempt == retries - 1:
                shutil.rmtree(path, ignore_errors=True)
                return
            time.sleep(delay_s)


def parse_args(argv: list[str] | None = None) -> argparse.Namespace:
    default_jobs = int(os.environ.get("CARGO_BUILD_JOBS", "2"))
    p = argparse.ArgumentParser(
        description="Verify DetForge Studio portable Windows release ZIP with zero-state /api/health smoke test."
    )
    p.add_argument("--zip", dest="zip_path", default=None, help="Explicit path to release ZIP.")
    p.add_argument("--checksums", default=None, help="Explicit path to dist/SHA256SUMS.txt.")
    p.add_argument(
        "--rebuild",
        action="store_true",
        help="Force running tools/package_win.py before verification.",
    )
    p.add_argument(
        "--no-build",
        action="store_true",
        help="Do not invoke tools/package_win.py if ZIP or SHA256SUMS.txt is missing.",
    )
    p.add_argument(
        "--jobs",
        type=int,
        default=default_jobs,
        help=f"Parallel cargo jobs if building (default: {default_jobs}).",
    )
    p.add_argument(
        "--timeout",
        type=float,
        default=30.0,
        help="Timeout in seconds waiting for df-server /api/health (default: 30).",
    )
    return p.parse_args(argv)


def main(argv: list[str] | None = None) -> int:
    pkg.configure_stdio()
    args = parse_args(argv)
    if args.rebuild and args.no_build:
        raise ValueError("--rebuild and --no-build cannot be combined")

    ver = pkg.read_workspace_version(ROOT)
    zip_name = f"detforge-{ver}-win64.zip"
    zip_path = Path(args.zip_path) if args.zip_path else (ROOT / "dist" / zip_name)
    sums_path = Path(args.checksums) if args.checksums else (zip_path.parent / "SHA256SUMS.txt")

    need_build = args.rebuild or (not zip_path.is_file() or not sums_path.is_file())
    if need_build:
        if args.no_build:
            raise FileNotFoundError(
                f"Release artifacts missing ({zip_path} / {sums_path}) and --no-build was specified."
            )
        print(f"[build] Building portable release package via tools/package_win.py (v{ver})...")
        subprocess.run(
            [
                sys.executable,
                str(ROOT / "tools" / "package_win.py"),
                "--skip-smoke",
                "--jobs",
                str(max(1, args.jobs)),
            ],
            cwd=ROOT,
            check=True,
        )

    # 1. Verify top-level dist/SHA256SUMS.txt
    top_sums = verify_sha256sums_file(
        sums_path,
        sums_path.parent,
        required_entries=(zip_path.name,),
    )
    zip_sha256 = top_sums[zip_path.name]
    zip_mib = zip_path.stat().st_size / (1024 * 1024)
    print(f"[OK  ] dist/SHA256SUMS.txt verified: {zip_path.name} ({zip_mib:.2f} MiB, sha256={zip_sha256[:16]}...)")

    # 2. Audit ZIP archive structure and hygiene
    stats = inspect_zip_archive(zip_path, expected_ver=ver)
    print(
        f"[OK  ] ZIP layout verified: {stats['total_files']} files "
        f"(library={stats['library_files']}, examples={stats['example_files']}, "
        f"docs/manual={stats['manual_files']}, ui/=absent)"
    )

    # 3. Extract to brand-new isolated temp dir & run zero-state verification
    tmp_dir = Path(tempfile.mkdtemp(prefix="detforge_rel_smoke_"))
    try:
        safe_extract_zip(zip_path, tmp_dir)
        pkg_root = tmp_dir / f"DetForge-Studio-{ver}"
        if not pkg_root.is_dir():
            raise RuntimeError(f"Expected extracted folder missing: {pkg_root}")

        # 3a. Verify in-package SHA256SUMS.txt (exact tree match!)
        inner_sums = verify_sha256sums_file(
            pkg_root / "SHA256SUMS.txt",
            pkg_root,
            require_exact_tree=True,
        )
        print(f"[OK  ] Extracted SHA256SUMS.txt verified ({len(inner_sums)} files, exact match)")

        # 3b. Verify extracted TR & EN PDF manuals
        pdf_sizes: dict[str, float] = {}
        for lang, rel in pkg.PDF_MANUALS:
            pdf_file = pkg_root / rel
            if not pkg.is_valid_pdf(pdf_file):
                raise RuntimeError(f"Extracted {lang.upper()} PDF manual is invalid: {pdf_file}")
            pdf_sizes[lang] = pdf_file.stat().st_size / 1024.0
        print(
            f"[OK  ] Extracted TR/EN PDF manuals valid "
            f"(TR={pdf_sizes['tr']:.1f} KiB, EN={pdf_sizes['en']:.1f} KiB)"
        )

        # 3c. Verify CLI from zero-state extracted folder
        cli_ver_line = run_cli_smoke(pkg_root, expected_ver=ver)
        print(f"[OK  ] CLI smoke passed: {cli_ver_line}")

        # 3d. Verify live df-server `/api/health`, embedded UI (no ui/), and core APIs
        live = run_live_server_smoke(pkg_root, expected_ver=ver, timeout_s=args.timeout)
        print(
            f"[OK  ] Zero-state live /api/health passed in {live['health_ms']} ms "
            f"(embedded UI {live['ui_assets_checked']} assets without ui/, "
            f"catalog={live['catalog_count']}, examples={live['example_count']}, "
            f"gallery={live['gallery_count']}, build={live['build']})"
        )

        # Update dist/RAPOR.md with live zero-state measured values when verifying canonical dist/
        canonical_pkg = ROOT / "dist" / f"DetForge-Studio-{ver}"
        if zip_path.resolve() == (ROOT / "dist" / zip_name).resolve() and canonical_pkg.is_dir():
            pkg.write_release_report(
                root=ROOT,
                ver=ver,
                pkg_dir=canonical_pkg,
                zip_path=zip_path,
                zip_sha256=zip_sha256,
                file_count=len(inner_sums),
                startup_ms=int(live["health_ms"]),
                ui_ok=True,
            )
    finally:
        _rmtree_with_retry(tmp_dir)

    print(f"[PASS] REL.1 portable Windows release verification succeeded for v{ver}.")
    return 0


if __name__ == "__main__":
    try:
        sys.exit(main())
    except Exception as exc:
        print(f"[FAIL] {exc}", file=sys.stderr)
        sys.exit(1)
