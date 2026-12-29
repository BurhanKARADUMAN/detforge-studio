# First Ten Minutes Guide (DetForge Studio)

> **Turkish guide:** [`docs/manual/ilk-on-dakika.md`](../ilk-on-dakika.md)
> **Verification note:** Every HTTP endpoint, CLI command, and JSON field name in this guide is verified by an in-process server test (`crates/df-server/src/first_ten_minutes_tests.rs`). The LOD-0 pipeline used here is a fast analytical/Monte Carlo approximation; actual wall-clock time depends on hardware and event count. External laboratory validation is ongoing (see `docs/VALIDATION.md`); this guide makes no unverified performance or accuracy claims.

This guide walks a new user through one complete end-to-end DetForge Studio workflow in six steps:
1. Open and validate an example project,
2. Run and archive the simulation study,
3. Upload an explicitly **synthetic**-labelled example measurement file,
4. Compare the measurement against the archived simulation run,
5. Read the uncertainty budget,
6. Export comparison and run reports.

---

## Launch (Server or CLI)

After building the workspace, start the local HTTP workbench (binds to `127.0.0.1` only):

```bash
./target/release/df-server --port 7878
# Alternative (opens your browser automatically unless --no-open is passed):
./target/release/df-studio serve --port 7878
```

Open `http://127.0.0.1:7878` in your browser. To check server readiness:

- `GET /api/health` → `{"ok": true, ...}`

Equivalent CLI commands to validate, run with archiving, and export the same example project:

```bash
./target/release/df-studio validate examples/lyso_sipm_tia.dfproj.json
./target/release/df-studio run examples/lyso_sipm_tia.dfproj.json --lod 0 --spice behavioral --archive
./target/release/df-studio report <run_id>
./target/release/df-studio export <run_id>
```

---

## Step 1 — Open the Example Project

- **Web UI:** Select `examples/lyso_sipm_tia.dfproj.json` from the top **Project** menu (or choose `LYSO + SiPM + TIA (511 keV gamma)` in the **Gallery** selector). This project models a 3×3×20 mm `LYSO:Ce` crystal coupled to a `Hamamatsu S14160-3015PS` SiPM (`V_bias = 42.0 V`, `T_op = 298.15 K` = `25.0 °C`) and a fast TIA (`R_f = 330 Ohm`, `BW_tia = 150 MHz`) with 5,000 events.
- **Server API:**
  - `GET /api/examples` → lists `lyso_sipm_tia.dfproj.json`.
  - `POST /api/load-project` → body `{"path": "examples/lyso_sipm_tia.dfproj.json"}`, returns the loaded `project` object.
  - `POST /api/validate` → validates the project JSON and returns `ok: true` with `resolved_parameters` (`E_gamma`, `L_scint`, `V_bias`, `R_f`, `BW_tia`, `T_op`).

---

## Step 2 — Run the Study

- **Web UI:** In the top **⚙ Engines ▾** menu keep **Fidelity: LOD-0 (Fast Rust MC)** and **SPICE: Behavioral (LOD-0)**, then click **▶ Compute Study**. Once finished, inspect **3D Geometry & Tracks** and **MCA Spectroscopy**.
- **Server API:**
  - `POST /api/run?lod=0&spice=behavioral` (body: project JSON) → HTTP `202` with `job_id`.
  - Poll `GET /api/job/{id}` until `status` is `"done"`.
  - Inspect `result`:
    - `run_id`: archive identifier under `runs/<run_id>/` (also listed by `GET /api/runs`),
    - `report.analysis.mca.fit`: photopeak centroid `mean_mv`, energy resolution `resolution_pct`, and `peak_region_counts`,
    - `report.analysis`: `mean_charge_pc` and `baseline_noise_rms_mv`,
    - `report.sensor_operating_point`: effective operating point including sensor `gain`.

---

## Step 3 — Upload the Example Measurement File (Synthetic-Labelled)

> **IMPORTANT — SYNTHETIC EXAMPLE DATA:** The bundled file `examples/user_measurement/synthetic_cs137.csv` is **NOT a real measurement**; it is a synthetic Cs-137 (662 keV) example spectrum created to test the workflow. Its first line is explicitly marked:
> `# SYNTHETIC EXAMPLE - NOT A MEASUREMENT (olcum degil)`
> DetForge detects this tag automatically, stamps `ÖLÇÜM DEĞİL / NOT A MEASUREMENT — synthetic example data` onto every report, and never grants an independent validation label to synthetic files.

- **Web UI:** Open the **Calibration (EC)** tab → **Compare my measurement** card → click **📂 Upload Measurement** and pick `examples/user_measurement/synthetic_cs137.csv` (or your own `.csv`, `.mca`, `.json`, `.n42`, `.chn` file). The complete supported/unsupported extension table is served by `GET /api/file-types` (see also [`../dosya-turleri.md`](../dosya-turleri.md)).
- **Comparison gate check (read-only):** Posting to `POST /api/user-compare` with `run_id: ""`, `file_name`, `content`, `setup` (`crystal`, `sensor`, `bias_v`, `temperature_c`, optional `electronics`), and `dataset_role` checks `gate` (`gate.open`) and `synthetic` status without writing anything to disk.

---

## Step 4 — Compare Measurement Against the Simulation

> **Physics note:** The default `lyso_sipm_tia.dfproj.json` project simulates 511 keV gammas whereas `synthetic_cs137.csv` is a synthetic 662 keV spectrum. Enabling `align_photopeak: true` here simply rescales the simulated mV axis onto the measured keV photopeak so you can exercise the comparison mechanics—it is not a physical validation. A 662 keV Cs-137 example project is also shipped in `examples/nai_tl_cs137.dfproj.json`.

- **Web UI:** Inside **Compare my measurement**:
  1. Select the `run_id` produced in Step 2 from **Simulation Run**.
  2. Fill all four required setup fields: **Crystal** (`crystal`: `LYSO 3x3x20 mm`), **Sensor** (`sensor`: `Hamamatsu S14160-3015PS`), **Bias [V]** (`bias_v`: `42.0`), **Temperature [°C]** (`temperature_c`: `25.0`), plus optional **Electronics** (`electronics`: `Fast TIA`).
  3. Set **Dataset Role** (`dataset_role`: `"sınama"` / `"validation"` or `"ayar"` / `"calibration"`), **Study ID** (`study_id`), **Normalization** (`normalization`: `"area"`), and **Align photopeak** (`align_photopeak`: `true`).
  4. Click **▶ Compare Measurement**.
- **Server API (`POST /api/user-compare`):**
  ```json
  {
    "file_name": "synthetic_cs137.csv",
    "content": "# SYNTHETIC EXAMPLE - NOT A MEASUREMENT (olcum degil)\nenergy [keV],counts\n...",
    "setup": {
      "crystal": "LYSO 3x3x20 mm",
      "sensor": "Hamamatsu S14160-3015PS",
      "bias_v": 42.0,
      "temperature_c": 25.0,
      "electronics": "Fast TIA"
    },
    "run_id": "<Step 2 run_id>",
    "normalization": "area",
    "align_photopeak": true,
    "dataset_role": "sınama",
    "study_id": "first_10_min"
  }
  ```
  (For pre-binned simulated spectra or digitized waveforms, use `POST /api/exp-compare`.)
- **Key response fields to read:**
  - `gate.open` (`true`), `synthetic` (`true`), `label` (`ÖLÇÜM DEĞİL / NOT A MEASUREMENT — synthetic example data`),
  - `independent_validation` (`false`), `validation_label` (`null`), `leakage_detected`,
  - `comparison.chi2_ndf`, `comparison.ks_d`, `comparison.ks_p`,
  - `comparison.d_position`, `comparison.d_fwhm`, `comparison.d_resolution_pp` (`meas − sim` sign convention),
  - `comparison_report` (`schema: "detforge.comparison.report/v1"`).

For exact formulas, limits, and caveats, see [`compare-measurement.md`](compare-measurement.md).

---

## Step 5 — Read the Uncertainty Budget

- **Web UI:**
  - View the inline summary in **MCA Spectroscopy** under **Uncertainty Budget (Energy FWHM)**.
  - For the full editable breakdown, open **Optimization & UQ** → **Uncertainty Budget**, click **⇄ Sync Active Run**, review each parameter's distribution (`normal`, `uniform`, `triangular`) and provenance tag (`datasheet`, `user`, `assumption`), and click **▶ Compute Uncertainty Budget**.
- **Server API (`POST /api/uncertainty-budget`):**
  Feed the values from Step 2 into the Knoll resolution-budget forward model (`model: "resolution_budget"`):
  ```json
  {
    "observable": "energy_fwhm",
    "model": "resolution_budget",
    "sampling": "sobol",
    "n_samples": 1024,
    "seed": 2026,
    "rho": 0.0,
    "statistical_counts": 3800,
    "resolution_budget": {
      "total_resolution_pct": 8.8,
      "photopeak_mv": 850.0,
      "baseline_noise_rms_mv": 0.04,
      "mean_charge_pc": 83.0,
      "sensor_gain": 360000.0,
      "excess_noise_factor": 1.05
    },
    "parameters": [
      { "name": "sensor_gain", "nominal": 360000.0, "sigma": 18000.0, "distribution": "normal", "source": "datasheet" },
      { "name": "mean_charge_pc", "unit": "pC", "nominal": 83.0, "half_width": 2.5, "distribution": "uniform", "source": "user" },
      { "name": "excess_noise_factor", "nominal": 1.05, "half_width": 0.05, "distribution": "triangular" }
    ]
  }
  ```
- **Key response fields to read:**
  - Total uncertainty and confidence intervals: `total_sigma`, `ci68`, `ci95`,
  - Sobol sensitivity ranking (`parameters[]` sorted descending by `sobol_total`): `sobol_first`, `sobol_total`, `share_of_total_pct`, `dominant_contributor`,
  - Provenance audit and physical bounds: because `excess_noise_factor` omits `source`, it is automatically marked `"assumption"` (`source_was_assumed: true`); summary counts appear in `assumption_count` and `unspecified_source_count`. The example uses a bounded `"triangular"` distribution (`[1.00, 1.10]`) to respect the physical lower bound `excess_noise_factor >= 1`; if an unbounded distribution (such as a wide `"normal"`) produces samples below the physical floor, the server clamps those samples to the floor and reports it in `warnings`.

For full mathematical details and limits, see [`uncertainty-budget.md`](uncertainty-budget.md).

---

## Step 6 — Export the Reports

DetForge provides two complementary exports:

1. **Comparison Report (JSON and script-free HTML):**
   - **Web UI:** Click **⬇ Report JSON** or **⬇ Report HTML** in the **Compare my measurement** card.
   - **Server API (`POST /api/comparison-report`):**
     - `{"format": "json", "report": <comparison_report>}` → pretty-printed `detforge.comparison.report/v1` JSON (with input SHA-256 digests, `synthetic`, `metrics`, and `warnings`).
     - `{"format": "html", "report": <comparison_report>}` → self-contained static XSS-safe HTML with inline SVG plots and zero `<script>` tags.
2. **Archived Simulation Run Report and ZIP Bundle:**
   - **Web UI:** Open the **Analysis** tab, choose your `run_id`, and click **⬇ Report**, **⬇ Plot**, or **⬇ Run data**.
   - **CLI:** `df-studio report <run_id>` and `df-studio export <run_id>`.
   - **Server API:**
     - `GET /api/run/{id}/report` → JSON containing `provenance.seed`, `provenance.project_sha256`, `provenance.project_hash_ok`, `markdown`, and `has_png`,
     - `GET /api/run/{id}/report.md` → downloadable Markdown report,
     - `GET /api/run/{id}/report.png` → MCA spectrum PNG plot,
     - `GET /api/run/{id}/export.zip` → ZIP archive containing all run artifacts, `report.md`, and `report.png`.

---

## Five Common Mistakes and How to Fix Them

| # | Common Mistake | Symptom / Server Response | Fix |
|---|---|---|---|
| **1** | **Leaving setup gate fields blank or entering temperature in Kelvin instead of °C** | `POST /api/user-compare` returns `gate.open: false` and `comparison: null`; `gate.reasons` lists missing fields (`setup.sensor`, etc.) or an implausible `setup.temperature_c` (e.g., `298.15` K), and no files are written. | Fill all four required fields: `crystal` (use `"none"` for a bare sensor), `sensor`, `bias_v > 0` (Volts), and `temperature_c ∈ [-273.15, 200]` (°C — subtract `273.15` from Kelvin). |
| **2** | **Uploading an unsupported file type (`.gdml`, `.step`, `.xls`, `.kicad_mod`) or a short/malformed CSV** | `POST /api/upload-file` rejects unsupported extensions with HTTP `400` (`Desteklenmeyen dosya türü`) without saving the file; `POST /api/user-compare` returns HTTP `400` on unknown extensions or CSVs with fewer than 10 rows / non-uniform `x` spacing. | Check `GET /api/file-types` (or [`../dosya-turleri.md`](../dosya-turleri.md)). Convert spreadsheets to `.xlsx` or a 2-column `.csv` with a header and ≥ 10 evenly spaced rows (`energy [keV],counts`); export CAD geometry as `.stl`. |
| **3** | **Reusing the same measurement file as both calibration (`ayar`) and validation (`sınama`), or expecting synthetic data to earn an independent-validation badge** | Reusing identical bytes (even renamed) across calibration and validation sets `leakage_detected: true`, `independent_validation: false`, `validation_label: null`, and appends a warning to `warnings`. Synthetic files never receive `"bağımsız sınama"`. | Keep physically separate files for calibration and holdout validation, never delete `calibration/results/dataset_split_ledger.jsonl` to clear warnings, and use real lab measurements (not synthetic example files) for validation. |
| **4** | **Omitting `source`, picking a non-power-of-two `n_samples` for Sobol, or passing unphysical values to the Uncertainty Budget** | Blank `source` auto-tags the parameter as `"assumption"` (`source_was_assumed: true`, `unspecified_source_count > 0`); non-power-of-two `n_samples` (e.g., `500`) under `sampling: "sobol"` adds a notice to `warnings`; out-of-range values (e.g., `total_resolution_pct: -5`) return HTTP `400`. | Label verified inputs as `"datasheet"` or `"user"`, choose a power-of-two `n_samples` (`1024`, `2048`, `4096`) for Sobol sampling, and supply strictly valid physical values. |
| **5** | **Passing a missing/unsafe `run_id` or hand-editing a server-issued `comparison_report` before exporting** | Path-traversal `run_id` (`../...`) returns HTTP `400`, missing runs return HTTP `404`, and tampering with metrics inside a `report` sent to `POST /api/comparison-report` fails the server integrity check with HTTP `400` (`unverified or modified comparison report`). | Run **Compute Study** (`POST /api/run`) first and use a `run_id` listed by `GET /api/runs` (ASCII `[A-Za-z0-9_-]` only). Never edit computed metrics; pass `title`, `notes`, or non-reserved `extra_inputs` to `POST /api/comparison-report` for annotations. |
