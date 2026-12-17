# Changelog

All notable changes to DetForge Studio will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [1.0.1] - 2026-12-18

### Added
- **GitHub Codespaces & Host Guard (`.devcontainer/devcontainer.json`, `df-server`):**
  - Added `.devcontainer/devcontainer.json` (Rust 1-bookworm image, 4 CPUs, auto-forwarded port `7878`) and an `Open in GitHub Codespaces` badge in `README.md`.
  - Added `DF_ALLOWED_HOSTS` environment variable with wildcard hostname matching (e.g. `*.app.github.dev`) and same-host `Origin`/CSRF validation while preserving strict loopback-only defaults (`127.0.0.1` / `localhost`).
- **Wide-Dynamic-Range SiPM Library Entry (`library/sensors/hamamatsu_s14160_3015ps`):**
  - Added datasheet-verified 15 µm-pitch `Hamamatsu S14160-3015PS` (`39,984` microcells, `V_br = 38 V`, `V_op = V_br + 4 V`, `gain = 3.6×10⁵`, `C_t = 530 pF`, `DCR = 700 kcps @ 25 °C`).
- **Demo Media & Cross-Linking (`README.md`, `docs/img/demo.gif`):**
  - Added English walkthrough demo video (`detforge-demo.mp4` on GitHub Release `v1.0.1`), 10 s README `demo.gif`, and a Related Project link to PhysForge.

### Fixed
- **Physics Diagnostics — Threshold-Aware DCR & Sensor Reference Fixes (`df-orchestrator`):**
  - Fixed datasheet SiPM DCR temperature scaling to honor each sensor's `reference_temperature_k` (`298.15 K`) instead of hardcoding `293.15 K`, and added PMT `dark_count_rate_hz` lookup so PMTs no longer fall back to `100 kcps`.
  - Made the `pileup_deadtime` dark-count check trigger-threshold-aware: dead-time/pile-up probability uses above-threshold dark trigger rate `R_trig = DCR · P(≥ N_th p.e.)` under geometric crosstalk cascade `P_ct^(N_th − 1)` (`N_th = V_th / V_1pe`), while baseline dark-count pedestal `μ_dark = DCR · τ_shaping` and energy-resolution contribution `√μ_dark / N_pe` are reported separately in `DcrBaselineImpact` (falling back conservatively to raw DCR with an explicit `"trigger threshold unknown — conservative estimate"` note when threshold is absent).
- **Default LYSO Example Saturation Fix (`examples/lyso_sipm_tia.dfproj.json`):**
  - Switched the default 511 keV `LYSO:Ce` example from the 50 µm-pitch `S14160-3050HS` (3,531 cells, which suffered 62.4% microcell saturation / 36.2% charge deficit) to the 15 µm-pitch `S14160-3015PS` (39,984 cells) at room temperature (`298.15 K`, `V_bias = 42.0 V`, `R_f = 330 Ω`), passing all 6 physics checks cleanly (`6/6 OK`).
- **English UI Translations (`ui/`, `df-server`):**
  - Completed EN translations across the status bar (`#advisoryBar` live switch), all 5 built-in analysis templates (titles, descriptions, and 13 settings), Supported File Types card, geometry/shield/hardware/About labels, and `radiation_api.rs`, with expanded `ui_i18n` regression tests enforcing zero Turkish characters in EN mode.

## [1.0.0] - 2026-12-17

Initial public open-source release under `AGPL-3.0-or-later`.

### Added
- **Core Transport, Scintillation & Spectroscopy (`df-core`, `df-schema`, `df-catalog`, `df-engine-lod0`, `df-spectro`, `df-neutron`, `df-radiation`):**
  - Project manifest schema (`.dfproj.json`), component catalog (scintillators, SiPM/PMT sensors, readout circuits), shielding, dead-time/pile-up, and LOD-0 radiation transport with MCA pulse-height analysis.
  - Gamma-ray nuclide identification, ANSI N42.42 import, peak search, neutron pulse-shape discrimination (PSD), and SiPM/scintillator radiation damage and aging models.
- **Optical Transport, FEM Multiphysics & CAD (`df-optics`, `df-fem`, `df-field-bridge`, `df-cad`, `df-cad-bridge`, `df-g4-bridge`, `df-multiphysics`):**
  - Ray-traced LOD-1.5 optical photon transport with surface reflection models.
  - 3D P1 tetrahedral finite-element solver for electrostatics, heat conduction, and linear elasticity, coupled with Shockley-Ramo semiconductor pulse simulation and COMSOL field grid import.
  - Parametric 3D CAD feature tree, assemblies, ASCII/binary STL parsing, and GDML tessellated export.
  - Bridges to optional user-installed Geant4 (`runners/g4-runner`), CERN ROOT, and COMSOL batch solvers.
- **Readout Electronics, DAQ & Front-End PCB (`df-spice-bridge`, `df-spice-chain`, `df-daq`, `df-pcb`):**
  - Behavioral pulse shaping, SPICE subcircuit import, PWL export, ngspice/LTspice co-simulation, and multi-stage analog readout chain simulation.
  - Digital acquisition chain: ADC digitizer, FPGA-style DSP pulse shaping, TDC, and M-of-N/veto trigger logic.
  - Front-end PCB engine: schematic/netlist conversion, KiCad `.kicad_mod` footprint import/export, placement, A* 2-layer routing, DRC, parasitic extraction, and Gerber/Excellon/SVG export.
- **Coincidence, Imaging, Optimization & Analysis (`df-coinc-engine`, `df-imaging`, `df-opt`, `df-calib`, `df-analysis`, `df-academic`, `df-orchestrator`):**
  - Two-channel coincidence, TOF-PET timing (leading-edge/CFD), cosmic-ray muon scattering & PoCA tomography, PET OSEM, and Compton camera LM-MLEM reconstruction.
  - Bayesian/LHS/Pareto design optimization, Monte Carlo & Sobol uncertainty quantification, parametric calibration curve fitting, run archival, LaTeX/VCD/bundle exports, and DAG stage caching.
- **CLI, Local Web Workbench & Python Bindings (`df-cli`, `df-server`, `ui/`, `python/detforge-py`):**
  - `df-studio` CLI, local HTTP workbench (`df-server` / `df-studio serve`) with self-contained UI, and optional PyO3 Python bindings (`detforge`).
