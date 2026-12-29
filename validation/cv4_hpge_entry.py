#!/usr/bin/env python3
"""CV.4 model entry for run_measured_r3.py (CV1-A). Prints ONE JSON object on stdout.

1. Verification gates first (energy conservation, Beer-Lambert limit, cascade-off == single line, ...):
   `cargo test --release -p df-engine-lod0 --lib hpge_cascade`. If they fail the measured counts are
   never read and the result is NOT_EVALUATED.
2. Then the single model + data run (`--with-data`). Nothing is tuned after a result.
"""
import hashlib
import json
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
LOCKED_NUC_SHA256 = "71ec888abbb7ef4a92d197dcef8950e604de43c180cab192801e6922bebd3135"


def main() -> int:
    nuc = ROOT / "validation" / "r3" / "nuclear_data_th228.json"
    if hashlib.sha256(nuc.read_bytes()).hexdigest() != LOCKED_NUC_SHA256:
        print(json.dumps({"status": "NOT_EVALUATED",
                          "reasons": ["nuclear_data_th228.json differs from the table locked in EK CV.4"]}))
        return 0
    gate = subprocess.run(["cargo", "test", "--release", "-p", "df-engine-lod0", "--lib", "hpge_cascade"],
                          cwd=ROOT, capture_output=True, text=True)
    if gate.returncode != 0:
        print(json.dumps({"status": "NOT_EVALUATED",
                          "reasons": ["verification gate failed; counts not read", gate.stdout[-600:] + gate.stderr[-300:]]}))
        return 0
    run = subprocess.run(["cargo", "run", "--release", "-q", "-p", "df-engine-lod0", "--example",
                          "cv4_hpge_th228", "--", "--with-data"], cwd=ROOT, capture_output=True, text=True)
    if run.returncode != 0:
        sys.stderr.write(run.stderr[-2000:])
        return run.returncode
    sys.stdout.write(run.stdout)
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
