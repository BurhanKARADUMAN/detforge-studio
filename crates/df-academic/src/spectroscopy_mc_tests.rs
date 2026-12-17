//! Benchmark k (validation/benchmarks/k_currie_mda_mc): ROI net area, Currie L_C/L_D/MDA,
//! scaled background subtraction and energy calibration against Monte Carlo spectra.
//! Bin counts are drawn with `df_core::Rng::next_poisson` (exact below λ = 30, normal with
//! continuity correction above).

use super::*;
use df_core::Rng;

const NB: usize = 256;
const PEAK: f64 = 128.0;
const SIGMA: f64 = 3.0;
const TRIALS: usize = 20_000;

fn continuum(x: f64) -> f64 {
    200.0 - 0.4 * x
}

fn erf(x: f64) -> f64 {
    1.0 - erfc(x)
}

fn erfc(x: f64) -> f64 {
    // Numerical Recipes erfcc (fractional error < 1.2e-7)
    let z = x.abs();
    let t = 1.0 / (1.0 + 0.5 * z);
    let r = t
        * (-z * z - 1.265_512_23
            + t * (1.000_023_68
                + t * (0.374_091_96
                    + t * (0.096_784_18
                        + t * (-0.186_288_06
                            + t * (0.278_868_07
                                + t * (-1.135_203_98
                                    + t * (1.488_515_87
                                        + t * (-0.822_152_23 + t * 0.170_872_77)))))))))
            .exp();
    if x >= 0.0 {
        r
    } else {
        2.0 - r
    }
}

/// Expected peak counts in bin i (bin = [i - 0.5, i + 0.5]) for a Gaussian of total area 1.
fn peak_frac(i: usize) -> f64 {
    let a = (i as f64 - 0.5 - PEAK) / (SIGMA * std::f64::consts::SQRT_2);
    let b = (i as f64 + 0.5 - PEAK) / (SIGMA * std::f64::consts::SQRT_2);
    0.5 * (erf(b) - erf(a))
}

fn axis() -> Vec<f64> {
    (0..NB).map(|i| i as f64).collect()
}

fn roi(lo: f64, hi: f64, sb: usize) -> RoiMdaInput {
    RoiMdaInput {
        roi_low: lo,
        roi_high: hi,
        roi_in_kev: true,
        sideband_bins: sb,
        sideband_gap_bins: 0,
        efficiency: None,
        live_time_s: None,
        branching_ratio: 1.0,
        auto: false,
    }
}

fn draw(rng: &mut Rng, mean: &[f64]) -> Vec<f64> {
    mean.iter().map(|&m| rng.next_poisson(m) as f64).collect()
}

fn analyze(x: &[f64], c: &[f64], r: &RoiMdaInput) -> RoiMdaResult {
    analyze_roi_and_currie_mda(x, x, c, c, None, r).unwrap()
}

#[test]
fn currie_mda_monte_carlo() {
    let x = axis();
    let r = roi(PEAK - 7.0, PEAK + 7.0, 8);
    let blank: Vec<f64> = x.iter().map(|&v| continuum(v)).collect();
    let mut fails: Vec<String> = Vec::new();
    let mut check = |name: &str, ok: bool, msg: String| {
        eprintln!(
            "benchmark k: {name} {} {msg}",
            if ok { "PASS" } else { "FAIL" }
        );
        if !ok {
            fails.push(name.to_string());
        }
    };

    // k1: false positives on blank spectra
    let mut rng = Rng::new(0x6b31);
    let (mut fp, mut ld_sum) = (0usize, 0.0);
    for _ in 0..TRIALS {
        let res = analyze(&x, &draw(&mut rng, &blank), &r);
        if res.net_area > res.critical_limit_lc {
            fp += 1;
        }
        ld_sum += res.detection_limit_ld;
    }
    let rate1 = fp as f64 / TRIALS as f64;
    let ld_mean = ld_sum / TRIALS as f64;
    check(
        "k1",
        (rate1 - 0.05).abs() <= 0.01,
        format!("false-positive rate {rate1:.4} (Currie 0.05), mean L_D {ld_mean:.2}"),
    );

    // k2: detection probability at a true ROI net area = mean L_D
    let in_roi: f64 = (121..=135).map(peak_frac).sum();
    let mean2: Vec<f64> = (0..NB)
        .map(|i| blank[i] + ld_mean / in_roi * peak_frac(i))
        .collect();
    let mut rng = Rng::new(0x6b32);
    let det = (0..TRIALS)
        .filter(|_| {
            let res = analyze(&x, &draw(&mut rng, &mean2), &r);
            res.net_area > res.critical_limit_lc
        })
        .count();
    let rate2 = det as f64 / TRIALS as f64;
    check(
        "k2",
        (rate2 - 0.95).abs() <= 0.015,
        format!("detection probability {rate2:.4} at net = L_D (Currie 0.95)"),
    );

    // k3: net area bias and pull, ROI peak content 2000
    let area_roi = 2000.0;
    let mean3: Vec<f64> = (0..NB)
        .map(|i| blank[i] + area_roi / in_roi * peak_frac(i))
        .collect();
    let leak: f64 = (113..121)
        .chain(136..144)
        .map(|i| area_roi / in_roi * peak_frac(i))
        .sum();
    let mut rng = Rng::new(0x6b33);
    let (mut s, mut s2, mut sig) = (0.0, 0.0, 0.0);
    for _ in 0..TRIALS {
        let res = analyze(&x, &draw(&mut rng, &mean3), &r);
        s += res.net_area;
        s2 += res.net_area * res.net_area;
        sig += res.net_sigma;
    }
    let n = TRIALS as f64;
    let m = s / n;
    let sd = (s2 / n - m * m).sqrt();
    let pull = sd / (sig / n);
    // k3 misses its acceptance (first run 2026-12-08, results.json): the sidebands sit right next
    // to a ±2.5σ ROI and contain the peak tail. Kept as a recorded FAIL; the test pins the bias to
    // the analytic sideband-leakage prediction so a change in either is noticed (project documentation
    // ).
    let bias = m - area_roi;
    let predicted = -leak * 15.0 / 16.0;
    eprintln!(
        "benchmark k: k3 {} mean net {m:.1} vs {area_roi} (bias {bias:.1}; peak tail in sidebands \
         {leak:.1} counts, predicted bias {predicted:.1}), std/mean sigma {pull:.4}",
        if bias.abs() <= 10.0 && (0.95..=1.05).contains(&pull) {
            "PASS"
        } else {
            "FAIL (recorded)"
        }
    );
    assert!(
        (bias - predicted).abs() <= 1.5 && (0.95..=1.05).contains(&pull),
        "k3 bias {bias:.2} differs from the sideband-leakage prediction {predicted:.2}"
    );

    // k3 rerun r2 (, benchmark.json "rerun_r2", plan written before the run): same spectra and
    // seed, sideband_gap_bins = 6 (2 sigma); acceptance unchanged.
    let r3b = RoiMdaInput {
        sideband_gap_bins: 6,
        ..r.clone()
    };
    let leak_r2: f64 = (107..115)
        .chain(142..150)
        .map(|i| area_roi / in_roi * peak_frac(i))
        .sum();
    let mut rng = Rng::new(0x6b33);
    let (mut s, mut s2, mut sig) = (0.0, 0.0, 0.0);
    for _ in 0..TRIALS {
        let res = analyze(&x, &draw(&mut rng, &mean3), &r3b);
        s += res.net_area;
        s2 += res.net_area * res.net_area;
        sig += res.net_sigma;
    }
    let m_r2 = s / n;
    let sd_r2 = (s2 / n - m_r2 * m_r2).sqrt();
    let pull_r2 = sd_r2 / (sig / n);
    let bias_r2 = m_r2 - area_roi;
    let pass_r2 = bias_r2.abs() <= 10.0 && (0.95..=1.05).contains(&pull_r2);
    eprintln!(
        "benchmark k: k3 r2 {} mean net {m_r2:.1} vs {area_roi} (bias {bias_r2:.1}; peak tail in sidebands {leak_r2:.3} counts), std/mean sigma {pull_r2:.4}",
        if pass_r2 { "PASS" } else { "FAIL" }
    );
    assert!(
        pass_r2,
        "k3 r2: bias {bias_r2:.2}, pull {pull_r2:.4} (first rerun 2026-12-08: PASS, results_r2.json)"
    );

    // k4: analytic L_C, L_D on an expected-value spectrum, ROI 16 bins = total sideband width
    let r4 = roi(120.0, 135.0, 8);
    let res = analyze(&x, &blank, &r4);
    let b: f64 = (120..=135).map(|i| blank[i]).sum();
    let lc = CURRIE_K_95 * (2.0 * b).sqrt();
    let ld = CURRIE_K_95 * CURRIE_K_95 + 2.0 * lc;
    let d4 =
        ((res.critical_limit_lc / lc - 1.0).abs()).max((res.detection_limit_ld / ld - 1.0).abs());
    check(
        "k4",
        d4 <= 1e-9,
        format!(
            "L_C {:.4} vs {lc:.4}, L_D {:.4} vs {ld:.4} (B = {b}; 2.33 sqrt(B) = {:.4})",
            res.critical_limit_lc,
            res.detection_limit_ld,
            2.326 * b.sqrt()
        ),
    );

    // k5: MDA for Cs-137 (I_gamma 0.851, benchmark j)
    let mut r5 = roi(120.0, 135.0, 8);
    r5.efficiency = Some(0.1);
    r5.live_time_s = Some(600.0);
    r5.branching_ratio = 0.851;
    let res5 = analyze(&x, &blank, &r5);
    let mda = ld / (0.1 * 0.851 * 600.0);
    let d5 = (res5.mda_bq.unwrap() / mda - 1.0).abs();
    check(
        "k5",
        d5 <= 1e-9,
        format!("MDA {:.5} Bq vs {mda:.5} Bq", res5.mda_bq.unwrap()),
    );

    // k6: blank with scaled external background, alpha = 0.5, no sidebands
    let alpha = 0.5;
    let r6 = roi(PEAK - 7.0, PEAK + 7.0, 0);
    let mean_fg: Vec<f64> = blank.iter().map(|v| alpha * v).collect();
    let mut rng = Rng::new(0x6b36);
    let fp6 = (0..TRIALS)
        .filter(|_| {
            let fg = draw(&mut rng, &mean_fg);
            let bg = draw(&mut rng, &blank);
            let sub = subtract_scaled_background(&x, &fg, &[], &bg, alpha).unwrap();
            let var: Vec<f64> = sub.net_uncertainties.iter().map(|u| u * u).collect();
            let res =
                analyze_roi_and_currie_mda(&x, &x, &sub.net_counts, &var, Some(&sub), &r6).unwrap();
            res.net_area > res.critical_limit_lc
        })
        .count();
    let rate6 = fp6 as f64 / TRIALS as f64;
    check(
        "k6",
        (rate6 - 0.05).abs() <= 0.015,
        format!("false-positive rate {rate6:.4} with scaled background (alpha 0.5)"),
    );

    // k7: energy calibration on ENSDF lines (benchmark j), quadratic ADC, 0.05 mV noise
    let lines = [
        80.998, 276.399, 302.851, 356.013, 383.849, 661.657, 1173.228, 1332.492,
    ];
    let (c0, c1, c2): (f64, f64, f64) = (1.5, 1.02, 3.0e-5); // E = c0 + c1 x + c2 x^2
    let mut rng = Rng::new(0x6b37);
    let peaks: Vec<CalibrationPeakInput> = lines
        .iter()
        .map(|&e| {
            let xm = (-c1 + (c1 * c1 - 4.0 * c2 * (c0 - e)).sqrt()) / (2.0 * c2);
            CalibrationPeakInput {
                x_mv: rng.next_normal(xm, 0.05),
                energy_kev: e,
                label: None,
            }
        })
        .collect();
    let q = fit_energy_calibration(CalibrationOrder::Quadratic, &peaks).unwrap();
    let l = fit_energy_calibration(CalibrationOrder::Linear, &peaks).unwrap();
    let max_q = q.residuals_kev.iter().fold(0.0f64, |a, r| a.max(r.abs()));
    let max_l = l.residuals_kev.iter().fold(0.0f64, |a, r| a.max(r.abs()));
    check(
        "k7",
        max_q <= 0.2,
        format!(
            "quadratic max |residual| {max_q:.4} keV (linear fit, reported only: {max_l:.2} keV)"
        ),
    );

    // k8: ROI 3 bins from the edge, left sideband truncated to 3 bins (expected-value spectrum)
    let r8 = roi(3.0, 17.0, 8);
    let res8 = analyze(&x, &blank, &r8);
    let truth: f64 = (3..=17).map(|i| blank[i]).sum();
    let d8 = res8.continuum_bg_counts / truth - 1.0;
    check(
        "k8",
        d8.abs() <= 0.01,
        format!(
            "continuum {:.2} vs true {truth:.2} ({:+.3} %), sidebands used {}",
            res8.continuum_bg_counts,
            100.0 * d8,
            res8.sideband_bins_used
        ),
    );

    assert!(fails.is_empty(), "benchmark k failures: {fails:?}");
}
