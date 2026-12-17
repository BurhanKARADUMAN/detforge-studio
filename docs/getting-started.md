# Getting Started with DetForge Studio

This guide covers building DetForge Studio from source, running example detector simulations from the CLI, launching the local web workbench, and optionally enabling external solvers or Python bindings.

## 1. Prerequisites

**Required:**
- Rust toolchain (`cargo` and `rustc`, edition 2021; tested with Rust 1.100.1)

**Optional external tools (installed separately by the user):**
- **Geant4** (tested with 11.2.2 in WSL2 Ubuntu 24.04.3 LTS) — for full Monte Carlo transport via `runners/g4-runner`
- **CERN ROOT** (tested with 6.36.14 in WSL2 Ubuntu) — for `.root` TTree inspection and analysis scripts
- **ngspice** or **LTspice** — for SPICE transient co-simulation
- **Python 3** (and `maturin` if building `python/detforge-py`)

## 2. Build and Test

```bash
cargo build --release
cargo test --workspace
```

By default, `cargo test --workspace` runs all pure-Rust workspace tests and skips tests that require a compiled Geant4 runner or locally downloaded calibration/validation datasets. To run Geant4 runner integration tests after building `runners/g4-runner`:

```bash
cargo test -p df-g4-bridge --features geant4-tests
```

## 3. Run Example Simulations from the CLI

Inspect the bundled component library:

```bash
./target/release/df-studio catalog
```

Validate and run the sample LYSO + SiPM + TIA project:

```bash
./target/release/df-studio validate examples/lyso_sipm_tia.dfproj.json
./target/release/df-studio run examples/lyso_sipm_tia.dfproj.json
```

Run a two-channel TOF-PET coincidence simulation:

```bash
./target/release/df-studio coinc --mode pet-511 --events 5000 --disc cfd
```

## 4. Launch the Web Workbench

Start the local HTTP workbench server (default port `7878`, or choose another port with `--port`):

```bash
./target/release/df-studio serve --port 7878
```

Open `http://127.0.0.1:7878` in your browser, select `lyso_sipm_tia.dfproj.json` from the project menu, and click **Compute Study** to run the transport, sensor, and readout pipeline.

## 5. Optional: Building the Geant4 Runner (WSL2 / Linux)

Geant4 is not distributed with DetForge Studio. After installing Geant4 and sourcing `geant4.sh`:

```bash
cd runners/g4-runner
cmake -S . -B build
cmake --build build -j
```

Probe detected external solvers from the repository root:

```bash
python3 tools/probe_env.py
```

## 6. Optional: Python Bindings (`python/detforge-py`)

To build the PyO3 Python extension module locally (requires Python 3.9+ and `maturin`):

```bash
cd python/detforge-py
maturin develop --release
pytest tests/
```

## 7. Optional: Open-Dataset Calibration Script

Third-party open datasets are not redistributed in this repository. To download open-license reference datasets locally and run calibration fits:

```bash
python3 scripts/fetch_and_calibrate.py
```

Downloaded files are not included in the public release; the script stores them locally under a git-ignored directory (`scripts/fetch_and_calibrate.py`).

Additional topic reference documentation (Turkish user manuals indexed by the built-in search) is located under [docs/manual/](manual/README.md).
