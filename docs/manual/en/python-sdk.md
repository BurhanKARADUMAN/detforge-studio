# Python SDK & Batch Automation

## Native Python Bindings (`python/detforge-py`)

DetForge Studio provides optional PyO3 native bindings exposing the core Rust simulation engines directly to Python (NumPy/SciPy workflows).

Build and install locally into a virtual environment with `maturin`:

```bash
cd python/detforge-py
pip install maturin pytest
maturin develop --release
pytest tests/test_detforge.py
```

Multi-platform `abi3-py39` wheel builds (Linux `manylinux`, Windows `x64`, macOS `arm64`) and automated `pytest` verification are defined in `.github/workflows/python-wheels.yml`.

## CLI Batch Matrix Runner (`df-studio batch`)

Run deterministic parameter sweeps from the command line with automatic resumption (`--resume`) and atomic `runs/<run_id>/` archival:

```bash
./target/release/df-studio batch --help
./target/release/df-studio run examples/lyso_sipm_tia.dfproj.json --lod 0 --spice behavioral --archive
```

## HTTP API Automation

When `df-server --port 7878` is running on loopback, every workbench capability can be scripted via JSON over HTTP:
- `POST /api/run` — Full detector chain + Physics Check
- `POST /api/optics` — LOD-1.5 optical ray tracing (including multi-SiPM Anger arrays and Davis LUT profiles)
- `POST /api/pcb`, `POST /api/pcb/export-gerber-zip`, `POST /api/pcb/export-kicad` — Front-end PCB routing, parasitics, Gerber ZIP, and KiCad 7/8 `.kicad_pcb` export
- `POST /api/fem`, `POST /api/fem-export-field`, `POST /api/fem-compare-czt` — 3D FEM solve, Ramo/MCA field export, and Planar vs Pixelated CZT comparison
- `POST /api/neutron`, `POST /api/spectro`, `POST /api/imaging`, `POST /api/imaging/import-root` — PSD, gamma spectroscopy (including binary ORTEC `.chn` + auto-calibration), and imaging (CSV or CERN ROOT `.root`)
