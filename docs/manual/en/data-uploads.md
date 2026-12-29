# Real Lab-Data Uploads (PSD, Spectroscopy & Imaging)

In addition to built-in synthetic scenarios, DetForge Studio supports uploading real laboratory files directly in the web workbench or via HTTP API.

## 1. Neutron / Gamma PSD Waveforms (`POST /api/neutron`, `mode: "waveform_csv"`)

Click **Upload Waveforms CSV** in the **Neutron / PSD** tab:
- **Format:** One digitized pulse waveform per row (comma, semicolon, tab, or whitespace delimited). Lines starting with `#` or `%` and an optional header row are ignored.
- **Optional Class Labels:** Prefix rows with `n`/`neutron` or `g`/`gamma` for labeled data. Unlabeled pulses are automatically partitioned using Otsu's 1D between-class variance threshold on `Q_tail / Q_total`, or a manual **PSD Cut** (`split_ratio`).
- **Live Digitizer Gate Tuning:** Adjust **Baseline (N)**, **Short Gate (N)**, and **PSD Cut** directly in the toolbar to re-integrate uploaded waveforms live without re-uploading. Negative-going PMT/SiPM pulses are auto-inverted and onset is detected at 10% of peak.

## 2. Gamma Spectroscopy (`POST /api/spectro`, `spectrum_text` / `spectrum_b64`)

Click **Upload Spectrum (.csv/.mca/.spe/.chn)** in the **Adv. Spectroscopy & N42.42** tab:
- **ORTEC `.chn` (Binary Maestro):** Parses the 32-byte little-endian header (including live time), `u32` channel counts, and optional 512-byte `-102` energy calibration trailer via `spectrum_b64`.
- **ORTEC `.spe`:** Parses `$DATA:` channel counts and automatically reads linear calibration from `$ENER_FIT:` when present.
- **Amptek `.mca`:** Parses counts between `<<DATA>>` and `<<END>>`.
- **CSV / TXT:** Supports 1-column (`counts`), 2-column (`channel,counts` or `energy_kev,counts`), and DetForge CSV exports.
- **Multi-Peak Auto-Calibration (`auto_calibrate: true`):** Enable **Auto-Calibrate (Cs/Co)** to automatically fit `E = a + b · ch` (returning slope, offset, `R²`, and residuals) from uncalibrated spectra against selected calibration nuclides before running Hypermet EMG peak fitting, Bayesian nuclide ID, Currie MDA, `H*(10)` dose rate, and ANSI N42.42 XML export.

## 3. Tomographic, Compton & Muon Imaging (`POST /api/imaging` & `POST /api/imaging/import-root`)

- **Upload Data CSV (`POST /api/imaging`):**
  - **FBP 2D / OSEM 2D (`sinogram_csv`):** 2D sinogram matrix (`n_angles × n_det`, up to `360 × 256`).
  - **Compton Camera (`compton_csv`):** 8-column list-mode events `x1,y1,z1,e1,x2,y2,z2,e2` (mm, keV).
  - **Muon 3D (`muon_csv`):** 12-column scattering tracks `px_in,py_in,pz_in,ux_in,uy_in,uz_in,px_out,py_out,pz_out,ux_out,uy_out,uz_out`.
- **CERN ROOT Bridge (`POST /api/imaging/import-root`):** Enter a workspace-relative `.root` file path and click **Import ROOT (.root)** (requires optional local/WSL CERN ROOT). Automatically extracts `TH2` sinograms for FBP/OSEM or `TTree` Compton/Muon branches into the corresponding reconstruction engine.
