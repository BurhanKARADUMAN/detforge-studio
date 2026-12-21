# DetForge Studio

An open-source workbench for simulating particle detectors together with their readout electronics.

[![DOI](https://img.shields.io/badge/DOI-10.5281%2Fzenodo.25344484-1682D4)](https://doi.org/10.5281/zenodo.25344484) [![Open in GitHub Codespaces](https://github.com/codespaces/badge.svg)](https://codespaces.new/BurhanKARADUMAN/detforge-studio?quickstart=1)

**Run in GitHub Codespaces (3 steps, GitHub account required):**
1. Click **Open in GitHub Codespaces** above and wait for the container to start (downloads the prebuilt Linux release binary; falls back to a local Rust build if unavailable).
2. DetForge Studio starts automatically on port `7878` and opens in the editor preview pane on the right (no browser popup required).
3. If the preview does not open automatically, open the **Ports** tab and click port **7878 (`DetForge Studio`)** — see [CODESPACES.md](CODESPACES.md). Geant4/ROOT-dependent features are unavailable in Codespaces.

![DetForge Studio main workbench](docs/img/ui-main.png)

## Features

- **Radiation transport, shielding & scintillation:** Fast LOD-0 analytical/Monte Carlo transport, NIST shielding layers, dead-time/pile-up, SiPM/PMT sensor response, and MCA pulse-height histograms (`df-engine-lod0`), plus ray-traced LOD-1.5 optical photon collection (`df-optics`).
- **Readout electronics, SPICE, DAQ & front-end PCB:** Behavioral pulse shaping, SPICE subcircuit import, PWL export, ngspice/LTspice co-simulation (`df-spice-bridge`), multi-stage analog chain simulation (`df-spice-chain`), digital ADC/FPGA-DSP/TDC/M-of-N trigger chain (`df-daq`), and front-end PCB schematic/footprint/routing/DRC/parasitics/Gerber export (`df-pcb`).
- **FEM multiphysics, fields & 3D CAD:** 3D P1 tetrahedral finite-element solver for electrostatics, heat conduction, and linear elasticity (`df-fem`), COMSOL & FEM Shockley-Ramo semiconductor pulse simulation (`df-field-bridge`, `df-multiphysics`), parametric 3D CAD feature tree & assemblies (`df-cad`), and STL/GDML export (`df-cad-bridge`).
- **Coincidence, imaging, spectroscopy, neutron PSD & radiation aging:** Two-channel coincidence, TOF-PET timing, cosmic-ray muon scattering & PoCA (`df-coinc-engine`), PET OSEM & Compton camera LM-MLEM reconstruction (`df-imaging`), gamma nuclide ID & ANSI N42.42 import (`df-spectro`), neutron pulse-shape discrimination (`df-neutron`), and SiPM/scintillator radiation damage modeling (`df-radiation`).
- **Optimization, calibration & academic export:** Bayesian/LHS/Pareto optimization and Sobol UQ (`df-opt`), parametric calibration & holdout utilities (`df-calib`), run archival (`df-analysis`), and LaTeX, VCD, and reproducible experiment bundle export (`df-academic`).
- **Optional external solvers & Python bindings:** Bridges to user-installed Geant4 (`runners/g4-runner`, `df-g4-bridge`) and CERN ROOT (`df-multiphysics`), plus optional PyO3 Python bindings (`python/detforge-py`).
- **CLI and local web workbench:** Command-line tool (`df-studio`) and local HTTP workbench (`df-studio serve` / `df-server`) with no external frontend CDN dependencies.

## Demo Video

[![DetForge Studio demo](docs/img/demo.gif)](https://github.com/BurhanKARADUMAN/detforge-studio/releases/download/v1.0.3/detforge-demo.mp4)

Full demo video (MP4, 1080p, ~1 min 45 s, recorded live from v1.0.3): https://github.com/BurhanKARADUMAN/detforge-studio/releases/download/v1.0.3/detforge-demo.mp4

## Visual Showcase

| 12-Bit ADC, FPGA Trapezoidal DSP & TDC · core | Optical Photon Transport (LOD-1.5) · core |
| :---: | :---: |
| ![12-bit ADC, FPGA trapezoidal DSP and TDC chain](docs/img/showcase-daq.png) | ![Ray-traced optical photon transport LOD-1.5](docs/img/showcase-optics.png) |
| Analog pulse train vs 12-bit ADC digitization, FPGA trapezoidal shaping, dCFD triggers, and M-of-N/veto logic (`df-daq`) | The engine's first 200 photon paths in the crystal (drag to rotate), first-photon arrival histogram, and wrap finish comparison (`df-optics`) |

| PCB Design: Route, DRC, Parasitics → Pulse · experimental | Compton Camera (LM-MLEM) · experimental, synthetic events |
| :---: | :---: |
| ![PCB design tab with the det_in net highlighted, pulse impact and Gerber output](docs/img/showcase-pcb.png) | ![Compton camera reconstruction of two Cs-137 point sources](docs/img/showcase-compton.png) |
| Built-in SiPM + fast TIA carrier: airwires → A* routing → DRC → per-net R/L/C/Z₀ → behavioural TIA pulse (2-layer vs 4-layer) → RS-274X Gerber; click a net to highlight it (`df-pcb`) | Klein–Nishina two-plane camera, single-pass cone back-projection vs list-mode MLEM, and the ARM distribution (`df-imaging`) |

| Two-Channel 511 keV TOF-PET Coincidence · core | PET OSEM 2D Reconstruction · experimental, synthetic phantom |
| :---: | :---: |
| ![Two-channel 511 keV TOF-PET coincidence and CTR](docs/img/showcase-coinc-tof.png) | ![PET OSEM 2D tomographic image reconstruction](docs/img/showcase-imaging.png) |
| Back-to-back 511 keV LYSO+SiPM coincidence timing histogram, Gaussian CTR fit, and Ch1–Ch2 amplitude scatter (`df-coinc-engine`) | 64×64 OSEM iterative reconstruction on a synthetic phantom with Viridis colormap and row/column intensity profiles (`df-imaging`) |

| 2D Neutron / Gamma PSD · experimental, synthetic default waveforms | 5-Year Radiation Damage & Annealing · experimental, synthetic default coefficients |
| :---: | :---: |
| ![2D neutron/gamma PSD density map](docs/img/showcase-neutron-psd.png) | ![5-year SiPM and scintillator radiation aging](docs/img/showcase-radiation.png) |
| 2D `Q_tail / Q_total` vs energy density map and bimodal projection using synthetic default waveforms (`df-neutron`) | Multi-year SiPM DCR, LCE/LY/PDE, FWHM, and CTR aging curves with annealing steps using synthetic default coefficients (`df-radiation`) |

## Requirements

Tested environment:

- **OS:** Windows 11 with WSL2 Ubuntu 24.04.3 LTS (native Linux also supported for Rust and Geant4/ROOT builds)
- **Rust:** `rustc 1.100.1` / `cargo 1.100.1` (Rust 2021 edition)
- **Optional external tools (not bundled; install separately):**
  - **Geant4** `11.2.2` (for `runners/g4-runner` Monte Carlo transport)
  - **CERN ROOT** `6.36.14` (for `.root` TTree inspection and analysis scripts)
  - **ngspice** or **LTspice** (for real SPICE transient co-simulation)
  - **Python 3** (for `tools/probe_env.py`, `scripts/fetch_and_calibrate.py`, and building `python/detforge-py` with `maturin`)

## Installation & Quick Start

Clone the repository, build in release mode, and run the test suite:

```bash
git clone https://github.com/BurhanKARADUMAN/detforge-studio.git
cd detforge-studio
cargo build --release
cargo test --workspace
```

Run an example detector project from the CLI:

```bash
./target/release/df-studio catalog
./target/release/df-studio validate examples/lyso_sipm_tia.dfproj.json
./target/release/df-studio run examples/lyso_sipm_tia.dfproj.json
```

Start the local web workbench server and open it in your browser:

```bash
./target/release/df-server --port 7878
```

Open `http://127.0.0.1:7878`, select `lyso_sipm_tia.dfproj.json` from the project menu, and click **Compute Study** to run the transport, sensor, and readout pipeline. (A lightweight CLI-launched server is also available via `./target/release/df-studio serve --port 7878`.)

> **Security note (`DF_ALLOWED_HOSTS`):** Both `df-studio serve` and `df-server` bind exclusively to `127.0.0.1` and reject non-loopback `Host` headers and cross-origin `POST` requests by default. To run behind a trusted port forwarder such as GitHub Codespaces (`.devcontainer/devcontainer.json`), set `DF_ALLOWED_HOSTS` to a comma-separated list of trusted hostnames or leading-wildcard patterns (for example `DF_ALLOWED_HOSTS="*.app.github.dev"`). Only enable `DF_ALLOWED_HOSTS` behind trusted proxies, and keep patterns as narrow as possible; state-changing requests still enforce same-host `Origin` checks.

For additional CLI commands, optional WSL2 Geant4 runner compilation, Python bindings, and calibration scripts, see [docs/getting-started.md](docs/getting-started.md). User manuals (docs/manual) are currently in Turkish; English versions are in progress.

## Engines

| Engine | Maturity | Crates | Scope |
| --- | --- | --- | --- |
| **E0** | Core *(SPICE chain & PoCA: experimental)* | `df-engine-lod0`, `df-g4-bridge`, `df-spice-bridge`, `df-spice-chain`, `df-coinc-engine`, `df-academic`, `df-analysis`, `df-calib` | Core LOD-0 transport, optional Geant4 bridge, SiPM/PMT sensor response, SPICE readout co-simulation, coincidence/TOF-PET, muon tomography, run archival, and open-data calibration |
| **E1** | Experimental | `df-fem`, `df-field-bridge`, `df-multiphysics` | Built-in 3D P1 tetrahedral FEM (electrostatics, heat conduction, linear elasticity) and Shockley-Ramo semiconductor pulse simulation |
| **E2** | Experimental | `df-pcb` | Front-end PCB schematic/netlist conversion, KiCad footprints, placement, A*/Lee routing, DRC, parasitic extraction, and Gerber/Excellon/SVG export |
| **E3** | Core viewport *(CAD tree/CSG: experimental)* | `df-cad`, `df-cad-bridge` | Parametric 3D CAD primitives, CSG booleans, feature tree, assemblies, STL/GDML export, and WebGL1 viewport |
| **E4** | Core | `df-optics` | Ray-traced LOD-1.5 optical photon transport, surface reflection models, and light collection timing |
| **E5** | Core | `df-daq` | Digital acquisition chain: ADC digitizer, FPGA-style DSP pulse shaping, TDC, and M-of-N/veto trigger logic |
| **E6** | Experimental | `df-opt` | Bayesian/LHS/Pareto design optimization and Monte Carlo / Sobol uncertainty quantification |
| **E7** | Experimental | `df-radiation` | SiPM and scintillator radiation damage, NIEL scaling, annealing, and aging models |
| **E8** | Experimental | `df-imaging` | 2D parallel-beam FBP, PET OSEM/MLEM, Compton camera LM-MLEM, and muon tomography reconstruction |
| **E9** | Experimental | `df-neutron` | Neutron interaction modeling, 2D pulse-shape discrimination (PSD), and moderator thickness sweeps |
| **E10** | Experimental | `df-spectro` | Advanced gamma spectroscopy, nuclide identification, Currie MDA, ambient dose rate, and ANSI N42.42 XML import/export |
| **E11** | Core | `df-cli` (`batch`), `df-schema` (`migrate`), `python/detforge-py` | Deterministic batch matrix runner, project schema migration, and optional PyO3 Python bindings (`detforge`) |

## Project Structure

| Path | Description |
| --- | --- |
| `crates/df-core` | Core utilities, version metadata, deterministic PRNG, SHA-256 hashing, and tick formatting |
| `crates/df-schema` | Project, geometry, shielding, sensor, physics, and component manifest schemas |
| `crates/df-catalog` | Component library loader, SPICE subcircuit parser, and local manual search index |
| `crates/df-engine-lod0` | Fast LOD-0 transport, scintillation, sensor, shielding, dead-time, and MCA engine |
| `crates/df-optics` | Ray-traced LOD-1.5 optical photon transport and surface reflection models |
| `crates/df-fem` | 3D P1 tetrahedral FEM solver (electrostatics, heat conduction, linear elasticity) |
| `crates/df-field-bridge` | COMSOL/FEM field grid interface and Shockley-Ramo semiconductor pulse simulator |
| `crates/df-cad` | Parametric 3D CAD primitives, feature tree, and assemblies |
| `crates/df-cad-bridge` | STL mesh parser, geometry validator, and GDML tessellated exporter |
| `crates/df-g4-bridge` | Bridge to the optional WSL2/Linux Geant4 C++ runner |
| `crates/df-spice-bridge` | SPICE netlist builder, PWL export, and ngspice/LTspice co-simulation bridge |
| `crates/df-spice-chain` | Multi-stage analog readout chain SPICE simulator |
| `crates/df-daq` | Digital acquisition chain (ADC, FPGA-style DSP pulse shaping, TDC, M-of-N trigger) |
| `crates/df-pcb` | Front-end PCB schematic, KiCad footprints, placement, routing, DRC, parasitics, and Gerber/SVG export |
| `crates/df-coinc-engine` | Two-channel coincidence, TOF-PET timing, and cosmic-ray muon tomography PoCA engine |
| `crates/df-imaging` | PET OSEM, Compton camera LM-MLEM, and muon tomography reconstruction |
| `crates/df-neutron` | Neutron interaction and pulse-shape discrimination (PSD) modeling |
| `crates/df-spectro` | Gamma-ray nuclide identification, ANSI N42.42 import, and peak deconvolution |
| `crates/df-radiation` | SiPM and scintillator radiation damage and aging models |
| `crates/df-opt` | Bayesian/LHS/Pareto optimization and Monte Carlo / Sobol UQ |
| `crates/df-calib` | Calibration curve fitting, holdout evaluation, and experimental data importers |
| `crates/df-multiphysics` | External tool discovery and bridges for CERN ROOT, COMSOL batch, and 3D semiconductor MCA |
| `crates/df-analysis` | Run archive manager, analysis templates, and zip exporter |
| `crates/df-academic` | LaTeX report generator, VCD export, spectroscopy, live DAQ ingest, and bundle builder |
| `crates/df-orchestrator` | Stage planner, DAG runner, FEM multiphysics coupling, parameter sweeps, and cache manager |
| `crates/df-cli` | `df-studio` command-line interface |
| `crates/df-server` | Local HTTP API and web workbench server (`df-server`) |
| `python/detforge-py` | Optional PyO3 Python bindings (`detforge`) |
| `ui/` | Self-contained HTML/CSS/JS workbench interface (includes MIT-licensed CodeMirror) |
| `library/` & `examples/` | JSON component definitions and sample `.dfproj.json`, CAD, FEM, PCB, and field files |
| `runners/g4-runner/` | Optional Geant4 C++ application source and `CMakeLists.txt` |
| `docs/`, `analysis/`, `scripts/`, `tools/` | Getting-started guide, topic manuals, analysis templates, and calibration/environment scripts |

## Validation Status

Validation against published open detector data is in progress; results will be reported in an upcoming paper.

The current release should be treated as an early-stage workbench: LOD-0 transport uses fast analytical approximations, behavioral electronics models simplify full circuit parasitics, and several multiphysics and imaging/radiation modules are draft implementations undergoing external validation.

In CI (`.github/workflows/ci.yml`), `cargo test --workspace` runs all pure-Rust workspace tests on Ubuntu and skips tests that require a compiled Geant4 runner or excluded local datasets. To run Geant4 runner integration tests locally after building `runners/g4-runner`:

```bash
cargo test -p df-g4-bridge --features geant4-tests
```

## Roadmap

- Deeper coupled FEM multiphysics workflows (thermal-structural-electrostatic detector loops)
- Expanded front-end PCB component libraries and signal-integrity workflows
- Interactive 3D geometry, mesh, and field visualization improvements
- Additional ROOT analysis templates and spectroscopy calibration utilities

## Limitations

- LOD-0 transport is a fast approximation and does not replace full Geant4 particle tracking for complex geometries or secondary cascades.
- Geant4, CERN ROOT, ngspice, LTspice, and COMSOL are not bundled and must be installed and licensed separately by the user.
- Geant4 and ROOT bridges on Windows rely on WSL2 (`wsl.exe`).
- File formats, HTTP API endpoints, and internal crate APIs may evolve between releases.
- Detailed calibration/validation benchmark datasets and fit outputs are not included in the public release (see `scripts/fetch_and_calibrate.py`).

## Related Project

[PhysForge](https://github.com/BurhanKARADUMAN/physforge): browser-based (Rust/WebAssembly) lab tools by the same author: optical instrument reader, physics LaTeX linter, WebSerial DAQ, uncertainty budgets, signal-chain and tomography labs. [Live demo](https://burhankaraduman.github.io/physforge/)

## Development Notes

Parts of the codebase were developed with the assistance of AI coding tools; design, physics modelling decisions and validation are by the author.

## Citing

If you use DetForge Studio in academic work, please cite it using the metadata in [CITATION.cff](CITATION.cff):

> Karaduman, B. (2026). *DetForge Studio* (v1.0.3) [Computer software]. Zenodo. https://doi.org/10.5281/zenodo.25500920

That DOI is for v1.0.3. To cite the project across all versions, use https://doi.org/10.5281/zenodo.25344484, which always resolves to the latest release.

## License

AGPL-3.0-or-later. For commercial licensing, contact the author.

Full license text is provided in [LICENSE](LICENSE). Component data tables under `library/` are licensed under CC-BY-4.0 (see [DATA_LICENSE.md](DATA_LICENSE.md)), and third-party Rust crate licenses are listed in [THIRD_PARTY_LICENSES.md](THIRD_PARTY_LICENSES.md). External solvers such as Geant4 (Geant4 Software License) and CERN ROOT (LGPL-2.1) are not distributed with DetForge Studio and must be installed separately by the user.

## Author

**Burhan Karaduman** — B.Sc. Physics, Middle East Technical University (METU)

- GitHub: https://github.com/BurhanKARADUMAN
- LinkedIn: https://www.linkedin.com/in/burhan-karaduman-57b348362
