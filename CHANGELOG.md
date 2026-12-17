# Changelog

All notable changes to DetForge Studio will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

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
