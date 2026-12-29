# Pre-Registered Validation Criteria — Round 2 (`PRE_REGISTERED_CRITERIA_R2.md`)

This file locks acceptance criteria, model definitions, and reference sources **before**
running Round 2 experiments on branch `fix/known-fails-r2`. Existing criteria in
`validation/PRE_REGISTERED_CRITERIA.md` and historical first results are never modified.
Any parameter or threshold changed after seeing a result is labeled **post-hoc**.
Any evaluation on data whose result was already inspected is labeled **sonuç biliniyordu**.

---

## B1 — Broad-Beam Shielding Build-Up (`h_buildup_2x2_ablation`, `h_nyo_definition`, `h_ans643_comparison`)

### Primary-Source Definition Audit (Locked Before Runs)
- **NYO-3075** (H. Goldstein & J. E. Wilkins Jr., *Calculations of the Penetration of Gamma Rays*, US AEC, June 30, 1954; `OSTI 4394676`, `doi:10.2172/4394676`, PDF SHA-256 `2bd3ee723386d9de90e256f12f1680b73918c83f370c1425f07d2a6e964410fa`):
  - **Included interactions (Ch. 2, §2.1, p. 7, Table 2.1):** free-electron Klein–Nishina Compton scattering, photoelectric effect, pair production ONLY.
  - **Coherent (Rayleigh) scattering (p. 8):** explicitly **excluded from BOTH total attenuation `μ` (hence `mfp = μ₀ r`) AND scattering kernel**.
  - **Fluorescence radiation (pp. 8–9, 68–69):** explicitly **excluded**.
  - **Bremsstrahlung & annihilation radiation (pp. 9, 69):** explicitly **excluded**.
  - **Tabulated buildup type (`nyo3075_buildup_tables.csv`, Ch. 7, Tables 7.112/7.115/7.118/7.124/7.126, pp. 135–140):** point-isotropic **dose/exposure buildup factor `B_r`** (air-kerma-weighted fluence; distinct from `B_E` energy flux and `B_a` energy absorption).
  - **Stated uncertainty (p. 69):** `±5%` average, up to `±10%` individual values.
- **ORNL/RSIC-49 / ANS-6.4.3** (D. K. Trubey, *New Gamma-Ray Buildup Factor Data for Point Kernel Calculations: ANS-6.4.3 Standard Reference Data*, Aug. 1988; `OSTI 7032799`, Public Domain, PDF SHA-256 `96e102faee3b40c93f78b0ca9d190c6b10bf602b9f6a8cde01cfff8d9df68aa8`):
  - Table 3 Exposure Buildup Factors (`Water`, `Al`, `Fe` via NBS moments; `W`, `Pb` via PALLAS) **exclude coherent scattering from `μ` (`μ_without_coherent`)** (pp. 4–5, 8–9). PALLAS (`W`, `Pb`) includes bremsstrahlung and fluorescence; NBS (`Water`, `Al`, `Fe`) excludes secondary sources.
  - Coherent-incoherent correction factors (Table 1, p. 5, Hirayama & Trubey EGS4) are published only for `40–200 keV`. No open-access, non-paywalled table with coherent scattering included at `0.5–2.0 MeV` was available.

### Experiment 1: `h_buildup_2x2_ablation` (Controlled 2×2 Factorial)
- **Target points:** `Pb` and `W`, `0.5 MeV`, depths `1, 2, 4, 7 mfp` (focus `4` and `7 mfp`), Geant4 11.2.2 `G4EmLivermorePhysics`, `sphere_events = 1_000_000`, `seed = 20261223`.
- **Factors:**
  1. `rayleigh` ∈ `{0, 1}`: when `0`, `Rayl` process removed from `gamma`, `μ_g4` sums `phot+compt+conv` only, and sphere radii use NIST XCOM `μ_without_coherent`. When `1`, `Rayl` active, `μ_g4` includes `Rayl`, and radii use NIST XCOM `μ_with_coherent`.
  2. `fluo` ∈ `{0, 1}`: `G4EmParameters::Instance()->SetFluo(fluo != 0)`.
- **Decision rule (locked before execution):** Report exact main effect of Rayleigh, main effect of fluorescence, and interaction on `B` at each `(material, depth)`. Hypothesis ("definition mismatch drives the `h2` excess") is confirmed if and only if disabling the excluded processes (`rayleigh=0, fluo=0`) reduces the `Pb`/`W` `0.5 MeV` `4 & 7 mfp` relative deviation vs NYO-3075 to `≤ 15%`.

### Experiment 2: `h_nyo_definition` (15-Combination Matched-Definition Validation)
- **Run condition:** Executed if Experiment 1 confirms the definition mismatch.
- **Configuration:** All 15 combinations (`Water, Al, Fe, W, Pb` × `0.5, 1.0, 2.0 MeV`), `depths = 1, 2, 4, 7 mfp` (60 points), Geant4 11.2.2 `G4EmLivermorePhysics`, `rayleigh=0, fluo=0`, NIST XCOM `μ_without_coherent`, `slab_events = 300_000`, `sphere_events = 1_000_000`, `seed = 20261223`.
- **Pass criteria (unchanged from `h_shielding_build_up`):**
  - `h1`: `|ln T_g4 + d| / d <= 0.02` for all 15 × 4 = 60 slab points (with `μ_without_coherent`).
  - `h2`: `|B_g4 / B_nyo3075 - 1| <= 0.15` for all 60 sphere points.
  - `h3`: `B >= 1 - 3σ` and `B(d_{i+1}) >= B(d_i) - 3σ`.
- **Preservation rule:** Original `h_shielding_build_up` remains **FAIL** in all reports; `h_nyo_definition` is reported as a separate benchmark ID (labeled *sonuç biliniyordu* for the NYO-3075 target).

### Experiment 3: `h_ans643_comparison` (ORNL/RSIC-49 / ANS-6.4.3 Reference Comparison)
- **Reference:** `validation/benchmarks/h_shielding_build_up/ans643_ornl_rsic49_tables.csv` (60 points from ORNL/RSIC-49 Table 3, Public Domain).
- **Pass criterion:** `|B_g4 / B_ans643 - 1| <= 0.15` across all 60 points using `rayleigh=0` (`μ_without_coherent`), `fluo=0` for `Water/Al/Fe` (NBS moments) and `fluo=1` for `W/Pb` (PALLAS with fluorescence+bremsstrahlung). Reported honestly regardless of pass/fail.

---

## B2 — Computed Optical Light Collection Efficiency (`d2_predicted_lce`, `d3_unseen_lyso_cs137_fwhm`)

### Experiment 1: `d2_predicted_lce` (BGO 5×5×5 mm³ + NNVT N2014 PMT, Cs-137 661.657 keV — **sonuç biliniyordu**)
- **Documented setup (`Zenodo 23512976`, `N2014_PMT_Dataset/README.md` §1 & §3.7, CC-BY-4.0):**
  - `5 × 5 × 5 mm³` BGO (`n = 2.15`, `LY = 9000 ph/MeV` [Luxium datasheet range `8000–10000`], `τ = 300 ns`, `λ_peak = 480 nm`, `σ_int = 0.017`), Teflon wrapped, silicone grease coupled to `NNVT N2014` PMT (`21 mm` bialkali cathode, `HV = 950 V`, `QE` table, `gain_spread_sigma = 0.341`), `CAEN DT5751` (`50 Ω`, `300 MHz`), `20 ± 5 °C`.
- **Undocumented setup variables (listed as `bilinmiyor`, swept without cherry-picking):**
  1. Crystal surface polish (all-polished vs. ground/microfacet `σ_α ∈ {0.10, 0.20, 0.30}` rad).
  2. Teflon diffuse reflectivity (`R_teflon ∈ {0.92, 0.95, 0.98}`) and crystal-wrap air gap vs. optical contact.
  3. Silicone grease index (`n_grease ∈ {1.465, 1.50}`) and air-gap sensitivity (`n = 1.0`).
  4. Bulk absorption length (`L_abs ∈ {150, 300, 400} mm`).
  5. Sample light yield within datasheet band (`8000–10000 ph/MeV`).
- **Forbidden:** Do **not** apply LSO/LYSO DAVIS tables (`RealSurface2.2`) to BGO.
- **Method:** Compute geometric LCE (`PDE = 1.0`) across the documented-setup Teflon+grease sweep with BOTH `df-optics` LOD-1.5 and Geant4 11.2.2 optical (`G4OpBoundaryProcess`, UNIFIED model), then propagate the full `[LCE_min, LCE_max]` range (and datasheet LY band) through `df-studio` to obtain a **prediction interval** `[FWHM_min, FWHM_max]`. Never select the single surface option closest to `15.3%` as a point prediction.
- **Criterion:** Report the full prediction interval and whether the measured `15.3 ± 0.1%` lies inside `[FWHM_min, FWHM_max]`; if not, quantify the exact residual gap honestly. Original `d_cs137_resolution` remains `FAIL (blind LCE=0.65) / PASS (post-hoc LCE=0.30)`.

### Experiment 2: `d3_unseen_lyso_cs137_fwhm` (True Blind Unseen Test — `PMC7663502`, `doi:10.3390/s20216092`, CC-BY-4.0)
- **Blindness guarantee:** Locked **before** reading Section 3 (Results) of `PMC7663502`. Only Section 2 (Materials & Methods) was inspected.
- **Documented setup (Section 2):**
  - Crystal: Hilger `LYSO(Ce)`, `3 × 3 × 15 mm³`, `n = 1.81 @ 420 nm`, `ρ = 7.1 g/cm³`, covered on 5 sides with affixed reflector; library `scint.lyso_ce` (`LY = 32000 ph/MeV`, `τ = 40 ns`, `σ_int = 0.032`).
  - Coupling: room-temperature silicone optical grease (`BC-630 / OG0010 / Bluesil V-788`, `n = 1.463–1.465`, and `SmartGel OC431A-LVP`, `n = 1.4988`).
  - Sensor: `Hamamatsu S13360-6050CS` (`6 × 6 mm²` active, `50 µm` pitch → `3600` illuminated cells under `3×3 mm²`, `PDE_peak = 0.40`, `P_ct = 0.03`, `V_op = V_br + 3 V`, datasheet).
  - Source: `Cs-137` (`661.657 keV`), room temperature, `CAEN SP5600 + DT5730`.
- **Undocumented setup variables (swept without cherry-picking):** Reflector type (`ESR(0.98)`, `Teflon(0.95)`, `Teflon(0.98)`, and `RealSurface2.2` `PolishedESR` & `RoughTeflon` — valid here because the crystal IS LYSO), `L_abs ∈ {200, 400} mm`.
- **Pass criterion (locked before viewing Results):** Room-temperature baseline Cs-137 FWHM reported in `PMC7663502` Section 3 falls within `[FWHM_min − 1.5 pp, FWHM_max + 1.5 pp]` of the computed `df-optics` + `df-studio` prediction interval (reported honestly regardless of pass/fail).

---

## B3 — SiPM Dark Count Rate (`c_sipm_noise_open_data`, `c2_sipm_dcr_independent`)

- **Preservation rule:** Original `c_sipm_noise_open_data` (`Zenodo 10639136`, `χ²/ndf = 18.54` & `698.91` vs `≤ 3.0`) remains **`FAIL`**.
- **Source uncertainty audit:** Inspected `Zenodo 10639136` metadata (`related_identifiers: None`) and `darkCountVsTemperature.xlsx` (all sheets); no temperature accuracy, dwell time, or bias uncertainty is reported, so no synthetic uncertainty is invented.
- **`c2_sipm_dcr_independent`:** Searched Zenodo, Hamburg ZFDM, Figshare, CERN Open Data, and Harvard Dataverse for an independent open-licensed SiPM `DCR(T, V_ov)` dataset with repeat measurements or full error budget (keeping `uhh_sipm_systematic` `10.25592/uhhfdm.18576` untouched as holdout). Result: **`AÇIK VERİ BULUNAMADI`** (`NOT_EVALUATED`, see `validation/benchmarks/c_sipm_noise_open_data/b3_audit_summary.json`).

---

## B4 — CZT Pixelated Resolution Physics & `Phi_w` Graded Mesh (`b4_czt_physics_and_mesh`)

### Experiment 1: `b4a_phi_w_graded_mesh` (Eliminating `Phi_w` Mesh Oscillation)
- **Geometry:** `10 × 10 × 5 mm³` CZT box, `2 × 2 mm²` central readout pixel on `z = 0`, evaluated at midpoint `r = (5, 5, 2.5) mm`.
- **Exact reference:** Independent 3D Fourier series `Phi_w_exact = 0.080373` (`crates/df-fem/src/electrostatics.rs`).
- **Method:** Replace piecewise-uniform `pixel_aligned_axis` with a smooth symmetric pixel-edge-graded (`sinh`) coordinate map (`h_in == h_out` identically across every pixel edge to eliminate `O(h_side - h_pix)` boundary-area bias, plus mild `z`-grading toward `z = 0`).
- **Pass criteria (locked before running):**
  1. Across `N ∈ {8, 12, 16, 20}` (`4` meshes), relative error `|Phi_w(N) - Phi_w_exact| / Phi_w_exact` decreases monotonically without even/odd oscillation.
  2. API default `cells = 12` achieves relative error **`< 2.0%`** (down from `-5.2%` / `0.0762`).
  3. Richardson extrapolation across `N ∈ {8, 12, 16, 20}` agrees with Fourier `0.080373` within **`< 0.5%`**.

### Experiment 2: `b4b_czt_unified_physics_ablation` (Li 2008 + Lucchetta 2022 Unified Model)
- **Primary sources:**
  - Li et al. 2008 (`arXiv:0811.3201`, SHA-256 `dacd2a6c...`): `w = 4.64 eV` (§I), bare NCI-ASIC noise `1.3 keV FWHM` (`ENC_0 = 119 e-`), mounted `1.5 keV` at `-1500 V` with `I_leak = 0.35 nA/pixel` (`0.50 nA/pixel` at `-2500 V`, §II.A–B, Fig. 3b), `τ_s = 1.0 µs` (§III.B), `200 µm` unsteered inter-pixel gap (`2.3 mm` pad / `2.5 mm` pitch; `1.6 mm` / `1.8 mm`), Table 1 measured `662 keV` DOI-corrected FWHM (`0.5 cm Orbotech 1.53% ave [1.28% best]`, `0.5 cm 1.8 mm eVProd 1.08%`, `0.75 cm Orbotech 0.92% ave [0.73% best]`, `1.0 cm eVProd 0.79% ave [0.61% best]`), and Fig. 6 pixel-to-pixel `μ_e τ_e` RMS (`31.8%`, `14.4%`, `21.0%`).
  - Lucchetta et al. 2022 (`arXiv:2204.00475`, SHA-256 `f135ef76...`): Redlen `20 × 20 × 15 mm³`, `8 × 8` pixels (`2.25 mm` pad, `2.45 mm` pitch, `0.20 mm` gap), `-2500 V`, VATA450.3 `τ_s = 4.0 µs` (Table 1), measured pedestal `15.4 keV FWHM` (`ENC = 1409.5 e-`), cathode discrete A250F+DRS4 giving `FWHM_z = 1.8 mm` (§5), measured interior DOI FWHM `≤ 3.0%` at `662 keV`.
  - Independent formulas: parallel leakage shot noise `ENC_leak = sqrt(F_i · I_leak · τ_s / q_e)` (`F_i = 0.924`, Spieler *Semiconductor Detector Systems* 2005 Eq. 3.39 / Knoll Ch. 17); CR-RC^4 ballistic deficit via exact shaper convolution of the 3D Ramo current pulse (Goulding & Landis 1988, *IEEE TNS* 35(1):119); unsteered inter-pixel gap dead-zone loss (`gap = pitch - pad`, Bolotnikov et al. 1999 *IEEE TNS* 46(3):187).
- **Ablation order (each term's incremental contribution reported in keV):**
  1. Ideal baseline (Fano + bare ASIC ENC + 3D Ramo/Hecht + diffusion)
  2. `+ leakage_current_nA` (pixel shot noise)
  3. `+ cathode_channel_noise` (planar cathode leakage + preamp noise propagated through DOI `C/A` ratio)
  4. `+ shaping_time_us` (CR-RC^4 ballistic deficit on pixel & cathode pulses)
  5. `+ inter_pixel_gap_loss` (unsteered `pitch - pad` gap charge loss)
  6. Intra-pixel trapping / Te-inclusion inhomogeneity: **NOT added** (no independent measurement in Li 2008 or Lucchetta 2022) — documented as **`"olası, nicelenmedi"`**.
- **Decision rule (locked before running):** Evaluate the **single unchanged model** on both Li 2008 (4 geometries) and Lucchetta 2022 (`≤ 3.0%` DOI FWHM). Report exact keV contributions and absolute comparisons; if Li 2008 simulation remains below measured array averages, classify honestly as **`"alt sınır (ideal kristal)"`** without fitting parameters.

---

## C — Expanded Real-Measurement Validation (`c_new1_hades_hpge_th228`, `c_new2_nai_sipm_sealed_sources`, `c_new3_sipm_crosstalk_saturation`)

All three Part C benchmarks compare DetForge engines against **real laboratory measurements** with verified open licenses (`CC-BY-4.0`) and documented setups. Criteria are locked below **before** reading result CSVs/tables or executing the models.

### C1: `c_new1_hades_hpge_th228` — Real Underground HPGe Th-228 Spectrum & Relative FEP Efficiency
- **Dataset:** Germanium energy spectra from a Th-228 source measurement at HADES (`Zenodo 22799602`, `doi:10.5281/zenodo.22799602`, `CC-BY-4.0`).
- **Setup (from `README.md`):** GERDA Phase II BEGe HPGe (`B00000B`, cylindrical Ø `75 mm × H 30 mm` Ge, `ρ = 5.323 g/cm³`, Agostini et al. EPJC 75:39, 2015), Th-228 point source on axis `41 mm` above detector end plate, `61,200 s` live time (`hades-th228-source-run.csv`) + `190,800 s` background (`hades-background-run.csv`), 475 energy bins.
- **Pre-registered criteria (locked before reading CSV data):**
  1. `df-spectro` peak detection on background-subtracted HADES spectrum detects the 6 primary Th-228 chain lines (`238.63, 583.19, 727.33, 860.56, 1620.50, 2614.51 keV`) within `±6.0 keV` (bin-width limited).
  2. `df-engine-lod0` simulated HPGe relative full-energy peak efficiency `ε_FEP(E) / ε_FEP(583.2)` across `583.2, 727.3, 860.6, 1620.5, 2614.5 keV` is monotonically decreasing with energy and matches the measured `(NetArea(E) / I_γ(E)) / (NetArea(583) / I_γ(583))` (using ENSDF Th-228 intensities) within **`≤ 30%`** max relative deviation (unmodeled dead-layer / cryostat endcap tolerance).

### C2: `c_new2_nai_sipm_sealed_sources` — Real NaI(Tl) + SiPM Sealed-Source Kinematics & Relative Efficiency
- **Dataset:** `PMC10141715` (*Compact Back-End Electronics with Temperature Compensation and Efficient Data Management for In Situ SiPM-Based Radiation Detection*, Sensors 2023, 23(8), 4053, `doi:10.3390/s23084053`, `CC-BY-4.0`).
- **Setup (from Section 4):** Cylindrical `40 mm Ø × 52 mm` Advatech `NaI(Tl)` crystal coupled with silicone grease to 3 C-series SiPMs, irradiated with sealed `Cs-137` (`661.7 keV`), `Co-60` (`1173.2, 1332.5 keV`), `Na-22` (`511.0, 1274.5 keV`), and `Am-241` (`59.5 keV`).
- **Pre-registered criteria (locked before reading Tables 2–3):**
  1. `df-engine-lod0` / `df-spectro` analytical & MC Compton edge and backscatter peak energies match the calibrated measured positions in Table 2 within **`≤ 10%`** relative error.
  2. `df-engine-lod0` `40 mm Ø × 52 mm` `NaI(Tl)` relative full-energy peak efficiency across `511–1332 keV` (normalized to `Cs-137 662 keV`) matches Table 3 within **`≤ 30%`** relative error and reproduces monotonic energy ordering.

### C3: `c_new3_sipm_crosstalk_saturation` — Real SiPM Optical Crosstalk vs `V_ov` & Microcell Saturation
- **Dataset:** Hamburg SUMLab `uhh_sipm_single_step` (`10.25592/uhhfdm.18483`, `CC-BY-4.0`, JINST 20 C08030; `KETEK PM1125`, `1.2 × 1.2 mm²`, `25 µm`, `N_pix = 2304`, `20 °C`, `V_ov = 3.0–5.0 V`, `451 nm` pulsed laser, derived CSVs `matrix_20c_finger_60ns.csv` & `corner_current_saturation.csv`; holdout `#2 uhh_sipm_systematic` strictly untouched).
- **Pre-registered criteria (locked before running):**
  1. `df-engine-lod0` Borel–Tanner optical crosstalk scaling across `V_ov = 3.0, 3.5, 4.0, 4.5, 5.0 V` (`+20 °C`) reproduces the measured `P_xt(V_ov)` growth (`P_xt(V_ov) = 1 - exp(-λ_0 (V_ov / V_0)^α)`) monotonically with max relative error **`≤ 15%`** (and `χ²/ndf` reported honestly).
  2. `df-engine-lod0` finite-microcell occupancy model `N_fired(μ) = N_pix (1 - exp(-μ / N_pix))` predicts the measured `KETEK PM1125` normalized response `Q(μ) / Q_lin(μ)` up to `μ / N_pix ≤ 0.7` (moderate saturation regime, before dynamic cell recharge dominates) within **`≤ 10%`** max relative error; excess at high occupancy (`μ / N_pix > 1`) is quantified honestly.




