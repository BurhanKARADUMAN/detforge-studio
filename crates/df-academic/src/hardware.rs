use crate::{compare_experimental_spectrum, ExpCompareReport, ExpCompareRequest};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Deserialize)]
pub struct HardwareBridgeRequest {
    pub csv_text: String,
    #[serde(default)]
    pub format: Option<String>,
    #[serde(default)]
    pub polarity: Option<String>,
    #[serde(default = "default_threshold_mv")]
    pub threshold_mv: f64,
    #[serde(default = "default_window_ns")]
    pub coincidence_window_ns: f64,
    #[serde(default = "default_holdoff_ns")]
    pub holdoff_ns: f64,
    #[serde(default = "default_bins")]
    pub bins: usize,
    #[serde(default)]
    pub compare_target: Option<String>,
    #[serde(default)]
    pub sim_x: Vec<f64>,
    #[serde(default)]
    pub sim_counts: Vec<f64>,
    #[serde(default)]
    pub label: Option<String>,
}

fn default_threshold_mv() -> f64 {
    25.0
}

fn default_window_ns() -> f64 {
    15.0
}

fn default_holdoff_ns() -> f64 {
    8.0
}

fn default_bins() -> usize {
    40
}

#[derive(Debug, Clone, Serialize)]
pub struct HardwareBridgeReport {
    pub label: String,
    pub detected_format: String,
    pub polarity_used: String,
    pub rows_parsed: usize,
    pub channels: usize,
    pub live_time_us: f64,
    pub ch1_counts: usize,
    pub ch2_counts: usize,
    pub coincidence_counts: usize,
    pub ch1_rate_khz: f64,
    pub ch2_rate_khz: f64,
    pub coinc_rate_khz: f64,
    pub mean_ch1_mv: f64,
    pub mean_ch2_mv: f64,
    pub mean_dt_ns: Option<f64>,
    pub std_dt_ns: Option<f64>,
    pub preview_t_ns: Vec<f64>,
    pub preview_ch1_mv: Vec<f64>,
    pub preview_ch2_mv: Vec<f64>,
    pub hist_x: Vec<f64>,
    pub hist_counts: Vec<f64>,
    pub hist_x_unit: String,
    pub comparison: Option<ExpCompareReport>,
    pub summary: String,
}

#[derive(Debug, Clone, Copy)]
struct PulseHit {
    t_ns: f64,
    peak_mv: f64,
}

fn parse_numeric_rows(text: &str) -> (String, Vec<Vec<f64>>) {
    let mut header = String::new();
    let mut rows = Vec::new();
    for raw in text.lines() {
        let line = raw.trim();
        if line.is_empty() {
            continue;
        }
        if line.starts_with('#') || line.starts_with('%') || line.starts_with("//") {
            if header.is_empty() {
                header = line.to_ascii_lowercase();
            }
            continue;
        }
        let cleaned = line.replace([',', ';', '\t'], " ");
        let nums: Vec<f64> = cleaned
            .split_whitespace()
            .filter_map(|tok| tok.parse::<f64>().ok())
            .filter(|v| v.is_finite())
            .collect();
        if nums.len() >= 2 {
            rows.push(nums);
        } else if header.is_empty() {
            header = line.to_ascii_lowercase();
        }
    }
    // Rows must share one column count (the branches below index fixed columns). Vendor exports
    // put a preamble (record length, sample interval, ...) in the first columns of the first data
    // rows: use the most common column count, keep the trailing columns of longer rows and drop
    // shorter rows (benchmark q4c).
    let mut freq: Vec<(usize, usize)> = Vec::new();
    for r in &rows {
        match freq.iter_mut().find(|(len, _)| *len == r.len()) {
            Some(f) => f.1 += 1,
            None => freq.push((r.len(), 1)),
        }
    }
    if let Some(&(width, _)) = freq.iter().max_by_key(|&&(len, cnt)| (cnt, len)) {
        rows = rows
            .into_iter()
            .filter(|r| r.len() >= width)
            .map(|r| r[r.len() - width..].to_vec())
            .collect();
    }
    (header, rows)
}

fn extract_waveform_pulses(
    ts_ns: &[f64],
    vs_mv: &[f64],
    threshold_mv: f64,
    holdoff_ns: f64,
) -> Vec<PulseHit> {
    let mut hits = Vec::new();
    let n = ts_ns.len().min(vs_mv.len());
    if n < 3 {
        return hits;
    }
    let mut i = 1usize;
    let mut last_t = f64::NEG_INFINITY;
    while i < n {
        if vs_mv[i - 1] < threshold_mv && vs_mv[i] >= threshold_mv {
            let dv = (vs_mv[i] - vs_mv[i - 1]).max(1e-9);
            let frac = ((threshold_mv - vs_mv[i - 1]) / dv).clamp(0.0, 1.0);
            let t_cross = ts_ns[i - 1] + frac * (ts_ns[i] - ts_ns[i - 1]);
            if t_cross - last_t >= holdoff_ns {
                let mut peak = vs_mv[i];
                let mut j = i;
                while j < n && vs_mv[j] >= threshold_mv * 0.5 {
                    if vs_mv[j] > peak {
                        peak = vs_mv[j];
                    }
                    j += 1;
                }
                hits.push(PulseHit {
                    t_ns: t_cross,
                    peak_mv: peak,
                });
                last_t = t_cross;
                i = j.max(i + 1);
                continue;
            }
        }
        i += 1;
    }
    hits
}

fn match_coincidences(
    ch1: &[PulseHit],
    ch2: &[PulseHit],
    window_ns: f64,
) -> (Vec<f64>, Vec<f64>, Vec<f64>) {
    let mut dts = Vec::new();
    let mut v1s = Vec::new();
    let mut v2s = Vec::new();
    if ch1.is_empty() || ch2.is_empty() {
        return (dts, v1s, v2s);
    }
    let mut j = 0usize;
    for h1 in ch1 {
        while j < ch2.len() && ch2[j].t_ns < h1.t_ns - window_ns {
            j += 1;
        }
        let mut best_k = None;
        let mut best_abs = f64::INFINITY;
        let mut k = j;
        while k < ch2.len() && ch2[k].t_ns <= h1.t_ns + window_ns {
            let ad = (ch2[k].t_ns - h1.t_ns).abs();
            if ad < best_abs {
                best_abs = ad;
                best_k = Some(k);
            }
            k += 1;
        }
        if let Some(idx) = best_k {
            dts.push(ch2[idx].t_ns - h1.t_ns);
            v1s.push(h1.peak_mv);
            v2s.push(ch2[idx].peak_mv);
        }
    }
    (dts, v1s, v2s)
}

fn build_histogram(
    values: &[f64],
    bins: usize,
    range_opt: Option<(f64, f64)>,
) -> (Vec<f64>, Vec<f64>) {
    let n_bins = bins.clamp(8, 128);
    if values.is_empty() {
        let (lo, hi) = range_opt.unwrap_or((0.0, 100.0));
        let bw = (hi - lo).max(1e-6) / (n_bins as f64);
        let xs = (0..n_bins).map(|i| lo + (i as f64 + 0.5) * bw).collect();
        return (xs, vec![0.0; n_bins]);
    }
    let (lo, hi) = range_opt.unwrap_or_else(|| {
        let mn = values.iter().copied().fold(f64::INFINITY, f64::min);
        let mx = values.iter().copied().fold(f64::NEG_INFINITY, f64::max);
        if (mx - mn).abs() < 1e-6 {
            (mn - 1.0, mx + 1.0)
        } else {
            (mn, mx)
        }
    });
    let span = (hi - lo).max(1e-6);
    let bw = span / (n_bins as f64);
    let xs: Vec<f64> = (0..n_bins).map(|i| lo + (i as f64 + 0.5) * bw).collect();
    let mut counts = vec![0.0; n_bins];
    for &v in values {
        if v >= lo && v <= hi {
            let idx = (((v - lo) / bw) as usize).min(n_bins - 1);
            counts[idx] += 1.0;
        }
    }
    (xs, counts)
}

fn detect_format(req_fmt: Option<&str>, header: &str, rows: &[Vec<f64>]) -> &'static str {
    if let Some(f) = req_fmt.map(str::trim).filter(|s| !s.is_empty()) {
        match f.to_ascii_lowercase().as_str() {
            "stm32" | "timestamp" | "events" => return "stm32-events",
            "pmt-pair" | "pmt1-pmt2" => return "pmt1-pmt2-waveform",
            "oscilloscope" | "scope" | "waveform" => return "oscilloscope-waveform",
            _ => {}
        }
    }
    if header.contains("stm32")
        || header.contains("t1_ns")
        || header.contains("channel")
        || header.contains("event_id")
    {
        return "stm32-events";
    }
    let cols = rows.first().map_or(2, Vec::len);
    if cols >= 4 {
        return "stm32-events";
    }
    if cols == 3 {
        // Check if col 0 looks like discrete channel IDs {1, 2} (STM32 channel, t_ns, mv)
        let ch_like = rows
            .iter()
            .take(50)
            .all(|r| (r[0] - 1.0).abs() < 1e-6 || (r[0] - 2.0).abs() < 1e-6);
        if ch_like {
            return "stm32-events";
        }
        return "pmt1-pmt2-waveform";
    }
    "oscilloscope-waveform"
}

pub fn analyze_hardware_csv(req: &HardwareBridgeRequest) -> Result<HardwareBridgeReport, String> {
    let (header, rows) = parse_numeric_rows(&req.csv_text);
    if rows.len() < 4 {
        return Err(
            "Hardware CSV requires at least 4 numeric rows (Oscilloscope t,V1[,V2] or STM32 event table)."
                .to_string(),
        );
    }
    let fmt = detect_format(req.format.as_deref(), &header, &rows);
    let threshold_mv = req.threshold_mv.max(0.1);
    let window_ns = req.coincidence_window_ns.max(0.1);
    let holdoff_ns = req.holdoff_ns.max(0.5);

    let mut ch1_hits: Vec<PulseHit> = Vec::new();
    let mut ch2_hits: Vec<PulseHit> = Vec::new();
    let mut preview_t_ns = Vec::new();
    let mut preview_ch1_mv = Vec::new();
    let mut preview_ch2_mv = Vec::new();
    let mut polarity_used = "positive".to_string();
    let channels: usize;
    let live_time_us: f64;

    if fmt == "stm32-events" {
        let cols = rows[0].len();
        if cols >= 5 {
            // Format: event_id, t1_ns, v1_mv, t2_ns, v2_mv
            channels = 2;
            for r in &rows {
                if r[2].abs() >= threshold_mv {
                    ch1_hits.push(PulseHit {
                        t_ns: r[1],
                        peak_mv: r[2].abs(),
                    });
                }
                if r[4].abs() >= threshold_mv {
                    ch2_hits.push(PulseHit {
                        t_ns: r[3],
                        peak_mv: r[4].abs(),
                    });
                }
            }
        } else if cols == 4 {
            // Format: t1_ns, v1_mv, t2_ns, v2_mv
            channels = 2;
            for r in &rows {
                if r[1].abs() >= threshold_mv {
                    ch1_hits.push(PulseHit {
                        t_ns: r[0],
                        peak_mv: r[1].abs(),
                    });
                }
                if r[3].abs() >= threshold_mv {
                    ch2_hits.push(PulseHit {
                        t_ns: r[2],
                        peak_mv: r[3].abs(),
                    });
                }
            }
        } else {
            // Format: channel (1|2), t_ns, v_mv
            channels = 2;
            for r in &rows {
                let ch = r[0].round() as i32;
                let t_ns = r[1];
                let v_mv = r[2].abs();
                if v_mv >= threshold_mv {
                    if ch == 2 {
                        ch2_hits.push(PulseHit {
                            t_ns,
                            peak_mv: v_mv,
                        });
                    } else {
                        ch1_hits.push(PulseHit {
                            t_ns,
                            peak_mv: v_mv,
                        });
                    }
                }
            }
        }
        ch1_hits.sort_by(|a, b| a.t_ns.total_cmp(&b.t_ns));
        ch2_hits.sort_by(|a, b| a.t_ns.total_cmp(&b.t_ns));
        let t_min = ch1_hits
            .iter()
            .chain(ch2_hits.iter())
            .map(|h| h.t_ns)
            .fold(f64::INFINITY, f64::min);
        let t_max = ch1_hits
            .iter()
            .chain(ch2_hits.iter())
            .map(|h| h.t_ns)
            .fold(f64::NEG_INFINITY, f64::max);
        live_time_us = ((t_max - t_min).max(1.0)) * 1e-3;
    } else {
        // Oscilloscope / PMT1-PMT2 continuous waveform: t, ch1 [, ch2]
        channels = if rows[0].len() >= 3 { 2 } else { 1 };
        let raw_t_span = (rows.last().unwrap()[0] - rows[0][0]).abs();
        // Auto-convert seconds -> ns if total span < 1e-2 s
        let t_scale = if raw_t_span > 0.0 && raw_t_span < 1e-2 {
            1e9
        } else {
            1.0
        };
        let ts_ns: Vec<f64> = rows.iter().map(|r| r[0] * t_scale).collect();
        let raw_v1: Vec<f64> = rows.iter().map(|r| r[1]).collect();
        let raw_v2: Vec<f64> = if channels == 2 {
            rows.iter().map(|r| r[2]).collect()
        } else {
            Vec::new()
        };

        // Auto-convert Volts -> mV if peak amplitude < 5.0 and header mentions V (not mV)
        let max_abs_v = raw_v1.iter().map(|v| v.abs()).fold(0.0_f64, f64::max);
        let v_scale = if max_abs_v > 0.0 && max_abs_v <= 5.0 && !header.contains("mv") {
            1e3
        } else {
            1.0
        };

        // Baseline estimate from first 16 samples (or median-like low percentile)
        let n_bl = raw_v1.len().clamp(1, 16);
        let bl1 = raw_v1[..n_bl].iter().sum::<f64>() / (n_bl as f64);
        let bl2 = if channels == 2 {
            raw_v2[..n_bl].iter().sum::<f64>() / (n_bl as f64)
        } else {
            0.0
        };

        let centered1: Vec<f64> = raw_v1.iter().map(|v| (v - bl1) * v_scale).collect();
        let min_v = centered1.iter().copied().fold(0.0_f64, f64::min);
        let max_v = centered1.iter().copied().fold(0.0_f64, f64::max);
        let invert = match req.polarity.as_deref().unwrap_or("auto") {
            "negative" => true,
            "positive" => false,
            _ => min_v.abs() > max_v.abs() * 1.25,
        };
        let sign = if invert {
            polarity_used = "negative (inverted)".to_string();
            -1.0
        } else {
            1.0
        };
        let v1_mv: Vec<f64> = centered1.iter().map(|v| v * sign).collect();
        let v2_mv: Vec<f64> = if channels == 2 {
            raw_v2.iter().map(|v| (v - bl2) * v_scale * sign).collect()
        } else {
            Vec::new()
        };

        ch1_hits = extract_waveform_pulses(&ts_ns, &v1_mv, threshold_mv, holdoff_ns);
        if channels == 2 {
            ch2_hits = extract_waveform_pulses(&ts_ns, &v2_mv, threshold_mv, holdoff_ns);
        }
        live_time_us = ((ts_ns.last().unwrap() - ts_ns[0]).abs().max(1.0)) * 1e-3;

        let stride = (ts_ns.len() / 360).max(1);
        for i in (0..ts_ns.len()).step_by(stride) {
            preview_t_ns.push(ts_ns[i]);
            preview_ch1_mv.push(v1_mv[i]);
            if channels == 2 {
                preview_ch2_mv.push(v2_mv[i]);
            }
        }
    }

    let (coinc_dts, _coinc_v1, _coinc_v2) = match_coincidences(&ch1_hits, &ch2_hits, window_ns);
    let ch1_counts = ch1_hits.len();
    let ch2_counts = ch2_hits.len();
    let coincidence_counts = coinc_dts.len();
    let lt_ms = (live_time_us * 1e-3).max(1e-6);
    let ch1_rate_khz = (ch1_counts as f64) / lt_ms;
    let ch2_rate_khz = (ch2_counts as f64) / lt_ms;
    let coinc_rate_khz = (coincidence_counts as f64) / lt_ms;

    let mean_ch1_mv = if ch1_counts > 0 {
        ch1_hits.iter().map(|h| h.peak_mv).sum::<f64>() / (ch1_counts as f64)
    } else {
        0.0
    };
    let mean_ch2_mv = if ch2_counts > 0 {
        ch2_hits.iter().map(|h| h.peak_mv).sum::<f64>() / (ch2_counts as f64)
    } else {
        0.0
    };
    let (mean_dt_ns, std_dt_ns) = if !coinc_dts.is_empty() {
        let m = coinc_dts.iter().sum::<f64>() / (coinc_dts.len() as f64);
        let var = coinc_dts.iter().map(|d| (d - m).powi(2)).sum::<f64>() / (coinc_dts.len() as f64);
        (Some(m), Some(var.sqrt()))
    } else {
        (None, None)
    };

    // Choose histogram domain: TOF Δt (ns) if target is "tof" (or auto with coincidences + negative sim_x), else MCA amplitude (mV)
    let target = req.compare_target.as_deref().unwrap_or("auto");
    let use_tof_hist = match target {
        "tof" => true,
        "mca" => false,
        _ => coincidence_counts >= 4 && req.sim_x.first().is_some_and(|&x0| x0 < 0.0),
    };

    let sim_range = if req.sim_x.len() >= 4 {
        Some((
            req.sim_x.first().copied().unwrap_or(0.0),
            req.sim_x.last().copied().unwrap_or(100.0),
        ))
    } else {
        None
    };

    let (hist_x, hist_counts, hist_x_unit) = if use_tof_hist {
        let (x, c) = build_histogram(
            &coinc_dts,
            req.bins,
            sim_range.or(Some((-window_ns, window_ns))),
        );
        (x, c, "ns".to_string())
    } else {
        let amps: Vec<f64> = ch1_hits.iter().map(|h| h.peak_mv).collect();
        let (x, c) = build_histogram(&amps, req.bins, sim_range);
        (x, c, "mV".to_string())
    };

    // Live chi2/dof + pull residual comparison against active simulation curve if provided
    let label = req
        .label
        .clone()
        .unwrap_or_else(|| format!("Hardware ({fmt})"));
    let comparison = if req.sim_x.len() >= 4
        && req.sim_x.len() == req.sim_counts.len()
        && hist_counts.iter().sum::<f64>() > 0.0
    {
        let exp_text = hist_x
            .iter()
            .zip(&hist_counts)
            .map(|(x, c)| format!("{x:.6},{c:.4}"))
            .collect::<Vec<_>>()
            .join("\n");
        compare_experimental_spectrum(&ExpCompareRequest {
            sim_x: req.sim_x.clone(),
            sim_counts: req.sim_counts.clone(),
            exp_text,
            label: Some(label.clone()),
        })
        .ok()
    } else {
        None
    };

    let cmp_txt = comparison
        .as_ref()
        .map(|c| {
            format!(
                " | Sim vs HW: chi2/dof = {:.3} (dof={}), r = {:.3}, KS D = {:.3}",
                c.chi2_per_dof, c.dof, c.pearson_r, c.ks_statistic
            )
        })
        .unwrap_or_default();
    let summary = format!(
        "{label} [{fmt}]: Ch1={ch1_counts}, Ch2={ch2_counts}, Coinc={coincidence_counts} (V_th={threshold_mv:.1} mV, ±{window_ns:.1} ns){cmp_txt}."
    );

    Ok(HardwareBridgeReport {
        label,
        detected_format: fmt.to_string(),
        polarity_used,
        rows_parsed: rows.len(),
        channels,
        live_time_us,
        ch1_counts,
        ch2_counts,
        coincidence_counts,
        ch1_rate_khz,
        ch2_rate_khz,
        coinc_rate_khz,
        mean_ch1_mv,
        mean_ch2_mv,
        mean_dt_ns,
        std_dt_ns,
        preview_t_ns,
        preview_ch1_mv,
        preview_ch2_mv,
        hist_x,
        hist_counts,
        hist_x_unit,
        comparison,
        summary,
    })
}

/// Request payload for `POST /api/hardware-live` ingesting live STM32 / Arduino serial packets
/// (JSONL or CSV lines containing `t_s, ch1_hz, ch2_hz, coinc_hz[, hv_v]`).
#[derive(Debug, Clone, Deserialize)]
pub struct LiveDaqIngestRequest {
    pub stream_text: String,
    #[serde(default = "default_window_ns")]
    pub coincidence_window_ns: f64,
    #[serde(default)]
    pub label: Option<String>,
}

/// Summary and time-series report for a live STM32 / Serial DAQ capture session.
#[derive(Debug, Clone, Serialize)]
pub struct LiveDaqReport {
    pub label: String,
    pub packets_parsed: usize,
    pub live_time_s: f64,
    pub mean_ch1_hz: f64,
    pub mean_ch2_hz: f64,
    pub mean_coinc_hz: f64,
    pub estimated_accidental_hz: f64,
    pub net_true_coinc_hz: f64,
    pub t_s: Vec<f64>,
    pub ch1_hz: Vec<f64>,
    pub ch2_hz: Vec<f64>,
    pub coinc_hz: Vec<f64>,
    pub hv_v: Vec<Option<f64>>,
    /// Ready-to-analyze EC HV plateau CSV (`HV_V, rate_hz`) when `hv_v` is present in the stream.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hv_plateau_csv: Option<String>,
    pub summary: String,
}

/// Parses a live STM32 / Serial DAQ stream (JSONL or CSV) into time-series rates,
/// accidental coincidence estimate `R_acc = 2*tau*R1*R2`, and optional EC HV plateau CSV.
pub fn ingest_live_daq_stream(req: &LiveDaqIngestRequest) -> Result<LiveDaqReport, String> {
    let mut t_s = Vec::new();
    let mut ch1_hz = Vec::new();
    let mut ch2_hz = Vec::new();
    let mut coinc_hz = Vec::new();
    let mut hv_v = Vec::new();

    for raw in req.stream_text.lines() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') || line.starts_with("//") {
            continue;
        }
        if line.starts_with('{') {
            if let Ok(v) = serde_json::from_str::<serde_json::Value>(line) {
                let t = v
                    .get("t_s")
                    .or_else(|| v.get("t"))
                    .and_then(|x| x.as_f64())
                    .unwrap_or(t_s.len() as f64 * 0.25);
                let r1 = v
                    .get("ch1_hz")
                    .or_else(|| v.get("ch1"))
                    .and_then(|x| x.as_f64())
                    .unwrap_or(0.0)
                    .max(0.0);
                let r2 = v
                    .get("ch2_hz")
                    .or_else(|| v.get("ch2"))
                    .and_then(|x| x.as_f64())
                    .unwrap_or(0.0)
                    .max(0.0);
                let rc = v
                    .get("coinc_hz")
                    .or_else(|| v.get("coinc"))
                    .and_then(|x| x.as_f64())
                    .unwrap_or(0.0)
                    .max(0.0);
                let hv = v
                    .get("hv_v")
                    .or_else(|| v.get("hv"))
                    .and_then(|x| x.as_f64());
                t_s.push(t);
                ch1_hz.push(r1);
                ch2_hz.push(r2);
                coinc_hz.push(rc);
                hv_v.push(hv);
            }
            continue;
        }
        let cleaned = line.replace([',', ';', '\t'], " ");
        let nums: Vec<f64> = cleaned
            .split_whitespace()
            .filter_map(|tok| tok.parse::<f64>().ok())
            .filter(|v| v.is_finite())
            .collect();
        if nums.len() >= 3 {
            let t = nums[0];
            let r1 = nums[1].max(0.0);
            let r2 = nums[2].max(0.0);
            let rc = nums.get(3).copied().unwrap_or(0.0).max(0.0);
            let hv = nums.get(4).copied();
            t_s.push(t);
            ch1_hz.push(r1);
            ch2_hz.push(r2);
            coinc_hz.push(rc);
            hv_v.push(hv);
        }
    }

    if t_s.is_empty() {
        return Err(
            "Live DAQ stream contains no valid JSONL or CSV packets (expected t_s, ch1_hz, ch2_hz, coinc_hz[, hv_v])."
                .to_string(),
        );
    }

    let n = t_s.len() as f64;
    let live_time_s = if t_s.len() >= 2 {
        (t_s.last().copied().unwrap_or(0.0) - t_s[0]).abs().max(0.1)
    } else {
        0.25
    };
    let mean_ch1_hz = ch1_hz.iter().sum::<f64>() / n;
    let mean_ch2_hz = ch2_hz.iter().sum::<f64>() / n;
    let mean_coinc_hz = coinc_hz.iter().sum::<f64>() / n;
    let tau_s = req.coincidence_window_ns.max(0.1) * 1e-9;
    let estimated_accidental_hz = 2.0 * tau_s * mean_ch1_hz * mean_ch2_hz;
    let net_true_coinc_hz = (mean_coinc_hz - estimated_accidental_hz).max(0.0);

    let hv_rows: Vec<String> = hv_v
        .iter()
        .zip(&ch1_hz)
        .filter_map(|(hv_opt, &r1)| hv_opt.map(|hv| format!("{hv:.1},{r1:.2}")))
        .collect();
    let hv_plateau_csv = if hv_rows.len() >= 4 {
        Some(format!("# HV_V, rate_hz\n{}", hv_rows.join("\n")))
    } else {
        None
    };

    let label = req
        .label
        .clone()
        .unwrap_or_else(|| "STM32 Live DAQ".to_string());
    let summary = format!(
        "{label}: {} packets ({live_time_s:.1} s) | Ch1={mean_ch1_hz:.1} Hz, Ch2={mean_ch2_hz:.1} Hz, Coinc={mean_coinc_hz:.2} Hz (R_acc={estimated_accidental_hz:.4} Hz).",
        t_s.len()
    );

    Ok(LiveDaqReport {
        label,
        packets_parsed: t_s.len(),
        live_time_s,
        mean_ch1_hz,
        mean_ch2_hz,
        mean_coinc_hz,
        estimated_accidental_hz,
        net_true_coinc_hz,
        t_s,
        ch1_hz,
        ch2_hz,
        coinc_hz,
        hv_v,
        hv_plateau_csv,
        summary,
    })
}

#[cfg(test)]
#[path = "hardware_bridge_tests.rs"]
mod hardware_bridge_tests;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracts_pmt1_pmt2_negative_pulses_and_counts_coincidences() {
        // Synthesize 400 ns oscilloscope trace (1 ns step) with 3 negative PMT1-PMT2 coincidences + 1 Ch1-only noise pulse
        let mut lines = vec!["# time_ns, pmt1_mV, pmt2_mV".to_string()];
        let events1 = [(50.0, 120.0), (150.0, 140.0), (250.0, 130.0), (340.0, 90.0)];
        let events2 = [(52.0, 115.0), (151.5, 135.0), (252.5, 125.0)];
        for i in 0..400 {
            let t = i as f64;
            let mut v1 = 0.0;
            let mut v2 = 0.0;
            for &(t0, amp) in &events1 {
                v1 -= amp * (-0.5 * ((t - t0) / 2.2).powi(2)).exp();
            }
            for &(t0, amp) in &events2 {
                v2 -= amp * (-0.5 * ((t - t0) / 2.2).powi(2)).exp();
            }
            lines.push(format!("{t:.2},{v1:.3},{v2:.3}"));
        }

        let rep = analyze_hardware_csv(&HardwareBridgeRequest {
            csv_text: lines.join("\n"),
            format: Some("auto".to_string()),
            polarity: Some("auto".to_string()),
            threshold_mv: 30.0,
            coincidence_window_ns: 10.0,
            holdoff_ns: 12.0,
            bins: 20,
            compare_target: Some("tof".to_string()),
            sim_x: (-10..10).map(|k| k as f64).collect(),
            sim_counts: (-10..10)
                .map(|k| 10.0 * (-0.5 * ((k as f64 - 2.0) / 1.0).powi(2)).exp())
                .collect(),
            label: Some("PMT1-PMT2 Scope Test".to_string()),
        })
        .unwrap();

        assert_eq!(rep.detected_format, "pmt1-pmt2-waveform");
        assert!(rep.polarity_used.contains("negative"));
        assert_eq!(rep.ch1_counts, 4);
        assert_eq!(rep.ch2_counts, 3);
        assert_eq!(rep.coincidence_counts, 3);
        let dt = rep.mean_dt_ns.unwrap();
        assert!(
            (dt - 2.0).abs() < 0.6,
            "Expected mean dt ~2.0 ns, got {dt:.3}"
        );
        assert!(rep.comparison.is_some());
    }

    #[test]
    fn parses_stm32_event_log_and_compares_mca_chi2_against_sim() {
        let mut lines = vec!["event_id,t1_ns,v1_mv,t2_ns,v2_mv".to_string()];
        // Triangular / bell-shaped peak centered at 100 mV (width ~10 mV)
        for i in 0..160 {
            let t1 = (i as f64) * 500.0;
            let u1 = ((i * 37 + 13) % 97) as f64 / 97.0;
            let u2 = ((i * 53 + 7) % 89) as f64 / 89.0;
            let u3 = ((i * 71 + 19) % 83) as f64 / 83.0;
            let v1 = 100.0 + (u1 + u2 + u3 - 1.5) * 20.0;
            let t2 = t1 + 1.5;
            let v2 = 95.0;
            lines.push(format!("{i},{t1:.1},{v1:.2},{t2:.1},{v2:.2}"));
        }
        let sim_x: Vec<f64> = (0..20).map(|i| 60.0 + (i as f64) * 4.0).collect();
        let sim_counts: Vec<f64> = sim_x
            .iter()
            .map(|&x| 25.0 * (-0.5 * ((x - 100.0) / 10.0).powi(2)).exp())
            .collect();

        let rep = analyze_hardware_csv(&HardwareBridgeRequest {
            csv_text: lines.join("\n"),
            format: Some("stm32".to_string()),
            polarity: None,
            threshold_mv: 25.0,
            coincidence_window_ns: 10.0,
            holdoff_ns: 8.0,
            bins: 20,
            compare_target: Some("mca".to_string()),
            sim_x,
            sim_counts,
            label: Some("STM32 Log".to_string()),
        })
        .unwrap();

        assert_eq!(rep.detected_format, "stm32-events");
        assert_eq!(rep.ch1_counts, 160);
        assert_eq!(rep.coincidence_counts, 160);
        let cmp = rep.comparison.expect("MCA comparison should be computed");
        assert!(cmp.chi2_per_dof.is_finite() && cmp.dof >= 1);
        assert!(
            cmp.pearson_r > 0.75,
            "Expected pearson_r > 0.75, got {}",
            cmp.pearson_r
        );
    }

    #[test]
    fn ingests_live_stm32_jsonl_and_csv_packets_with_hv_export() {
        let stream = concat!(
            "# t_s, ch1_hz, ch2_hz, coinc_hz, hv_v\n",
            "{\"t_s\":0.0,\"ch1_hz\":120.0,\"ch2_hz\":115.0,\"coinc_hz\":4.2,\"hv_v\":800.0}\n",
            "{\"t_s\":0.5,\"ch1_hz\":450.0,\"ch2_hz\":440.0,\"coinc_hz\":5.0,\"hv_v\":850.0}\n",
            "1.0, 480.0, 470.0, 5.1, 900.0\n",
            "1.5, 495.0, 485.0, 5.3, 950.0\n"
        );
        let rep = ingest_live_daq_stream(&LiveDaqIngestRequest {
            stream_text: stream.to_string(),
            coincidence_window_ns: 20.0,
            label: Some("STM32 Bench".to_string()),
        })
        .unwrap();
        assert_eq!(rep.packets_parsed, 4);
        assert!((rep.live_time_s - 1.5).abs() < 1e-9);
        assert!(rep.mean_ch1_hz > 300.0);
        assert!(rep.net_true_coinc_hz > 4.0);
        assert!(rep
            .hv_plateau_csv
            .as_deref()
            .unwrap()
            .contains("800.0,120.00"));
    }
}
