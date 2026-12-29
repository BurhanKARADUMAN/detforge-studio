"""REL.1 unit tests for tools/package_win.py and tools/verify_release_zip.py (pure logic, no cargo runs).

Run from the repo root:
  py -m unittest discover -s tests -v
"""

import os
import pathlib
import sys
import tempfile
import unittest
import zipfile

ROOT = pathlib.Path(__file__).resolve().parent.parent
sys.path.insert(0, str(ROOT / "tools"))

import package_win as pkg  # noqa: E402
import verify_release_zip as vrz  # noqa: E402


def _build_synthetic_release_zip(zip_path: pathlib.Path, ver: str, extra: dict[str, bytes] | None = None, omit: set[str] | None = None) -> None:
    """Create a minimal synthetic release zip matching REL.1 layout for unit tests."""
    root_name = f"DetForge-Studio-{ver}"
    pdf_stub = b"%PDF-1.4\n" + b"0" * 9000
    ext = ".exe" if os.name == "nt" else ""
    files: dict[str, bytes] = {
        f"df-server{ext}": b"MZ-server",
        f"df-studio{ext}": b"MZ-studio",
        "DetForge-Studio.bat": b"@echo off\r\n",
        "docs/pdf/DetForge_Kilavuz_TR.pdf": pdf_stub,
        "docs/pdf/DetForge_Manual_EN.pdf": pdf_stub,
        "docs/manual/README.md": b"# Manual\n",
        "library/scintillators/lyso_ce/component.json": b"{}\n",
        "examples/lyso_sipm_tia.dfproj.json": b"{}\n",
        "examples/gallery.json": b"{}\n",
        "README.md": b"# DetForge\n",
        "LICENSE": b"Apache-2.0\n",
        "NOTICE": b"Notice\n",
        "THIRD_PARTY_LICENSES.md": b"Licenses\n",
        "DATA_LICENSE.md": b"CC-BY-4.0\n",
        "CHANGELOG.md": b"## [1.0.0]\n",
        "CITATION.cff": b'version: "1.0.0"\n',
    }
    if extra:
        files.update(extra)
    if omit:
        for k in omit:
            files.pop(k, None)

    with tempfile.TemporaryDirectory() as td:
        staging = pathlib.Path(td) / root_name
        entries: list[tuple[str, str]] = []
        for rel, data in sorted(files.items()):
            p = staging / rel
            p.parent.mkdir(parents=True, exist_ok=True)
            p.write_bytes(data)
            entries.append((rel, pkg.sha256_file(p)))
        if not omit or "SHA256SUMS.txt" not in omit:
            pkg.write_text_atomic(staging / "SHA256SUMS.txt", pkg.format_sha256sums(entries))
        pkg.create_portable_zip(staging, zip_path)


class TestSha256Sums(unittest.TestCase):
    def test_format_parse_and_verify_roundtrip(self):
        with tempfile.TemporaryDirectory() as td:
            base = pathlib.Path(td)
            (base / "a.bin").write_bytes(b"hello detforge")
            (base / "sub").mkdir()
            (base / "sub" / "b.txt").write_bytes(b"world")
            entries = [
                ("sub/b.txt", pkg.sha256_file(base / "sub" / "b.txt")),
                ("a.bin", pkg.sha256_file(base / "a.bin")),
            ]
            sums_path = base / "SHA256SUMS.txt"
            pkg.write_text_atomic(sums_path, pkg.format_sha256sums(entries))

            verified = vrz.verify_sha256sums_file(
                sums_path, base, require_exact_tree=True, required_entries=("a.bin",)
            )
            self.assertEqual(list(verified.keys()), ["a.bin", "sub/b.txt"])

            # Tampering is detected
            (base / "a.bin").write_bytes(b"tampered")
            with self.assertRaises(RuntimeError):
                vrz.verify_sha256sums_file(sums_path, base, require_exact_tree=True)

    def test_parse_rejects_malformed_and_traversal(self):
        with self.assertRaises(ValueError):
            vrz.parse_sha256sums("")
        with self.assertRaises(ValueError):
            vrz.parse_sha256sums("not-a-hash  file.txt\n")
        with self.assertRaises(ValueError):
            vrz.parse_sha256sums("0" * 64 + "  ../escape.txt\n")


class TestZipInspection(unittest.TestCase):
    def test_valid_synthetic_zip_passes(self):
        with tempfile.TemporaryDirectory() as td:
            zp = pathlib.Path(td) / "detforge-1.0.0-win64.zip"
            _build_synthetic_release_zip(zp, "1.0.0")
            stats = vrz.inspect_zip_archive(zp, "1.0.0")
            self.assertGreaterEqual(stats["total_files"], 16)
            self.assertEqual(stats["library_files"], 1)
            self.assertEqual(stats["example_files"], 2)
            self.assertEqual(stats["manual_files"], 1)

    def test_rejects_shipped_ui_directory(self):
        with tempfile.TemporaryDirectory() as td:
            zp = pathlib.Path(td) / "detforge-1.0.0-win64.zip"
            _build_synthetic_release_zip(zp, "1.0.0", extra={"ui/index.html": b"<html/>"})
            with self.assertRaisesRegex(RuntimeError, "Forbidden path"):
                vrz.inspect_zip_archive(zp, "1.0.0")

    def test_rejects_missing_pdf_manual(self):
        with tempfile.TemporaryDirectory() as td:
            zp = pathlib.Path(td) / "detforge-1.0.0-win64.zip"
            _build_synthetic_release_zip(
                zp, "1.0.0", omit={"docs/pdf/DetForge_Kilavuz_TR.pdf"}
            )
            with self.assertRaisesRegex(RuntimeError, "missing required files"):
                vrz.inspect_zip_archive(zp, "1.0.0")

    def test_rejects_user_scratch_and_cache(self):
        with tempfile.TemporaryDirectory() as td:
            for bad_rel in ("cache/stage.json", "library/user_projects/tmp.dfproj.json"):
                zp = pathlib.Path(td) / "bad.zip"
                _build_synthetic_release_zip(zp, "1.0.0", extra={bad_rel: b"x"})
                with self.assertRaisesRegex(RuntimeError, "Forbidden path"):
                    vrz.inspect_zip_archive(zp, "1.0.0")

    def test_rejects_zip_traversal_and_wrong_root(self):
        with tempfile.TemporaryDirectory() as td:
            zp = pathlib.Path(td) / "trav.zip"
            with zipfile.ZipFile(zp, "w") as zf:
                zf.writestr("DetForge-Studio-1.0.0/../evil.txt", "boom")
            with self.assertRaisesRegex(RuntimeError, "traversal"):
                vrz.inspect_zip_archive(zp, "1.0.0")

            zp2 = pathlib.Path(td) / "root.zip"
            with zipfile.ZipFile(zp2, "w") as zf:
                zf.writestr("WrongRoot/README.md", "hi")
            with self.assertRaisesRegex(RuntimeError, "single root folder"):
                vrz.inspect_zip_archive(zp2, "1.0.0")


class TestWorkspaceVersion(unittest.TestCase):
    def test_reads_current_version(self):
        self.assertEqual(pkg.read_workspace_version(ROOT), "1.1.0")


if __name__ == "__main__":
    unittest.main()
