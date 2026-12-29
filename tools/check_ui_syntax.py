#!/usr/bin/env python3
"""Check every top-level ui/*.js file as a strict ES module using `node --check`.

Each file is copied to a temporary `.mjs` file so Node parses it with ES module
semantics (catching duplicate top-level `function`/`const`/`let` declarations
and `import`/`export` syntax errors that classic-script checks miss).
"""

import glob
import os
import shutil
import subprocess
import sys
import tempfile


def find_node() -> str:
    env_node = os.environ.get("NODE_BIN")
    if env_node and os.path.isfile(env_node):
        return env_node
    on_path = shutil.which("node")
    if on_path:
        return on_path
    # Fallback: Playwright's bundled Node driver if installed
    try:
        import playwright  # type: ignore

        drv = os.path.join(os.path.dirname(playwright.__file__), "driver")
        for name in ("node.exe", "node"):
            cand = os.path.join(drv, name)
            if os.path.isfile(cand):
                return cand
    except Exception:
        pass
    raise RuntimeError("Node.js binary not found on PATH or in Playwright driver")


def main() -> int:
    repo_root = os.path.abspath(os.path.join(os.path.dirname(__file__), ".."))
    ui_dir = os.path.join(repo_root, "ui")
    js_files = sorted(
        set(
            glob.glob(os.path.join(ui_dir, "*.js"))
            + glob.glob(os.path.join(ui_dir, "pcb", "*.js"))
        )
    )
    if not js_files:
        print(f"ERROR: No ui/*.js files found under {ui_dir}", file=sys.stderr)
        return 2

    node_bin = find_node()
    failures = 0
    with tempfile.TemporaryDirectory(prefix="detforge_mjs_check_") as tmpdir:
        for path in js_files:
            rel = os.path.relpath(path, repo_root)
            safe_name = rel.replace(os.sep, "_").replace("/", "_") + ".mjs"
            mjs_path = os.path.join(tmpdir, safe_name)
            shutil.copyfile(path, mjs_path)
            res = subprocess.run(
                [node_bin, "--check", mjs_path],
                capture_output=True,
                text=True,
            )
            if res.returncode != 0:
                failures += 1
                print(f"[FAIL] {rel} (ES module syntax check failed):")
                if res.stderr.strip():
                    print(res.stderr.strip())
            else:
                print(f"[OK]   {rel}")

    if failures:
        print(f"UI ES MODULE CHECK FAILED: {failures}/{len(js_files)} file(s) failed.")
        return 1
    print(f"UI ES MODULE CHECK PASSED: {len(js_files)}/{len(js_files)} file(s) valid.")
    return 0


if __name__ == "__main__":
    sys.exit(main())
