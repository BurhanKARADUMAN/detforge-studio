//! Measurement vs simulation comparison: photopeak alignment, area normalization,
//! photopeak position/resolution, χ²/ndf, binned Kolmogorov–Smirnov, residuals, report files.

use crate::fit::fit_peak;
use crate::measurement::Spectrum;
use serde::Serialize;
use std::fmt::Write as _;
use std::path::Path;

#[derive(Debug, Clone, PartialEq)]
pub struct CompareOptions {
    /// Scale the simulated axis so both photopeaks coincide (different gains/calibrations).
    pub align_photopeak: bool,
    /// Comparison window in measured x units; default [0.05, 1.3] × measured photopeak.
    pub window: Option<(f64, f64)>,
    /// Half width of the photopeak fit window relative to the peak position.
    pub peak_half_width: f64,
    /// Measured photopeak position guess (x units); automatic when None.
    pub peak_guess: Option<f64>,
}

impl Default for CompareOptions {
    fn default() -> Self {
        CompareOptions {
            align_photopeak: true,
            window: None,
            peak_half_width: 0.15,
            peak_guess: None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Peak {
    pub position: f64,
    pub position_err: f64,
    pub sigma: f64,
    pub fwhm: f64,
    pub resolution_pct: f64,
    pub chi2_ndf: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Comparison {
    pub x_unit: String,
    /// Simulated value × scale = measured axis (1 without alignment).
    pub scale: f64,
    /// Simulated counts × norm = measured area in the window.
    pub norm: f64,
    pub window: (f64, f64),
    pub measured_peak: Option<Peak>,
    pub simulated_peak: Option<Peak>,
    /// (sim − meas) / meas of the photopeak position after scaling [%] (0 if aligned).
    pub d_position_pct: Option<f64>,
    /// Simulated − measured resolution [percentage points].
    pub d_resolution_pp: Option<f64>,
    pub chi2: f64,
    pub ndf: usize,
    pub chi2_ndf: f64,
    pub ks_d: f64,
    pub ks_p: f64,
    pub n_measured: f64,
    pub n_simulated: usize,
    pub x: Vec<f64>,
    pub measured: Vec<f64>,
    pub simulated: Vec<f64>,
    /// (meas − sim) / σ per bin (0 outside the window or for empty bins).
    pub pull: Vec<f64>,
}

fn peak_from(x: &[f64], y: &[f64], guess: f64, hw: f64) -> Option<Peak> {
    let r = fit_peak(x, y, guess * (1.0 - hw), guess * (1.0 + hw))?;
    let (mu, s) = (r.params[1], r.params[2]);
    Some(Peak {
        position: mu,
        position_err: r.errors[1],
        sigma: s,
        fwhm: 2.3548 * s,
        resolution_pct: 100.0 * 2.3548 * s / mu,
        chi2_ndf: if r.ndf > 0 {
            r.chi2 / r.ndf as f64
        } else {
            f64::NAN
        },
    })
}

/// Photopeak guess: the rightmost local maximum (3-bin smoothed, ±3 bins) above 10 % of the
/// highest bin beyond `skip` × x_max. The photopeak is the highest-energy prominent peak; the
/// tallest bin is often the low-energy continuum or noise edge.
fn photopeak_guess(x: &[f64], y: &[f64], skip: f64) -> Option<f64> {
    let n = x.len();
    let xmax = x.iter().copied().fold(f64::MIN, f64::max);
    let sm: Vec<f64> = (0..n)
        .map(|i| {
            let (a, b) = (i.saturating_sub(1), (i + 1).min(n - 1));
            y[a..=b].iter().sum::<f64>() / (b - a + 1) as f64
        })
        .collect();
    let top = (0..n)
        .filter(|&i| x[i] > skip * xmax)
        .map(|i| sm[i])
        .fold(0.0, f64::max);
    if top <= 0.0 {
        return None;
    }
    (0..n)
        .rev()
        .find(|&i| {
            x[i] > skip * xmax
                && sm[i] >= 0.1 * top
                && (i.saturating_sub(3)..=(i + 3).min(n - 1)).all(|j| sm[j] <= sm[i])
        })
        .map(|i| x[i])
}

/// Kolmogorov distribution tail Q(λ) = 2 Σ (−1)^{k−1} e^{−2k²λ²}.
fn kolmogorov_q(lambda: f64) -> f64 {
    if lambda < 0.2 {
        return 1.0;
    }
    let s: f64 = (1..=100)
        .map(|k| {
            let k = k as f64;
            (if k as i64 % 2 == 1 { 1.0 } else { -1.0 }) * (-2.0 * k * k * lambda * lambda).exp()
        })
        .sum();
    (2.0 * s).clamp(0.0, 1.0)
}

/// Compares a measured spectrum with simulated per-event pulse heights.
pub fn compare(
    meas: &Spectrum,
    sim_values: &[f64],
    opts: &CompareOptions,
) -> Result<Comparison, String> {
    let n = meas.counts.len();
    if n < 10 {
        return Err("measured spectrum has fewer than 10 channels".into());
    }
    let x: Vec<f64> = (0..n).map(|c| meas.x(c)).collect();
    let dx = (x[n - 1] - x[0]) / (n - 1) as f64;
    if dx <= 0.0 {
        return Err("measured axis is not increasing".into());
    }
    let m_guess = match opts.peak_guess {
        Some(g) => g,
        None => photopeak_guess(&x, &meas.counts, 0.05).ok_or("empty measured spectrum")?,
    };
    let m_peak = peak_from(&x, &meas.counts, m_guess, opts.peak_half_width);

    let sim: Vec<f64> = sim_values
        .iter()
        .copied()
        .filter(|v| v.is_finite() && *v > 0.0)
        .collect();
    if sim.len() < 100 {
        return Err("fewer than 100 simulated events".into());
    }
    // fine histogram of the simulation for its own photopeak
    let smax = sim.iter().copied().fold(0.0, f64::max);
    let nb = 400;
    let mut sh = vec![0.0; nb];
    for v in &sim {
        sh[((v / smax * nb as f64) as usize).min(nb - 1)] += 1.0;
    }
    let sx: Vec<f64> = (0..nb)
        .map(|i| (i as f64 + 0.5) * smax / nb as f64)
        .collect();
    let s_guess = photopeak_guess(&sx, &sh, 0.05).ok_or("empty simulation")?;
    let s_peak_raw = peak_from(&sx, &sh, s_guess, opts.peak_half_width);

    let scale = match (&m_peak, &s_peak_raw, opts.align_photopeak) {
        (Some(m), Some(s), true) => m.position / s.position,
        (_, _, true) => return Err("photopeak alignment needs a photopeak in both spectra".into()),
        _ => 1.0,
    };
    let mu_m = m_peak.as_ref().map(|p| p.position).unwrap_or(m_guess);
    let (w0, w1) = opts.window.unwrap_or((0.05 * mu_m, 1.3 * mu_m));
    // clipped to the measured axis: everything above it goes to the overflow bin
    let window = (w0.max(x[0] - 0.5 * dx), w1.min(x[n - 1]));

    // simulated events on the measured binning
    let mut s_counts = vec![0.0; n];
    // Simulated events above the window, including those beyond the measured axis: one overflow
    // bin, so a peak that leaves the measured range is penalized instead of dropped.
    let mut s_over = 0.0;
    for v in &sim {
        let xv = v * scale;
        let i = ((xv - (x[0] - 0.5 * dx)) / dx).floor();
        if i >= 0.0 && (i as usize) < n {
            s_counts[i as usize] += 1.0;
        }
        if xv > window.1 {
            s_over += 1.0;
        }
    }
    let in_win: Vec<usize> = (0..n)
        .filter(|&i| x[i] >= window.0 && x[i] <= window.1)
        .collect();
    let m_over: f64 = (0..n)
        .filter(|&i| x[i] > window.1)
        .map(|i| meas.counts[i])
        .sum();
    let area_m: f64 = in_win.iter().map(|&i| meas.counts[i]).sum();
    let area_s: f64 = in_win.iter().map(|&i| s_counts[i]).sum();
    if area_m <= 0.0 || area_s <= 0.0 {
        return Err("no counts inside the comparison window".into());
    }
    let norm = (area_m + m_over) / (area_s + s_over);
    let simulated: Vec<f64> = s_counts.iter().map(|c| c * norm).collect();

    let mut chi2 = 0.0;
    let mut used = 0usize;
    let mut pull = vec![0.0; n];
    for &i in &in_win {
        let var = meas.counts[i] + norm * norm * s_counts[i];
        if var > 0.0 {
            let d = meas.counts[i] - simulated[i];
            pull[i] = d / var.sqrt();
            chi2 += d * d / var;
            used += 1;
        }
    }
    let var_over = m_over + norm * norm * s_over;
    if var_over > 0.0 {
        chi2 += (m_over - norm * s_over).powi(2) / var_over;
        used += 1;
    }
    let n_par = 1 + usize::from(opts.align_photopeak);
    let ndf = used.saturating_sub(n_par);

    // binned KS inside the window
    let (mut fm, mut fs, mut d) = (0.0, 0.0, 0.0f64);
    for &i in &in_win {
        fm += meas.counts[i] / area_m;
        fs += s_counts[i] / area_s;
        d = d.max((fm - fs).abs());
    }
    let n_eff = area_m * area_s / (area_m + area_s);
    let ks_p = kolmogorov_q((n_eff.sqrt() + 0.12 + 0.11 / n_eff.sqrt()) * d);

    let s_peak = s_peak_raw.map(|p| Peak {
        position: p.position * scale,
        position_err: p.position_err * scale,
        sigma: p.sigma * scale,
        fwhm: p.fwhm * scale,
        ..p
    });
    let (d_position_pct, d_resolution_pp) = match (&m_peak, &s_peak) {
        (Some(m), Some(s)) => (
            Some(100.0 * (s.position - m.position) / m.position),
            Some(s.resolution_pct - m.resolution_pct),
        ),
        _ => (None, None),
    };
    Ok(Comparison {
        x_unit: meas.x_unit.clone(),
        scale,
        norm,
        window,
        measured_peak: m_peak,
        simulated_peak: s_peak,
        d_position_pct,
        d_resolution_pp,
        chi2,
        ndf,
        chi2_ndf: if ndf > 0 { chi2 / ndf as f64 } else { f64::NAN },
        ks_d: d,
        ks_p,
        n_measured: meas.total(),
        n_simulated: sim.len(),
        x,
        measured: meas.counts.clone(),
        simulated,
        pull,
    })
}

// ------------------------------------------------------------------ report

fn svg_plot(
    title: &str,
    xlab: &str,
    series: &[(&str, &str, &[f64], &[f64])],
    log_y: bool,
) -> String {
    let (w, h, l, r, t, b) = (720.0, 400.0, 70.0, 20.0, 30.0, 50.0);
    let all_x = series.iter().flat_map(|s| s.2.iter().copied());
    let (x0, x1) = all_x.fold((f64::MAX, f64::MIN), |(a, b), v| (a.min(v), b.max(v)));
    let tf = |v: f64| if log_y { v.max(0.5).log10() } else { v };
    let ys = series.iter().flat_map(|s| s.3.iter().map(|&v| tf(v)));
    let (mut y0, mut y1) = ys.fold((f64::MAX, f64::MIN), |(a, b), v| (a.min(v), b.max(v)));
    if !log_y {
        y0 = y0.min(0.0);
    }
    if y1 <= y0 {
        y1 = y0 + 1.0;
    }
    let px = |v: f64| l + (v - x0) / (x1 - x0).max(1e-300) * (w - l - r);
    let py = |v: f64| h - b - (tf(v) - y0) / (y1 - y0) * (h - t - b);
    let mut s = format!(
        r##"<svg xmlns="http://www.w3.org/2000/svg" width="{w}" height="{h}" font-family="sans-serif" font-size="12"><rect width="100%" height="100%" fill="white"/><text x="{l}" y="18">{title}</text><rect x="{l}" y="{t}" width="{}" height="{}" fill="none" stroke="#888"/>"##,
        w - l - r,
        h - t - b
    );
    for k in 0..=4 {
        let xv = x0 + (x1 - x0) * k as f64 / 4.0;
        let _ = write!(
            s,
            r#"<text x="{:.1}" y="{:.1}" text-anchor="middle">{:.4}</text>"#,
            px(xv),
            h - b + 16.0,
            xv
        );
        let yv = y0 + (y1 - y0) * k as f64 / 4.0;
        let label = if log_y { 10f64.powf(yv) } else { yv };
        let _ = write!(
            s,
            r#"<text x="{:.1}" y="{:.1}" text-anchor="end">{:.3}</text>"#,
            l - 4.0,
            h - b - (h - t - b) * k as f64 / 4.0 + 4.0,
            label
        );
    }
    let _ = write!(
        s,
        r#"<text x="{:.1}" y="{:.1}" text-anchor="middle">{xlab}</text>"#,
        (l + w - r) / 2.0,
        h - 8.0
    );
    for (k, (name, color, xs, vs)) in series.iter().enumerate() {
        let pts: Vec<String> = xs
            .iter()
            .zip(vs.iter())
            .map(|(&a, &c)| format!("{:.1},{:.1}", px(a), py(c)))
            .collect();
        let _ = write!(
            s,
            r#"<polyline fill="none" stroke="{color}" stroke-width="1.5" points="{}"/>"#,
            pts.join(" ")
        );
        let _ = write!(
            s,
            r#"<text x="{:.1}" y="{:.1}" fill="{color}">{name}</text>"#,
            w - r - 160.0,
            t + 16.0 + 16.0 * k as f64
        );
    }
    s.push_str("</svg>\n");
    s
}

/// Context printed at the top of the report.
pub struct ReportContext<'a> {
    pub dataset: &'a crate::Dataset,
    pub measurement: &'a str,
    pub run_id: &'a str,
}

/// Writes comparison.json, overlay.csv, overlay.svg, residuals.svg and report.md into `dir`.
pub fn write_report(dir: &Path, c: &Comparison, ctx: &ReportContext) -> Result<(), String> {
    std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let w = |name: &str, text: String| {
        std::fs::write(dir.join(name), text).map_err(|e| format!("{name}: {e}"))
    };
    w(
        "comparison.json",
        serde_json::to_string_pretty(c).map_err(|e| e.to_string())? + "\n",
    )?;
    let mut csv = format!("x_{0},measured,simulated,pull\n", c.x_unit);
    for i in 0..c.x.len() {
        let _ = writeln!(
            csv,
            "{},{},{},{}",
            c.x[i], c.measured[i], c.simulated[i], c.pull[i]
        );
    }
    w("overlay.csv", csv)?;
    let win: Vec<usize> = (0..c.x.len())
        .filter(|&i| c.x[i] >= c.window.0 && c.x[i] <= c.window.1)
        .collect();
    let pick = |v: &[f64]| -> Vec<f64> { win.iter().map(|&i| v[i]).collect() };
    let xw = pick(&c.x);
    w(
        "overlay.svg",
        svg_plot(
            &format!("{} vs run {} (log scale)", ctx.dataset.id, ctx.run_id),
            &c.x_unit,
            &[
                ("measured", "#1f77b4", &xw, &pick(&c.measured)),
                (
                    "simulated (scaled, normalized)",
                    "#d62728",
                    &xw,
                    &pick(&c.simulated),
                ),
            ],
            true,
        ),
    )?;
    w(
        "residuals.svg",
        svg_plot(
            "pull (meas − sim) / σ",
            &c.x_unit,
            &[("pull", "#2ca02c", &xw, &pick(&c.pull))],
            false,
        ),
    )?;

    let d = ctx.dataset;
    let g = d.gate();
    let f = |v: Option<f64>, unit: &str| {
        v.map(|v| format!("{v:.3} {unit}"))
            .unwrap_or_else(|| "—".into())
    };
    let peak = |p: &Option<Peak>| match p {
        Some(p) => format!(
            "{:.4} ± {:.4} {} | FWHM {:.4} | R {:.2} % | χ²/ndf {:.2}",
            p.position, p.position_err, c.x_unit, p.fwhm, p.resolution_pct, p.chi2_ndf
        ),
        None => "no photopeak fit".into(),
    };
    let mut md = String::new();
    let _ = writeln!(md, "# Measurement vs simulation: {}\n", d.title);
    let _ = writeln!(
        md,
        "- Data set: #{} `{}` ({}), DOI {}, license {}",
        d.number,
        d.id,
        d.url,
        d.doi.as_deref().unwrap_or("—"),
        d.license.id
    );
    let _ = writeln!(
        md,
        "- Role / gate status: **{:?} / {}**{}",
        d.role,
        d.status(),
        if g.reasons.is_empty() {
            String::new()
        } else {
            format!(" — {}", g.reasons.join("; "))
        }
    );
    if d.status() != "fit" {
        let _ = writeln!(
            md,
            "- **Qualitative comparison only**: this data set does not pass the calibration gate."
        );
    }
    let _ = writeln!(
        md,
        "- Measurement: `{}` · simulation run: `{}`\n",
        ctx.measurement, ctx.run_id
    );
    let _ = writeln!(md, "| quantity | value |\n|---|---|");
    let _ = writeln!(md, "| axis scale sim → meas | {:.6} |", c.scale);
    let _ = writeln!(md, "| area normalization | {:.6} |", c.norm);
    let _ = writeln!(
        md,
        "| window | {:.4} – {:.4} {} |",
        c.window.0, c.window.1, c.x_unit
    );
    let _ = writeln!(md, "| measured photopeak | {} |", peak(&c.measured_peak));
    let _ = writeln!(md, "| simulated photopeak | {} |", peak(&c.simulated_peak));
    let _ = writeln!(md, "| Δ position | {} |", f(c.d_position_pct, "%"));
    let _ = writeln!(
        md,
        "| Δ resolution (sim − meas) | {} |",
        f(c.d_resolution_pp, "pp")
    );
    let _ = writeln!(
        md,
        "| χ² / ndf | {:.1} / {} = {:.3} |",
        c.chi2, c.ndf, c.chi2_ndf
    );
    let _ = writeln!(md, "| KS D (binned) / p | {:.4} / {:.3e} |", c.ks_d, c.ks_p);
    let _ = writeln!(
        md,
        "| events meas / sim | {} / {} |\n",
        c.n_measured, c.n_simulated
    );
    let _ = writeln!(
        md,
        "![overlay](overlay.svg)\n\n![residuals](residuals.svg)\n"
    );
    let _ = writeln!(md, "Notes: σ² per bin = measured + norm²·simulated (Poisson on both). The KS test is binned and therefore approximate (conservative for wide bins). With photopeak alignment the position difference is 0 by construction and the scale factor carries the gain/calibration difference.");
    if let Some(doi) = &d.doi {
        let _ = writeln!(
            md,
            "\nData: {} ({}), https://doi.org/{doi}, {}.",
            d.authors.join("; "),
            d.year.map(|y| y.to_string()).unwrap_or_default(),
            d.license.id
        );
    }
    w("report.md", md)
}

#[cfg(test)]
mod tests {
    use super::*;
    use df_core::Rng;
    use std::collections::BTreeMap;

    /// Synthetic "detector": photopeak at `mu` with relative σ, plus a flat Compton shelf.
    fn events(n: usize, mu: f64, rel_sigma: f64, seed: u64) -> Vec<f64> {
        let mut r = Rng::new(seed);
        (0..n)
            .map(|_| {
                if r.next_f64() < 0.5 {
                    r.next_normal(mu, rel_sigma * mu)
                } else {
                    r.next_f64() * 0.7 * mu
                }
            })
            .collect()
    }

    fn spectrum(values: &[f64], bins: usize, max: f64) -> Spectrum {
        let mut c = vec![0.0; bins];
        for v in values {
            let i = (v / max * bins as f64).floor();
            if i >= 0.0 && (i as usize) < bins {
                c[i as usize] += 1.0;
            }
        }
        Spectrum {
            name: "m".into(),
            counts: c,
            calibration: vec![0.5 * max / bins as f64, max / bins as f64],
            x_unit: "keV".into(),
            live_time_s: None,
            meta: BTreeMap::new(),
        }
    }

    #[test]
    fn same_distribution_agrees_and_gain_difference_is_the_scale() {
        // measurement in keV (peak 662), simulation in mV with a different gain (peak 400)
        let meas = spectrum(&events(40_000, 662.0, 0.03, 1), 256, 1000.0);
        let sim = events(80_000, 400.0, 0.03, 2);
        let c = compare(&meas, &sim, &CompareOptions::default()).unwrap();
        assert!(
            (c.scale - 662.0 / 400.0).abs() < 0.01 * c.scale,
            "scale {}",
            c.scale
        );
        assert!(c.d_position_pct.unwrap().abs() < 1e-9);
        assert!(
            c.d_resolution_pp.unwrap().abs() < 0.3,
            "{:?}",
            c.d_resolution_pp
        );
        assert!(c.chi2_ndf < 1.6, "χ²/ndf {}", c.chi2_ndf);
        assert!(c.ks_p > 0.01, "KS p {}", c.ks_p);
        let m = c.measured_peak.unwrap();
        assert!(
            (m.resolution_pct - 100.0 * 2.3548 * 0.03).abs() < 0.4,
            "{m:?}"
        );
    }

    #[test]
    fn broader_simulation_is_detected() {
        let meas = spectrum(&events(40_000, 662.0, 0.03, 3), 256, 1000.0);
        let sim = events(80_000, 662.0, 0.05, 4);
        let c = compare(&meas, &sim, &CompareOptions::default()).unwrap();
        let expect = 100.0 * 2.3548 * 0.02;
        assert!(
            (c.d_resolution_pp.unwrap() - expect).abs() < 0.6,
            "{:?}",
            c.d_resolution_pp
        );
        assert!(
            c.chi2_ndf > 3.0 && c.ks_p < 1e-3,
            "χ²/ndf {} p {}",
            c.chi2_ndf,
            c.ks_p
        );

        // without alignment a gain error shows up as a position difference
        let sim = events(80_000, 700.0, 0.03, 5);
        let o = CompareOptions {
            align_photopeak: false,
            ..CompareOptions::default()
        };
        let c = compare(&meas, &sim, &o).unwrap();
        assert!((c.d_position_pct.unwrap() - 100.0 * 38.0 / 662.0).abs() < 0.5);
        assert_eq!(c.scale, 1.0);
    }

    #[test]
    #[ignore = "requires local validation/calibration datasets excluded from public release"]
    fn report_files_are_written() {
        let meas = spectrum(&events(20_000, 662.0, 0.03, 6), 128, 1000.0);
        let sim = events(20_000, 500.0, 0.03, 7);
        let c = compare(&meas, &sim, &CompareOptions::default()).unwrap();
        let lib = crate::load_library(
            &Path::new(env!("CARGO_MANIFEST_DIR")).join("../../calibration/datasets"),
        )
        .unwrap();
        // #1 passes the gate since regression; drop the record check in memory so the report must flag it
        let mut ds = lib.iter().find(|d| d.number == 1).unwrap().clone();
        ds.record_verified = false;
        let ds = &ds;
        let dir = std::env::temp_dir().join("df_calib_report_test");
        let _ = std::fs::remove_dir_all(&dir);
        write_report(
            &dir,
            &c,
            &ReportContext {
                dataset: ds,
                measurement: "synthetic",
                run_id: "r",
            },
        )
        .unwrap();
        for f in [
            "comparison.json",
            "overlay.csv",
            "overlay.svg",
            "residuals.svg",
            "report.md",
        ] {
            assert!(dir.join(f).is_file(), "{f}");
        }
        let md = std::fs::read_to_string(dir.join("report.md")).unwrap();
        assert!(
            md.contains("Qualitative comparison only"),
            "excluded set must be flagged"
        );
        assert!(md.contains("10.25592/uhhfdm.18483"));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
