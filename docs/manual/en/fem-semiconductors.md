# 3D FEM & Pixelated CZT Semiconductors (`df-fem`, Experimental)

> **Maturity note:** Built-in P1 tetrahedral FEM (`df-fem`) is an experimental solver intended for rapid detector electrostatics, thermal, and structural studies.

## Supported Physics Stages

Projects containing a `"physics"` block run built-in 3D P1 tetrahedral FEM with IC(0)-preconditioned conjugate gradient (`Pcg`):
- **Electrostatics (`0_fem_electrostatics`):** Solves −∇·(ε₀ εᵣ ∇V) = ρ for the drift field `E = −∇V` and Laplace's equation for the Shockley–Ramo weighting potential `Φ_w` of the selected readout electrode.
- **Heat Conduction (`0_fem_heat`):** Steady-state or transient heat transfer with temperature, flux, and convection boundaries; optionally feeds the volume-averaged sensor temperature into `V_br(T)` and DCR.
- **Linear Elasticity (`0_fem_structural`):** Mechanical and thermal-strain displacement and von Mises stress.

## Pixelated Anode & Small-Pixel Effect

Structured box meshes (`mesh.kind = "box"`) accept an optional central readout pixel on the `z = 0` plane:

```json
"mesh": {
  "kind": "box",
  "size_mm": [10.0, 10.0, 5.0],
  "cells": [15, 15, 15],
  "pixel_anode_mm": [2.0, 2.0]
}
```

- Boundary faces on `z = 0` inside the central `2 × 2 mm` patch receive **tag `7`** (pixel readout anode).
- Surrounding `z = 0` faces remain **tag `5`** (guard/neighbor anode).
- The `z = 5 mm` cathode is **tag `6`**.

Open `examples/fem_czt_pixelated.dfproj.json` in the **FEM** tab and click **Run FEM only** to solve the 10 × 10 × 5 mm CZT detector (`V_cathode = −500 V`, `readout = 7`). Because `w / L = 2 / 5 = 0.4`, `Φ_w` stays below `0.25` at mid-depth and rises steeply near the anode pixel (Barrett/He Small-Pixel Effect), strongly suppressing hole-tailing sensitivity.

## One-Click Bridge to Shockley–Ramo & 3D Semiconductor MCA

After opening any electrostatic FEM project, click **Send Field to Ramo / 3D MCA** (`POST /api/fem-export-field`):
1. Solves the 3D FEM drift and weighting potentials.
2. Samples the mid-plane (`y = centre`) X–Z slice and computes conservative potential gradients `(Ex, Ez, Ewx, Ewz)` so `∫ E_w · dl = −ΔΦ_w` is preserved accurately across steep pixel gradients.
3. Saves the field under `library/user_fields/` and opens the **Field / Ramo** tab with the exported 3D FEM field and material (`czt`, `cdte`, `si`, `hpge`) pre-selected for Shockley–Ramo pulse and 3D Semiconductor MCA simulation.

## Planar vs Pixelated CZT (Small-Pixel Effect) Comparison

Click **Planar vs Pixelated CZT (Small-Pixel MCA)** (`POST /api/fem-compare-czt`) in the **FEM** tab to run a side-by-side 3D FEM + 3D Monte Carlo 662 keV Cs-137 simulation comparing an identical 10 × 10 × 5 mm CZT crystal (`−500 V`) with a planar anode vs a `2 × 2 mm` pixel anode:

- **Pixel-edge-aligned 3D mesh:** `box_mesh_with_pixel` aligns X and Y node planes onto the exact pixel edges `(Lx ± px)/2` and `(Ly ± py)/2` and assigns angle-weighted harmonic boundary values along the pixel/guard discontinuity. On the 10 × 10 × 5 mm, 2 × 2 mm geometry, mid-depth `Φ_w(5, 5, 2.5 mm)` converges to `0.0810` at `20³` cells (`0.82%` from the independent 3D Fourier reference `0.08037`).
- **3D NIST XCOM + Klein–Nishina transport:** Photons enter from the selected **Irradiation** side (**Cathode** by default, or **Anode** / **Side**), interact using NIST XCOM `μ_pe`, `μ_compton`, and `μ_rayleigh` tables for `Cd0.9Zn0.1Te` (`ρ = 5.760 g/cm³`, PDG 2024), undergo multi-step Klein–Nishina Compton and Molière–Thomas–Fermi Rayleigh scattering, and can escape the crystal (producing the Compton continuum).
- **3D Shockley–Ramo + lateral diffusion & charge sharing:** Each energy deposit drifts along the 3D FEM field with Hecht trapping (`τ_e`, `τ_h`) and Einstein lateral thermal diffusion (`σ = sqrt(2 (kT/q) μ_e t_drift)`), splitting charge smoothly between the central pixel and neighboring pixels.
- **Definitions & simulation uncertainty:** FWHM is measured by linearly interpolated half-maximum crossings on a fine `0.25–0.50 keV` internal histogram (independent of display bin width). Photopeak tail fraction is the percentage of photopeak-region events (above the Compton edge `+ 3σ`, excluding Compton continuum) with `E < E_peak − 1.5·FWHM`. All reported metrics include split-batch statistical uncertainty (`± 1σ`). For 10 × 10 × 5 mm CZT (`−500 V`, 662 keV, cathode irradiation, `20³` aligned mesh), simulation yields pixelated single-pixel full-energy mean CCE `82.8 ± 0.6%` (vs `51.8 ± 0.9%` planar), peak `594.8 ± 0.2 keV`, FWHM `4.94 ± 0.25 keV` (`0.83%`), photopeak tail `53.3 ± 3.5%` (vs `89.7 ± 5.0%` planar), and multi-pixel charge-sharing `38.0%`.
