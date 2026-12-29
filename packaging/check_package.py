#!/usr/bin/env python3
"""Start a staged release folder the way a user does and check that no panel is empty.

python packaging/check_package.py <release folder>
Uses the launcher that ships in the folder (.bat on Windows, .sh elsewhere). Port 8787 must be free.
"""
import json
import os
import signal
import shutil
import socket
import subprocess
import sys
import tempfile
import time
import urllib.request
from pathlib import Path

BASE = "http://127.0.0.1:8787"


def get(path):
    with urllib.request.urlopen(BASE + path, timeout=60) as r:
        return r.status, r.read().decode("utf-8", "replace")


def busy():
    with socket.socket() as s:
        return s.connect_ex(("127.0.0.1", 8787)) == 0


def problems(folder: Path):
    bad = []
    version = json.loads(get("/api/version")[1])
    want = next(line.split('"')[1] for line in (folder / "CITATION.cff").read_text(encoding="utf-8").splitlines() if line.startswith("version:"))
    if version["version"] != want:
        bad.append(f"version {version['version']}, CITATION.cff says {want}")
    if not version["changelog_available"]:
        bad.append("changelog panel is empty")
    counts = json.loads(get("/api/validation-status")[1])["counts"]
    if counts["unreadable"] or not counts["fail"] or not counts["pass"]:
        bad.append(f"validation status panel: {counts}")
    for path in ("/", "/api/benchmarks", "/api/catalog", "/api/examples", "/api/engines"):
        try:
            get(path)
        except OSError as e:
            bad.append(f"{path}: {e}")
    return bad


def main():
    # a copy in a folder with a space and non-ASCII letters: runs leave files, the package must stay clean
    tmp = tempfile.TemporaryDirectory(prefix="DetForge denemesi ığş ", ignore_cleanup_errors=True)
    folder = Path(shutil.copytree(Path(sys.argv[1]).resolve(), Path(tmp.name) / "detforge-studio"))
    if busy():
        sys.exit("error: port 8787 is in use")
    win = sys.platform == "win32"
    cmd = ["cmd.exe", "/c", str(folder / "DetForge-Studio.bat")] if win else [str(folder / "detforge-studio.sh")]
    # started from another directory on purpose: the launcher must find its own folder
    p = subprocess.Popen(cmd, cwd=folder.parent, stdin=subprocess.DEVNULL, start_new_session=not win)
    try:
        for _ in range(60):
            if busy():
                break
            time.sleep(1)
        else:
            sys.exit("error: the program did not start within 60 s")
        bad = problems(folder)
    finally:
        if win:
            subprocess.run(["taskkill", "/T", "/F", "/PID", str(p.pid)], capture_output=True)
        else:
            os.killpg(p.pid, signal.SIGTERM)
        p.wait(timeout=30)
    for b in bad:
        print("error:", b)
    print("package check:", "FAIL" if bad else "OK")
    return 1 if bad else 0


if __name__ == "__main__":
    sys.exit(main())
