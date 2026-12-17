//! Laboratory HV plateau and integral threshold scan protocols (EC evidence class).
//!
//! Experimental measurements uploaded by the physicist (`HV_V, rate_hz[, err_hz]` or
//! `threshold_mV, rate_hz[, err_hz]`) are analyzed directly to extract:
//! - HV operating plateau window, plateau slope (%/100 V), and recommended operating HV.
//! - Integral threshold scan differential spectrum (-dR/dV_th), noise valley, and signal peak.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub struct LabScanPoint {
    pub x: f64,
    pub rate_hz: f64,
    #[serde(default)]
    pub err_hz: Option<f64>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct LabScanRequest {
    /// `"hv-plateau"` or `"threshold-scan"`.
    pub mode: String,
    #[serde(default)]
    pub csv_text: Option<String>,
    #[serde(default)]
    pub points: Vec<LabScanPoint>,
}

#[derive(Debug, Clone, Serialize)]
pub struct LabScanReport {
    pub mode: String,
    /// Always `"EC"` (Experimental Calibration from user laboratory scan).
    pub evidence_class: String,
    pub points_used: usize,
    pub sorted_points: Vec<LabScanPoint>,
    /// HV plateau fields (populated when `mode == "hv-plateau"`).
    pub plateau_start_v: Option<f64>,
    pub plateau_end_v: Option<f64>,
    pub plateau_width_v: Option<f64>,
    pub recommended_hv_v: Option<f64>,
    pub plateau_mean_rate_hz: Option<f64>,
    pub plateau_slope_pct_per_100v: Option<f64>,
    pub plateau_fit_line: Vec<[f64; 2]>,
    /// Threshold scan fields (populated when `mode == "threshold-scan"`).
    pub noise_cutoff_mv: Option<f64>,
    pub signal_peak_mv: Option<f64>,
    pub signal_peak_deriv: Option<f64>,
    pub derivative_curve: Vec<[f64; 2]>,
    pub summary: String,
}

/// Parses a 2- or 3-column CSV/TSV laboratory scan (`x, rate_hz[, err_hz]`).
pub fn parse_lab_scan_csv(csv_text: &str) -> Result<Vec<LabScanPoint>, String> {
    let mut pts = Vec::new();
    for raw_line in csv_text.lines() {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let tokens: Vec<&str> = if line.contains(',') {
            line.split(',')
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .collect()
        } else if line.contains(';') {
            line.split(';')
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .collect()
        } else {
            line.split_whitespace().collect()
        };
        if tokens.len() < 2 {
            continue;
        }
        let Ok(x) = tokens[0].parse::<f64>() else {
            continue; // skip header row
        };
        let Ok(rate_hz) = tokens[1].parse::<f64>() else {
            continue;
        };
        if !x.is_finite() || !rate_hz.is_finite() {
            continue;
        }
        let err_hz = tokens
            .get(2)
            .and_then(|t| t.parse::<f64>().ok())
            .filter(|e| e.is_finite() && *e > 0.0);
        pts.push(LabScanPoint { x, rate_hz, err_hz });
    }
    if pts.len() < 5 {
        return Err(format!(
            "Lab scan requires at least 5 numeric (x, rate_hz) rows (parsed {}).",
            pts.len()
        ));
    }
    Ok(pts)
}

fn ols_line(pts: &[LabScanPoint]) -> (f64, f64, f64, f64) {
    let mut sw = 0.0;
    let mut sx = 0.0;
    let mut sy = 0.0;
    let mut sxx = 0.0;
    let mut sxy = 0.0;
    for p in pts {
        let w = match p.err_hz {
            Some(e) if e > 0.0 => 1.0 / (e * e),
            _ => 1.0,
        };
        sw += w;
        sx += w * p.x;
        sy += w * p.rate_hz;
        sxx += w * p.x * p.x;
        sxy += w * p.x * p.rate_hz;
    }
    let mean_x = sx / sw.max(1e-30);
    let mean_y = sy / sw.max(1e-30);
    let den = (sxx - sw * mean_x * mean_x).max(1e-18);
    let slope = (sxy - sw * mean_x * mean_y) / den;
    let intercept = mean_y - slope * mean_x;
    let mut rss = 0.0;
    for p in pts {
        let r = p.rate_hz - (intercept + slope * p.x);
        rss += r * r;
    }
    let rmse = (rss / pts.len().max(1) as f64).sqrt();
    (intercept, slope, mean_y, rmse)
}

fn seg_slope_pct_per_100v(a: LabScanPoint, b: LabScanPoint) -> f64 {
    let dv = (b.x - a.x).abs();
    if dv < 1e-9 {
        return f64::INFINITY;
    }
    let mid_r = 0.5 * (a.rate_hz + b.rate_hz);
    if mid_r <= 1e-9 {
        return f64::INFINITY;
    }
    ((b.rate_hz - a.rate_hz) / mid_r) * (100.0 / dv) * 100.0
}

fn analyze_hv_plateau(pts: Vec<LabScanPoint>) -> Result<LabScanReport, String> {
    let n = pts.len();
    let mut pos_rates: Vec<f64> = pts.iter().map(|p| p.rate_hz).filter(|r| *r > 0.0).collect();
    if pos_rates.len() < 4 {
        return Err("HV plateau scan requires at least 4 positive count-rate points.".to_string());
    }
    pos_rates.sort_by(|a, b| a.total_cmp(b));
    let median_rate = pos_rates[pos_rates.len() / 2];
    let min_active_rate = if pts[0].rate_hz < 0.25 * median_rate {
        0.25 * median_rate
    } else {
        0.05 * median_rate
    };

    // 1. Find the flattest 3-point core in the active signal region
    let mut best_core: Option<(usize, f64, f64)> = None;
    for i in 0..=(n - 3) {
        let win = &pts[i..=i + 2];
        let span = win[2].x - win[0].x;
        if span <= 1e-6 {
            continue;
        }
        let (_, slope, mean_r, rmse) = ols_line(win);
        if mean_r < min_active_rate {
            continue;
        }
        let slope_pct = (slope / mean_r) * 10_000.0;
        let rel_rmse = rmse / mean_r;
        let max_seg = seg_slope_pct_per_100v(win[0], win[1])
            .abs()
            .max(seg_slope_pct_per_100v(win[1], win[2]).abs());
        // Physical plateaus have small non-negative or near-zero slope
        let neg_penalty = if slope_pct < -2.0 {
            (-slope_pct) * 2.0
        } else {
            0.0
        };
        let score = slope_pct.abs() + neg_penalty + 60.0 * rel_rmse + 0.35 * max_seg;
        if best_core.is_none_or(|(_, best_s, _)| score < best_s) {
            best_core = Some((i, score, slope_pct.abs()));
        }
    }

    let (core_start, _, core_abs_slope) = best_core.ok_or_else(|| {
        "Could not locate an active HV plateau region above the noise floor.".to_string()
    })?;
    let mut left = core_start;
    let mut right = core_start + 2;
    let seg_limit = (2.5 * core_abs_slope + 5.0).clamp(8.0, 20.0);

    // 2. Expand left and right across contiguous points belonging to the same flat plateau
    while left > 0 {
        let s = seg_slope_pct_per_100v(pts[left - 1], pts[left]).abs();
        let (_, w_slope, w_mean, w_rmse) = ols_line(&pts[left - 1..=right]);
        let w_slope_pct = (w_slope / w_mean.max(1e-9)) * 10_000.0;
        if pts[left - 1].rate_hz >= min_active_rate
            && s <= seg_limit
            && w_slope_pct.abs() <= 18.0
            && (w_rmse / w_mean.max(1e-9)) <= 0.08
        {
            left -= 1;
        } else {
            break;
        }
    }
    while right + 1 < n {
        let s = seg_slope_pct_per_100v(pts[right], pts[right + 1]).abs();
        let (_, w_slope, w_mean, w_rmse) = ols_line(&pts[left..=right + 1]);
        let w_slope_pct = (w_slope / w_mean.max(1e-9)) * 10_000.0;
        if pts[right + 1].rate_hz >= min_active_rate
            && s <= seg_limit
            && w_slope_pct.abs() <= 18.0
            && (w_rmse / w_mean.max(1e-9)) <= 0.08
        {
            right += 1;
        } else {
            break;
        }
    }

    let plateau = &pts[left..=right];
    let (intercept, slope, mean_r, _) = ols_line(plateau);
    let slope_pct = (slope / mean_r.max(1e-9)) * 10_000.0;
    let v_start = plateau[0].x;
    let v_end = plateau[plateau.len() - 1].x;
    let width = (v_end - v_start).max(0.0);
    // Standard lab practice: bias slightly below plateau midpoint (45%) for margin from breakdown
    let v_op = v_start + 0.45 * width;
    let fit_line = vec![
        [v_start, intercept + slope * v_start],
        [v_end, intercept + slope * v_end],
    ];

    let summary = format!(
        "EC HV Plateau: {:.0}–{:.0} V (width {:.0} V), slope {:.2}%/100V, recommended V_op = {:.0} V (mean {:.1} Hz).",
        v_start, v_end, width, slope_pct, v_op, mean_r
    );

    Ok(LabScanReport {
        mode: "hv-plateau".to_string(),
        evidence_class: "EC".to_string(),
        points_used: n,
        sorted_points: pts,
        plateau_start_v: Some(v_start),
        plateau_end_v: Some(v_end),
        plateau_width_v: Some(width),
        recommended_hv_v: Some(v_op),
        plateau_mean_rate_hz: Some(mean_r),
        plateau_slope_pct_per_100v: Some(slope_pct),
        plateau_fit_line: fit_line,
        noise_cutoff_mv: None,
        signal_peak_mv: None,
        signal_peak_deriv: None,
        derivative_curve: Vec::new(),
        summary,
    })
}

fn analyze_threshold_scan(pts: Vec<LabScanPoint>) -> Result<LabScanReport, String> {
    let n = pts.len();
    let mut deriv = Vec::with_capacity(n);
    for i in 0..n {
        let d = if i == 0 {
            let dx = (pts[1].x - pts[0].x).max(1e-9);
            -(pts[1].rate_hz - pts[0].rate_hz) / dx
        } else if i + 1 == n {
            let dx = (pts[n - 1].x - pts[n - 2].x).max(1e-9);
            -(pts[n - 1].rate_hz - pts[n - 2].rate_hz) / dx
        } else {
            let dx = (pts[i + 1].x - pts[i - 1].x).max(1e-9);
            -(pts[i + 1].rate_hz - pts[i - 1].rate_hz) / dx
        };
        deriv.push([pts[i].x, d.max(0.0)]);
    }

    // Light 3-point smoothing for robust valley/peak detection while preserving edge points
    let mut smooth = vec![0.0; n];
    for i in 0..n {
        if i == 0 || i + 1 == n {
            smooth[i] = deriv[i][1];
        } else {
            smooth[i] = 0.25 * deriv[i - 1][1] + 0.5 * deriv[i][1] + 0.25 * deriv[i + 1][1];
        }
    }

    // Identify noise valley after initial pedestal drop, then primary differential signal peak
    let mut valley_idx = 0usize;
    for i in 1..(n - 1) {
        if smooth[i] <= smooth[i - 1] && smooth[i] <= smooth[i + 1] {
            valley_idx = i;
            break;
        }
    }
    if valley_idx == 0 {
        let mut min_v = f64::INFINITY;
        for (i, &s) in smooth.iter().enumerate().take(n.saturating_sub(2)).skip(1) {
            if s < min_v {
                min_v = s;
                valley_idx = i;
            }
        }
    }

    let search_start = if valley_idx + 1 < n {
        valley_idx + 1
    } else {
        0
    };
    let mut peak_idx = search_start;
    let mut peak_val = -1.0_f64;
    for (i, &s) in smooth.iter().enumerate().skip(search_start) {
        if s > peak_val {
            peak_val = s;
            peak_idx = i;
        }
    }
    // Refine peak index using raw derivative in +-1 neighbor around smoothed peak
    let lo = peak_idx.saturating_sub(1);
    let hi = (peak_idx + 1).min(n - 1);
    let mut raw_peak_idx = peak_idx;
    for (i, d) in deriv.iter().enumerate().take(hi + 1).skip(lo) {
        if d[1] > deriv[raw_peak_idx][1] {
            raw_peak_idx = i;
        }
    }

    let noise_cutoff_mv = deriv[valley_idx][0];
    let signal_peak_mv = deriv[raw_peak_idx][0];
    let signal_peak_deriv = deriv[raw_peak_idx][1];
    let summary = format!(
        "EC Threshold Scan: noise valley at V_th = {:.1} mV, differential peak (-dR/dV) at {:.1} mV ({:.2} Hz/mV).",
        noise_cutoff_mv, signal_peak_mv, signal_peak_deriv
    );

    Ok(LabScanReport {
        mode: "threshold-scan".to_string(),
        evidence_class: "EC".to_string(),
        points_used: n,
        sorted_points: pts,
        plateau_start_v: None,
        plateau_end_v: None,
        plateau_width_v: None,
        recommended_hv_v: None,
        plateau_mean_rate_hz: None,
        plateau_slope_pct_per_100v: None,
        plateau_fit_line: Vec::new(),
        noise_cutoff_mv: Some(noise_cutoff_mv),
        signal_peak_mv: Some(signal_peak_mv),
        signal_peak_deriv: Some(signal_peak_deriv),
        derivative_curve: deriv,
        summary,
    })
}

/// Executes laboratory HV plateau or integral threshold scan analysis (EC evidence class).
pub fn analyze_lab_scan(req: &LabScanRequest) -> Result<LabScanReport, String> {
    let mut pts = if !req.points.is_empty() {
        req.points.clone()
    } else if let Some(csv) = req.csv_text.as_deref() {
        parse_lab_scan_csv(csv)?
    } else {
        return Err("Provide either `points` or `csv_text` for lab scan analysis.".to_string());
    };

    pts.retain(|p| p.x.is_finite() && p.rate_hz.is_finite() && p.rate_hz >= 0.0);
    if pts.len() < 5 {
        return Err(format!(
            "Lab scan requires at least 5 valid finite points (got {}).",
            pts.len()
        ));
    }
    pts.sort_by(|a, b| a.x.total_cmp(&b.x));

    match req.mode.trim().to_ascii_lowercase().as_str() {
        "hv-plateau" | "hv_plateau" | "plateau" => analyze_hv_plateau(pts),
        "threshold-scan" | "threshold_scan" | "threshold" => analyze_threshold_scan(pts),
        other => Err(format!(
            "Unsupported lab scan mode '{other}'. Expected 'hv-plateau' or 'threshold-scan'."
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hv_plateau_extracts_operating_window_and_low_slope() {
        let csv = "\
# HV_V, rate_hz, err_hz
650, 3.0, 1.0
700, 12.0, 2.0
750, 145.0, 8.0
800, 690.0, 15.0
850, 992.0, 18.0
900, 1008.0, 18.0
950, 1022.0, 18.0
1000, 1038.0, 18.0
1050, 1054.0, 18.0
1100, 1071.0, 18.0
1150, 1090.0, 19.0
1200, 1490.0, 25.0
1250, 2750.0, 40.0
1300, 5400.0, 70.0
";
        let rep = analyze_lab_scan(&LabScanRequest {
            mode: "hv-plateau".to_string(),
            csv_text: Some(csv.to_string()),
            points: Vec::new(),
        })
        .unwrap();
        assert_eq!(rep.evidence_class, "EC");
        let v_start = rep.plateau_start_v.unwrap();
        let v_end = rep.plateau_end_v.unwrap();
        let v_op = rep.recommended_hv_v.unwrap();
        let slope = rep.plateau_slope_pct_per_100v.unwrap();
        assert!((840.0..=910.0).contains(&v_start), "v_start={v_start}");
        assert!((1100.0..=1160.0).contains(&v_end), "v_end={v_end}");
        assert!((920.0..=1080.0).contains(&v_op), "v_op={v_op}");
        assert!((1.0..=6.0).contains(&slope), "slope={slope:.2}%/100V");
    }

    #[test]
    fn threshold_scan_recovers_noise_valley_and_differential_photopeak() {
        // Synthetic integral curve: exponential noise pedestal + logistic photopeak step at 180 mV
        let mut pts = Vec::new();
        for k in 0..32 {
            let v = 10.0 + (k as f64) * 10.0;
            let noise = 4000.0 * (-v / 14.0).exp();
            let signal = 1200.0 / (1.0 + ((v - 180.0) / 14.0).exp());
            pts.push(LabScanPoint {
                x: v,
                rate_hz: noise + signal,
                err_hz: None,
            });
        }
        let rep = analyze_lab_scan(&LabScanRequest {
            mode: "threshold-scan".to_string(),
            csv_text: None,
            points: pts,
        })
        .unwrap();
        assert_eq!(rep.evidence_class, "EC");
        let valley = rep.noise_cutoff_mv.unwrap();
        let peak = rep.signal_peak_mv.unwrap();
        assert!((60.0..=140.0).contains(&valley), "valley={valley} mV");
        assert!((165.0..=195.0).contains(&peak), "peak={peak} mV");
    }

    #[test]
    fn csv_parser_skips_comments_and_headers() {
        let csv =
            "# demo\nHV_V;rate_hz;err_hz\n700;10;1\n800;100;5\n900;102;5\n1000;104;5\n1100;106;5\n";
        let pts = parse_lab_scan_csv(csv).unwrap();
        assert_eq!(pts.len(), 5);
        assert_eq!(pts[0].err_hz, Some(1.0));
    }
}
