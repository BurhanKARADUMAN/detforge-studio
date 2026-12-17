//! DOC.2 / DOC.4 / DOC.E3 / DOC.E7 / DOC.E8 / DOC.E9 / DOC.E10: Automated audit of the TR/EN manual HTML sources.
//!
//! Verifies:
//! 1. Every screenshot has a semantic `<figure class="shot-card">` with non-empty `alt`
//!    and a numbered `<figcaption class="shot-caption">` matching all 22 tabs in `ui/index.html`
//!    plus the 3D CAD Feature Tree panel view (`3d-feature-tree`, 23 figures per language);
//!    the "Nötron & PSD" / "Neutron & PSD" figure must reference `POST /api/neutron`, and
//!    the "İleri Spektroskopi & N42.42" / "Adv. Spectroscopy & N42.42" figure must
//!    reference `POST /api/spectro`.
//! 2. TR and EN manuals have strict structural parity (chapters, subsections, tables, row counts,
//!    KPI cards, cover cards, and screenshot order).
//! 3. Key numbers, release stamp (`DOC.2` + + `v1.0.0`), calibration registry (`#1-#31`), and
//!    component/file-type/CAD/E4-E11 references trace directly to their source files (`Cargo.toml`,
//!    `THIRD_PARTY_LICENSES.md`, `validation/benchmarks/`, `docs/calibration/`,
//!    `calibration/calibration_report.json`, `library/`, `examples/cad/`, `ui/cad3d.js`,
//!    `docs/manual/*.md`, and `df_server::filetypes::FILE_TYPES`). DOC.E9 numbers trace to
//!    `validation/benchmarks/y_neutron_psd/result.json`, DOC.E10 numbers trace to
//!    `validation/benchmarks/z_spectro_nuclide_id/result.json`, and numbers trace to
//!    `validation/benchmarks/perf_regression.json`.

use df_server::filetypes::FILE_TYPES;
use serde_json::Value;
use std::fs;
use std::path::PathBuf;

fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn read_text(rel: &str) -> String {
    let p = root().join(rel);
    fs::read_to_string(&p).unwrap_or_else(|e| panic!("failed to read {}: {e}", p.display()))
}

fn read_json(rel: &str) -> Value {
    let text = read_text(rel);
    serde_json::from_str(&text).unwrap_or_else(|e| panic!("failed to parse {rel}: {e}"))
}

fn f64_key(v: &Value, key: &str) -> f64 {
    v[key].as_f64().expect(key)
}

fn fmt_f64(v: &Value, key: &str, prec: usize) -> String {
    let val = f64_key(v, key);
    format!("{val:.prec$}")
}

fn extract_ui_tabs(ui_html: &str) -> Vec<String> {
    let mut tabs = Vec::new();
    let needle = "data-tab=\"";
    let mut rest = ui_html;
    while let Some(pos) = rest.find(needle) {
        let after = &rest[pos + needle.len()..];
        if let Some(end) = after.find('"') {
            tabs.push(after[..end].to_string());
            rest = &after[end + 1..];
        } else {
            break;
        }
    }
    tabs
}

fn extract_blocks<'a>(html: &'a str, open_tag: &str, close_tag: &str) -> Vec<&'a str> {
    let mut out = Vec::new();
    let mut rest = html;
    while let Some(start) = rest.find(open_tag) {
        let after = &rest[start + open_tag.len()..];
        let end = after
            .find(close_tag)
            .unwrap_or_else(|| panic!("unclosed {open_tag} (missing {close_tag})"));
        out.push(&after[..end]);
        rest = &after[end + close_tag.len()..];
    }
    out
}

fn strip_html_tags(fragment: &str) -> String {
    let mut out = String::with_capacity(fragment.len());
    let mut in_tag = false;
    for ch in fragment.chars() {
        match ch {
            '<' => {
                in_tag = true;
                out.push(' ');
            }
            '>' => {
                in_tag = false;
            }
            _ if !in_tag => out.push(ch),
            _ => {}
        }
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn table_row_counts(html: &str) -> Vec<usize> {
    extract_blocks(html, "<table", "</table>")
        .into_iter()
        .map(|tbl| tbl.matches("<tr").count())
        .collect()
}

fn expected_shots(tabs: &[String]) -> Vec<String> {
    let mut shots = Vec::with_capacity(tabs.len() + 1);
    if let Some((first, rest)) = tabs.split_first() {
        shots.push(first.clone());
        shots.push("3d-feature-tree".to_string());
        shots.extend(rest.iter().cloned());
    }
    shots
}

fn assert_manual_captions(html: &str, lang: &str, expected_shots: &[String]) {
    let figures = extract_blocks(html, "<figure class=\"shot-card\">", "</figure>");
    assert_eq!(
        figures.len(),
        expected_shots.len(),
        "{lang} manual figure count mismatch vs expected screenshots"
    );
    let prefix = if lang == "tr" { "Şekil" } else { "Figure" };
    for (idx, (fig, shot)) in figures.iter().zip(expected_shots.iter()).enumerate() {
        let num = idx + 1;
        let expected_src = format!("src=\"../screenshots/{lang}/tab_{shot}.png\"");
        assert!(
            fig.contains(&expected_src),
            "{lang} figure {num} missing expected image {expected_src}"
        );
        let alt_needle = "alt=\"";
        let alt_pos = fig
            .find(alt_needle)
            .unwrap_or_else(|| panic!("{lang} figure {num} (shot={shot}) missing alt attribute"));
        let alt_rest = &fig[alt_pos + alt_needle.len()..];
        let alt_end = alt_rest
            .find('"')
            .unwrap_or_else(|| panic!("{lang} figure {num} (shot={shot}) unterminated alt"));
        let alt_text = alt_rest[..alt_end].trim();
        assert!(
            !alt_text.is_empty(),
            "{lang} figure {num} (shot={shot}) has empty alt text"
        );

        let captions = extract_blocks(fig, "<figcaption class=\"shot-caption\">", "</figcaption>");
        assert_eq!(
            captions.len(),
            1,
            "{lang} figure {num} (shot={shot}) must have exactly one <figcaption class=\"shot-caption\">"
        );
        let cap_plain = strip_html_tags(captions[0]);
        let expected_prefix = format!("{prefix} {num} (");
        assert!(
            cap_plain.starts_with(&expected_prefix),
            "{lang} figure {num} (shot={shot}) caption should start with '{expected_prefix}', got '{cap_plain}'"
        );
        assert!(
            cap_plain.chars().count() >= 40,
            "{lang} figure {num} (shot={shot}) caption too short: '{cap_plain}'"
        );
    }
}

#[test]
#[ignore = "requires local validation/calibration datasets excluded from public release"]
fn doc3_manuals_have_captions_and_tr_en_parity() {
    let css_path = root().join("docs/pdf/src/manual.css");
    assert!(css_path.is_file(), "missing {}", css_path.display());
    assert!(
        root().join("tools/build_manuals.py").is_file(),
        "missing tools/build_manuals.py"
    );
    let build_py = read_text("tools/build_manuals.py");
    assert!(
        build_py.contains("\"3d-feature-tree\"") && build_py.contains("\"&cad=1\""),
        "tools/build_manuals.py must define the 3d-feature-tree (&cad=1) live capture"
    );
    assert!(
        build_py.contains("\"radiation\""),
        "tools/build_manuals.py must include the radiation tab live capture"
    );
    assert!(
        build_py.contains("\"imaging\""),
        "tools/build_manuals.py must include the imaging tab live capture"
    );
    assert!(
        build_py.contains("\"neutron\""),
        "tools/build_manuals.py must include the neutron tab live capture"
    );
    assert!(
        build_py.contains("\"spectro\""),
        "tools/build_manuals.py must include the spectro tab live capture"
    );

    let ui_html = read_text("ui/index.html");
    let tabs = extract_ui_tabs(&ui_html);
    assert_eq!(tabs.len(), 22, "expected 22 tabs in ui/index.html");
    let shots = expected_shots(&tabs);
    assert_eq!(shots.len(), 23, "expected 22 tabs + 3d-feature-tree shot");

    let tr = read_text("docs/pdf/src/DetForge_Kilavuz_TR.html");
    let en = read_text("docs/pdf/src/DetForge_Manual_EN.html");

    for (label, html) in [("TR", &tr), ("EN", &en)] {
        assert!(
            html.contains("href=\"manual.css\""),
            "{label} manual must link manual.css"
        );
        let upper = html.to_uppercase();
        for bad in ["TODO-KAYNAK", "TBD", "LOREM IPSUM"] {
            assert!(
                !upper.contains(bad),
                "{label} manual contains placeholder marker {bad}"
            );
        }
        for sec in 1..=9 {
            let anchor = format!("href=\"#sec{sec}\"");
            let id = format!("id=\"sec{sec}\"");
            assert!(html.contains(&anchor), "{label} missing TOC link {anchor}");
            assert!(html.contains(&id), "{label} missing section anchor {id}");
        }
    }

    assert_manual_captions(&tr, "tr", &shots);
    assert_manual_captions(&en, "en", &shots);

    // DOC.E9: the neutron tab figure must be captioned with its live API and manual.
    for (lang, html, head) in [
        ("tr", &tr, "Nötron &amp; PSD"),
        ("en", &en, "Neutron &amp; PSD"),
    ] {
        let figures = extract_blocks(html, "<figure class=\"shot-card\">", "</figure>");
        let fig = figures
            .iter()
            .find(|f| f.contains(&format!("src=\"../screenshots/{lang}/tab_neutron.png\"")))
            .unwrap_or_else(|| panic!("{lang} manual missing neutron tab figure"));
        for needle in [
            head,
            "data-tab=\"neutron\"",
            "POST /api/neutron",
            "psd_density",
            "<code>fom</code>",
            "moderator_scan",
            "y_neutron_psd",
            "docs/manual/notron-psd.md",
            "DOC.E9",
        ] {
            assert!(
                fig.contains(needle),
                "{lang} neutron figure missing '{needle}'"
            );
        }
    }

    // DOC.E10 / the spectro tab figure must be captioned with its live API, modes, benchmark, and manual.
    for (lang, html, head) in [
        ("tr", &tr, "İleri Spektroskopi &amp; N42.42"),
        ("en", &en, "Adv. Spectroscopy &amp; N42.42"),
    ] {
        let figures = extract_blocks(html, "<figure class=\"shot-card\">", "</figure>");
        let fig = figures
            .iter()
            .find(|f| f.contains(&format!("src=\"../screenshots/{lang}/tab_spectro.png\"")))
            .unwrap_or_else(|| panic!("{lang} manual missing spectro tab figure"));
        for needle in [
            head,
            "data-tab=\"spectro\"",
            "POST /api/spectro",
            "<code>analyze</code>",
            "<code>n42_import</code>",
            "<code>n42_export</code>",
            "<code>currie_mda</code>",
            "n42_nuclide_id",
            "z_spectro_nuclide_id",
            "docs/manual/ileri-spektroskopi.md",
            "DOC.E10",
        ] {
            assert!(
                fig.contains(needle),
                "{lang} spectro figure missing '{needle}'"
            );
        }
    }

    assert_eq!(
        tr.matches("class=\"chapter").count(),
        9,
        "TR chapter count mismatch"
    );
    assert_eq!(
        tr.matches("class=\"chapter").count(),
        en.matches("class=\"chapter").count(),
        "TR/EN chapter count mismatch"
    );
    assert_eq!(
        tr.matches("<h2>").count(),
        en.matches("<h2>").count(),
        "TR/EN <h2> count mismatch"
    );
    assert_eq!(
        tr.matches("<div class=\"kpi\">").count(),
        en.matches("<div class=\"kpi\">").count(),
        "TR/EN KPI count mismatch"
    );
    assert_eq!(
        tr.matches("<div class=\"cover-card\">").count(),
        en.matches("<div class=\"cover-card\">").count(),
        "TR/EN cover card count mismatch"
    );
    assert_eq!(
        table_row_counts(&tr),
        table_row_counts(&en),
        "TR/EN table count or per-table row count mismatch"
    );
}

#[test]
#[ignore = "requires local validation/calibration datasets excluded from public release"]
fn doc3_manuals_trace_numbers_and_references_to_sources() {
    let tr = read_text("docs/pdf/src/DetForge_Kilavuz_TR.html");
    let en = read_text("docs/pdf/src/DetForge_Manual_EN.html");

    let version_tag = format!("v{}", env!("CARGO_PKG_VERSION"));
    let cargo_toml = read_text("Cargo.toml");
    let crate_count = cargo_toml
        .lines()
        .filter(|line| line.trim().starts_with("\"crates/"))
        .count();
    assert!(
        crate_count >= 24,
        "unexpected workspace crate count: {crate_count}"
    );

    let licenses_md = read_text("THIRD_PARTY_LICENSES.md");
    assert!(
        licenses_md.contains("Third-party crates: 74."),
        "THIRD_PARTY_LICENSES.md crate count changed"
    );

    let tia_comp = read_json("library/circuits/tia_fast_ideal/component.json");
    let tia_id = tia_comp["id"]
        .as_str()
        .expect("tia_fast_ideal component id");

    let g_r2 = read_json("validation/benchmarks/g_shielding_narrow_beam/results_r2.json");
    let g_r3 = read_json("validation/benchmarks/g_shielding_narrow_beam/results_r3.json");
    let h_r2 = read_json("validation/benchmarks/h_shielding_build_up/results_r2.json");
    let p_r3 = read_json("validation/benchmarks/p_hecht_ramo_fem/results_r3.json");
    let b_r2 = read_json("validation/benchmarks/b_speed_accuracy/results_r2.json");
    let v10 = read_json("docs/calibration/hamburg_v10_result.json");
    let calib = read_json("calibration/calibration_report.json");

    let g_r2_loo = format!("{:.5}", g_r2["loo_interpolation_rel_max"].as_f64().unwrap());
    let g_r3_loo = format!("{:.4}", g_r3["loo_interpolation_rel_max"].as_f64().unwrap());
    let h_opt4 = format!(
        "{:.5}",
        h_r2["cases"][0]["h1_log_rel_dev_max"].as_f64().unwrap()
    );
    let h_opt3 = format!(
        "{:.5}",
        h_r2["cases"][1]["h1_log_rel_dev_max"].as_f64().unwrap()
    );
    let h_liv = format!(
        "{:.5}",
        h_r2["cases"][2]["h1_log_rel_dev_max"].as_f64().unwrap()
    );
    let p_face = format!("{:.2}", p_r3["p3"]["max_dEz_rel"].as_f64().unwrap() * 1.0e5);
    let b_us = format!("{:.3}", b_r2["lod0_us_per_event"].as_f64().unwrap());

    let v10_chi2 = format!("{:.2}", v10["corner"]["chi2_ndf"].as_f64().unwrap());
    let v10_dev = format!("{:.1}", v10["corner"]["max_dev_pct"].as_f64().unwrap());
    let v10_ndf = v10["corner"]["ndf"].as_u64().unwrap().to_string();
    let v10_pts = v10["corner"]["n_points_ge_5sigma"]
        .as_u64()
        .unwrap()
        .to_string();

    let n2014_hv = &calib["results"][3];
    let n2014_tts = &calib["results"][4];
    let n2014_dcr = &calib["results"][5];
    let ctr_c3 = &calib["results"][2];

    let gain_1000 = format!(
        "{:.4}",
        n2014_hv["fitted_gain_at_1000v_1e6"].as_f64().unwrap()
    );
    let hv_beta = format!("{:.4}", n2014_hv["fitted_hv_exponent"].as_f64().unwrap());
    let tts_eff = format!(
        "{:.3}",
        n2014_tts["reproduced_df_calib"]["effective_tts_sigma_ns"]
            .as_f64()
            .unwrap()
    );
    let dcr_10mv = format!(
        "{:.4}",
        n2014_dcr["steady_state_rates_hz"]["rate_10mv_quarter_spe"]["rate_hz"]
            .as_f64()
            .unwrap()
    );
    let dcr_log_0 = format!(
        "{:.2}",
        n2014_dcr["reproduced_df_calib"]["log_linear_uniform_rel_err"]["dcr_0mv_hz"]
            .as_f64()
            .unwrap()
    );
    let dcr_lin_0 = format!(
        "{:.3}",
        n2014_dcr["reproduced_df_calib"]["linear_space_ls"]["dcr_0mv_hz"]
            .as_f64()
            .unwrap()
    );
    let ctr_fwhm = format!("{:.2}", ctr_c3["cfd_ctr_fwhm_ps"].as_f64().unwrap());

    // DOC.E2: Hamburg #1, Benchmark d (BGO Cs-137), Holdout #2, and PCB engine.
    let bench_d = read_json("validation/benchmarks/d_cs137_resolution/result.json");
    let d_model_fwhm = format!("{:.2}", bench_d["model_lod0"]["fwhm_pct"].as_f64().unwrap());
    let d_meas_fwhm = format!(
        "{:.1}",
        bench_d["measured"]["readme_table2_fwhm_pct"]
            .as_f64()
            .unwrap()
    );
    let d_abs_pp = format!("{:.2}", bench_d["abs_diff_vs_readme_pp"].as_f64().unwrap());

    let c4_res = &calib["results"][6];
    let c4_gain = format!(
        "{:.4}",
        c4_res["finger_spectrum_and_linearity"]["corner_120ns_20c_5v"]["exact_lm_output"]
            ["gain_mv_ns"]
            .as_f64()
            .unwrap()
    );
    let c4_slope = format!(
        "{:.4}",
        c4_res["finger_spectrum_and_linearity"]["matrix_20c_gain_overvoltage_120ns"]
            ["exact_lm_output"]["slope_mv_ns_per_v"]
            .as_f64()
            .unwrap()
    );
    let c4_dvbd = format!(
        "{:.3}",
        c4_res["breakdown_voltage_vs_temp"]["dv_bd_dt_mv_per_k"]
            .as_f64()
            .unwrap()
    );
    let c7_h2 = &calib["holdout_c7"]["holdout_results"]["uhh_sipm_systematic"]["blind_validation"];
    let c7_rel_120 = format!(
        "{:.2}",
        c7_h2["gain_120ns_rel_diff_pct"].as_f64().unwrap().abs()
    );
    let c7_dvbd_meas = format!("{:.3}", c7_h2["dvbd_dt_meas_mv_k"].as_f64().unwrap());

    // DOC.E3: 3D CAD engine schemas, examples, API routes, and WebGL1 UI.
    let cad_csg = read_json("examples/cad/collimator_housing.dfcad.json");
    let cad_csg_schema = cad_csg["schema_version"]
        .as_str()
        .expect("collimator_housing.dfcad.json schema_version");
    let cad_tree = read_json("examples/cad/scintillator_array_housing.dfcad_tree.json");
    let cad_tree_schema = cad_tree["schema_version"]
        .as_str()
        .expect("scintillator_array_housing.dfcad_tree.json schema_version");
    let cad_tree_steps = cad_tree["features"]
        .as_array()
        .expect("scintillator_array_housing.dfcad_tree.json features")
        .len();
    assert_eq!(cad_tree_steps, 12, "unexpected CAD feature tree step count");
    let cad_tree_params = cad_tree["parameters"]
        .as_object()
        .expect("scintillator_array_housing.dfcad_tree.json parameters")
        .len();
    assert_eq!(
        cad_tree_params, 18,
        "unexpected CAD feature tree parameter count"
    );
    assert!(
        root()
            .join("examples/assembly_example.dfproj.json")
            .is_file(),
        "missing examples/assembly_example.dfproj.json"
    );
    assert!(root().join("ui/cad3d.js").is_file(), "missing ui/cad3d.js");
    assert!(
        root().join("docs/manual/cad.md").is_file(),
        "missing docs/manual/cad.md"
    );

    // DOC.E7: Radiation damage & ageing benchmark, manual, example, and API references.
    let bench_w = read_json("validation/benchmarks/w_radiation_aging/result.json");
    assert_eq!(
        bench_w["all_pass"].as_bool(),
        Some(true),
        "w_radiation_aging all_pass must be true after w1a (#18553) and w1b (V=40V arXiv:2503.14622)"
    );
    let w_tau_h = format!(
        "{:.1}",
        bench_w["w1b_annealing_fit"]["tau_eff_120c_h"]
            .as_f64()
            .expect("w1b tau_eff_120c_h")
    );
    let w_chi2 = format!(
        "{:.2}",
        bench_w["w1b_annealing_fit"]["chi2_per_ndf"]
            .as_f64()
            .expect("w1b chi2_per_ndf")
    );
    let w_tau_rel = format!(
        "{:.4}",
        bench_w["w1b_annealing_fit"]["tau_rel_err"]
            .as_f64()
            .expect("w1b tau_rel_err")
    );
    assert!(
        root().join("docs/manual/radyasyon-yaslanma.md").is_file(),
        "missing docs/manual/radyasyon-yaslanma.md"
    );
    assert!(
        root()
            .join("crates/df-radiation/examples/aging_5yr_lyso_sipm.rs")
            .is_file(),
        "missing crates/df-radiation/examples/aging_5yr_lyso_sipm.rs"
    );

    // DOC.2: Full E4-E6 & E8 benchmarks (t, u, v, x), dataset registry (#1-#31), and release stamp.
    let bench_t = read_json("validation/benchmarks/t_optics_lod15/result.json");
    let t1 = &bench_t["t1"];
    let t3 = &bench_t["t3"];
    assert_eq!(t1["verdict"].as_str(), Some("PASS"));
    assert_eq!(bench_t["t2"]["verdict"].as_str(), Some("PASS"));
    assert_eq!(t3["verdict"].as_str(), Some("PASS"));
    let t_n_lyso = fmt_f64(t1, "n_lyso", 2);
    let t_escape = fmt_f64(t1, "lambertian_escape_frac_closed_form", 4);
    let t_mphotons_s = format!("{:.2}", f64_key(t3, "optics_photons_per_s") / 1.0e6);

    let bench_u = read_json("validation/benchmarks/u_daq_dsp_tdc/result.json");
    let u1 = &bench_u["u1_adc_snr_enob"];
    let u2 = &bench_u["u2_trapezoid_bd_resolution"];
    let u2_syn = &u2["synthetic"];
    let u3 = &bench_u["u3_dcfd_tdc_crlb"];
    let u4_3of4 = &bench_u["u4_muon_coinc_trigger"]["false_trigger_rate"]["three_of_four"];
    assert_eq!(u1["verdict"].as_str(), Some("PASS"));
    assert_eq!(u2["verdict_e54_real_waveforms"].as_str(), Some("PASS"));
    let u_sinad = fmt_f64(u1, "ideal_sinad_max_abs_err_db", 3);
    let u_enob = fmt_f64(u1, "ideal_enob_max_abs_err_bits", 3);
    let u_bd_red = fmt_f64(u2_syn, "exp_bd_reduction_factor", 1);
    let u_tri_trap = fmt_f64(u2_syn, "tri_to_trap_fwhm_ratio", 2);
    let u_led_walk = fmt_f64(u3, "led_noiseless_walk_ps", 0);
    let u_supp = fmt_f64(u4_3of4, "suppression_2of4_to_3of4", 1);

    let bench_v = read_json("validation/benchmarks/v_opt_uq/result.json");
    assert_eq!(bench_v["criteria_status"].as_str(), Some("all passed"));
    let vm = &bench_v["metrics"];
    let v_branin = fmt_f64(vm, "v1_bo_branin_regret_vs_global", 5);
    let v_hartmann = fmt_f64(vm, "v1_bo_hartmann6_regret_vs_global", 4);
    let v_ctr = fmt_f64(vm, "v3_ctr_pct_at_design", 2);
    let v_res = fmt_f64(vm, "v3_resolution_pct_at_design", 2);
    let v_pareto = vm["v3_pareto_front_size"].as_u64().unwrap().to_string();

    // DOC.E8: Imaging & tomography benchmark, manual, example, and API references.
    let bench_x = read_json("validation/benchmarks/x_imaging_recon/result.json");
    assert_eq!(bench_x["verdict"].as_str(), Some("PASS"));
    assert_eq!(bench_x["x1"]["verdict"].as_str(), Some("PASS"));
    assert_eq!(bench_x["x2"]["verdict"].as_str(), Some("PASS"));
    assert_eq!(bench_x["x3"]["verdict"].as_str(), Some("PASS"));
    let x1_fwhm = &bench_x["x1"]["fwhm_bins"];
    let x_fwhm_ramlak = fmt_f64(&x1_fwhm[0], "fwhm_bins", 2);
    let x_fwhm_sl = fmt_f64(&x1_fwhm[1], "fwhm_bins", 2);
    let x_fwhm_hann = fmt_f64(&x1_fwhm[2], "fwhm_bins", 2);
    let x_fwhm_osem = fmt_f64(&x1_fwhm[3], "fwhm_bins", 2);
    let x1_act = &bench_x["x1"]["activity_rel_err"];
    let x_act_ramlak = format!("{:.2}", f64_key(&x1_act[0], "rel_err") * 100.0);
    let x_act_sl = format!("{:.2}", f64_key(&x1_act[1], "rel_err") * 100.0);
    let x_act_hann = format!("{:.2}", f64_key(&x1_act[2], "rel_err") * 100.0);
    let x_act_osem = format!("{:.2e}", f64_key(&x1_act[3], "rel_err"));
    let x_arm_meas = fmt_f64(&bench_x["x2"], "arm_fwhm_rad_measured", 4);
    let x_arm_ana = fmt_f64(&bench_x["x2"], "arm_fwhm_rad_analytic", 4);
    let x_arm_rel = format!(
        "{:.2}",
        f64_key(&bench_x["x2"], "arm_fwhm_rel_diff") * 100.0
    );
    let x_arm_bias = fmt_f64(&bench_x["x2"], "mean_bias_rad", 5);
    let x_poca = fmt_f64(&bench_x["x3"], "poca_contrast_ratio", 1);
    assert!(
        root().join("docs/manual/goruntuleme.md").is_file(),
        "missing docs/manual/goruntuleme.md"
    );
    assert!(
        root()
            .join("crates/df-imaging/examples/pet_osem_phantom.rs")
            .is_file(),
        "missing crates/df-imaging/examples/pet_osem_phantom.rs"
    );
    assert!(
        root()
            .join("validation/benchmarks/x_imaging_recon/benchmark.json")
            .is_file(),
        "missing validation/benchmarks/x_imaging_recon/benchmark.json"
    );

    // DOC.E9: Neutron transport & PSD benchmark, manual, example, and API references.
    let bench_y = read_json("validation/benchmarks/y_neutron_psd/result.json");
    assert_eq!(bench_y["id"].as_str(), Some("y_neutron_psd"));
    assert_eq!(
        bench_y["acceptance_checks"]["y1_bonner_sphere_response"]["status"].as_str(),
        Some("PASS"),
        "y1 Bonner sphere response must pass analytic HDPE age-diffusion monotonicity check"
    );
    let y1 = &bench_y["y1_moderator_thermalization"];
    let y2 = &bench_y["y2_psd_fom_and_leakage"];
    let y3 = &bench_y["y3_tof_energy_recovery"];
    let y_therm = fmt_f64(y1, "max_rel_err", 5);
    let y_fom_min = fmt_f64(y2, "fom_min", 3);
    let y_fom_std = fmt_f64(y2, "fom_batch_rel_std", 5);
    let y_tof_fwhm = fmt_f64(y3, "recovered_rel_fwhm", 6);
    let y_tof_err = fmt_f64(y3, "mean_recovery_rel_err", 6);
    let y_tof_mean = fmt_f64(y3, "recovered_mean_mev", 4);
    let y_tof_t = fmt_f64(y3, "true_flight_time_ns", 2);
    let y_seed = bench_y["determinism"]["seed_base"]
        .as_u64()
        .expect("y seed_base")
        .to_string();
    for rel in [
        "docs/manual/notron-psd.md",
        "crates/df-neutron/examples/ej309_psd_fom.rs",
        "validation/benchmarks/y_neutron_psd/benchmark.json",
        "crates/df-server/src/neutron_api.rs",
    ] {
        assert!(root().join(rel).is_file(), "missing {rel}");
    }

    // DOC.E10: Advanced Spectroscopy & ANSI N42.42 benchmark, manual, example, and API references.
    let bench_z = read_json("validation/benchmarks/z_spectro_nuclide_id/result.json");
    assert_eq!(bench_z["id"].as_str(), Some("z_spectro_nuclide_id"));
    assert_eq!(
        bench_z["all_pass"].as_bool(),
        Some(true),
        "z_spectro_nuclide_id synthetic checks must pass"
    );
    let z_checks = &bench_z["acceptance_checks"];
    assert_eq!(
        z_checks["z3_roundtrip_identical"]["pass"].as_bool(),
        Some(true)
    );
    assert_eq!(
        z_checks["z3_malformed_rejected"]["pass"].as_bool(),
        Some(true)
    );
    let z_peaks = &bench_z["z2_overlapping_peak_areas"]["per_peak"];
    let z_sens = fmt_f64(&z_checks["z1_sensitivity"], "measured", 4);
    let z_fpr = fmt_f64(&z_checks["z1_false_positive_rate"], "measured", 4);
    let z_area_max = fmt_f64(&z_checks["z2_peak_area_max_rel_err"], "measured", 5);
    let z_area_cs = fmt_f64(&z_peaks[0], "rel_err", 5);
    let z_area_co1 = fmt_f64(&z_peaks[1], "rel_err", 5);
    let z_seed = bench_z["determinism"]["seed_base"]
        .as_u64()
        .expect("z seed_base")
        .to_string();
    for rel in [
        "docs/manual/ileri-spektroskopi.md",
        "crates/df-spectro/examples/n42_nuclide_id.rs",
        "validation/benchmarks/z_spectro_nuclide_id/benchmark.json",
        "crates/df-server/src/spectro_api.rs",
    ] {
        assert!(root().join(rel).is_file(), "missing {rel}");
    }

    // / Performance regression suite artifact and release audit metadata.
    let perf = read_json("validation/benchmarks/perf_regression.json");
    assert_eq!(
        perf["gate"]["fail"].as_bool(),
        Some(false),
        "perf_regression.json gate.fail must be false"
    );
    let perf_lod0_s = fmt_f64(&perf["crates"]["df-engine-lod0"], "wall_s", 3);
    let perf_cli_s = fmt_f64(&perf["crates"]["df-cli"], "wall_s", 3);
    let perf_cli_rss = fmt_f64(&perf["crates"]["df-cli"], "peak_rss_mb", 1);
    for rel in [
        "tools/bench_perf_suite.py",
        "crates/df-cli/src/batch.rs",
        "crates/df-schema/src/migrate.rs",
        "docs/AUDIT.md",
        "docs/VALIDATION.md",
    ] {
        assert!(root().join(rel).is_file(), "missing {rel}");
    }

    let required_tokens = [
        version_tag.as_str(),
        "DOC.2",
        "74 ",
        tia_id,
        g_r2_loo.as_str(),
        g_r3_loo.as_str(),
        h_opt4.as_str(),
        h_opt3.as_str(),
        h_liv.as_str(),
        p_face.as_str(),
        b_us.as_str(),
        v10_chi2.as_str(),
        v10_dev.as_str(),
        v10_ndf.as_str(),
        v10_pts.as_str(),
        gain_1000.as_str(),
        hv_beta.as_str(),
        tts_eff.as_str(),
        dcr_10mv.as_str(),
        dcr_log_0.as_str(),
        dcr_lin_0.as_str(),
        ctr_fwhm.as_str(),
        d_model_fwhm.as_str(),
        d_meas_fwhm.as_str(),
        d_abs_pp.as_str(),
        c4_gain.as_str(),
        c4_slope.as_str(),
        c4_dvbd.as_str(),
        c7_rel_120.as_str(),
        c7_dvbd_meas.as_str(),
        "E2.1",
        "E2.8",
        "RS-274X",
        "DRC-SHORT",
        "23926171",
        "10.5281/zenodo.6566804",
        "Okapi BM25",
        "127.0.0.1:11434",
        "qwen2.5:7b",
        "/api/assistant-ask",
        "/api/assistant-guide",
        "asistan.md",
        "DOC.E3",
        "E3.1",
        "E3.3",
        "E3.6",
        cad_csg_schema,
        cad_tree_schema,
        "collimator_housing.dfcad.json",
        "scintillator_array_housing.dfcad_tree.json",
        "assembly_example.dfproj.json",
        "df-studio assembly",
        "/api/cad-feature-trees",
        "/api/cad-feature-tree",
        "ui/cad3d.js",
        "WebGL1",
        "#featureTreePanel",
        "docs/manual/cad.md",
        "DOC.E6",
        "E6.5",
        "optimizasyon-uq.md",
        "v_opt_uq",
        "DOC.E7",
        "E7.1",
        "E7.5",
        "df-radiation",
        "POST /api/radiation",
        "aging_5yr_lyso_sipm",
        "docs/manual/radyasyon-yaslanma.md",
        "w_radiation_aging",
        "14520936",
        w_tau_h.as_str(),
        w_chi2.as_str(),
        w_tau_rel.as_str(),
        "K59",
        "t_optics_lod15",
        t_n_lyso.as_str(),
        t_escape.as_str(),
        t_mphotons_s.as_str(),
        "docs/manual/optik-lod15.md",
        "POST /api/optics",
        "u_daq_dsp_tdc",
        u_sinad.as_str(),
        u_enob.as_str(),
        u_bd_red.as_str(),
        u_tri_trap.as_str(),
        u_led_walk.as_str(),
        u_supp.as_str(),
        "docs/manual/daq-dsp.md",
        "POST /api/daq",
        v_branin.as_str(),
        v_hartmann.as_str(),
        v_ctr.as_str(),
        v_res.as_str(),
        v_pareto.as_str(),
        "POST /api/opt",
        "DOC.E8",
        "E8.1",
        "E8.4",
        "df-imaging",
        "pet_osem_phantom",
        "shepp_logan_2d",
        "fbp2d",
        "osem2d",
        "muon3d",
        "x_imaging_recon",
        x_fwhm_ramlak.as_str(),
        x_fwhm_sl.as_str(),
        x_fwhm_hann.as_str(),
        x_fwhm_osem.as_str(),
        x_act_ramlak.as_str(),
        x_act_sl.as_str(),
        x_act_hann.as_str(),
        x_act_osem.as_str(),
        x_arm_meas.as_str(),
        x_arm_ana.as_str(),
        x_arm_rel.as_str(),
        x_arm_bias.as_str(),
        x_poca.as_str(),
        "docs/manual/goruntuleme.md",
        "POST /api/imaging",
        "df-neutron",
        "DOC.E9",
        "E9.1",
        "E9.2",
        "E9.3",
        "E9.4",
        "POST /api/neutron",
        "ej309_psd_fom",
        "y_neutron_psd",
        "y_neutron_psd/benchmark.json",
        "y_neutron_psd/result.json",
        "docs/manual/notron-psd.md",
        "field::separate",
        "Bonner",
        y_therm.as_str(),
        y_fom_min.as_str(),
        y_fom_std.as_str(),
        y_tof_fwhm.as_str(),
        y_tof_err.as_str(),
        y_tof_mean.as_str(),
        y_tof_t.as_str(),
        y_seed.as_str(),
        "df-spectro",
        "DOC.E10",
        "E10.1",
        "E10.2",
        "E10.3",
        "E10.4",
        "POST /api/spectro",
        "n42_nuclide_id",
        "z_spectro_nuclide_id",
        "validation/benchmarks/z_spectro_nuclide_id/benchmark.json",
        "z_spectro_nuclide_id/result.json",
        "docs/manual/ileri-spektroskopi.md",
        z_sens.as_str(),
        z_fpr.as_str(),
        z_area_max.as_str(),
        z_area_cs.as_str(),
        z_area_co1.as_str(),
        z_seed.as_str(),
        "scint_fibre_fastsim_optics",
        "xie_siamese_timing_waveforms",
        "conca_digital_sipm_tdc_figs",
        "eic_sipm_irradiation_14520936",
        "#1–#31",
        "G1",
        "E11.1",
        "E11.2",
        "E11.3",
        "E11.4",
        "df-studio batch",
        "perf_regression.json",
        "detforge.perf_regression/v2",
        perf_lod0_s.as_str(),
        perf_cli_s.as_str(),
        perf_cli_rss.as_str(),
    ];

    for (label, html) in [("TR", &tr), ("EN", &en)] {
        for token in required_tokens {
            assert!(
                html.contains(token),
                "{label} manual missing source-verified token '{token}'"
            );
        }
        for ft in FILE_TYPES.iter().filter(|t| t.status == "supported") {
            assert!(
                html.contains(ft.example),
                "{label} manual missing supported file example '{}' ({})",
                ft.example,
                ft.id
            );
        }
    }

    let tr_crates = format!("{crate_count} Crate");
    let en_crates = format!("{crate_count} Crates");
    assert!(tr.contains(&tr_crates), "TR manual missing '{tr_crates}'");
    assert!(en.contains(&en_crates), "EN manual missing '{en_crates}'");
}
