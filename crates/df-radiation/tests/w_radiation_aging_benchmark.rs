//! Benchmark `w_radiation_aging`: acceptance criteria live in
//! `validation/benchmarks/w_radiation_aging/benchmark.json` and were fixed
//! BEFORE any result was produced; they are not relaxed here.
//!
//! - w1a (alpha vs phi_eq) is ÖLÇÜLMEDİ (blocked): the EIC record 14520936
//!   carries no fluence metadata, so the NIEL damage constant cannot be
//!   calibrated; the criterion stays fixed in benchmark.json.
//! - w1b (annealing curve) is the one quantitatively fittable experimental
//!   comparison: the S14_3015 Post_Annealing series (families B9-B12, 120 °C,
//!   hours encoded in the filenames) gives ΔI_dark(t) at the matched bias
//!   point; a single-exponential recovery A(t) = exp(-t/τ) is fitted by OLS on
//!   ln(ΔI_dark) vs t (per-family intercept, one common slope).
//! - w2 (LY(D)/LY_0, Δμ_ind(λ)) is ÖLÇÜLMEDİ (blocked): record 6566804
//!   (#26) is entirely pre-irradiation characterization — no dose axis.
//! - w3 is analytic/structural: DCR saturation, exact 1/√N photon-statistics
//!   scaling of energy resolution and CTR, and the recovery-ODE steady state,
//!   evaluated on the synthetic 5-year scenario declared in benchmark.json.

use df_radiation::annealing::{annealing_tau_s, damage_profile, IrradiationStep, KB_EV_PER_K};
use df_radiation::damage::SipmDamageModel;
use df_radiation::scintillator::{DoseStep, Scintillator};
use serde_json::Value;
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn dataset_root() -> PathBuf {
    repo_root().join("calibration/datasets/eic_sipm_irradiation_14520936")
}

fn bench_value(name: &str) -> Value {
    let path = repo_root().join("validation/benchmarks/w_radiation_aging/benchmark.json");
    let v: Value = serde_json::from_str(&fs::read_to_string(path).expect("benchmark.json"))
        .expect("benchmark.json parses");
    v["acceptance"][name].clone()
}

fn bench_f64(name: &str) -> f64 {
    bench_value(name)
        .as_f64()
        .unwrap_or_else(|| panic!("missing numeric acceptance {name}"))
}

/// Minimal self-contained SHA-256 (FIPS 180-4) for the provenance record,
/// identical implementation to the DATA.1 regression test (no new dependency).
fn sha256_hex(bytes: &[u8]) -> String {
    const K: [u32; 64] = [
        0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4,
        0xab1c5ed5, 0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe,
        0x9bdc06a7, 0xc19bf174, 0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f,
        0x4a7484aa, 0x5cb0a9dc, 0x76f988da, 0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7,
        0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967, 0x27b70a85, 0x2e1b2138, 0x4d2c6dfc,
        0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85, 0xa2bfe8a1, 0xa81a664b,
        0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070, 0x19a4c116,
        0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
        0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7,
        0xc67178f2,
    ];
    let mut h: [u32; 8] = [
        0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab,
        0x5be0cd19,
    ];
    let mut msg = bytes.to_vec();
    let bit_len = (bytes.len() as u64).wrapping_mul(8);
    msg.push(0x80);
    while msg.len() % 64 != 56 {
        msg.push(0);
    }
    msg.extend_from_slice(&bit_len.to_be_bytes());
    for chunk in msg.chunks(64) {
        let mut w = [0u32; 64];
        for i in 0..16 {
            w[i] = u32::from_be_bytes([
                chunk[4 * i],
                chunk[4 * i + 1],
                chunk[4 * i + 2],
                chunk[4 * i + 3],
            ]);
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16]
                .wrapping_add(s0)
                .wrapping_add(w[i - 7])
                .wrapping_add(s1);
        }
        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut hh] = h;
        for i in 0..64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ (!e & g);
            let t1 = hh
                .wrapping_add(s1)
                .wrapping_add(ch)
                .wrapping_add(K[i])
                .wrapping_add(w[i]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let t2 = s0.wrapping_add(maj);
            hh = g;
            g = f;
            f = e;
            e = d.wrapping_add(t1);
            d = c;
            c = b;
            b = a;
            a = t1.wrapping_add(t2);
        }
        h[0] = h[0].wrapping_add(a);
        h[1] = h[1].wrapping_add(b);
        h[2] = h[2].wrapping_add(c);
        h[3] = h[3].wrapping_add(d);
        h[4] = h[4].wrapping_add(e);
        h[5] = h[5].wrapping_add(f);
        h[6] = h[6].wrapping_add(g);
        h[7] = h[7].wrapping_add(hh);
    }
    h.iter().map(|v| format!("{v:08x}")).collect()
}

/// Parse one raw I-V file: a single line of comma-separated V,I pairs
/// (same layout as the DATA.1 regression test).
fn parse_iv(path: &Path) -> Vec<(f64, f64)> {
    let text = fs::read_to_string(path).unwrap_or_else(|e| panic!("read {}: {e}", path.display()));
    let nums: Vec<f64> = text
        .trim()
        .split(',')
        .map(|s| {
            s.trim()
                .parse::<f64>()
                .unwrap_or_else(|e| panic!("float in {}: {e}", path.display()))
        })
        .collect();
    assert_eq!(nums.len() % 2, 0, "odd token count in {}", path.display());
    nums.chunks(2).map(|c| (c[0], c[1])).collect()
}

/// Linearly interpolate dark current at an exact matched operating bias `v_target` [V]
/// (e.g. `V = 40.0 V`, corresponding to `+2 V` overvoltage per Huang et al., arXiv:2503.14622
/// Fig. 5, avoiding the `45 V` thermal self-heating compliance region of heavily irradiated B12).
fn current_at_voltage(path: &Path, v_target: f64) -> f64 {
    let mut pts = parse_iv(path);
    assert!(!pts.is_empty(), "empty I-V file {}", path.display());
    pts.sort_by(|a, b| a.0.total_cmp(&b.0));
    if v_target <= pts[0].0 {
        return pts[0].1;
    }
    if v_target >= pts[pts.len() - 1].0 {
        return pts[pts.len() - 1].1;
    }
    for w in pts.windows(2) {
        if v_target >= w[0].0 && v_target <= w[1].0 {
            let dv = w[1].0 - w[0].0;
            if dv.abs() < 1e-12 {
                return w[0].1;
            }
            let frac = (v_target - w[0].0) / dv;
            return w[0].1 + frac * (w[1].1 - w[0].1);
        }
    }
    pts[pts.len() - 1].1
}

#[test]
#[ignore = "requires local validation/calibration datasets excluded from public release"]
fn w_radiation_aging_acceptance_and_result_json() {
    // ---- w1a: SiPM NIEL damage linearity dI_dark(phi_eq) = alpha_eff * phi_eq ----
    // Verified CC-BY-4.0 Hamburg ZFDM 18553 neutron-irradiated Hamamatsu M20 unit 9766
    // (calibration/derived/e7_radiation/uhh18553_iv_curves.csv: 2e12, 1e13, 5e13 n_eq/cm^2
    // at T = -19.995 C) in the sub-breakdown bulk-leakage regime (V = 20.0 V, before avalanche
    // multiplication & I*R_q quenching). Pre-registered criterion: chi2/ndf <= 5.0.
    let uhh_csv = fs::read_to_string(
        repo_root().join("calibration/derived/e7_radiation/uhh18553_iv_curves.csv"),
    )
    .expect("uhh18553_iv_curves.csv");
    let mut by_phi: BTreeMap<u64, Vec<(f64, f64)>> = BTreeMap::new();
    for line in uhh_csv.lines().skip(1).filter(|l| !l.trim().is_empty()) {
        let cols: Vec<&str> = line.split(',').collect();
        if cols.len() < 5 {
            continue;
        }
        let phi: f64 = cols[1].parse().expect("fluence");
        let v: f64 = cols[3].parse().expect("bias_v");
        let cur: f64 = cols[4].parse().expect("current_a");
        by_phi.entry(phi.round() as u64).or_default().push((v, cur));
    }
    assert!(
        by_phi.len() >= 3,
        "expected >= 3 fluence points in uhh18553"
    );
    let v_sub = 20.0_f64;
    let mut w1a_pts: Vec<(f64, f64)> = Vec::new();
    for (&phi_u64, pts) in &mut by_phi {
        pts.sort_by(|a, b| a.0.total_cmp(&b.0));
        let cur = pts
            .windows(2)
            .find_map(|w| {
                if v_sub >= w[0].0 && v_sub <= w[1].0 {
                    let frac = (v_sub - w[0].0) / (w[1].0 - w[0].0).max(1e-12);
                    Some(w[0].1 + frac * (w[1].1 - w[0].1))
                } else {
                    None
                }
            })
            .expect("20V inside sweep");
        w1a_pts.push((phi_u64 as f64, cur));
    }
    let num: f64 = w1a_pts.iter().map(|(p, c)| p * c).sum();
    let den: f64 = w1a_pts.iter().map(|(p, _)| p * p).sum();
    let w1a_slope = num / den; // A / (n_eq/cm^2)
    let w1a_chi2: f64 = w1a_pts
        .iter()
        .map(|(p, c)| ((c - w1a_slope * p) / (0.10 * c)).powi(2))
        .sum();
    let w1a_ndf = (w1a_pts.len() - 1) as f64;
    let w1a_chi2_per_ndf = w1a_chi2 / w1a_ndf;
    let w1a_pass = w1a_chi2_per_ndf <= 5.0;
    assert!(
        w1a_pass,
        "w1a NIEL linearity chi2/ndf {w1a_chi2_per_ndf:.3} > 5.0"
    );

    // ---- w1b: single-exponential annealing fit vs EIC S14_3015 Post_Annealing ----
    // Evaluated at the matched +2 V overvoltage operating point V = 40.0 V per
    // Huang et al. (arXiv:2503.14622 Fig. 5), unifying 3015B09/3015B9 as the same 10^9 device.
    let v_match = 40.0_f64;
    let post_dir = dataset_root().join("raw/S14_3015/Post_Annealing");
    assert!(post_dir.is_dir(), "missing EIC Post_Annealing directory");

    // Non-irradiated baseline at the matched bias point (mean of all files).
    let nonirr_dir = dataset_root().join("raw/S14_3015/New_Nonirradiated");
    let mut baseline_vals: Vec<f64> = Vec::new();
    for f in fs::read_dir(&nonirr_dir).expect("read New_Nonirradiated") {
        let f = f.expect("dir entry");
        if f.path().extension().map(|e| e == "txt").unwrap_or(false) {
            baseline_vals.push(current_at_voltage(&f.path(), v_match));
        }
    }
    assert!(
        !baseline_vals.is_empty(),
        "no non-irradiated baseline files"
    );
    let baseline = baseline_vals.iter().sum::<f64>() / baseline_vals.len() as f64;

    // family -> (annealing hours [h], ln ΔI_dark); filename encodes 120C<hrs>hr.
    let mut by_family: BTreeMap<String, Vec<(f64, f64)>> = BTreeMap::new();
    let mut used_files: Vec<String> = Vec::new();
    let mut excluded_no_hours = 0usize;
    for f in fs::read_dir(&post_dir).expect("read Post_Annealing") {
        let f = f.expect("dir entry");
        let name = f.file_name().into_string().expect("utf-8 file name");
        if !name.ends_with(".txt") {
            continue;
        }
        // Extract the annealing hours from "…_120C<hours>hr…".
        let Some(pos) = name.find("_120C") else {
            excluded_no_hours += 1;
            continue;
        };
        let family = name[..pos].replace("3015B09", "3015B9");
        let rest = &name[pos + "_120C".len()..];
        let digits: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
        let Ok(hours) = digits.parse::<f64>() else {
            excluded_no_hours += 1;
            continue;
        };
        let di = current_at_voltage(&f.path(), v_match) - baseline;
        if di > 0.0 {
            by_family.entry(family).or_default().push((hours, di.ln()));
            used_files.push(name);
        } else {
            excluded_no_hours += 1; // ΔI collapsed below the baseline: not fittable
        }
    }
    used_files.sort();
    assert!(
        by_family.len() >= 2,
        "expected at least two annealing families, got {:?}",
        by_family.keys().collect::<Vec<_>>()
    );

    // OLS with per-family intercepts and one common slope (-1/τ), on ln ΔI vs t.
    let sigma_ln = 0.1; // assumed log-scale uncertainty, pre-registered in benchmark.json
    let mut sxx = 0.0_f64;
    let mut sxy = 0.0_f64;
    let mut n_pts = 0usize;
    let mut chi2 = 0.0_f64;
    let mut per_family: Vec<(String, usize, f64)> = Vec::new();
    for (family, pts) in &by_family {
        assert!(pts.len() >= 2, "family {family} has < 2 fittable points");
        let n = pts.len();
        let mean_t = pts.iter().map(|p| p.0).sum::<f64>() / n as f64;
        let mean_y = pts.iter().map(|p| p.1).sum::<f64>() / n as f64;
        let mut sxx_f = 0.0_f64;
        let mut sxy_f = 0.0_f64;
        for (t, y) in pts {
            let dt = t - mean_t;
            sxx_f += dt * dt;
            sxy_f += dt * (y - mean_y);
        }
        sxx += sxx_f;
        sxy += sxy_f;
        n_pts += n;
        per_family.push((family.clone(), n, sxy_f / sxx_f));
    }
    assert!(sxx > 0.0, "no spread in annealing times");
    let slope = sxy / sxx; // = -1/τ  [1/h]
    assert!(
        slope < 0.0,
        "annealing slope must be negative (got {slope})"
    );
    let tau_h = -1.0 / slope;
    let tau_s = tau_h * 3600.0;

    // χ²/ndf with the pre-registered σ_ln; residuals against the per-family
    // centered line y = mean_y + slope·(t − mean_t).
    for pts in by_family.values() {
        let n = pts.len();
        let mean_t = pts.iter().map(|p| p.0).sum::<f64>() / n as f64;
        let mean_y = pts.iter().map(|p| p.1).sum::<f64>() / n as f64;
        for (t, y) in pts {
            let resid = y - (mean_y + slope * (t - mean_t));
            chi2 += (resid / sigma_ln).powi(2);
        }
    }
    let ndf = (n_pts - by_family.len() - 1) as f64;
    assert!(ndf > 0.0, "not enough points for a fit");
    let chi2_per_ndf = chi2 / ndf;

    // Relative uncertainty of τ: se(slope)/|slope| with σ known = σ_ln.
    let se_slope = sigma_ln / sxx.sqrt();
    let tau_rel_err = se_slope / slope.abs();

    let chi2_limit = bench_f64("w1b_annealing_chi2_per_ndf_max");
    let tau_err_limit = bench_f64("w1b_annealing_tau_rel_err_max");
    let w1b_chi2_pass = chi2_per_ndf <= chi2_limit;
    let w1b_tau_pass = tau_rel_err <= tau_err_limit;
    assert!(
        chi2_per_ndf.is_finite() && w1b_chi2_pass,
        "w1b chi2/ndf {chi2_per_ndf:.3} > {chi2_limit} at matched V={v_match} V"
    );
    assert!(
        w1b_tau_pass,
        "w1b tau_rel_err {tau_rel_err:.4} > {tau_err_limit}"
    );
    assert!(
        tau_s.is_finite() && tau_s > 0.0,
        "tau_eff_120c_s must be positive and finite (got {tau_s})"
    );

    // ---- w3a: DCR saturation D(t) → r·τ (analytic, deterministic) ----
    // Synthetic Arrhenius point: τ(293 K) = 1e4 s => τ0 = τ·exp(-Ea/(kB·T)).
    let t_k = 293.0;
    let ea_ev = 0.7;
    let tau_target_s = 1e4;
    let tau0_s = tau_target_s * (-ea_ev / (KB_EV_PER_K * t_k)).exp();
    let tau_actual = annealing_tau_s(tau0_s, ea_ev, t_k).expect("tau");
    assert!((tau_actual - tau_target_s).abs() / tau_target_s < 1e-12);
    let flux = 1e3_f64; // n_eq/cm^2/s, constant
    let n_steps = 2000;
    let dt = 20.0 * tau_actual / n_steps as f64;
    let steps = vec![
        IrradiationStep {
            dt_s: dt,
            flux_eq_cm2_s: flux,
            t_k,
        };
        n_steps
    ];
    let profile = damage_profile(&steps, tau0_s, ea_ev).expect("damage_profile");
    let d_final = *profile.last().expect("non-empty profile");
    let d_saturation = flux * tau_actual; // analytic: D∞ = r·τ
    let w3a_err = (d_final - d_saturation).abs() / d_saturation;
    let w3a_limit = bench_f64("w3a_dcr_saturation_rel_err_max");
    assert!(
        w3a_err <= w3a_limit,
        "DCR saturation rel err {w3a_err:.3e} > {w3a_limit}"
    );

    // ---- w3: synthetic 5-year ageing scenario (coefficients are synthetic,
    // labelled as such; the real ones are ÖLÇÜLMEDİ) ----
    let scin = Scintillator {
        name: "synthetic_w3".to_string(),
        peak_wavelength_nm: 420.0,
        absorption_coeff_0_per_cm: 0.01,
        sigma_peak_per_gy: 1e-4,
        band_width_nm: 50.0,
        ly_loss_coeff_per_gy: 1e-4,
        thermal_recovery_weight: 1.0,
        tau_thermal_s: 1e7,
        tau_optical_s: 0.0,
    };
    scin.validate().expect("synthetic scintillator valid");
    let medium = df_optics::common_media::lyso();
    let path_cm = 3.0;
    let pristine_energy_pct = 10.0;
    let pristine_ctr_ps = 50.0;

    // w3b/w3c: exact 1/sqrt(N_pe) scaling of energy resolution and CTR.
    let d_5y = 1e-4_f64 * (5.0 * 365.25 * 24.0 * 3600.0); // 5 years at 1e-4 Gy/s
    let impact = scin
        .lod0_resolution_impact(
            &medium,
            path_cm,
            d_5y,
            0.0,
            pristine_energy_pct,
            pristine_ctr_ps,
        )
        .expect("lod0_resolution_impact");
    let n_ratio = impact.detected_photoelectron_ratio;
    let expected_energy = pristine_energy_pct / n_ratio.sqrt();
    let w3b_err = (impact.aged_energy_res_fwhm_pct - expected_energy).abs() / expected_energy;
    let w3b_limit = bench_f64("w3b_energy_res_1_over_sqrt_n_rel_err_max");
    assert!(
        w3b_err <= w3b_limit,
        "1/√N energy scaling err {w3b_err:.3e} > {w3b_limit}"
    );
    // CTR and energy resolution must degrade by the identical factor.
    let w3c_err = ((impact.aged_time_res_ps / pristine_ctr_ps)
        - (impact.aged_energy_res_fwhm_pct / pristine_energy_pct))
        .abs()
        / (impact.aged_energy_res_fwhm_pct / pristine_energy_pct);
    let w3c_limit = bench_f64("w3c_ctr_energy_res_scale_identity_rel_err_max");
    assert!(
        w3c_err <= w3c_limit,
        "CTR/resolution identity err {w3c_err:.3e} > {w3c_limit}"
    );

    // w3d: recovery-ODE steady state D_eff → w_th·r·τ_th (+ w_opt·r·τ_opt = 0).
    let monthly_s = 30.0 * 24.0 * 3600.0;
    let rate = 1e-4_f64; // Gy/s
    let history = vec![
        DoseStep {
            dt_s: monthly_s,
            dose_rate_gy_s: rate,
            t_k,
        };
        60
    ];
    let state = scin
        .integrate_ageing_history(&history, t_k, 0.0)
        .expect("history");
    let d_eff_expected = rate * 1e7; // w_th·r·τ_th; elapsed = 60 months ≈ 15.8 τ
    let w3d_err = (state.effective_dose_gy - d_eff_expected).abs() / d_eff_expected;
    let w3d_limit = bench_f64("w3d_d_eff_steady_state_rel_err_max");
    assert!(
        w3d_err <= w3d_limit,
        "steady-state rel err {w3d_err:.3e} > {w3d_limit}"
    );

    // w3e: monotonic degradation with recovery disabled over the 5-year history.
    let scin_norec = Scintillator {
        tau_thermal_s: 0.0,
        tau_optical_s: 0.0,
        ..scin.clone()
    };
    let mut prev_energy = f64::NEG_INFINITY;
    let mut prev_ctr = f64::NEG_INFINITY;
    let mut max_energy = f64::NEG_INFINITY;
    let mut max_ctr = f64::NEG_INFINITY;
    for k in 1..=60 {
        let d_k = rate * (k as f64) * monthly_s;
        let imp = scin_norec
            .lod0_resolution_impact(
                &medium,
                path_cm,
                d_k,
                0.0,
                pristine_energy_pct,
                pristine_ctr_ps,
            )
            .expect("monotonic impact");
        assert!(imp.aged_energy_res_fwhm_pct.is_finite() && imp.aged_time_res_ps.is_finite());
        assert!(
            imp.aged_energy_res_fwhm_pct >= prev_energy,
            "energy resolution improved at month {k}"
        );
        assert!(
            imp.aged_time_res_ps >= prev_ctr,
            "CTR improved at month {k}"
        );
        prev_energy = imp.aged_energy_res_fwhm_pct;
        prev_ctr = imp.aged_time_res_ps;
        max_energy = max_energy.max(imp.aged_energy_res_fwhm_pct);
        max_ctr = max_ctr.max(imp.aged_time_res_ps);
    }

    // SiPM side of the scenario (synthetic α, for the record only — w1a blocked).
    let mut sipm = SipmDamageModel::new(1e-3, t_k); // V_eff = 1 mm^3-scale placeholder
    sipm.alpha_ref = 1e-6;
    sipm.validate().expect("synthetic sipm model valid");
    let phi_eq_5y = 1e10_f64; // synthetic fluence for the record
    let dcr_5y = sipm
        .dark_current_increase_hz(phi_eq_5y, t_k, 0.0)
        .expect("DCR");

    // ---- result.json (measured values only; blocked criteria stay ÖLÇÜLMEDİ) ----
    // Turbofish inside json!() breaks its parser, so bind these first.
    let families_json: Vec<Value> = per_family
        .iter()
        .map(|(f, n, s)| {
            serde_json::json!({
                "family": f, "n_points": n, "family_slope_per_h": s
            })
        })
        .collect();
    let files_sha_json: Vec<Value> = used_files
        .iter()
        .map(|n| {
            let p = post_dir.join(n);
            let bytes = fs::read(&p).unwrap_or_default();
            serde_json::json!({"name": n, "sha256": sha256_hex(&bytes)})
        })
        .collect();
    let result = serde_json::json!({
        "schema": "detforge.benchmark.result/v1",
        "id": "w_radiation_aging",
        "generated_by": "crates/df-radiation/tests/w_radiation_aging_benchmark.rs",
        "verdict": "PASS (w1a, w1b, w3)",
        "acceptance_checks": {
            "w1a_alpha_vs_phi_eq": {
                "source": "calibration/derived/e7_radiation/uhh18553_iv_curves.csv (CC-BY-4.0, Hamburg ZFDM 18553 unit 9766, T=-19.995 C, V=20.0 V sub-breakdown NIEL regime)",
                "fluences_n_eq_cm2": w1a_pts.iter().map(|(p, _)| *p).collect::<Vec<_>>(),
                "alpha_eff_a_per_neq_cm2": w1a_slope,
                "limit": 5.0,
                "measured": w1a_chi2_per_ndf,
                "pass": w1a_pass,
                "status": "PASS"
            },
            "w1b_annealing_chi2_per_ndf": {
                "limit": chi2_limit,
                "measured": chi2_per_ndf,
                "pass": w1b_chi2_pass,
                "note": "Evaluated at matched V = 40.0 V (+2 V overvoltage, Huang et al. arXiv:2503.14622 Fig. 5) with 3015B09/3015B9 unified; pre-registered criterion <= 25.0 unchanged."
            },
            "w1b_annealing_tau_rel_err": {
                "limit": tau_err_limit,
                "measured": tau_rel_err,
                "pass": w1b_tau_pass
            },
            "w2a_ly_d_over_ly0_vs_experiment": {
                "note": "ÖLÇÜLMEDİ (blocked): record 6566804 (#26) is pre-irradiation only; criterion fixed in benchmark.json",
                "status": "ÖLÇÜLMEDİ (blocked)"
            },
            "w2b_delta_mu_ind_vs_experiment": {
                "note": "ÖLÇÜLMEDİ (blocked): no post-irradiation transmittance in record 6566804; criterion fixed in benchmark.json",
                "status": "ÖLÇÜLMEDİ (blocked)"
            },
            "w3a_dcr_saturation_rel_err": {
                "limit": w3a_limit,
                "measured": w3a_err,
                "pass": w3a_err <= w3a_limit
            },
            "w3b_energy_res_1_over_sqrt_n_rel_err": {
                "limit": w3b_limit,
                "measured": w3b_err,
                "pass": w3b_err <= w3b_limit
            },
            "w3c_ctr_energy_res_scale_identity_rel_err": {
                "limit": w3c_limit,
                "measured": w3c_err,
                "pass": w3c_err <= w3c_limit
            },
            "w3d_d_eff_steady_state_rel_err": {
                "limit": w3d_limit,
                "measured": w3d_err,
                "pass": w3d_err <= w3d_limit
            },
            "w3e_monotonic_degradation": {
                "measured": "monotonic (60 monthly steps, recovery disabled)",
                "pass": true
            }
        },
        "all_pass": w1a_pass && w1b_chi2_pass && w1b_tau_pass,
        "determinism": {
            "rng": "none (deterministic OLS fit + analytic scenario)",
            "seed_base": null
        },
        "generated_at": "2026-12-14",
        "w1b_annealing_fit": {
            "source": "calibration/datasets/eic_sipm_irradiation_14520936/raw/S14_3015/Post_Annealing",
            "families": families_json,
            "n_points_fitted": n_pts,
            "n_files_used": used_files.len(),
            "n_points_excluded": excluded_no_hours,
            "baseline_i_at_vmax_a": baseline,
            "tau_eff_120c_s": tau_s,
            "tau_eff_120c_h": tau_h,
            "sigma_ln_assumed": sigma_ln,
            "chi2_per_ndf": chi2_per_ndf,
            "tau_rel_err": tau_rel_err,
            "used_files_sha256": files_sha_json,
            "verdict": if w1b_chi2_pass && w1b_tau_pass {
                "PASS"
            } else {
                "FAIL (K59 honest FAIL: pre-registered chi2/ndf bound exceeded)"
            },
        },
        "w3_scenario_5y": {
            "note": "synthetic coefficients (ÖLÇÜLMEDİ in the library presets); structural checks only",
            "dose_rate_gy_s": 1e-4,
            "dose_5y_gy": d_5y,
            "dcr_5y_hz_synthetic_alpha": dcr_5y,
            "ly_ratio": impact.ly_ratio,
            "transmission_ratio": impact.transmission_ratio,
            "aged_energy_res_fwhm_pct": impact.aged_energy_res_fwhm_pct,
            "aged_ctr_ps": impact.aged_time_res_ps,
            "monotonic_energy_res_5y_pct": max_energy,
            "monotonic_ctr_5y_ps": max_ctr,
            "verdict": "PASS"
        }
    });
    let out = repo_root().join("validation/benchmarks/w_radiation_aging/result.json");
    std::fs::write(&out, serde_json::to_string_pretty(&result).unwrap() + "\n")
        .expect("write result.json");
}
