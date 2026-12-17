//! Built-in analyses computed in Rust: available without the WSL Python/ROOT environment
//! (`GET /api/run/{id}/builtin/photopeak`). Same model as the `photopeak_fwhm` template.
use df_calib::fit::{fit_peak, FitResult};
use serde::Serialize;
use std::fs;
use std::path::Path;

pub use df_core::peak::FWHM_FACTOR;
/// Fit window half-width in σ, histogram bins per σ, refit passes (window follows the fit).
const WINDOW_SIGMA: f64 = 2.5;
const BINS_PER_SIGMA: f64 = 4.0;
const PASSES: usize = 3;
/// A peak candidate must reach this fraction of the tallest (smoothed) bin.
const MIN_PEAK_FRACTION: f64 = 0.2;

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct PhotopeakFit {
    pub mean_mv: f64,
    pub mean_err_mv: f64,
    pub sigma_mv: f64,
    pub sigma_err_mv: f64,
    pub fwhm_mv: f64,
    /// FWHM / mean in percent, with its 1σ error.
    pub resolution_pct: f64,
    pub resolution_err_pct: f64,
    pub chi2_ndf: f64,
    pub window_mv: [f64; 2],
    pub events_used: usize,
    /// Engine's own fit from `report.json` (`analysis.mca.fit.resolution_pct`), for comparison.
    pub engine_resolution_pct: Option<f64>,
}

/// One numeric column of a CSV with a header row; non-numeric cells are skipped.
pub fn csv_column(text: &str, name: &str) -> Result<Vec<f64>, String> {
    let mut lines = text.lines();
    let header = lines.next().ok_or("empty CSV")?;
    let col = header
        .split(',')
        .position(|h| h.trim() == name)
        .ok_or_else(|| format!("no column '{name}'"))?;
    Ok(lines
        .filter_map(|l| l.split(',').nth(col)?.trim().parse::<f64>().ok())
        .filter(|v| v.is_finite())
        .collect())
}

/// Highest-energy prominent peak of the coarse spectrum; (centre, σ estimate from its FWHM).
pub fn find_photopeak(x: &[f64], y: &[f64]) -> Option<(f64, f64)> {
    df_core::peak::find_photopeak(x, y, MIN_PEAK_FRACTION).map(|(c, w)| (c, w / FWHM_FACTOR))
}

/// Histogram of `values` with `BINS_PER_SIGMA` bins per σ over μ ± 6σ; (centres, counts).
fn fine_histogram(values: &[f64], mu: f64, sigma: f64) -> (Vec<f64>, Vec<f64>) {
    let width = sigma / BINS_PER_SIGMA;
    let lo = mu - 6.0 * sigma;
    let nb = (12.0 * BINS_PER_SIGMA).round() as usize;
    let mut counts = vec![0.0; nb];
    for &v in values {
        let k = ((v - lo) / width).floor();
        if k >= 0.0 && (k as usize) < nb {
            counts[k as usize] += 1.0;
        }
    }
    let centres = (0..nb).map(|k| lo + (k as f64 + 0.5) * width).collect();
    (centres, counts)
}

/// Gaussian + linear background fit of per-event pulse heights around the photopeak located
/// in the coarse spectrum (Poisson weights; the window follows the fit for three passes).
pub fn fit_photopeak(
    spectrum_x: &[f64],
    spectrum_y: &[f64],
    peaks_mv: &[f64],
) -> Result<PhotopeakFit, String> {
    let (mut mu, mut sigma) =
        find_photopeak(spectrum_x, spectrum_y).ok_or("no photopeak candidate in the spectrum")?;
    let mut last: Option<(FitResult, [f64; 2])> = None;
    for _ in 0..PASSES {
        let (xs, ys) = fine_histogram(peaks_mv, mu, sigma);
        let win = [mu - WINDOW_SIGMA * sigma, mu + WINDOW_SIGMA * sigma];
        let r = fit_peak(&xs, &ys, win[0], win[1]).ok_or("photopeak fit failed")?;
        if !(r.params[1].is_finite() && r.params[2] > 0.0) {
            return Err("photopeak fit diverged".into());
        }
        mu = r.params[1];
        sigma = r.params[2];
        last = Some((r, win));
    }
    let (r, win) = last.ok_or("photopeak fit failed")?;
    let (s_mu, s_sig) = (r.errors[1], r.errors[2]);
    let res = FWHM_FACTOR * sigma / mu;
    let res_err = res * ((s_sig / sigma).powi(2) + (s_mu / mu).powi(2)).sqrt();
    Ok(PhotopeakFit {
        mean_mv: mu,
        mean_err_mv: s_mu,
        sigma_mv: sigma,
        sigma_err_mv: s_sig,
        fwhm_mv: FWHM_FACTOR * sigma,
        resolution_pct: 100.0 * res,
        resolution_err_pct: 100.0 * res_err,
        chi2_ndf: if r.ndf > 0 {
            r.chi2 / r.ndf as f64
        } else {
            f64::NAN
        },
        window_mv: win,
        events_used: peaks_mv
            .iter()
            .filter(|&&v| v >= win[0] && v <= win[1])
            .count(),
        engine_resolution_pct: None,
    })
}

/// Photopeak fit of an archived study run (`spectrum.csv`, `events.csv`, `report.json`).
pub fn photopeak_for_run(run_dir: &Path) -> Result<PhotopeakFit, String> {
    let read = |name: &str| {
        fs::read_to_string(run_dir.join(name))
            .map_err(|e| format!("{name}: {e} (a study run is needed)"))
    };
    let spec = read("spectrum.csv")?;
    let x = csv_column(&spec, "bin_center_mv")?;
    let y = csv_column(&spec, "counts")?;
    let peaks = csv_column(&read("events.csv")?, "peak_mv")?;
    let mut fit = fit_photopeak(&x, &y, &peaks)?;
    fit.engine_resolution_pct = read("report.json")
        .ok()
        .and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok())
        .and_then(|v| v.pointer("/analysis/mca/fit/resolution_pct")?.as_f64());
    Ok(fit)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Deterministic normal samples (Box–Muller on a 64-bit LCG).
    fn normal_samples(n: usize, mu: f64, sigma: f64, seed: u64) -> Vec<f64> {
        let mut s = seed;
        let mut u = || {
            s = s
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            ((s >> 11) as f64 + 0.5) / (1u64 << 53) as f64
        };
        (0..n)
            .map(|_| {
                let (a, b) = (u(), u());
                mu + sigma * (-2.0 * a.ln()).sqrt() * (2.0 * std::f64::consts::PI * b).cos()
            })
            .collect()
    }

    fn coarse(values: &[f64], w: f64, n: usize) -> (Vec<f64>, Vec<f64>) {
        let mut y = vec![0.0; n];
        for &v in values {
            let k = (v / w).floor();
            if k >= 0.0 && (k as usize) < n {
                y[k as usize] += 1.0;
            }
        }
        ((0..n).map(|k| (k as f64 + 0.5) * w).collect(), y)
    }

    /// Known Gaussian on a flat Compton-like continuum: μ, σ and R recovered within 3σ of the
    /// fit errors, and σ(μ) close to the statistical limit σ/√N.
    #[test]
    fn recovers_known_photopeak_on_continuum() {
        let (mu, sigma, n) = (500.0, 15.0, 20_000);
        let mut v = normal_samples(n, mu, sigma, 7);
        // flat continuum 0..450 mV and a weak bump at 200 mV (must not be taken as the peak)
        let mut s = 11u64;
        for _ in 0..30_000 {
            s = s.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1);
            v.push(450.0 * ((s >> 11) as f64 / (1u64 << 53) as f64));
        }
        v.extend(normal_samples(2_000, 200.0, 20.0, 3));
        let (x, y) = coarse(&v, 8.0, 100);
        let f = fit_photopeak(&x, &y, &v).unwrap();
        assert!((f.mean_mv - mu).abs() < 3.0 * f.mean_err_mv + 0.05, "{f:?}");
        assert!(
            (f.sigma_mv - sigma).abs() < 3.0 * f.sigma_err_mv + 0.05,
            "{f:?}"
        );
        let r_true = 100.0 * FWHM_FACTOR * sigma / mu;
        assert!(
            (f.resolution_pct - r_true).abs() < 3.0 * f.resolution_err_pct + 0.01,
            "{f:?}"
        );
        let stat = sigma / (n as f64).sqrt();
        assert!(
            f.mean_err_mv > 0.7 * stat && f.mean_err_mv < 1.6 * stat,
            "{f:?}"
        );
        assert!(f.chi2_ndf > 0.3 && f.chi2_ndf < 2.5, "{f:?}");
    }

    #[test]
    fn rejects_empty_spectrum_and_reads_columns() {
        assert!(fit_photopeak(&[0.0; 10], &[0.0; 10], &[]).is_err());
        let c = csv_column("a,b\n1,2\n3,x\n5,6\n", "b").unwrap();
        assert_eq!(c, [2.0, 6.0]);
        assert!(csv_column("a\n1\n", "b").is_err());
    }
}
