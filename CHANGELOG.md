# Changelog

All notable changes to DetForge Studio will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

### Fixed
- **Coincidence & TOF, PET mode:** the engine reported the mode as `pet511` while the UI expected `pet-511`, so 511 keV PET runs were drawn and labelled as a muon telescope and showed a muon rate instead of CTR and NECR. The engine now writes `pet-511`, and the UI accepts both names.
- **Citation:** the README and `CITATION.cff` pointed to the v1.0.0 Zenodo record; they now use the v1.0.3 DOI and the all-versions DOI.
- **README images** refreshed from v1.0.3; the DOI badge loads again.

## [1.0.3] - 2026-12-21

### Added
- **PCB Design tab (`df-pcb`, experimental; `POST /api/pcb`, `ui/pcb.js`):** the built-in LYSO SiPM + fast TIA 2-layer carrier is placed, shown with its rat's-nest airwires, routed (A* or Lee grid router), checked by the DRC, and its trace/via parasitics are extracted and fed into a behavioural TIA pulse model; the pulse is compared with the ideal case and with the same placement routed on a 4-layer stackup, and the RS-274X Gerber + Excellon drill output is listed with a top-copper preview. A deliberately faulty board shows DRC markers and the violation list. A live counter follows the router (segments and copper length), clicking a net in the parasitics table (or a trace on the board) highlights only that net, and the `df-pcb` layout advice for the 2-layer and 4-layer cases is shown with its severity.
- **Optics ray-trace preview (`df-optics`):** the first 200 photon paths that the engine already returned are now drawn inside the crystal box, coloured by outcome (detected / absorbed / escaped / lost), with drag-to-rotate.
- **Compton camera mode in Imaging (`compton2d`, experimental):** synthetic two-plane camera (Klein–Nishina scattering, energy and position blur) imaging two Cs-137 point sources, with single-pass cone back-projection, list-mode LM-MLEM and the angular resolution measure (ARM) distribution.
- **Analytic planar field maps for CZT, CdTe and HPGe (`examples/fields/*_analytic.txt`):** closed-form uniform-field files (not COMSOL solves) so the semiconductor 3D MCA and the Shockley–Ramo tab can run every listed material without the mismatch override.
- **Gallery:** BGO + NNVT N2014 PMT + Cs-137 example.

### Fixed
- **Compton cone convention (`df-imaging`):** the cone axis now points from the absorber back through the scatter point (reversed scattered-photon direction), so the source lies at the Compton angle from the incident direction; the previous scatter→absorber axis placed reconstructed sources on the wrong side for physical events. Test events are now generated with physical kinematics.
- **Imaging grid size per mode:** switching to Muon 3D (max 40) or Compton (max 64) resets the size field instead of failing with an out-of-range error.
- **Field file / material matching:** choosing a material selects the matching field file; the default field file stays the Si PIN example.
- **PCB layout advice (`df-pcb`):** when no single layout rule fires but the summed pulse impact is above the negligible band, the advice now says so instead of calling the impact negligible; board SVG copper and vias carry `data-net`.
- **Optics finish comparison:** the table fits its panel (constant photon count moved to a note) and states that `lut_davis` uses a diffuse approximation until the Davis LUT ships.
- **Shockley–Ramo drift window & CZT field support (`df-field-bridge`, `df-server`):** added `CZT (300 K)` to the Field & Ramo tab and scaled the Ramo integration window adaptively to detector thickness and slow-carrier drift speed so thick CZT/CdTe/HPGe runs conserve charge without early truncation.
- **Gallery selector:** examples blocked by a missing library component are no longer listed as runnable entries (the guided assistant still explains them).

## [1.0.2] - 2026-12-19

### Added
- **Engine Maturity Indicators & Public UI Cleanup (`ui/`, `README.md`):**
  - Added subtle `experimental` badges (with tooltip *"Early-stage model; not validated against measurements."*) to experimental engine tabs (`COMSOL & Ramo`, `SPICE Chain`, `Engines · 3D MCA`, `FEM Physics`, `Optimization & UQ`, `Imaging`, `Radiation & Ageing`, `Neutron & PSD`, `Adv. Spectroscopy`) and an inline `experimental` note inside the 3D CAD Feature Tree panel while keeping the 3D viewport tab core.
  - Hidden the placeholder `Validation` (`bench`) tab in the public UI and updated the `README.md` Engines table and Visual Showcase gallery with explicit `core` / `experimental` maturity labels (core modules first).
- **Prebuilt Linux x86_64 Release Asset (`detforge-linux-x86_64.tar.gz`):**
  - Added unversioned Linux x86_64 release tarball (`df-server`, `df-studio`, UI, catalog, examples, and public docs; excluding internal validation/audit material) plus SHA-256 checksum for fast Codespaces and Linux startup.
- **Codespaces Landing Guide (`CODESPACES.md`):**
  - Added `CODESPACES.md` opened automatically on Codespace launch and a 3-step Codespaces quick-start section in `README.md`.

### Fixed
- **GitHub Codespaces Startup & Port-Forward `Origin` Handling (`.devcontainer/`, `df-server`):**
  - Switched `.devcontainer/devcontainer.json` from `postAttachCommand` to `postStartCommand` (`post-start.sh`, independent of Workspace Trust) running `df-server --port 7878` in the background (`nohup`), switched port `7878` to `onAutoForward: "openPreview"` (opens inside VS Code preview without popup blocking), and configured `post-create.sh` to download `releases/latest/download/detforge-linux-x86_64.tar.gz` with fallback to `cargo build --release -p df-server -p df-cli`.
  - Updated `df-server`'s `local_guard_with_extra` to accept loopback-rewritten `Host` headers paired with a trusted `DF_ALLOWED_HOSTS` `Origin` header on state-changing requests while preserving strict default loopback-only CSRF protection.
- **Browser Auto-Language Detection & Responsive Topbar (`ui/app.js`, `ui/styles.css`, `ui/index.html`):**
  - Default UI language now follows `navigator.language` (`tr*` → Turkish, otherwise English), persists user selection via `try/catch`-guarded `localStorage` (safe in embedded preview iframes), and refreshes dynamic labels (`Recent projects…`, engine status badges) live on language toggle.
  - Refactored `.topbar` and `.cat-ribbon` for 900–1280 px viewports so controls wrap cleanly into two balanced rows with zero horizontal overflow (`overflowX: false`).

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
