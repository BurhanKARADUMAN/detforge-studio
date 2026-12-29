#!/usr/bin/env python3
"""Round 3 measured-data validation runner (CV.2). One command:  python validation/run_measured_r3.py

Runs ONCE against the criteria locked in PRE_REGISTERED_CRITERIA_R3.md and writes the result as-is to
validation/r3/results_r3.json (PASS / FAIL / NOT_EVALUATED). No parameter is tuned after seeing a result.
The measured counts are NOT read unless every precondition of the pre-registration is met.

CV1-A preconditions (R3, "BILINMEYEN" + "Model parametreleri"):
  1. data present and SHA-256 verified (scripts/fetch_hades_th228.py),
  2. crystal geometry addendum locked from the cited paper  -> validation/r3/GEOMETRY_ADDENDUM.md,
  3. evaluated nuclear-data table                           -> validation/r3/nuclear_data_th228.json,
  4. a model with event-wise cascade summing for Th-228     -> validation/r3/model_entry.json
     (JSON with a "command" list that prints a result JSON on stdout).
Any missing precondition -> NOT_EVALUATED with the reason (never a made-up number).
CV1-B / CV1-C: no open data found in CV.1 -> NOT_EVALUATED.
"""
from __future__ import annotations

import hashlib
import json
import subprocess
import sys
from datetime import datetime, timezone
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
R3 = ROOT / "validation" / "r3"
DATA = ROOT / "validation" / "data" / "zenodo_22799602"
OUT = R3 / "results_r3.json"

sys.path.insert(0, str(ROOT / "scripts"))
import fetch_hades_th228 as fh  # noqa: E402


def sha256(p: Path) -> str:
    return hashlib.sha256(p.read_bytes()).hexdigest()


PROTECTED = ("id", "dataset", "criteria", "data_sha256_ok")
VALID_STATUS = ("PASS", "FAIL", "NOT_EVALUATED")
MODEL_TIMEOUT_S = 3600


def _error(res: dict, *reasons: str) -> dict:
    res.update(status="ERROR", reasons=list(reasons))
    return res


def run_model(entry: Path, res: dict) -> dict:
    """Run the model entry; accept its JSON only if rc==0, a JSON object, and a valid status.

    Runner-owned fields (PROTECTED) are never overwritten by the model output."""
    try:
        cmd = json.loads(entry.read_text(encoding="utf-8"))["command"]
        if not (isinstance(cmd, list) and cmd and all(isinstance(c, str) for c in cmd)):
            raise ValueError("'command' must be a non-empty list of strings")
    except Exception as e:
        return _error(res, f"model_entry.json invalid: {type(e).__name__}: {e}")
    try:
        p = subprocess.run(cmd, cwd=ROOT, capture_output=True, timeout=MODEL_TIMEOUT_S)
    except subprocess.TimeoutExpired:
        return _error(res, f"model entry timed out after {MODEL_TIMEOUT_S} s")
    except OSError as e:
        return _error(res, f"model entry could not start: {type(e).__name__}: {e}")
    stdout, enc_bad = _decode(p.stdout)
    stderr, _ = _decode(p.stderr)
    if p.returncode != 0:
        return _error(res, f"model entry exited with rc={p.returncode}; output discarded",
                      "stderr tail: " + stderr[-300:].strip())
    try:
        out = json.loads(stdout, parse_constant=_reject_constant, parse_float=_parse_finite)
        if not isinstance(out, dict):
            raise ValueError("top-level JSON is not an object")
    except Exception as e:
        return _error(res, f"model entry gave invalid JSON: {type(e).__name__}: {e}")
    if out.get("status") not in VALID_STATUS:
        return _error(res, f"model entry status {out.get('status')!r} not in {VALID_STATUS}")
    dropped = sorted(k for k in PROTECTED if k in out)
    res.update({k: v for k, v in out.items() if k not in PROTECTED})
    if enc_bad:
        res["output_encoding_warning"] = (
            "model stdout was not valid UTF-8; undecodable bytes were replaced with U+FFFD")
    if dropped:
        res["ignored_model_fields"] = dropped
    return res


def _decode(b: bytes) -> tuple[str, bool]:
    """UTF-8 decode; on failure replace bad bytes and report it (never raises)."""
    try:
        return b.decode("utf-8"), False
    except UnicodeDecodeError:
        return b.decode("utf-8", errors="replace"), True


def _parse_finite(tok: str) -> float:
    """JSON float literal -> float, rejecting overflow to +-inf (e.g. 1e999)."""
    v = float(tok)
    if v != v or v in (float("inf"), float("-inf")):
        raise ValueError(f"non-finite JSON number {tok} is not allowed")
    return v


def _reject_constant(name: str):
    raise ValueError(f"non-finite JSON constant {name} is not allowed")


def cv1a() -> dict:
    res = {
        "id": "CV1-A",
        "dataset": fh.DOI,
        "criteria": ["A1_relative_efficiency_tol_0.15", "A2_absolute_efficiency_tol_0.25"],
    }
    reasons: list[str] = []
    errors: list[str] = []
    try:
        missing_pin = [n for n, _, _ in fh.FILES if not fh.SHA256_PINS.get(n)]
        if missing_pin:
            errors.append(f"SHA-256 pin missing (refusing to skip verification): {missing_pin}")
        if not all((DATA / n).is_file() for n, _, _ in fh.FILES):
            fh.fetch(DATA)
        bad = [n for n, _, _ in fh.FILES
               if fh.SHA256_PINS.get(n) and sha256(DATA / n) != fh.SHA256_PINS[n]]
        res["data_sha256_ok"] = not bad and not missing_pin
        if bad:
            errors.append(f"SHA-256 mismatch: {bad}")
    except Exception as e:
        res["data_sha256_ok"] = False
        reasons.append(f"data unavailable: {type(e).__name__}: {e}")
    if errors:
        return _error(res, *errors)
    if not (R3 / "GEOMETRY_ADDENDUM.md").is_file():
        reasons.append("geometry addendum (crystal size, dead layers from EPJC 79 (2019) 978) not locked: R3 BILINMEYEN-1")
    if not (R3 / "nuclear_data_th228.json").is_file():
        reasons.append("evaluated Th-228 nuclear-data table (LNHB-DDEP/ENSDF) not recorded")
    entry = R3 / "model_entry.json"
    if not entry.is_file():
        reasons.append(
            "no repository model with event-wise Th-228 cascade summing for HPGe; "
            "R3 declares a model without cascade summing invalid for this criterion"
        )
    if reasons:
        res.update(status="NOT_EVALUATED", reasons=reasons)
        return res
    return run_model(entry, res)


def main() -> int:
    R3.mkdir(parents=True, exist_ok=True)
    none_found = ["no open dataset satisfying the conditions found in CV.1"]
    out = {
        "round": 3,
        "pre_registration": "validation/PRE_REGISTERED_CRITERIA_R3.md",
        "run_utc": datetime.now(timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ"),
        "note": "single run; thresholds and windows unchanged after the result",
        "results": [
            cv1a(),
            {"id": "CV1-B", "status": "NOT_EVALUATED", "reasons": none_found},
            {"id": "CV1-C", "status": "NOT_EVALUATED", "reasons": none_found},
        ],
    }
    OUT.write_text(json.dumps(out, indent=2, ensure_ascii=False) + "\n", encoding="utf-8")
    for r in out["results"]:
        print(r["id"], r["status"])
    return 2 if any(r["status"] == "ERROR" for r in out["results"]) else 0


if __name__ == "__main__":
    raise SystemExit(main())
