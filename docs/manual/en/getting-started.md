# Getting Started & Component Library

## Launching the Workbench

Build and launch the local HTTP workbench:

```bash
cargo build --release
./target/release/df-server --port 7878
```

Open `http://127.0.0.1:7878` in your browser. The UI automatically picks English or Turkish from `navigator.language` and persists your choice in `localStorage`.

CLI examples:

```bash
./target/release/df-studio catalog
./target/release/df-studio validate examples/lyso_sipm_tia.dfproj.json
./target/release/df-studio run examples/nai_tl_cs137.dfproj.json
./target/release/df-studio run examples/labr3_sipm_cs137.dfproj.json
```

## Scintillator, Sensor & Circuit Library (`library/`)

All scintillator photon attenuation tables (`mu_pe_per_cm.csv`, `mu_compton_per_cm.csv`, `mu_rayleigh_per_cm.csv`) are sourced from public-domain NIST XCOM / NIST SRD 126 data:

| Component ID | Material / Part | Key Properties |
| --- | --- | --- |
| `scint.lyso_ce` | LYSO:Ce | 7.10 g/cm³, 32,000 ph/MeV, 40 ns decay, 420 nm peak |
| `scint.bgo` | BGO (Bi₄Ge₃O₁₂) | 7.13 g/cm³, 9,000 ph/MeV, 300 ns decay, 480 nm peak |
| `scint.nai_tl` | NaI(Tl) | 3.67 g/cm³, 38,000 ph/MeV, 250 ns decay, 415 nm peak |
| `scint.labr3_ce` | BrilLanCe 380 (LaBr₃:Ce) | 5.08 g/cm³, 63,000 ph/MeV, 16 ns decay, 380 nm peak |
| `scint.csi_tl` | CsI(Tl) | 4.51 g/cm³, 54,000 ph/MeV, 1000 ns decay, 550 nm peak |
| `scint.gagg_ce` | GAGG:Ce (Gd₃Al₂Ga₃O₁₂:Ce) | 6.63 g/cm³, 46,000 ph/MeV, 90 ns decay, 520 nm peak |
| `scint.ej200_plastic` | Eljen EJ-200 | 1.023 g/cm³, 10,000 ph/MeV, 2.1 ns decay, 425 nm peak |
| `scint.ej309_liquid` | Eljen EJ-309 (PSD liquid) | 0.959 g/cm³, 12,300 ph/MeV, 3.5 ns fast decay, 424 nm peak |
| `circuit.tia_fast_ideal` | Fast 1-pole TIA (`DF_TIA_FAST`) | Rail-clamped SPICE3 subcircuit (`ngspice` & `LTspice`) |
| `circuit.csa_cr_rc` | CSA + CR-RC Shaper (`DF_CSA_CR_RC`) | Pole-zero compensated spectroscopy shaper (`ngspice` & `LTspice`) |

Additional runnable example projects under `examples/` include `nai_tl_cs137.dfproj.json`, `labr3_sipm_cs137.dfproj.json`, `csi_tl_sipm_cs137.dfproj.json`, `gagg_ce_sipm_cs137.dfproj.json`, and `fem_czt_pixelated.dfproj.json`.

## 6-Point Physics Check

Every simulation run evaluates six real-time sanity diagnostics (`crates/df-orchestrator/src/diagnostics.rs`):
1. **SiPM microcell saturation** (p95 fired cells vs total microcells)
2. **Threshold-aware dark-count pile-up & dead time** (above-threshold dark rate via crosstalk probability + baseline RMS energy contribution)
3. **TIA / amplifier rail clipping**
4. **Bandwidth-to-decay matching**
5. **Optical collection & PDE consistency**
6. **Geometry containment & bias range**
