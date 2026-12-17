#!/usr/bin/env python3
"""Single-folder portable Windows distribution builder for DetForge Studio (REL.1).

Builds release binaries (`cargo build --release --bin df-server --bin df-studio`),
ensures TR/EN PDF manuals exist, assembles `dist/DetForge-Studio-<ver>/` (embedded UI,
no `ui/` folder shipped), packs `dist/detforge-<ver>-win64.zip`, and writes
`dist/SHA256SUMS.txt` (plus in-package `SHA256SUMS.txt` and `dist/RAPOR.md`).

Usage (repo root):
    py tools/package_win.py [--skip-build] [--jobs 2] [--rebuild-manuals] [--skip-smoke]
"""

from __future__ import annotations

import argparse
import hashlib
import json
import os
import re
import shutil
import socket
import subprocess
import sys
import time
import urllib.error
import urllib.request
import zipfile
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent

PDF_MANUALS: tuple[tuple[str, str], ...] = (
    ("tr", "docs/pdf/DetForge_Kilavuz_TR.pdf"),
    ("en", "docs/pdf/DetForge_Manual_EN.pdf"),
)

ROOT_DOCS: tuple[str, ...] = (
    "README.md",
    "LICENSE",
    "NOTICE",
    "THIRD_PARTY_LICENSES.md",
    "DATA_LICENSE.md",
    "CHANGELOG.md",
    "CITATION.cff",
)

OPTIONAL_DOCS: tuple[str, ...] = (
    "docs/VALIDATION.md",
    "docs/AUDIT.md",
)

LIBRARY_EXCLUDED_DIRS: frozenset[str] = frozenset(
    {
        "user",
        "user_cad",
        "user_fields",
        "user_projects",
        "user_files",
        "__pycache__",
    }
)

COMMON_EXCLUDED_NAMES: frozenset[str] = frozenset(
    {
        "__pycache__",
        ".DS_Store",
        "Thumbs.db",
    }
)

_NO_PROXY_OPENER = urllib.request.build_opener(urllib.request.ProxyHandler({}))


def configure_stdio() -> None:
    """Avoid UnicodeEncodeError on Windows pipes with legacy codepages."""
    for stream in (sys.stdout, sys.stderr):
        if hasattr(stream, "reconfigure"):
            try:
                stream.reconfigure(encoding="utf-8", errors="replace")
            except Exception:
                pass


def read_workspace_version(root: Path = ROOT) -> str:
    """Extract `[workspace.package].version` from root Cargo.toml."""
    text = (root / "Cargo.toml").read_text(encoding="utf-8")
    in_ws_pkg = False
    for line in text.splitlines():
        stripped = line.strip()
        if stripped.startswith("["):
            in_ws_pkg = stripped == "[workspace.package]"
            continue
        if in_ws_pkg:
            m = re.match(r'^version\s*=\s*"([^"]+)"', stripped)
            if m:
                return m.group(1)
    m = re.search(r'^version\s*=\s*"([^"]+)"', text, re.MULTILINE)
    if not m:
        raise RuntimeError("Could not parse workspace version from Cargo.toml")
    return m.group(1)


def resolve_target_dir(root: Path = ROOT) -> Path:
    """Resolve CARGO_TARGET_DIR relative to repo root if not absolute."""
    raw = os.environ.get("CARGO_TARGET_DIR")
    if not raw:
        return root / "target"
    p = Path(raw)
    return p if p.is_absolute() else (root / p)


def sha256_file(path: Path) -> str:
    """Compute lowercase SHA-256 hex digest of a file in streaming chunks."""
    h = hashlib.sha256()
    with path.open("rb") as fh:
        while True:
            chunk = fh.read(1 << 20)
            if not chunk:
                break
            h.update(chunk)
    return h.hexdigest()


def format_sha256sums(entries: list[tuple[str, str]]) -> str:
    """Format `(rel_posix_path, hex_digest)` pairs in standard `sha256sum` layout."""
    lines = [f"{digest}  {rel}\n" for rel, digest in sorted(entries, key=lambda kv: kv[0])]
    return "".join(lines)


def write_text_atomic(path: Path, content: str) -> None:
    """Atomically write UTF-8 LF text to `path`."""
    path.parent.mkdir(parents=True, exist_ok=True)
    tmp = path.with_suffix(path.suffix + ".tmp")
    with tmp.open("w", encoding="utf-8", newline="\n") as fh:
        fh.write(content)
    os.replace(tmp, path)


def is_valid_pdf(path: Path) -> bool:
    """Check `%PDF-` magic header and non-trivial file size (>= 8 KiB)."""
    if not path.is_file():
        return False
    try:
        size = path.stat().st_size
        if size < 8192:
            return False
        with path.open("rb") as fh:
            return fh.read(5) == b"%PDF-"
    except OSError:
        return False


def is_valid_png(path: Path) -> bool:
    """Check PNG magic header and non-trivial size (>= 2 KiB)."""
    if not path.is_file():
        return False
    try:
        if path.stat().st_size < 2048:
            return False
        with path.open("rb") as fh:
            return fh.read(8) == b"\x89PNG\r\n\x1a\n"
    except OSError:
        return False


def all_manual_screenshots_present(root: Path = ROOT) -> bool:
    """Return True if all TR/EN PNG screenshots referenced by build_manuals.py exist."""
    sys.path.insert(0, str(root / "tools"))
    try:
        import build_manuals  # type: ignore
    except Exception:
        return False
    shot_dir = root / "docs" / "pdf" / "screenshots"
    for lang in build_manuals.LANGS:
        for shot in build_manuals.SHOTS:
            if not is_valid_png(shot_dir / lang / f"tab_{shot}.png"):
                return False
    return True


def ensure_pdf_manuals(root: Path, rebuild: bool) -> list[Path]:
    """Ensure both TR and EN PDF manuals exist and are valid, building via Edge if needed."""
    pdf_paths = [root / rel for _, rel in PDF_MANUALS]
    if not rebuild and all(is_valid_pdf(p) for p in pdf_paths):
        print("[pdf ] Reusing existing valid TR/EN PDF manuals under docs/pdf/.")
        return pdf_paths

    cmd = [sys.executable, str(root / "tools" / "build_manuals.py"), "--skip-build"]
    if not rebuild and all_manual_screenshots_present(root):
        cmd.append("--skip-screenshots")
        print("[pdf ] Building TR/EN PDF manuals from existing 46 screenshots...")
    else:
        print("[pdf ] Building 46 screenshots + TR/EN PDF manuals via tools/build_manuals.py...")
    subprocess.run(cmd, cwd=root, check=True)

    for p in pdf_paths:
        if not is_valid_pdf(p):
            raise RuntimeError(f"Expected valid PDF manual after build: {p}")
    return pdf_paths


def build_release_binaries(root: Path, jobs: int) -> tuple[Path, Path]:
    """Compile release `df-server` and `df-studio` binaries."""
    cmd = [
        "cargo",
        "build",
        "--release",
        "-j",
        str(jobs),
        "--bin",
        "df-server",
        "--bin",
        "df-studio",
    ]
    print(f"[build] Running: {' '.join(cmd)}")
    subprocess.run(cmd, cwd=root, check=True)
    return find_release_binaries(root)


def find_release_binaries(root: Path = ROOT) -> tuple[Path, Path]:
    """Locate built release binaries under CARGO_TARGET_DIR/release."""
    rel = resolve_target_dir(root) / "release"
    ext = ".exe" if os.name == "nt" else ""
    server_exe = rel / f"df-server{ext}"
    studio_exe = rel / f"df-studio{ext}"
    for exe in (server_exe, studio_exe):
        if not exe.is_file():
            raise FileNotFoundError(
                f"Release binary missing: {exe}. Run without --skip-build first."
            )
    return server_exe, studio_exe


def _ignore_factory(extra_dirs: frozenset[str] = frozenset()):
    excluded = COMMON_EXCLUDED_NAMES | extra_dirs

    def _ignore(_src: str, names: list[str]) -> set[str]:
        bad: set[str] = set()
        for name in names:
            if name in excluded or name.endswith(".pyc") or name.endswith(".pyo"):
                bad.add(name)
        return bad

    return _ignore


def stage_portable_folder(
    root: Path,
    ver: str,
    server_exe: Path,
    studio_exe: Path,
    pdf_paths: list[Path],
) -> tuple[Path, list[tuple[str, str]]]:
    """Assemble `dist/DetForge-Studio-<ver>/` and return `(folder, sha256_entries)`."""
    dist_dir = root / "dist"
    out = dist_dir / f"DetForge-Studio-{ver}"
    if out.exists():
        shutil.rmtree(out)
    out.mkdir(parents=True)

    # 1. Release binaries (UI is embedded at compile time; never ship ui/)
    shutil.copy2(server_exe, out / server_exe.name)
    shutil.copy2(studio_exe, out / studio_exe.name)

    # 2. Windows one-click launcher (canonical 22-tab df-server on port 8787)
    launcher = (
        "@echo off\r\n"
        'cd /d "%~dp0"\r\n'
        f"echo DetForge Studio v{ver} - http://127.0.0.1:8787\r\n"
        'start "" http://127.0.0.1:8787/\r\n'
        "df-server.exe --port 8787\r\n"
        "pause\r\n"
    )
    (out / "DetForge-Studio.bat").write_bytes(launcher.encode("ascii"))

    # 3. Runtime catalog and examples (clean of local user scratch directories)
    shutil.copytree(
        root / "library",
        out / "library",
        ignore=_ignore_factory(LIBRARY_EXCLUDED_DIRS),
    )
    shutil.copytree(
        root / "examples",
        out / "examples",
        ignore=_ignore_factory(),
    )

    # 4. Built-in analysis templates & helper library (if present)
    analysis_src = root / "analysis"
    if analysis_src.is_dir():
        for sub in ("templates", "lib"):
            if (analysis_src / sub).is_dir():
                shutil.copytree(
                    analysis_src / sub,
                    out / "analysis" / sub,
                    ignore=_ignore_factory(),
                )
        user_readme = analysis_src / "user" / "README.md"
        if user_readme.is_file():
            (out / "analysis" / "user").mkdir(parents=True, exist_ok=True)
            shutil.copy2(user_readme, out / "analysis" / "user" / "README.md")

    # 5. Documentation: Markdown manuals + TR/EN PDF manuals + validation/audit reports
    shutil.copytree(
        root / "docs" / "manual",
        out / "docs" / "manual",
        ignore=_ignore_factory(),
    )
    pdf_out = out / "docs" / "pdf"
    pdf_out.mkdir(parents=True, exist_ok=True)
    for pdf in pdf_paths:
        shutil.copy2(pdf, pdf_out / pdf.name)
    for rel_doc in OPTIONAL_DOCS:
        src = root / rel_doc
        if src.is_file():
            dest = out / rel_doc
            dest.parent.mkdir(parents=True, exist_ok=True)
            shutil.copy2(src, dest)

    # 6. Top-level license, citation, and release notes
    for fname in ROOT_DOCS:
        src = root / fname
        if not src.is_file():
            raise FileNotFoundError(f"Required release file missing: {src}")
        shutil.copy2(src, out / fname)

    if (out / "ui").exists():
        raise RuntimeError("Packaged folder must NOT contain a ui/ directory (UI is embedded).")

    # 7. Per-file SHA256SUMS.txt inside the portable folder
    entries: list[tuple[str, str]] = []
    for p in sorted(out.rglob("*")):
        if p.is_file():
            rel = p.relative_to(out).as_posix()
            entries.append((rel, sha256_file(p)))
    write_text_atomic(out / "SHA256SUMS.txt", format_sha256sums(entries))
    return out, entries


def create_portable_zip(pkg_dir: Path, zip_path: Path) -> str:
    """Pack `pkg_dir` into `zip_path` under a single root folder and return its SHA-256."""
    zip_path.parent.mkdir(parents=True, exist_ok=True)
    tmp_zip = zip_path.with_suffix(".zip.tmp")
    if tmp_zip.exists():
        tmp_zip.unlink()

    files = sorted(p for p in pkg_dir.rglob("*") if p.is_file())
    prefix = pkg_dir.name
    with zipfile.ZipFile(
        tmp_zip,
        mode="w",
        compression=zipfile.ZIP_DEFLATED,
        compresslevel=6,
    ) as zf:
        for file_path in files:
            arcname = f"{prefix}/{file_path.relative_to(pkg_dir).as_posix()}"
            zf.write(file_path, arcname=arcname)

    os.replace(tmp_zip, zip_path)
    return sha256_file(zip_path)


def _pick_free_port() -> int:
    with socket.socket(socket.AF_INET, socket.SOCK_STREAM) as sock:
        sock.bind(("127.0.0.1", 0))
        return int(sock.getsockname()[1])


def quick_smoke_folder(pkg_dir: Path, timeout_s: float = 20.0) -> tuple[int, bool]:
    """Launch packaged df-server and probe `/api/health` + embedded `/` without `ui/`."""
    ext = ".exe" if os.name == "nt" else ""
    server_exe = pkg_dir / f"df-server{ext}"
    port = _pick_free_port()
    t0 = time.perf_counter()
    proc = subprocess.Popen(
        [str(server_exe), "--port", str(port), "--root", str(pkg_dir)],
        cwd=str(pkg_dir),
        stdout=subprocess.DEVNULL,
        stderr=subprocess.DEVNULL,
    )
    startup_ms = -1
    ui_ok = False
    try:
        deadline = time.monotonic() + timeout_s
        health_url = f"http://127.0.0.1:{port}/api/health"
        while time.monotonic() < deadline:
            if proc.poll() is not None:
                raise RuntimeError(f"df-server exited prematurely with rc={proc.returncode}")
            try:
                with _NO_PROXY_OPENER.open(health_url, timeout=2.0) as resp:
                    payload = json.loads(resp.read().decode("utf-8"))
                    if resp.status == 200 and payload.get("ok") is True:
                        startup_ms = round((time.perf_counter() - t0) * 1000)
                        break
            except (OSError, urllib.error.URLError, ValueError):
                time.sleep(0.05)
        if startup_ms < 0:
            raise RuntimeError(f"df-server did not answer /api/health within {timeout_s}s")

        with _NO_PROXY_OPENER.open(f"http://127.0.0.1:{port}/", timeout=5.0) as resp:
            body = resp.read().decode("utf-8", "replace")
            ui_ok = resp.status == 200 and "<html" in body.lower() and not (pkg_dir / "ui").exists()
    finally:
        proc.terminate()
        try:
            proc.wait(timeout=5)
        except subprocess.TimeoutExpired:
            proc.kill()
            proc.wait(timeout=5)
    return startup_ms, ui_ok


def write_release_report(
    root: Path,
    ver: str,
    pkg_dir: Path,
    zip_path: Path,
    zip_sha256: str,
    file_count: int,
    startup_ms: int | str,
    ui_ok: bool | str,
) -> Path:
    """Write `dist/RAPOR.md` summarizing the built portable distribution."""
    ext = ".exe" if os.name == "nt" else ""
    folder_bytes = sum(p.stat().st_size for p in pkg_dir.rglob("*") if p.is_file())
    zip_bytes = zip_path.stat().st_size
    srv_bytes = (pkg_dir / f"df-server{ext}").stat().st_size
    cli_bytes = (pkg_dir / f"df-studio{ext}").stat().st_size
    tr_pdf_bytes = (pkg_dir / "docs" / "pdf" / "DetForge_Kilavuz_TR.pdf").stat().st_size
    en_pdf_bytes = (pkg_dir / "docs" / "pdf" / "DetForge_Manual_EN.pdf").stat().st_size

    ms_str = f"{startup_ms} ms" if isinstance(startup_ms, int) else str(startup_ms)
    report = (
        f"# Dagitim Raporu (REL.1 - v{ver})\n"
        f"- Surum: {ver}\n"
        f"- Klasor: dist/{pkg_dir.name} ({file_count} dosya + SHA256SUMS.txt)\n"
        f"- Tasinabilir ZIP: dist/{zip_path.name}\n"
        f"- ZIP SHA-256: `{zip_sha256}`\n"
        f"- ZIP boyutu: {zip_bytes / 2**20:.2f} MiB ({zip_bytes} bayt)\n"
        f"- Klasor boyutu: {folder_bytes / 2**20:.2f} MiB ({folder_bytes} bayt)\n"
        f"- df-server.exe: {srv_bytes / 2**20:.2f} MiB\n"
        f"- df-studio.exe: {cli_bytes / 2**20:.2f} MiB\n"
        f"- TR PDF kilavuz: {tr_pdf_bytes / 1024:.1f} KiB\n"
        f"- EN PDF manual: {en_pdf_bytes / 1024:.1f} KiB\n"
        f"- Acilis suresi (df-server -> GET /api/health 200): {ms_str}\n"
        f"- Gomulu UI, ui/ klasoru olmadan sunuldu: {ui_ok}\n"
    )
    report_path = root / "dist" / "RAPOR.md"
    write_text_atomic(report_path, report)
    return report_path


def parse_args(argv: list[str] | None = None) -> argparse.Namespace:
    default_jobs = int(os.environ.get("CARGO_BUILD_JOBS", "2"))
    p = argparse.ArgumentParser(
        description="Build the DetForge Studio portable Windows ZIP distribution and SHA256SUMS.txt."
    )
    p.add_argument(
        "--skip-build",
        action="store_true",
        help="Reuse existing release binaries instead of running cargo build --release.",
    )
    p.add_argument(
        "--jobs",
        type=int,
        default=default_jobs,
        help=f"Parallel cargo jobs (default: {default_jobs}).",
    )
    p.add_argument(
        "--rebuild-manuals",
        action="store_true",
        help="Force regenerating TR/EN screenshots and PDF manuals via tools/build_manuals.py.",
    )
    p.add_argument(
        "--skip-smoke",
        action="store_true",
        help="Skip the post-staging /api/health smoke check (e.g. when called by verify_release_zip.py).",
    )
    return p.parse_args(argv)


def main(argv: list[str] | None = None) -> int:
    configure_stdio()
    args = parse_args(argv)
    os.chdir(ROOT)

    ver = read_workspace_version(ROOT)
    if args.skip_build:
        server_exe, studio_exe = find_release_binaries(ROOT)
    else:
        server_exe, studio_exe = build_release_binaries(ROOT, jobs=max(1, args.jobs))

    pdf_paths = ensure_pdf_manuals(ROOT, rebuild=args.rebuild_manuals)
    pkg_dir, entries = stage_portable_folder(ROOT, ver, server_exe, studio_exe, pdf_paths)

    zip_name = f"detforge-{ver}-win64.zip"
    zip_path = ROOT / "dist" / zip_name
    zip_sha256 = create_portable_zip(pkg_dir, zip_path)
    write_text_atomic(
        ROOT / "dist" / "SHA256SUMS.txt",
        format_sha256sums([(zip_name, zip_sha256)]),
    )

    startup_ms: int | str = "ATLANDI (--skip-smoke)"
    ui_ok: bool | str = "ATLANDI (--skip-smoke)"
    if not args.skip_smoke:
        startup_ms, ui_ok = quick_smoke_folder(pkg_dir)
        if not ui_ok:
            raise RuntimeError("Embedded UI smoke check failed on staged folder.")

    report_path = write_release_report(
        root=ROOT,
        ver=ver,
        pkg_dir=pkg_dir,
        zip_path=zip_path,
        zip_sha256=zip_sha256,
        file_count=len(entries),
        startup_ms=startup_ms,
        ui_ok=ui_ok,
    )
    print(report_path.read_text(encoding="utf-8").strip())
    return 0


if __name__ == "__main__":
    try:
        sys.exit(main())
    except Exception as exc:
        print(f"[FAIL] {exc}", file=sys.stderr)
        sys.exit(1)
