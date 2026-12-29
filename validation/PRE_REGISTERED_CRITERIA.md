# Pre-Registered Validation Criteria (Locked Before Execution)

This file records the exact acceptance criteria, model parameters, and reference sources
**before** running the validation benchmarks on branch `fix/validation-2026-12`. Any parameter
changed after observing a benchmark outcome must be explicitly labeled **post-hoc**, and the
original pre-registered outcome must remain reported alongside it.

## Stage 2 — NIST XCOM Semiconductor Photon Attenuation
- **Materials & authoritative densities:**
  - `si`: 2.3290 g/cm³ (PDG 2024)
  - `hpge` (Ge): 5.3230 g/cm³ (PDG 2024)
  - `gaas` (GaAs): 5.3176 g/cm³ (NIST / CRC)
  - `cdte` (CdTe): 5.850 g/cm³ (NISTIR 5632 / PDG 2024)
  - `czt` (`Cd0.9Zn0.1Te`, PDG 2024 mass fractions Zn 0.033879, Cd 0.421528, Te 0.544593): 5.760 g/cm³ (PDG 2024)
- **Test energies (independent NIST XCOM exact evaluations, excluded from standard grid):**
  `59.5, 122.0, 356.0, 511.0, 661.7, 1332.0 keV`.
- **Pass criteria:**
  1. Relative error `|interp - exact| / exact < 2.0%` for `mu_total`, `mu_pe`, and `mu_compton` at all 6 energies across all 5 materials.
  2. K-edge interpolation check: evaluating just below and just above Cd (26.71 keV), Te (31.81 keV), and Ge (11.10 keV) K-edges stays strictly on the lower and upper branches respectively (never interpolating across the jump).

## Stage 3 — 3D Pixelated CZT Transport, FEM Weighting Potential & Measurement Comparison
- **Analytical guard test (independent 2D/3D Fourier series):**
  - Geometry: 10 × 10 × 5 mm³ CZT, 2 × 2 mm² central pixel anode on `z = 0`, guard anode on `z = 0`, planar cathode on `z = 5 mm`.
  - Exact Fourier reference at mid-depth `(5, 5, 2.5) mm`: `Phi_w(L/2) = 0.0807`.
  - Pass criterion: pixel-aligned FEM convergence reaches `|Phi_w_FEM - 0.0807| <= 0.006` (≤ 7.5% relative error on finest mesh) and monotonic convergence across 3 aligned mesh densities (10×10×10, 15×15×15, 20×20×20 cells).
- **Primary measurement target (Lucchetta et al., arXiv:2204.00475):**
  - Detector: Redlen CdZnTe, 20 × 20 × 15 mm³, 8×8 pixels, 2.25 mm pixel pad, 2.45 mm pitch, cathode bias −2500 V, cathode-side 661.657 keV irradiation.
  - Literature transport parameters fixed a priori (no fitting to target): `mu_e = 1000 cm²/Vs`, `tau_e = 3.0..10.0 us` (sensitivity scan `[3, 5, 10] us`), `mu_h = 50 cm²/Vs`, `tau_h = 0.5..1.0 us` (`[0.5, 1.0] us`), `W = 4.64 eV`, `Fano = 0.14`, `ENC = 200..400 e-` (`[200, 350] e-`), lateral thermal diffusion `sigma_diff = sqrt(2 D t)`.
  - Pass criterion: depth-corrected interior-pixel 662 keV photopeak FWHM in simulation is comparable to the published Redlen benchmark (`FWHM <= 3.0%` after depth correction; uncorrected vs depth-corrected FWHM both reported with statistical ± mesh uncertainty).
- **Secondary measurement target (arXiv:0811.3201):**
  - Compare cathode-side 662 keV photopeak resolution/tailing trend across pixel-size-to-thickness ratios `w/L` against published data.
- **Raw spectrum target (JRC Pu/CdZnTe, DOI 10.2905/JRC.VB9VP18, CC BY 4.0):**
  - Peak centroid accuracy (within calibration tolerance) and peak shape (asymmetric Hypermet/EMG vs Gaussian) on real downloaded CdZnTe gamma spectra.

## Stage 4 — Optical Surface Model & Geant4 RealSurface 2.2 DAVIS LUT
- **Conservation law:** `detected + absorbed + escaped + lost == emitted` exactly.
- **Step-limit lost photon check:** Under default Teflon 6×6×40 mm LYSO setup (`2000` photons), diagnose cause of `lost` photons (PDE rejection vs `max_steps` truncation) and ensure `max_steps` truncation loss is `< 1.0%` (reporting PDE non-detection separately from step-limit loss).
- **Geant4 LUTDAVIS code-to-code comparison:**
  - Same 3 × 3 × 20 mm³ LSO/LYSO crystal geometry, polished-ESR and rough-Teflon RealSurface 2.2 LUTs; compare DetForge LCE vs local WSL Geant4 11.2.2 (`LUTDAVIS`) LCE.
  - Pass criterion: `|LCE_DetForge - LCE_G4| / LCE_G4 <= 10.0%` (with exact statistical uncertainty reported; note literature GATE/standalone spread is ~2% code-to-code and ~9% vs experiment).

## Stage 5 — Neutron PSD, Real ORTEC `.chn`, and Real KiCad CLI DRC
- **Neutron PSD (Zenodo 6611419 & 7754573 / arXiv:2305.18242):**
  - Inspect license & schema first. Compute PSD `FoM = |mu_n - mu_g| / (FWHM_n + FWHM_g)` using exact published gate widths and energy cut; report bootstrap 95% CI (1000 resamples).
  - Pass criterion: `|FoM_DetForge - FoM_published| / FoM_published <= 10.0%` when exact raw pulses and gate definitions match.
- **Real ORTEC `.chn` test:** Parse at least one openly licensed real `.chn` file with zero errors and verify live time, channel count, and photopeak identification.
- **Real KiCad CLI DRC (`kicad-cli pcb drc`):**
  - Run installed KiCad `kicad-cli pcb drc --format json` on DetForge's exported 2-layer and 4-layer `.kicad_pcb` files.
  - Pass criterion: file opens and parses in KiCad CLI with exit code 0 (zero parser errors) and report exact KiCad DRC error/warning counts honestly.

## Stage 6 — 26-Benchmark Verification Suite (`validation/run_all.py`)
- Re-run all 26 benchmarks against current code; preserve `c_sipm_noise_open_data` FAIL status honestly and label `d_cs137_resolution` LCE=0.30 adjustment explicitly as **post-hoc**.
