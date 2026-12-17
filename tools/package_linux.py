#!/usr/bin/env python3
"""Single-folder portable Linux x86_64 distribution builder for DetForge Studio.

Builds release binaries (`cargo build --release --bin df-server --bin df-studio`),
assembles `dist/DetForge-Studio-<ver>-linux-x86_64/` (embedded UI, no `ui/` folder),
packs `dist/detforge-<ver>-linux-x86_64.zip` with UNIX executable permissions
(`0o755` on `df-server`, `df-studio`, and `start-detforge.sh`), runs a zero-state
smoke test against `/api/health` and embedded `/`, and writes `SHA256SUMS.txt`.

Usage (inside Linux / WSL2 at repo root):
    python3 tools/package_linux.py [--skip-build] [--jobs 4] [--target-dir /tmp/detforge-linux-target]
"""

from __future__ import annotations

import argparse
import hashlib
import os
import re
import shutil
import socket
import stat
import subprocess
import sys
import time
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

EXECUTABLE_NAMES: frozenset[str] = frozenset(
    {
        "df-server",
        "df-studio",
        "start-detforge.sh",
    }
)

_NO_PROXY_OPENER = urllib.request.build_opener(urllib.request.ProxyHandler({}))


def read_workspace_version(root: Path = ROOT) -> str:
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
    raise RuntimeError("Could not parse workspace version from Cargo.toml")


def sha256_file(path: Path) -> str:
    h = hashlib.sha256()
    with path.open("rb") as fh:
        while True:
            chunk = fh.read(1 << 20)
            if not chunk:
                break
            h.update(chunk)
    return h.hexdigest()


def format_sha256sums(entries: list[tuple[str, str]]) -> str:
    return "".join(f"{digest}  {rel}\n" for rel, digest in sorted(entries, key=lambda kv: kv[0]))


def _ignore_factory(extra_dirs: frozenset[str] = frozenset()):
    excluded = COMMON_EXCLUDED_NAMES | extra_dirs

    def _ignore(_src: str, names: list[str]) -> set[str]:
        return {n for n in names if n in excluded or n.endswith((".pyc", ".pyo"))}

    return _ignore


def build_release_binaries(root: Path, jobs: int, target_dir: Path) -> tuple[Path, Path]:
    env = os.environ.copy()
    cargo_bin = str(Path.home() / ".cargo" / "bin")
    if cargo_bin not in env.get("PATH", ""):
        env["PATH"] = f"{cargo_bin}:{env.get('PATH', '')}"
    env["CARGO_TARGET_DIR"] = str(target_dir)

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
    print(f"[build] Running: {' '.join(cmd)} (CARGO_TARGET_DIR={target_dir})", flush=True)
    subprocess.run(cmd, cwd=root, env=env, check=True)
    rel = target_dir / "release"
    server = rel / "df-server"
    studio = rel / "df-studio"
    for b in (server, studio):
        if not b.is_file():
            raise FileNotFoundError(f"Missing built Linux binary: {b}")
    return server, studio


def stage_portable_folder(
    root: Path,
    ver: str,
    server_bin: Path,
    studio_bin: Path,
) -> tuple[Path, list[tuple[str, str]]]:
    dist_dir = root / "dist"
    out = dist_dir / f"DetForge-Studio-{ver}-linux-x86_64"
    if out.exists():
        shutil.rmtree(out)
    out.mkdir(parents=True)

    # 1. Release ELF binaries (embedded UI; no ui/ folder)
    for src in (server_bin, studio_bin):
        dst = out / src.name
        shutil.copy2(src, dst)
        os.chmod(dst, 0o755)

    # 2. One-command Linux launcher
    launcher = (
        "#!/usr/bin/env bash\n"
        "set -euo pipefail\n"
        'DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"\n'
        'cd "$DIR"\n'
        'PORT="${1:-8787}"\n'
        f'echo "DetForge Studio v{ver} (Linux x86_64) -> http://127.0.0.1:${{PORT}}"\n'
        'if command -v xdg-open >/dev/null 2>&1 && [ -n "${DISPLAY:-}${WAYLAND_DISPLAY:-}" ]; then\n'
        '  (sleep 1 && xdg-open "http://127.0.0.1:${PORT}/" >/dev/null 2>&1) &\n'
        "fi\n"
        'exec "$DIR/df-server" --port "$PORT" --root "$DIR"\n'
    )
    launcher_path = out / "start-detforge.sh"
    launcher_path.write_bytes(launcher.encode("utf-8"))
    os.chmod(launcher_path, 0o755)

    # 3. Runtime catalog & examples
    shutil.copytree(root / "library", out / "library", ignore=_ignore_factory(LIBRARY_EXCLUDED_DIRS))
    shutil.copytree(root / "examples", out / "examples", ignore=_ignore_factory())

    # 4. Analysis templates & helper library
    analysis_src = root / "analysis"
    if analysis_src.is_dir():
        for sub in ("templates", "lib"):
            if (analysis_src / sub).is_dir():
                shutil.copytree(analysis_src / sub, out / "analysis" / sub, ignore=_ignore_factory())
        user_readme = analysis_src / "user" / "README.md"
        if user_readme.is_file():
            (out / "analysis" / "user").mkdir(parents=True, exist_ok=True)
            shutil.copy2(user_readme, out / "analysis" / "user" / "README.md")

    # 5. Documentation & TR/EN PDF manuals
    shutil.copytree(root / "docs" / "manual", out / "docs" / "manual", ignore=_ignore_factory())
    pdf_out = out / "docs" / "pdf"
    pdf_out.mkdir(parents=True, exist_ok=True)
    for _, rel_pdf in PDF_MANUALS:
        src = root / rel_pdf
        if not src.is_file():
            raise FileNotFoundError(f"Missing PDF manual: {src}")
        shutil.copy2(src, pdf_out / src.name)
    for rel_doc in OPTIONAL_DOCS:
        src = root / rel_doc
        if src.is_file():
            dst = out / rel_doc
            dst.parent.mkdir(parents=True, exist_ok=True)
            shutil.copy2(src, dst)

    # 6. Top-level licenses & metadata
    for fname in ROOT_DOCS:
        src = root / fname
        if not src.is_file():
            raise FileNotFoundError(f"Missing root doc: {src}")
        shutil.copy2(src, out / fname)

    if (out / "ui").exists():
        raise RuntimeError("Packaged Linux folder must NOT contain ui/ directory.")

    # 7. Per-file SHA256SUMS.txt
    entries: list[tuple[str, str]] = []
    for p in sorted(out.rglob("*")):
        if p.is_file():
            entries.append((p.relative_to(out).as_posix(), sha256_file(p)))
    (out / "SHA256SUMS.txt").write_text(format_sha256sums(entries), encoding="utf-8", newline="\n")
    return out, entries


def create_portable_zip(pkg_dir: Path, zip_path: Path) -> str:
    """Pack `pkg_dir` into `zip_path` preserving UNIX 0o755 permissions on executables."""
    zip_path.parent.mkdir(parents=True, exist_ok=True)
    tmp_zip = zip_path.with_suffix(".zip.tmp")
    if tmp_zip.exists():
        tmp_zip.unlink()

    files = sorted(p for p in pkg_dir.rglob("*") if p.is_file())
    prefix = pkg_dir.name
    with zipfile.ZipFile(tmp_zip, mode="w", compression=zipfile.ZIP_DEFLATED, compresslevel=6) as zf:
        for file_path in files:
            rel = file_path.relative_to(pkg_dir).as_posix()
            arcname = f"{prefix}/{rel}"
            st = file_path.stat()
            zi = zipfile.ZipInfo(arcname)
            zi.date_time = time.localtime(st.st_mtime)[:6]
            zi.compress_type = zipfile.ZIP_DEFLATED
            zi.create_system = 3  # UNIX
            mode = 0o100755 if file_path.name in EXECUTABLE_NAMES else 0o100644
            zi.external_attr = mode << 16
            zf.writestr(zi, file_path.read_bytes())

    os.replace(tmp_zip, zip_path)
    return sha256_file(zip_path)


def _pick_free_port() -> int:
    with socket.socket(socket.AF_INET, socket.SOCK_STREAM) as sock:
        sock.bind(("127.0.0.1", 0))
        return int(sock.getsockname()[1])


def verify_extracted_linux_zip(zip_path: Path, ver: str) -> None:
    """Extract ZIP into /tmp, verify UNIX +x bits, SHA256SUMS, CLI, and live /api/health."""
    import tempfile

    with tempfile.TemporaryDirectory(prefix="df_linux_verify_") as td:
        td_path = Path(td)
        # Extract using Python while applying UNIX external_attr permissions
        with zipfile.ZipFile(zip_path, "r") as zf:
            for info in zf.infolist():
                target = td_path / info.filename
                target.parent.mkdir(parents=True, exist_ok=True)
                target.write_bytes(zf.read(info.filename))
                unix_mode = (info.external_attr >> 16) & 0o777
                if unix_mode:
                    os.chmod(target, unix_mode)

        pkg = td_path / f"DetForge-Studio-{ver}-linux-x86_64"
        for name in EXECUTABLE_NAMES:
            p = pkg / name
            assert p.is_file(), f"Missing executable {p}"
            assert bool(p.stat().st_mode & stat.S_IXUSR), f"Missing +x bit on {name}"

        # 1. Verify SHA256SUMS.txt
        subprocess.run(["sha256sum", "-c", "--quiet", "SHA256SUMS.txt"], cwd=pkg, check=True)
        print("[OK  ] Extracted Linux SHA256SUMS.txt verified (exact match)", flush=True)

        # 2. CLI smoke
        cli = subprocess.run([str(pkg / "df-studio"), "--version"], cwd=pkg, capture_output=True, text=True, check=True)
        print(f"[OK  ] Linux CLI smoke: {cli.stdout.strip().splitlines()[0]}", flush=True)

        # 3. Live zero-state server smoke (no ui/ folder)
        port = _pick_free_port()
        t0 = time.perf_counter()
        proc = subprocess.Popen(
            [str(pkg / "df-server"), "--port", str(port), "--root", str(pkg)],
            cwd=str(pkg),
            stdout=subprocess.DEVNULL,
            stderr=subprocess.DEVNULL,
        )
        try:
            deadline = time.perf_counter() + 20.0
            health = None
            while time.perf_counter() < deadline:
                try:
                    with _NO_PROXY_OPENER.open(f"http://127.0.0.1:{port}/api/health", timeout=2) as r:
                        if r.status == 200:
                            health = r.read().decode("utf-8")
                            break
                except Exception:
                    time.sleep(0.05)
            assert health is not None, "Linux df-server failed to answer /api/health"
            ms = (time.perf_counter() - t0) * 1000.0
            with _NO_PROXY_OPENER.open(f"http://127.0.0.1:{port}/", timeout=5) as r:
                html = r.read().decode("utf-8", errors="replace")
                assert r.status == 200 and "DetForge" in html, "Embedded UI failed on Linux"
            print(f"[OK  ] Linux zero-state /api/health + embedded UI passed in {ms:.0f} ms", flush=True)
        finally:
            proc.terminate()
            try:
                proc.wait(timeout=5)
            except subprocess.TimeoutExpired:
                proc.kill()


def main() -> int:
    ap = argparse.ArgumentParser()
    ap.add_argument("--skip-build", action="store_true")
    ap.add_argument("--jobs", type=int, default=max(1, (os.cpu_count() or 4) // 2))
    ap.add_argument("--target-dir", type=Path, default=Path("/tmp/detforge-linux-target"))
    args = ap.parse_args()

    ver = read_workspace_version(ROOT)
    if args.skip_build:
        server = args.target_dir / "release" / "df-server"
        studio = args.target_dir / "release" / "df-studio"
    else:
        server, studio = build_release_binaries(ROOT, args.jobs, args.target_dir)

    pkg_dir, entries = stage_portable_folder(ROOT, ver, server, studio)
    zip_path = ROOT / "dist" / f"detforge-{ver}-linux-x86_64.zip"
    zip_sha = create_portable_zip(pkg_dir, zip_path)
    zip_mb = zip_path.stat().st_size / (1024 * 1024)
    print(f"[OK  ] Built {zip_path.name} ({zip_mb:.2f} MiB, {len(entries)} files, sha256={zip_sha})", flush=True)

    # Update dist/SHA256SUMS.txt to list all release ZIPs present in dist/
    dist_entries = [
        (p.name, sha256_file(p))
        for p in sorted((ROOT / "dist").glob("detforge-*.zip"))
    ]
    (ROOT / "dist" / "SHA256SUMS.txt").write_text(format_sha256sums(dist_entries), encoding="utf-8", newline="\n")

    verify_extracted_linux_zip(zip_path, ver)
    print(f"[PASS] Linux x86_64 portable release verified: {zip_path}", flush=True)
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
