"""DetForge Studio analysis helpers.

Load an archived run (``runs/<run_id>/``, schema ``detforge.run/v1``) and write results that
the Studio UI shows and zips. Inside a Studio analysis job everything is preconfigured:

    import detforge as df
    run = df.load_run()                 # the run the job was started on
    spec = run.spectrum()               # pandas DataFrame: bin_center_mv, counts, fit_counts
    ev = run.events()                   # one row per interacting event
    df.save_table(ev.describe(), "event_stats")
    df.save_figure(fig, "spectrum")     # PNG + SVG into the output directory
    df.progress(1, 1)

Outside Studio (your own Python/Jupyter), pass a run directory or an id plus ``runs_dir``:

    run = df.load_run("C:/.../detforge-studio/runs/20261205-230133-000")

Format reference: docs/manual/veri-bicimi.md. Only the standard library is needed to load
manifests; ``table()`` and friends need pandas, ``save_figure`` needs matplotlib and
``to_parquet`` needs pyarrow.
"""

from __future__ import annotations

import csv
import hashlib
import io
import json
import os
from pathlib import Path
from typing import Any, Dict, Iterable, List, Optional, Sequence, Union

__all__ = [
    "Run",
    "load_run",
    "out_dir",
    "save_table",
    "save_figure",
    "save_text",
    "report",
    "progress",
    "RUN_SCHEMA",
]

RUN_SCHEMA = "detforge.run/v1"
MANIFEST = "manifest.json"
TABLES_INDEX = "tables.json"
REPORT_FILE = "report.md"


class Run:
    """An archived run. Files are only read when asked for."""

    def __init__(self, path: Union[str, os.PathLike]):
        self.path = Path(path)
        manifest_path = self.path / MANIFEST
        if not manifest_path.is_file():
            raise FileNotFoundError(f"no {MANIFEST} in {self.path}")
        self.manifest: Dict[str, Any] = json.loads(manifest_path.read_text(encoding="utf-8"))
        if self.manifest.get("schema") != RUN_SCHEMA:
            raise ValueError(f"unsupported run schema {self.manifest.get('schema')!r}")
        self._report: Optional[Dict[str, Any]] = None

    # ------------------------------------------------------------------ metadata
    @property
    def run_id(self) -> str:
        return self.manifest["run_id"]

    @property
    def kind(self) -> str:
        """``study`` or ``sweep``."""
        return self.manifest["kind"]

    @property
    def summary(self) -> Dict[str, Any]:
        return self.manifest.get("summary", {})

    @property
    def files(self) -> List[str]:
        return [f["name"] for f in self.manifest.get("files", [])]

    def file_info(self, name: str) -> Dict[str, Any]:
        for f in self.manifest.get("files", []):
            if f["name"] == name:
                return f
        raise KeyError(f"{name!r} is not part of run {self.run_id} (files: {self.files})")

    def has(self, name: str) -> bool:
        return name in self.files

    def units(self, name: str) -> Dict[str, str]:
        """Column name -> unit ('' for dimensionless) of a CSV file."""
        return {c["name"]: c.get("unit", "") for c in self.file_info(name).get("columns", [])}

    def file(self, name: str) -> Path:
        """Absolute path of a run file (must be listed in the manifest)."""
        self.file_info(name)
        return self.path.joinpath(*name.split("/"))

    @property
    def report(self) -> Dict[str, Any]:
        """The full study report (``report.json``); fit parameters are in
        ``report['analysis']['mca']['fit']``."""
        if self._report is None:
            self._report = self.json("report.json")
        return self._report

    @property
    def project(self) -> Dict[str, Any]:
        return self.json("project.dfproj.json")

    def json(self, name: str) -> Any:
        return json.loads(self.file(name).read_text(encoding="utf-8"))

    @property
    def truncated(self) -> bool:
        """True if any CSV was cut at the archive row limit."""
        return bool(self.manifest.get("truncated"))

    def verify(self) -> List[str]:
        """Names of files whose size or SHA-256 differ from the manifest (empty = intact)."""
        bad = []
        for f in self.manifest.get("files", []):
            p = self.path.joinpath(*f["name"].split("/"))
            if not p.is_file() or p.stat().st_size != f["bytes"]:
                bad.append(f["name"])
                continue
            h = hashlib.sha256()
            with open(p, "rb") as fh:
                for chunk in iter(lambda: fh.read(1 << 20), b""):
                    h.update(chunk)
            if h.hexdigest() != f["sha256"]:
                bad.append(f["name"])
        return bad

    # ------------------------------------------------------------------ tables
    def rows(self, name: str) -> List[Dict[str, str]]:
        """A CSV file as a list of dicts of strings (standard library only)."""
        with open(self.file(name), newline="", encoding="utf-8") as fh:
            return list(csv.DictReader(fh))

    def table(self, name: str):
        """A CSV file as a pandas DataFrame. Empty fields become NaN."""
        import pandas as pd

        return pd.read_csv(self.file(name))

    def spectrum(self):
        """MCA spectrum: ``bin_center_mv``, ``counts``, ``fit_counts``."""
        return self.table("spectrum.csv")

    def events(self):
        """Per-event chain: ``edep_kev``, ``n_pe``, ``charge_pc``, ``peak_mv``, …"""
        return self.table("events.csv")

    def waveform(self):
        """Representative pulse: ``t_ns``, ``current_ua``, ``voltage_mv``."""
        return self.table("waveform.csv")

    def tracks(self):
        """Sampled Geant4 trajectories (LOD-1/2 runs only)."""
        return self.table("tracks.csv")

    def sweep(self):
        """Sweep points (sweep runs only)."""
        return self.table("sweep.csv")

    def photopeak(self) -> Optional[Dict[str, float]]:
        """The engine's photopeak Gaussian fit (mean_mv, sigma_mv, fwhm_mv, resolution_pct, …)."""
        if self.kind != "study":
            return None
        return self.report.get("analysis", {}).get("mca", {}).get("fit")

    def to_parquet(self, name: str, dest: Union[str, os.PathLike, None] = None) -> Path:
        """Converts a CSV file to Parquet (needs pyarrow). Default destination: the output
        directory inside a Studio job, else next to the current directory."""
        import pyarrow.csv as pacsv
        import pyarrow.parquet as pq

        stem = Path(name).stem
        target = Path(dest) if dest is not None else _default_out() / f"{stem}.parquet"
        target.parent.mkdir(parents=True, exist_ok=True)
        pq.write_table(pacsv.read_csv(self.file(name)), target)
        return target

    def __repr__(self) -> str:
        return f"Run({self.run_id!r}, kind={self.kind!r}, files={len(self.files)})"


def load_run(
    run: Union[str, os.PathLike, None] = None, runs_dir: Union[str, os.PathLike, None] = None
) -> Run:
    """Opens a run.

    - no argument: the run of the current Studio job (``DETFORGE_RUN_DIR``);
    - a directory path: that run;
    - a run id: looked up in ``runs_dir``, ``$DETFORGE_RUNS_DIR`` or ``./runs``.
    """
    if run is None:
        env = os.environ.get("DETFORGE_RUN_DIR")
        if not env:
            raise RuntimeError(
                "not inside a DetForge analysis job: pass a run directory or id to load_run()"
            )
        return Run(env)
    p = Path(run)
    if p.is_dir():
        return Run(p)
    base = Path(runs_dir or os.environ.get("DETFORGE_RUNS_DIR") or "runs")
    return Run(base / str(run))


# ---------------------------------------------------------------------- outputs
def _default_out() -> Path:
    return Path(os.environ.get("DETFORGE_OUT_DIR") or "detforge_out")


def out_dir() -> Path:
    """Directory for results; everything written here is listed, shown and zipped by Studio."""
    d = _default_out()
    d.mkdir(parents=True, exist_ok=True)
    return d


def _safe_name(name: str) -> str:
    keep = "".join(c if (c.isalnum() or c in "-_.") else "_" for c in name).strip("._")
    if not keep:
        raise ValueError(f"bad output name {name!r}")
    return keep


def _register_table(file_name: str, title: str) -> None:
    idx_path = out_dir() / TABLES_INDEX
    try:
        idx = json.loads(idx_path.read_text(encoding="utf-8"))
    except (OSError, ValueError):
        idx = []
    idx = [t for t in idx if t.get("file") != file_name]
    idx.append({"file": file_name, "title": title})
    idx_path.write_text(json.dumps(idx, indent=2), encoding="utf-8")


def save_table(data, name: str, title: Optional[str] = None, index: bool = False) -> Path:
    """Writes a table to ``<out>/<name>.csv`` and lists it in ``tables.json`` (shown in the UI).

    ``data`` may be a pandas DataFrame/Series, a list of dicts, or a dict of column lists.
    """
    fname = _safe_name(name)
    if not fname.endswith(".csv"):
        fname += ".csv"
    path = out_dir() / fname
    if hasattr(data, "to_csv"):
        data.to_csv(path, index=index)
    else:
        if isinstance(data, dict):
            keys = list(data.keys())
            rows = [dict(zip(keys, vals)) for vals in zip(*data.values())]
        else:
            rows = list(data)
            keys = list(rows[0].keys()) if rows else []
        with open(path, "w", newline="", encoding="utf-8") as fh:
            w = csv.DictWriter(fh, fieldnames=keys)
            w.writeheader()
            w.writerows(rows)
    _register_table(fname, title or name)
    return path


def save_figure(fig=None, name: str = "figure", formats: Sequence[str] = ("png", "svg"), dpi: int = 120) -> List[Path]:
    """Saves a matplotlib figure (default: the current one) as PNG and SVG."""
    import matplotlib

    matplotlib.use("Agg", force=False)
    import matplotlib.pyplot as plt

    fig = fig or plt.gcf()
    base = _safe_name(name)
    paths = []
    for fmt in formats:
        p = out_dir() / f"{base}.{fmt}"
        fig.savefig(p, dpi=dpi, bbox_inches="tight")
        paths.append(p)
    return paths


def save_text(text: str, name: str) -> Path:
    """Writes a text/markdown file into the output directory."""
    p = out_dir() / _safe_name(name)
    p.write_text(text, encoding="utf-8")
    return p


def report(text: str) -> Path:
    """Appends a markdown paragraph to ``<out>/report.md`` (part of the analysis zip)."""
    p = out_dir() / REPORT_FILE
    with open(p, "a", encoding="utf-8") as fh:
        fh.write(text.rstrip() + "\n\n")
    return p


def progress(done: int, total: int) -> None:
    """Reports progress to the Studio job (atomic write)."""
    target = os.environ.get("DETFORGE_PROGRESS")
    if not target:
        return
    tmp = target + ".tmp"
    with open(tmp, "w", encoding="utf-8") as fh:
        fh.write(f"{int(done)} {int(total)}\n")
    os.replace(tmp, target)
