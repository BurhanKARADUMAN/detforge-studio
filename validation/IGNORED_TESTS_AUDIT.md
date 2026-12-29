# Audit of Ignored Workspace Tests (Part B5)

All **82** `#[ignore]` tests present at the start of Round 2 were audited on `2026-12-22`.
- **12 tests** whose reference data is already tracked in git (or pure synthetic) were **re-enabled** to run automatically in `cargo test --workspace` and CI.
- **14 open-data tests** are wired into `validation/run_all.py` so they **auto-run whenever their open-licensed dataset is present locally** (and report `NOT_EVALUATED` with the fetch command otherwise).
- **56 remaining ignored tests** cannot run in a clean public clone for the exact 1-line reason recorded below.

---

## 1. Re-Enabled Tests (12 — Now Run Automatically in `cargo test --workspace` & CI)

| Crate | Test | Reason re-enabled |
|---|---|---|
| `df-engine-lod0` | `shielding_matches_nist_mu_rho` | Reads git-tracked `validation/benchmarks/g_shielding_narrow_beam/nist_mu_rho.csv` |
| `df-engine-lod0` | `i4_ptb_zenodo_4483256_real_dead_time_validation` | Reads git-tracked CC-BY-4.0 `validation/benchmarks/i_dead_time_pileup/ptb_spad_deadtime_4483256.csv` |
| `df-engine-lod0` | `compton_continuum_matches_geant4_histogram` | Reads git-tracked `validation/benchmarks/b_speed_accuracy/results/hist_edep.csv` |
| `df-engine-lod0` | `mesh_crystals_match_geant4_shape_reference` | Reads git-tracked `validation/g4_lyso_shapes_reference.csv` |
| `df-engine-lod0` | `source_models_match_geant4_reference` | Reads git-tracked `validation/g4_lyso_sources_reference.csv` |
| `df-coinc-engine` | `highland_matches_geant4` | Reads git-tracked `validation/benchmarks/n_highland_mcs_g4/g4_runs.json` |
| `df-coinc-engine` | `highland_with_momentum_loss_rerun_r2` | Reads git-tracked `validation/benchmarks/n_highland_mcs_g4/g4_runs.json` |
| `df-coinc-engine` | `moliere_bethe_with_loss_rerun_r3_passes_all_60` | Reads git-tracked `validation/benchmarks/n_highland_mcs_g4/g4_runs.json` |
| `df-coinc-engine` | `momentum_loss_warning_matches_geant4` | Reads git-tracked `validation/benchmarks/n_highland_mcs_g4/g4_runs.json` |
| `df-schema` | `line_library_matches_ensdf` | Reads git-tracked `validation/benchmarks/j_line_library_ensdf/lines_ensdf.csv` |
| `df-spectro` | `z1_low_count_nuclide_id_meets_criteria` | Self-contained synthetic low-count nuclide-ID benchmark |
| `df-spectro` | `z2_overlapping_peak_area_accuracy` | Self-contained synthetic overlapping-peak benchmark |

---

## 2. Open-Licensed Dataset Tests Auto-Run by `validation/run_all.py` When Data Exists (19)

| Crate | Test(s) | Count | Fetch script / Dataset (License) |
|---|---|---:|---|
| `df-radiation` | `data1_eic_14520936.rs` (5 tests) | 5 | `scripts/fetch_and_calibrate.py` · Zenodo `14520936` (CC-BY-4.0) — auto-run in `run_all.py` as `data1_eic_sipm_irradiation` |
| `df-radiation` | `w_radiation_aging_acceptance_and_result_json` | 1 | `scripts/fetch_and_calibrate.py` · Hamburg ZFDM `18553` (CC-BY-4.0) — auto-run in `run_all.py` as `w_radiation_aging` |
| `df-neutron` | `data2_real_psd.rs` (3 tests) | 3 | `scripts/fetch_neutron_psd.py` · Zenodo `7754573` & `14305929` — auto-run in `run_all.py` as `data2_real_psd` (and `stage5_neutron_chn_kicad`) |
| `df-daq` / `df-server` | `data2_real_waveforms_ingest_through_bridge_and_stream_buffer`, `hw1_data2_real_zenodos_7754573_and_14305929_end_to_end_via_http_bridge` | 2 | Requires derived CSVs from `scripts/fetch_neutron_psd.py` under `calibration/datasets/zenodo_psd_waveforms_7754573/derived/` |
| `df-imaging` | `data3_gate_pet.rs` (2 tests) | 2 | Zenodo `3521034` (CC-BY-4.0, GATE PET NEMA sinogram subset) — auto-run in `run_all.py` as `data3_gate_pet` when present |
| `df-spectro` | `data4_opengamma.rs` (4 tests) | 4 | Zenodo `23580810` (CC-BY-4.0, Open Gamma Detector Cs-137/Bi-207) — auto-run in `run_all.py` as `data4_opengamma` when present |
| `df-calib` | `flexray_benchmark_c_reproduction_and_failure_decomposition`, `flexray_dcr_temp_linear_space_fits_converge_without_stalling` | 2 | `scripts/fetch_and_calibrate.py` · Zenodo `10639136` (CC-BY-4.0) — auto-run in `run_all.py` as `c_sipm_noise_open_data` |

---

## 3. Remaining Ignored Tests — One-Line Reason Each (51)

### 3a. Benchmark writers that mutate `validation/benchmarks/*/result.json` (3 — run via `validation/run_all.py`)
- `df-daq::u_daq_dsp_tdc_acceptance_and_result_json`: Writes `validation/benchmarks/u_daq_dsp_tdc/result.json`; executed via `validation/run_all.py` (`u_daq_dsp_tdc`).
- `df-opt::v_opt_uq_acceptance_and_result_json`: Writes `validation/benchmarks/v_opt_uq/result.json`; executed via `validation/run_all.py` (`v_opt_uq`).
- `df-optics::t_optics_lod15_acceptance_and_result_json`: Writes `validation/benchmarks/t_optics_lod15/result.json`; executed via `validation/run_all.py` (`t_optics_lod15`).

### 3b. External OS / Tooling / Performance / Dev-Helper Tests (6)
- `df-analysis::real_wsl_script_done_cancel_timeout_memory`: Requires WSL2 Ubuntu Python runtime.
- `df-analysis::real_wsl_detforge_python_module_and_root_header`: Requires WSL2 Ubuntu + `detforge-py` + CERN ROOT headers.
- `df-analysis::real_wsl_all_templates_run_on_real_archives`: Requires WSL2 Ubuntu + `scipy`/`pandas` + local run archives.
- `df-calib::real_wsl_hdf5_conversion`: Requires WSL2 Ubuntu + `h5py` Python package.
- `df-fem::electrostatics_100k_tets_under_10s`: Heavy 100k-tetrahedron release performance benchmark (slow in debug CI).
- `df-engine-lod0::dump_lod0_events_511_20mm`: Developer diagnostic helper that dumps raw event CSVs to disk.

### 3c. Calibration-Repository & Holdout-Guard Tests (`df-calib`, 33 tests)
- `df-calib::calibrate` (`pmt_spe_fit_recovers_synthetic_parameters`, `gain_voltage_count_rate_and_afterpulse_estimators`, `weighted_dcr_fit_matches_uniform_relative_errors`, `degenerate_fit_inputs_are_errors_not_panics`, `dcr_and_breakdown_temperature_recovered`, `finger_spectrum_recovers_gain_noise_and_crosstalk`, `interarrival_and_time_spread_recovered`, `simulation_fit_recovers_light_yield_scale_and_writes_a_suggestion`, `dcr_threshold_recovers_synthetic_and_rejects_degenerate_inputs` — 9 tests): Expect local `calibration/` workspace fixtures/temp-root layout excluded from public git.
- `df-calib::calibrate` (`e5_daq_waveform_datasets_load_and_derived_summaries_match_provenance`, `n2014_pmt_tts_and_dcr_threshold_reproduction_from_derived_csvs`, `qualitative_ctr_comparison_rejects_holdout_and_invalid_inputs`, `lyso_ctr_ncn_gate_blocks_fit_and_qualitative_comparison_runs`, `cs137_resolution_audit_rejects_holdout_and_invalid_inputs`, `c5_clyc_and_inorganic_scint_gate_blocks_fit_and_benchmark_d_stays_blocked` — 6 tests): Require local `calibration/datasets/*/mapping.json` and `calibration/derived/` CSVs (`scripts/fetch_and_calibrate.py`).
- `df-calib::compare::report_files_are_written` (1 test): Writes calibration report fixture against local `calibration/datasets/`.
- `df-calib::hamburg` (10 tests: `gate_admits_hamburg_1_and_refuses_holdout_2`, `audited_hamburg_h5_schema_confirms_observables_and_not_measured_items`, `finger_fit_recovers_gain_crosstalk_and_scales_vs_identically`, `real_hamburg_v10_matrix_dark_current_temperature_fit_and_dcr_proxy`, `gain_overvoltage_baseline_tagger_gate_scan_and_degenerate_inputs`, `end_to_end_derived_directory_pipeline_matches_extract_py_schema`, `real_hamburg_derived_matrix_conditions_vbd_idark_and_zero_tagger`, `estimate_finger_seed_ignores_left_tail_poisson_spike`, `real_hamburg_derived_full_c4_pipeline_and_60ns_crosscheck`, `real_hamburg_derived_lowlight_angles_gain_and_crosstalk_invariance`): Require local Hamburg ZFDM `18483` (`8.8 GB` HDF5 derived CSVs) and internal `docs/calibration/hamburg_*.json`.
- `df-calib::holdout` (2 tests: `holdout_report_uses_fitted_parameters_and_is_produced_once`, `c7_holdout_final_validation_audits_2_and_10_without_fabricating_data`): Require local holdout datasets `#2 uhh_sipm_systematic` and `#10 nai_field_phits` excluded from public release.
- `df-calib::lib` / `mapping` / `muon` (5 tests: `link_local_checks_checksums_and_resolves_the_file`, `library_loads_and_marks_the_documented_holdouts`, `eh12_candidate_drafts_load_unverified_and_keep_22_excluded`, `every_library_mapping_parses_and_names_its_dataset`, `c6_muon_kalibrasyon_v1_awaits_real_data_and_blocks_fit`): Require local `calibration/datasets/*/dataset.json` manifests excluded from public release.

### 3d. Internal Paper & Legacy Manual Audit Tests (9)
- `df-academic::pub1_consistency` (5 tests: `pub1_required_files_structure_and_internal_paths`, `pub1_bidirectional_citation_integrity`, `pub1_citation_cff_matches_workspace_version`, `pub1_paper_metrics_trace_to_verified_json_and_csv_outputs`, `pub1_datasets_v2_matches_all_verified_dataset_jsons_and_sha256s`): Audit unpublished `paper/paper.md` and `docs/calibration/DATASETS_V2.md` excluded from public release.
- `df-academic::pub2_reproducibility::pub2_make_figures_py_exists_and_is_clean_clone_compatible` (1 test): Audits excluded `paper/make_figures.py`.
- `df-server::benchboard::board_matches_validation_md_and_shows_failures` (1 test): Audits legacy internal `docs/VALIDATION.md` benchboard parser against historical `results_r2.json` layout.
- `df-server::manuals_audit` (2 tests: `doc3_manuals_have_captions_and_tr_en_parity`, `doc3_manuals_trace_numbers_and_references_to_sources`): Audit excluded `docs/pdf/src/DetForge_Kilavuz_TR.html` and `docs/calibration/hamburg_v10_result.json`.
