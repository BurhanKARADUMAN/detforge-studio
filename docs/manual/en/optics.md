# Optical Photon Transport (LOD-1.5)

The `df-optics` engine performs 3D ray-traced optical photon transport inside box or cylindrical scintillators without requiring Geant4 or a GPU.

## Supported Crystals

Built-in media in `df-optics` and the **Optics** tab (`POST /api/optics`):
- `lyso` (LYSO:Ce, `n = 1.82`, `L_abs = 420 mm`, `τ = 40 ns`)
- `bgo` (BGO, `n = 2.15`, `τ = 300 ns`)
- `nai` (NaI(Tl), `n = 1.85`, `τ = 250 ns`)
- `labr3` (LaBr₃:Ce, `n = 1.90`, `τ = 16 ns`)
- `csi` (CsI(Tl), `n = 1.79`, `τ = 1000 ns`)
- `gagg` (GAGG:Ce, `n = 1.91`, `τ = 90 ns`)
- `ej200` (EJ-200 plastic, `n = 1.58`, `τ = 2.1 ns`)
- `ej309` (EJ-309 PSD liquid, `n = 1.57`, `τ = 3.5 ns`)
- `custom` (user-defined `n`, bulk absorption length, decay time)

## Surface Finish Models

- **`polished`**: Unpolarized Fresnel reflection, Snell refraction, and exact total internal reflection (TIR) using `(n₁, n₂)`.
- **`ground`**: UNIFIED microfacet roughness model (`sigma_alpha_rad`) sampling a tilted microfacet normal in an orthonormal basis and applying Fresnel reflection/refraction/TIR at the facet.
- **`teflon` (`lambertian`)**: Cosine-weighted diffuse back-reflection constrained to the inward hemisphere of the crystal.
- **`esr`**: Specular mirror wrap (3M Vikuiti ESR) with configurable reflectivity.
- **`analytic_lut`**: Shipped **analytic** Fresnel/PTFE angular CSV approximations (`analytic_polished_esr` from `library/optics/analytic_polished_esr.csv`, `analytic_rough_teflon` from `library/optics/analytic_rough_teflon.csv`, or custom CSVs with `theta_deg,reflectivity,transmit_prob,lambertian_fraction,microfacet_sigma_rad`). `analytic_rough_teflon` includes an explicit Lambertian diffuse reflection component. These are **analytic approximations, not measured UC Davis LUTs**. Legacy API names (`lut_davis`, `davis_polished_esr`, `davis_rough_teflon`) remain accepted with a deprecation warning.
- **`realsurface_davis`**: Authentic **Geant4 RealSurface 2.2 DAVIS LUT** reader (`*_LUTR.z` + `*_LUT.z`), sampling both angular reflectivity and the empirical reflected direction distribution `(azimuth, elevation)` identically to `G4OpBoundaryProcess::DielectricLUTDAVIS()`.
  - **Dataset setup:** RealSurface 2.2 (~126 MB, Geant4 Software License) is not bundled in git. Download and verify it locally with `python scripts/fetch_realsurface.py` (or set `G4REALSURFACEDATA` / `DF_REALSURFACE_DIR`). If the data files are absent, DetForge returns an explicit error and **never silently falls back** to analytic tables.
  - **Crystal scope:** Geant4 RealSurface 2.2 DAVIS LUTs were measured/computed for **LSO/LYSO** (`n = 1.82`). Applying them to another crystal emits an explicit warning.
  - **Literature references (external context):** Roncali, Stockhoff & Cherry (3×3×20 mm³ LSO LUT-DAVIS benchmark); GATE V8.0 DAVIS implementation (reference code-to-code ~2%, experiment ~9%); Trigila & Roncali (2021, PMC8455426, known roughness bias).

## Photon Conservation & Loss Accounting

Every run enforces `detected + absorbed + escaped + lost == emitted` exactly, with `lost` broken down into:
- `pde_missed`: photons that entered the `+Z` detector face but failed the PDE Bernoulli trial (e.g., at `pde = 0.30`, ~70% of refracted detector hits are `pde_missed`),
- `step_limit_lost`: photons truncated by `max_steps` (default `10,000`, yielding `0.00%` step-limit truncation on the default LYSO+Teflon setup),
- `dead_gap_hits`: photons hitting inactive inter-pixel gaps when a multi-SiPM array is active.

## Multi-SiPM Array, Light-Sharing & Anger Logic

Select **SiPM Array** (`1×1`, `2×2`, `4×4`, `8×8`) in the **Optics** tab (or pass `sipm_array` / `sipm_dead_gap_mm` via `POST /api/optics` or Python `detforge.simulate_optics`) to compute the 2D light-sharing heatmap, Anger center-of-gravity `(x_anger, y_anger)`, and transverse light spread `σ_xy (mm)`.
