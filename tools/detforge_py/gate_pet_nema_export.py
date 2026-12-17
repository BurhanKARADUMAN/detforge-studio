"""DATA.3 — export a small, reproducible subset of the GATE cylindrical-PET
sinograms (Zenodo 3522199) to CSV for the `df-imaging` reconstruction tests.

The source files are MATLAB v7 (HDF5) / MATLAB <v7 binary; they are read with
h5py/scipy. We do NOT resample or normalise the GATE data — the sinogram is a
parallel-beam projection of a cylindrical phantom onto a 200x168x703 LOR
binning, and the Rust test compares reconstruction quality against the
GATE "ideal" ground-truth activity maps shipped in the same record
(`Cylindrical_PET_example_Ideal_image_coordinates...`, 128x128x63).

Outputs (written under calibration/datasets/gate_pet_nema_3521034/):
  raw/<original .mat files>          (downloaded via fetch_allowed.py)
  subset/gate_sinogram_subset.csv    sinogram slice [angles x LOR-bins]
  subset/gate_ideal_truth_slice.csv  ideal activity ground truth [x y]
  subset/provenance.json             SHA-256 + source record + licence

Usage:
  python tools/detforge_py/gate_pet_nema_export.py <dataset_root>
"""
import hashlib
import json
import sys
from pathlib import Path

import h5py
import numpy as np
from scipy.io import loadmat

RECORD = 3522199
DOI = "10.5281/zenodo.3522199"
LICENSE = "CC-BY-4.0"

SINO_FILE = "Cylindrical_PET_example_cylpet_example_sinograms_combined_static_200x168x703_span3.mat"
TRUTH_FILE = "Cylindrical_PET_example_Ideal_image_coordinates_cylpet_example_ASCII.mat"
RAW_FILE = "Cylindrical_PET_example_measurements_cylpet_example_static_raw_ASCII.mat"


def sha256(path: Path) -> str:
    h = hashlib.sha256()
    with path.open("rb") as fh:
        for chunk in iter(lambda: fh.read(1 << 20), b""):
            h.update(chunk)
    return h.hexdigest()


def load_sinogram(path: Path) -> np.ndarray:
    """Return the combined sinogram SinM as float64 [n_planes, n_angles, n_bins]."""
    with h5py.File(path, "r", locking=False) as f:
        return np.asarray(f["SinM"][()], dtype=np.float64)


def load_truth(path: Path) -> tuple[np.ndarray, np.ndarray]:
    """Return (RA, SC) ideal activity maps [x, y, z] as float64."""
    m = loadmat(path)
    ra = np.asarray(m["RA"], dtype=np.float64)
    sc = np.asarray(m["SC"], dtype=np.float64)
    return ra, sc


def main(root: Path) -> None:
    raw = root / "raw"
    subset = root / "subset"
    subset.mkdir(parents=True, exist_ok=True)

    for name in (SINO_FILE, TRUTH_FILE, RAW_FILE):
        p = raw / name
        if not p.exists():
            raise SystemExit(f"missing {p} — download it first with fetch_allowed.py")

    sino = load_sinogram(raw / SINO_FILE)
    ra, sc = load_truth(raw / TRUTH_FILE)

    # In HDF5 (row-major), SinM is [703 planes, 168 angles, 200 radial bins].
    # Planes 0..63 are the 63 direct transverse planes matching RA[:, :, 0..63].
    # Sum over the 63 direct planes to get a high-statistics [168 angles x 200 bins]
    # parallel-beam sinogram and matching axially summed ideal truth RA.
    sino_t = sino[:63].sum(axis=0)  # [168 angles, 200 bins]
    assert sino_t.shape == (168, 200), sino_t.shape

    truth = ra.sum(axis=2)  # [128, 128]
    assert truth.shape == (128, 128), truth.shape

    # Write the sinogram subset: angle-major CSV (168 angles x 200 radial bins).
    sino_path = subset / "gate_sinogram_subset.csv"
    with sino_path.open("w", newline="") as fh:
        fh.write("angle,bin,value\n")
        for a in range(sino_t.shape[0]):
            for b in range(sino_t.shape[1]):
                fh.write(f"{a},{b},{sino_t[a, b]:.9g}\n")

    truth_path = subset / "gate_ideal_truth_slice.csv"
    with truth_path.open("w", newline="") as fh:
        fh.write("x,y,activity\n")
        for i in range(truth.shape[0]):
            for j in range(truth.shape[1]):
                fh.write(f"{i},{j},{truth[i, j]:.9g}\n")

    prov = {
        "record": RECORD,
        "doi": DOI,
        "license": LICENSE,
        "files": {
            p.name: {"bytes": p.stat().st_size, "sha256": sha256(p)}
            for p in sorted(raw.glob("*.mat"))
        },
        "subset": {
            p.name: {"bytes": p.stat().st_size, "sha256": sha256(p)}
            for p in sorted(subset.glob("*.csv"))
        },
        "sinogram_source_shape": list(sino.shape),
        "truth_shape": list(truth.shape),
    }
    (subset / "provenance.json").write_text(json.dumps(prov, indent=2))
    print("wrote", sino_path, truth_path)


if __name__ == "__main__":
    main(Path(sys.argv[1]))