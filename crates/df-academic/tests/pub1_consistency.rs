//! PUB.1 automated publication-package consistency audit.
//!
//! Verifies:
//! 1. Required publication artifacts (`paper/paper.md`, `paper/paper.bib`, `CITATION.cff`,
//!    `docs/calibration/DATASETS_V2.md`) exist, meet size/structure requirements, and contain
//!    zero broken internal file references or forbidden placeholder markers.
//! 2. Bi-directional citation integrity between `paper/paper.md` and `paper/paper.bib`
//!    (every cited `@key` exists in `paper.bib`, every BibTeX entry is cited, no duplicate keys,
//!    and every entry includes required bibliographic metadata).
//! 3. `CITATION.cff` aligns with the workspace version (`CARGO_PKG_VERSION`) and license.
//! 4. Key quantitative metrics reported in `paper/paper.md` trace verbatim to verified JSON/CSV
//!    outputs under `validation/benchmarks/`, `paper/figures/`, `calibration/`, and
//!    `docs/calibration/`.
//! 5. Every verified dataset in `calibration/datasets/*/dataset.json` has its `id`, `doi`,
//!    `license.id`, and pinned `sha256` digests faithfully recorded in
//!    `docs/calibration/DATASETS_V2.md`, and `DATA.1–DATA.4` status is reported honestly.

use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::PathBuf;

fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn read_text(rel: &str) -> String {
    let p = repo_root().join(rel);
    fs::read_to_string(&p).unwrap_or_else(|e| panic!("failed to read {}: {e}", p.display()))
}

fn read_json(rel: &str) -> Value {
    let text = read_text(rel);
    serde_json::from_str(&text).unwrap_or_else(|e| panic!("failed to parse {rel}: {e}"))
}

fn f64_at(v: &Value, key: &str) -> f64 {
    v[key].as_f64().expect(key)
}

fn fmt_f64(v: &Value, key: &str, prec: usize) -> String {
    let val = f64_at(v, key);
    format!("{val:.prec$}")
}

fn extract_citations(md: &str) -> BTreeSet<String> {
    let mut keys = BTreeSet::new();
    let bytes = md.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'[' {
            let start = i + 1;
            let mut end = start;
            while end < bytes.len() && bytes[end] != b']' && bytes[end] != b'\n' {
                end += 1;
            }
            if end < bytes.len() && bytes[end] == b']' {
                let inner = &md[start..end];
                let mut pos = 0;
                while let Some(rel_at) = inner[pos..].find('@') {
                    let key_start = pos + rel_at + 1;
                    let key_end = inner[key_start..]
                        .find(|c: char| !(c.is_ascii_alphanumeric() || c == '_' || c == '-'))
                        .map_or(inner.len(), |off| key_start + off);
                    if key_end > key_start {
                        keys.insert(inner[key_start..key_end].to_string());
                    }
                    pos = key_end;
                }
                i = end + 1;
                continue;
            }
        }
        i += 1;
    }
    keys
}

struct BibEntry {
    entry_type: String,
    body: String,
}

fn parse_bib(bib: &str) -> BTreeMap<String, BibEntry> {
    let mut out = BTreeMap::new();
    let mut cur_key: Option<String> = None;
    let mut cur_type = String::new();
    let mut cur_body = String::new();

    for line in bib.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with('%') {
            continue;
        }
        if let Some(rest) = trimmed.strip_prefix('@') {
            if let Some(key) = cur_key.take() {
                let entry = BibEntry {
                    entry_type: cur_type.clone(),
                    body: cur_body.clone(),
                };
                let prev = out.insert(key.clone(), entry);
                assert!(prev.is_none(), "duplicate BibTeX key '{key}'");
                cur_body.clear();
            }
            let brace = rest
                .find('{')
                .unwrap_or_else(|| panic!("malformed BibTeX header: {trimmed}"));
            let comma = rest
                .find(',')
                .unwrap_or_else(|| panic!("missing comma in BibTeX header: {trimmed}"));
            cur_type = rest[..brace].trim().to_ascii_lowercase();
            let key = rest[brace + 1..comma].trim().to_string();
            assert!(!key.is_empty(), "empty BibTeX key in: {trimmed}");
            cur_key = Some(key);
        } else if cur_key.is_some() {
            cur_body.push_str(trimmed);
            cur_body.push('\n');
        }
    }
    if let Some(key) = cur_key.take() {
        let entry = BibEntry {
            entry_type: cur_type,
            body: cur_body,
        };
        let prev = out.insert(key.clone(), entry);
        assert!(prev.is_none(), "duplicate BibTeX key '{key}'");
    }
    out
}

#[test]
#[ignore = "requires local validation/calibration datasets excluded from public release"]
fn pub1_required_files_structure_and_internal_paths() {
    let root = repo_root();
    for rel in [
        "paper/paper.md",
        "paper/paper.bib",
        "CITATION.cff",
        "docs/calibration/DATASETS_V2.md",
        "docs/devlog/2026-12-14-pub1-academic-package.md",
        "docs/VALIDATION.md",
        "docs/AI_KULLANIMI.md",
        "paper/make_figures",
        "crates/df-radiation/tests/data1_eic_14520936.rs",
        "LICENSE",
        "DATA_LICENSE.md",
    ] {
        assert!(root.join(rel).is_file(), "missing required file {rel}");
    }

    let md_meta = fs::metadata(root.join("paper/paper.md")).expect("paper/paper.md metadata");
    assert!(
        md_meta.len() > 4000,
        "paper/paper.md must exceed 4000 bytes, got {}",
        md_meta.len()
    );

    let paper = read_text("paper/paper.md");
    assert!(
        paper.starts_with("---\n") || paper.starts_with("---\r\n"),
        "paper/paper.md must start with JOSS YAML frontmatter"
    );
    for needle in [
        "title:",
        "tags:",
        "authors:",
        "affiliations:",
        "date:",
        "bibliography: paper.bib",
        "# Summary",
        "# Statement of need",
        "# State of the field",
        "# Architecture and multiphysics capabilities",
        "# Quantitative validation and honest benchmark ledger",
        "# Open-data calibration, holdout discipline, and v2 dataset registry",
        "# Reproducibility and limitations",
        "# Use of AI tools",
        "# References",
    ] {
        assert!(
            paper.contains(needle),
            "paper/paper.md missing expected section or metadata '{needle}'"
        );
    }

    let upper = paper.to_ascii_uppercase();
    for bad in ["TODO-KAYNAK", "TBD", "LOREM IPSUM"] {
        assert!(
            !upper.contains(bad),
            "paper/paper.md contains forbidden placeholder '{bad}'"
        );
    }

    for referenced in [
        "Cargo.toml",
        "THIRD_PARTY_LICENSES.md",
        "docs/VALIDATION.md",
        "docs/AI_KULLANIMI.md",
        "docs/calibration/DATASETS_V2.md",
        "docs/manual/motor-sinirlari.md",
        "paper/make_figures",
        "paper/figures/table_lod0_vs_g4.csv",
        "validation/benchmarks/b_speed_accuracy/results/summary.csv",
        "validation/benchmarks/perf_regression.json",
        "calibration/calibration_report.json",
        "docs/calibration/hamburg_v10_result.json",
        "tools/bench_perf_suite.py",
        "crates/df-academic/tests/pub1_consistency.rs",
    ] {
        assert!(
            paper.contains(referenced),
            "paper/paper.md expected to reference '{referenced}'"
        );
        assert!(
            root.join(referenced).is_file(),
            "referenced file '{referenced}' does not exist"
        );
    }
}

#[test]
#[ignore = "requires local validation/calibration datasets excluded from public release"]
fn pub1_bidirectional_citation_integrity() {
    let paper = read_text("paper/paper.md");
    let bib_text = read_text("paper/paper.bib");

    let cited = extract_citations(&paper);
    let entries = parse_bib(&bib_text);
    let bib_keys: BTreeSet<String> = entries.keys().cloned().collect();

    assert!(
        cited.len() >= 15,
        "expected at least 15 distinct citations in paper/paper.md, got {}",
        cited.len()
    );

    let missing: Vec<&String> = cited.difference(&bib_keys).collect();
    assert!(
        missing.is_empty(),
        "citations in paper/paper.md missing from paper/paper.bib: {missing:?}"
    );

    let unused: Vec<&String> = bib_keys.difference(&cited).collect();
    assert!(
        unused.is_empty(),
        "BibTeX entries in paper/paper.bib not cited in paper/paper.md: {unused:?}"
    );

    for (key, entry) in &entries {
        let lower = entry.body.to_ascii_lowercase();
        assert!(lower.contains("title"), "BibTeX '{key}' missing title");
        if entry.entry_type == "article" {
            for field in ["author", "journal", "year", "doi"] {
                assert!(
                    lower.contains(field),
                    "BibTeX @article '{key}' missing required field '{field}'"
                );
            }
        } else {
            assert!(
                lower.contains("doi") || lower.contains("url"),
                "BibTeX @{} '{key}' missing doi or url",
                entry.entry_type
            );
        }
    }
}

#[test]
#[ignore = "requires local validation/calibration datasets excluded from public release"]
fn pub1_citation_cff_matches_workspace_version() {
    let cff = read_text("CITATION.cff");
    let version_line = format!("version: \"{}\"", env!("CARGO_PKG_VERSION"));
    for needle in [
        "cff-version: 1.2.0",
        "type: software",
        "title:",
        "authors:",
        "family-names: Karaduman",
        "given-names: Burhan",
        version_line.as_str(),
        "date-released:",
        "license: Apache-2.0",
        "repository-code:",
        "keywords:",
    ] {
        assert!(
            cff.contains(needle),
            "CITATION.cff missing expected metadata '{needle}'"
        );
    }
}

#[test]
#[ignore = "requires local validation/calibration datasets excluded from public release"]
fn pub1_paper_metrics_trace_to_verified_json_and_csv_outputs() {
    let paper = read_text("paper/paper.md");

    // a_lod0_vs_g4 from paper/figures/table_lod0_vs_g4.csv
    let lod0_csv = read_text("paper/figures/table_lod0_vs_g4.csv");
    let mut ref_int = 0.0_f64;
    let mut ref_full = 0.0_f64;
    let mut hold_int = 0.0_f64;
    let mut hold_full = 0.0_f64;
    for line in lod0_csv.lines().skip(1) {
        let cols: Vec<&str> = line.split(',').collect();
        if cols.len() < 9 {
            continue;
        }
        let di = cols[5].parse::<f64>().expect("d_interaction_pp").abs();
        let df = cols[8].parse::<f64>().expect("d_full_pp").abs();
        if cols[0] == "reference" {
            ref_int = ref_int.max(di);
            ref_full = ref_full.max(df);
        } else if cols[0] == "holdout" {
            hold_int = hold_int.max(di);
            hold_full = hold_full.max(df);
        }
    }

    // b_speed_accuracy from summary.csv and results_r2.json
    let speed_csv = read_text("validation/benchmarks/b_speed_accuracy/results/summary.csv");
    let mut us = [0.0_f64; 3];
    let mut tr_us = [0.0_f64; 3];
    for line in speed_csv.lines().skip(1) {
        let cols: Vec<&str> = line.split(',').collect();
        if cols.len() < 7 {
            continue;
        }
        let lod: usize = cols[0].parse().expect("lod index");
        us[lod] = cols[5].parse().expect("us_per_event");
        tr_us[lod] = cols[6].parse().expect("transport_us_per_event");
    }
    let b_r2 = read_json("validation/benchmarks/b_speed_accuracy/results_r2.json");
    let b_r3 = read_json("validation/benchmarks/b_speed_accuracy/results_r3.json");

    let c_res = read_json("validation/benchmarks/c_sipm_noise_open_data/result.json");
    let d_res = read_json("validation/benchmarks/d_cs137_resolution/result.json");
    let e_res = read_json("validation/benchmarks/e_ctr_lyso/result.json");
    let g_r2 = read_json("validation/benchmarks/g_shielding_narrow_beam/results_r2.json");
    let g_r3 = read_json("validation/benchmarks/g_shielding_narrow_beam/results_r3.json");
    let h_r2 = read_json("validation/benchmarks/h_shielding_build_up/results_r2.json");
    let h_r3 = read_json("validation/benchmarks/h_shielding_build_up/results_r3.json");
    let i_r2 = read_json("validation/benchmarks/i_dead_time_pileup/results_r2.json");
    let n_r2 = read_json("validation/benchmarks/n_highland_mcs_g4/results_r2.json");
    let n_r3 = read_json("validation/benchmarks/n_highland_mcs_g4/results_r3.json");
    let o_r2 = read_json("validation/benchmarks/o_poca_phantom/results_r2.json");
    let o_r3 = read_json("validation/benchmarks/o_poca_phantom/results_r3.json");
    let p_r3 = read_json("validation/benchmarks/p_hecht_ramo_fem/results_r3.json");
    let t_res = read_json("validation/benchmarks/t_optics_lod15/result.json");
    let u_res = read_json("validation/benchmarks/u_daq_dsp_tdc/result.json");
    let v_res = read_json("validation/benchmarks/v_opt_uq/result.json");
    let w_res = read_json("validation/benchmarks/w_radiation_aging/result.json");
    let x_res = read_json("validation/benchmarks/x_imaging_recon/result.json");
    let y_res = read_json("validation/benchmarks/y_neutron_psd/result.json");
    let z_res = read_json("validation/benchmarks/z_spectro_nuclide_id/result.json");
    let perf = read_json("validation/benchmarks/perf_regression.json");
    let calib = read_json("calibration/calibration_report.json");
    let v10 = read_json("docs/calibration/hamburg_v10_result.json");

    assert_eq!(w_res["all_pass"].as_bool(), Some(true));
    assert_eq!(perf["gate"]["fail"].as_bool(), Some(false));
    assert_eq!(
        o_r2["o4_posthoc"]["verdict"].as_str(),
        Some("FAIL (2 of 6 runs)")
    );
    assert_eq!(o_r3["verdict"].as_str(), Some("PASS"));
    assert_eq!(n_r3["verdict"].as_str(), Some("PASS"));
    assert_eq!(h_r3["verdict"].as_str(), Some("PASS"));
    assert_eq!(b_r3["verdict"].as_str(), Some("PASS"));
    assert_eq!(i_r2["verdict"].as_str(), Some("PASS"));
    assert_eq!(e_res["verdict"].as_str(), Some("PASS"));

    let bench_md = read_text("paper/figures/table_benchmarks.md");
    for fem_order in ["1.991", "2.000", "1.999"] {
        assert!(
            bench_md.contains(fem_order),
            "table_benchmarks.md missing FEM L2 order {fem_order}"
        );
        assert!(
            paper.contains(fem_order),
            "paper/paper.md missing FEM L2 order {fem_order}"
        );
    }

    let c1375 = &c_res["fits"]["dcr_s13360-1375cs_keysight"];
    let c3075 = &c_res["fits"]["dcr_s13360-3075cs_keysight"];
    let u1 = &u_res["u1_adc_snr_enob"];
    let u2s = &u_res["u2_trapezoid_bd_resolution"]["synthetic"];
    let u4 = &u_res["u4_muon_coinc_trigger"]["false_trigger_rate"]["three_of_four"];
    let vm = &v_res["metrics"];
    let w1b = &w_res["w1b_annealing_fit"];
    let x1_fwhm = &x_res["x1"]["fwhm_bins"];
    let zc = &z_res["acceptance_checks"];
    let c4_corner = &calib["results"][6]["finger_spectrum_and_linearity"]["corner_120ns_20c_5v"];
    let c4_lm = &c4_corner["exact_lm_output"];
    let c7_uhh = &calib["holdout_c7"]["holdout_results"]["uhh_sipm_systematic"];
    let c7_h2 = &c7_uhh["blind_validation"];
    let n2014_hv = &calib["results"][3];
    let n2014_tts = &calib["results"][4]["reproduced_df_calib"];

    let expected_tokens = [
        format!("{ref_int:.2} pp"),
        format!("{ref_full:.2} pp"),
        format!("{hold_int:.2} pp"),
        format!("{hold_full:.2} pp"),
        format!("{:.2}", us[0]),
        format!("{:.2}", us[1]),
        format!("{:.0}×", us[1] / us[0]),
        format!("{:.0}×", tr_us[1] / tr_us[0]),
        format!("{:.0}×", us[2] / us[0]),
        fmt_f64(&b_r2, "lod0_us_per_event", 3),
        fmt_f64(&b_r3["lod0"], "us_per_event", 3),
        fmt_f64(&b_r3["comparison"], "speedup_wall_vs_lod1", 2),
        fmt_f64(c1375, "chi2_ndf", 2),
        fmt_f64(c3075, "chi2_ndf", 1),
        fmt_f64(&d_res["model_lod0"], "fwhm_pct", 2),
        fmt_f64(&d_res["measured"], "readme_table2_fwhm_pct", 1),
        fmt_f64(&d_res, "abs_diff_vs_readme_pp", 2),
        fmt_f64(&e_res["model_lod0"], "le_ctr_fwhm_ps", 1),
        fmt_f64(&e_res["model_lod0"], "cfd_ctr_fwhm_ps", 1),
        fmt_f64(&g_r2, "loo_interpolation_rel_max", 5),
        fmt_f64(&g_r3, "loo_interpolation_rel_max", 4),
        fmt_f64(&g_r3, "loo_first_run_scheme_rel_max", 4),
        fmt_f64(&h_r2["cases"][0], "h1_log_rel_dev_max", 5),
        fmt_f64(&h_r2["cases"][1], "h1_log_rel_dev_max", 5),
        fmt_f64(&h_r2["cases"][2], "h1_log_rel_dev_max", 5),
        fmt_f64(&h_r3["h1"], "overall_max_log_rel_dev", 4),
        fmt_f64(&i_r2["i4"], "tau_rel_err_vs_paper_pct", 2),
        fmt_f64(&n_r2["ratio_range"], "max", 4),
        fmt_f64(&n_r3["ratio_range"], "min", 4),
        fmt_f64(&n_r3["ratio_range"], "max", 4),
        format!("{:.2e}", f64_at(&p_r3["p3"], "max_dEz_rel")),
        fmt_f64(&t_res["t1"], "lambertian_escape_frac_closed_form", 4),
        format!(
            "{:.2}",
            f64_at(&t_res["t3"], "optics_photons_per_s") / 1.0e6
        ),
        fmt_f64(u1, "ideal_sinad_max_abs_err_db", 3),
        fmt_f64(u1, "ideal_enob_max_abs_err_bits", 3),
        fmt_f64(u2s, "exp_bd_reduction_factor", 1),
        fmt_f64(u4, "suppression_2of4_to_3of4", 1),
        fmt_f64(vm, "v1_bo_branin_regret_vs_global", 5),
        fmt_f64(vm, "v1_bo_hartmann6_regret_vs_global", 4),
        vm["v3_pareto_front_size"].as_u64().unwrap().to_string(),
        fmt_f64(w1b, "tau_eff_120c_h", 1),
        fmt_f64(w1b, "chi2_per_ndf", 2),
        fmt_f64(w1b, "tau_rel_err", 4),
        fmt_f64(&x1_fwhm[0], "fwhm_bins", 2),
        fmt_f64(&x1_fwhm[2], "fwhm_bins", 2),
        fmt_f64(&x_res["x2"], "arm_fwhm_rad_measured", 4),
        fmt_f64(&x_res["x2"], "arm_fwhm_rad_analytic", 4),
        fmt_f64(&x_res["x3"], "poca_contrast_ratio", 1),
        fmt_f64(&y_res["y1_moderator_thermalization"], "max_rel_err", 5),
        fmt_f64(&y_res["y2_psd_fom_and_leakage"], "fom_min", 3),
        fmt_f64(&y_res["y3_tof_energy_recovery"], "recovered_rel_fwhm", 6),
        fmt_f64(&y_res["y3_tof_energy_recovery"], "mean_recovery_rel_err", 6),
        fmt_f64(&zc["z1_sensitivity"], "measured", 4),
        fmt_f64(&zc["z1_false_positive_rate"], "measured", 4),
        fmt_f64(&zc["z2_peak_area_max_rel_err"], "measured", 5),
        fmt_f64(&perf["crates"]["df-engine-lod0"], "wall_s", 3),
        fmt_f64(&perf["crates"]["df-cli"], "wall_s", 3),
        fmt_f64(&perf["crates"]["df-cli"], "peak_rss_mb", 1),
        fmt_f64(c4_lm, "gain_mv_ns", 4),
        fmt_f64(c4_lm, "chi2_ndf", 3),
        fmt_f64(&v10["corner"], "chi2_ndf", 2),
        format!("{:.2}", f64_at(c7_h2, "gain_120ns_rel_diff_pct").abs()),
        fmt_f64(c7_h2, "gain_60ns_rel_diff_pct", 2),
        fmt_f64(c7_h2, "slope_rel_diff_pct", 2),
        format!("{:.1}", f64_at(c7_h2, "dvbd_dt_rel_diff_pct").abs()),
        fmt_f64(n2014_hv, "fitted_gain_at_1000v_1e6", 4),
        fmt_f64(n2014_hv, "fitted_hv_exponent", 4),
        fmt_f64(n2014_tts, "effective_tts_sigma_ns", 3),
    ];

    for token in &expected_tokens {
        assert!(
            paper.contains(token.as_str()),
            "paper/paper.md missing JSON/CSV-derived metric '{token}'"
        );
    }
}

#[test]
#[ignore = "requires local validation/calibration datasets excluded from public release"]
fn pub1_datasets_v2_matches_all_verified_dataset_jsons_and_sha256s() {
    let datasets_v2 = read_text("docs/calibration/DATASETS_V2.md");
    let upper = datasets_v2.to_ascii_uppercase();
    for bad in ["TODO-KAYNAK", "TBD", "LOREM IPSUM"] {
        assert!(
            !upper.contains(bad),
            "DATASETS_V2.md contains forbidden placeholder '{bad}'"
        );
    }

    // DATA.1-DATA.3 are verified; DATA.4 has restricted Zenodo + GPL-3.0 OpenGamma qualitative reference.
    for needle in [
        "DATA.1",
        "eic_sipm_irradiation_14520936",
        "10.5281/zenodo.14520936",
        "DATA.2",
        "zenodo_psd_waveforms_7754573",
        "10.5281/zenodo.7754573",
        "DATA.3",
        "gate_pet_nema_3521034",
        "10.5281/zenodo.3522199",
        "DATA.4",
        "zenodo_csitl_sipm_23580810",
        "10.5281/zenodo.23580810",
        "ÖLÇÜLMEDİ",
    ] {
        assert!(
            datasets_v2.contains(needle),
            "DATASETS_V2.md missing expected DATA.1-DATA.4 token '{needle}'"
        );
    }

    let data1_sums =
        read_text("calibration/datasets/eic_sipm_irradiation_14520936/raw/SHA256SUMS.txt");
    let data1_lines = data1_sums.lines().filter(|l| !l.trim().is_empty()).count();
    assert_eq!(
        data1_lines, 97,
        "DATA.1 raw/SHA256SUMS.txt must pin 97 raw I-V files"
    );

    let ds_dir = repo_root().join("calibration/datasets");
    let mut verified_count = 0usize;
    let mut checked_hashes = 0usize;

    let mut entries: Vec<PathBuf> = fs::read_dir(&ds_dir)
        .expect("read calibration/datasets")
        .filter_map(|e| e.ok().map(|x| x.path()))
        .collect();
    entries.sort();

    for dir in entries {
        let json_path = dir.join("dataset.json");
        if !json_path.is_file() {
            continue;
        }
        let text = fs::read_to_string(&json_path)
            .unwrap_or_else(|e| panic!("read {}: {e}", json_path.display()));
        let ds: Value = serde_json::from_str(&text)
            .unwrap_or_else(|e| panic!("parse {}: {e}", json_path.display()));
        if ds["record_verified"].as_bool() != Some(true) {
            continue;
        }
        verified_count += 1;

        let id = ds["id"].as_str().expect("dataset id");
        assert!(
            datasets_v2.contains(id),
            "DATASETS_V2.md missing verified dataset id '{id}'"
        );

        if let Some(doi) = ds["doi"].as_str().filter(|s| !s.is_empty()) {
            assert!(
                datasets_v2.contains(doi),
                "DATASETS_V2.md missing verified DOI '{doi}' for '{id}'"
            );
        }

        let lic = ds["license"]["id"].as_str().expect("license.id");
        assert!(
            datasets_v2.contains(lic),
            "DATASETS_V2.md missing license '{lic}' for '{id}'"
        );

        if let Some(files) = ds["files"].as_array() {
            for file in files {
                if let Some(sha) = file["sha256"].as_str().filter(|s| !s.is_empty()) {
                    assert_eq!(sha.len(), 64, "invalid sha256 length in {id}");
                    assert!(
                        datasets_v2.contains(sha),
                        "DATASETS_V2.md missing verified SHA-256 '{sha}' for '{id}'"
                    );
                    checked_hashes += 1;
                }
            }
        }
    }

    assert!(
        verified_count >= 15,
        "expected >= 15 verified dataset.json entries, found {verified_count}"
    );
    assert!(
        checked_hashes >= 30,
        "expected >= 30 pinned SHA-256 digests verified, found {checked_hashes}"
    );
}
