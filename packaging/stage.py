#!/usr/bin/env python3
"""Build the release folder: python packaging/stage.py <out dir> [--bin target/release]

The program reads validation/, calibration/, docs/VALIDATION.md and CHANGELOG.md at run time, so a
package without them shows empty or failing panels. check_package.py starts the staged program and
checks exactly that.
"""
import argparse
import os
import shutil
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
DIRS = ["ui", "library", "examples", "analysis", "validation", "calibration", "docs/manual"]
FILES = ["README.md", "LICENSE", "DATA_LICENSE.md", "THIRD_PARTY_LICENSES.md", "CITATION.cff", "CHANGELOG.md", "docs/VALIDATION.md"]
USER_DIRS = ["library/user_projects", "library/user_fields"]
SKIP = shutil.ignore_patterns("__pycache__", "*.pyc", "user_parts", "user_projects", "user_fields")


def stage(out: Path, bin_dir: Path, system: str = sys.platform) -> Path:
    if out.exists():
        shutil.rmtree(out)
    (out / "bin").mkdir(parents=True)
    exe = ".exe" if system == "win32" else ""
    for name in ("df-studio", "df-server"):
        shutil.copy2(bin_dir / (name + exe), out / "bin" / (name + exe))
    for d in DIRS:
        shutil.copytree(ROOT / d, out / d, ignore=SKIP)
    for f in FILES:
        (out / f).parent.mkdir(parents=True, exist_ok=True)
        shutil.copy2(ROOT / f, out / f)
    for d in USER_DIRS:
        (out / d).mkdir(parents=True, exist_ok=True)
    if system == "win32":
        shutil.copy2(ROOT / "packaging/DetForge-Studio.bat", out)
    else:
        names = ["detforge-studio.sh"] + (["DetForge-Studio.command"] if system == "darwin" else [])
        for name in names:
            shutil.copy2(ROOT / "packaging/detforge-studio.sh", out / name)
            os.chmod(out / name, 0o755)
    return out


if __name__ == "__main__":
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("out", type=Path)
    ap.add_argument("--bin", type=Path, default=ROOT / "target/release")
    a = ap.parse_args()
    print(stage(a.out, a.bin))
