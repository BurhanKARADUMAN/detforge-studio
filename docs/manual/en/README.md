# DetForge Studio — English User Manual

Welcome to the English user manual for **DetForge Studio**, an open-source workbench for simulating particle detectors together with their readout electronics.

- Turkish reference manuals remain available in [`docs/manual/`](../README.md).
- Validation against published open detector data is in progress; results will be reported in an upcoming paper.

## Guides

| Guide | Topics Covered |
| --- | --- |
| [First Ten Minutes](first-ten-minutes.md) | End-to-end new-user walkthrough verified by server tests: open & validate an example project, compute & archive a study, upload the explicitly synthetic example measurement (`synthetic_cs137.csv`), compare, read the uncertainty budget, export JSON/HTML/Markdown/PNG/ZIP reports, and fix five common mistakes |
| [Getting Started & Component Library](getting-started.md) | Building, launching `df-server` / `df-studio`, NIST XCOM scintillator library (`LYSO:Ce`, `BGO`, `NaI(Tl)`, `LaBr3:Ce`, `CsI(Tl)`, `GAGG:Ce`, `EJ-200`, `EJ-309`), SiPM/PMT sensors, TIA & CSA+CR-RC SPICE circuits, and 6-point Physics Check |
| [Optical Photon Transport (LOD-1.5)](optics.md) | Ray-traced crystal optical transport, Fresnel/TIR, UNIFIED ground microfacets, PTFE/ESR wraps, analytic angular LUTs, optional Geant4 RealSurface 2.2 DAVIS LUTs (LSO/LYSO), multi-SiPM light-sharing & Anger Logic, and first-photon timing |
| [Interactive Front-End PCB Design](pcb.md) | 2-layer vs 4-layer FR-4 stackup, direct SVG drag-and-drop placement, A*/Lee routing, DRC, parasitic RLC extraction, TIA CFD timing impact, RS-274X Gerber ZIP, and KiCad 7/8 `.kicad_pcb` export |
| [PCB Editor](pcb-editor.md) | From an empty board to fabrication files: component search, schematic and nets, ratsnest, two-layer routing with vias, GND pour, DRC/ERC and repair, Gerber / Excellon / CPL / BOM / KiCad export and KiCad import |
| [Board Simulation](pcb-simulation.md) | DC supply voltage drop, steady-state thermal solver with nonlinear radiation and DC–thermal coupling, power tree, SiPM gain/PDE/CTR impact, re-solve-verified advice, pre-registered independent Python verification tolerances, assumptions, and limits |
| [3D FEM & Pixelated CZT Semiconductors](fem-semiconductors.md) | Built-in 3D P1 tetrahedral FEM (electrostatics, heat, elasticity), pixelated anode (`pixel_anode_mm`) Small-Pixel Effect, one-click export to Ramo/MCA, and side-by-side Planar vs Pixelated CZT comparison |
| [Real Lab-Data Uploads (PSD, Spectroscopy & Imaging)](data-uploads.md) | Digitizer waveforms (`.csv`) with live PSD gate tuning, ORTEC `.chn`/`.spe` & Amptek `.mca` spectra with multi-peak auto-calibration & ANSI N42.42, and sinogram / Compton / Muon `.csv` + CERN ROOT `.root` imaging bridge |
| [Compare My Measurement](compare-measurement.md) | Step-by-step measurement-vs-simulation comparison (`.csv`, `.mca`, `.json`, `.n42`/`.xml`, `.chn`, waveform CSV), conservative rebinning, normalization & $\chi^2/\mathrm{ndf}$ / KS formulas, calibration/validation SHA-256 leakage audit, JSON & XSS-safe HTML reports, limits, and when not to trust results |
| [Optimization & UQ](optimization-uq.md) | `POST /api/opt` Bayesian optimization (LHS + GP), `MC UQ (Sobol · Saltelli/Jansen)` (`sobol_first` / `sobol_total`, `sobol_estimator: "saltelli_jansen"`, deprecated `mean_fix_ratio`, `warnings`), ZDT1 Pareto front, analytic Ishigami reference, and known limits |
| [Uncertainty Budget](uncertainty-budget.md) | Statistical + Sobol-ranked input-parameter uncertainty budgets for Energy FWHM, LCE, CTR, Detection Efficiency, and linear models, provenance labels (`datasheet`/`user`/`assumption`), formulas, limits, and when not to trust results |
| [Python SDK & Batch Automation](python-sdk.md) | Native PyO3 `detforge` Python package (`python/detforge-py`), multi-platform PyPI wheel CI, `df-studio batch` matrix sweeps, and HTTP API automation |
