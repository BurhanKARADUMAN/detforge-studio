#![allow(clippy::chunks_exact_to_as_chunks)] // TODO: use as_chunks once toolchain is pinned
use df_catalog::LoadedComponent;
use df_core::{Rng, K_BOLTZMANN};
use df_engine_lod0::{bi_exp_current_a, ElectronicsArtifact, SensorArtifact};
use serde::{Deserialize, Serialize};
use std::env;
use std::f64::consts::PI;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case")]
pub enum SpiceEngine {
    NgspiceNative { binary: PathBuf },
    NgspiceWsl { distro: Option<String> },
    LtspiceNative { binary: PathBuf },
}

impl SpiceEngine {
    pub fn label(&self) -> &'static str {
        match self {
            Self::NgspiceNative { .. } => "ngspice-native",
            Self::NgspiceWsl { .. } => "ngspice-wsl2",
            Self::LtspiceNative { .. } => "ltspice-win",
        }
    }
}

#[derive(Debug, Clone)]
pub struct PwlPulse {
    pub times_s: Vec<f64>,
    pub currents_a: Vec<f64>,
    pub target_charge_c: f64,
    pub integrated_charge_c: f64,
    pub relative_charge_error: f64,
}

#[derive(Debug, Clone)]
pub struct SpiceWaveform {
    pub t_ns: Vec<f64>,
    pub current_ua: Vec<f64>,
    pub voltage_mv: Vec<f64>,
    pub peak_voltage_mv: f64,
}

#[derive(Debug, Clone)]
pub struct SpiceSimParams {
    pub feedback_r_ohm: f64,
    pub bandwidth_mhz: f64,
    pub temperature_k: f64,
    pub rail_v: f64,
    pub anchor_count: usize,
    pub seed: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SpiceCoSimSummary {
    pub engine_used: String,
    pub anchors_simulated: usize,
    pub max_pwl_charge_err_pct: f64,
    pub rail_clipped_events: usize,
    pub deck_path: String,
    pub waveform_csv_path: String,
}

#[derive(Debug, Clone)]
pub struct SpiceCoSimOutput {
    pub electronics: ElectronicsArtifact,
    pub summary: SpiceCoSimSummary,
}

fn integrate_trapezoid(times: &[f64], values: &[f64]) -> f64 {
    times
        .windows(2)
        .zip(values.windows(2))
        .map(|(tw, vw)| 0.5 * (vw[0] + vw[1]) * (tw[1] - tw[0]))
        .sum()
}

/// Generates an adaptive-timestep PWL current pulse conserving total charge `q_c`.
pub fn generate_pwl_pulse(q_c: f64, tau_r_s: f64, tau_f_s: f64) -> PwlPulse {
    let q_c = q_c.max(1e-18);
    let tau_r_s = tau_r_s.max(0.1e-9);
    let tau_f_s = tau_f_s.max(0.5e-9);
    let t_end = (8.0 * tau_f_s + 5.0 * tau_r_s).clamp(50e-9, 20e-6);

    let mut times_s = Vec::with_capacity(140);
    let t_rise_zone = (4.0 * tau_r_s).min(0.25 * t_end);
    let n_rise = 40usize;
    for i in 0..=n_rise {
        times_s.push(t_rise_zone * (i as f64) / (n_rise as f64));
    }
    let n_tail = 80usize;
    for i in 1..=n_tail {
        let u = (i as f64) / (n_tail as f64);
        let t = t_rise_zone + (t_end - t_rise_zone) * u * u;
        times_s.push(t);
    }

    let currents_a: Vec<f64> = times_s
        .iter()
        .map(|&t| bi_exp_current_a(t, q_c, tau_r_s, tau_f_s))
        .collect();

    let integral = integrate_trapezoid(&times_s, &currents_a);
    let scale = if integral > 0.0 { q_c / integral } else { 1.0 };
    let scaled_currents: Vec<f64> = currents_a.iter().map(|&i| i * scale).collect();
    let verified_integral = integrate_trapezoid(&times_s, &scaled_currents);
    let rel_err = (verified_integral - q_c).abs() / q_c;

    PwlPulse {
        times_s,
        currents_a: scaled_currents,
        target_charge_c: q_c,
        integrated_charge_c: verified_integral,
        relative_charge_error: rel_err,
    }
}

fn find_in_path(names: &[&str]) -> Option<PathBuf> {
    let path_var = env::var_os("PATH")?;
    for dir in env::split_paths(&path_var) {
        for name in names {
            let cand = dir.join(name);
            if cand.is_file() {
                return Some(cand);
            }
        }
    }
    None
}

fn detect_ltspice_windows() -> Option<PathBuf> {
    if let Some(p) = find_in_path(&["LTspice.exe", "XVIIx64.exe", "LTspice"]) {
        return Some(p);
    }
    let mut candidates = vec![
        PathBuf::from(r"C:\Program Files\ADI\LTspice\LTspice.exe"),
        PathBuf::from(r"C:\Program Files\LTC\LTspiceXVII\XVIIx64.exe"),
    ];
    if let Ok(local_app) = env::var("LOCALAPPDATA") {
        candidates.push(PathBuf::from(local_app).join(r"Programs\ADI\LTspice\LTspice.exe"));
    }
    candidates.into_iter().find(|p| p.is_file())
}

fn detect_ngspice_wsl() -> bool {
    if !cfg!(windows) {
        return false;
    }
    Command::new("wsl")
        .args(["-e", "bash", "-lc", "command -v ngspice >/dev/null 2>&1"])
        .status()
        .is_ok_and(|s| s.success())
}

/// Detects available SPICE backends in priority order (or honors explicit preference).
pub fn detect_spice_engine(preferred: Option<&str>) -> Option<SpiceEngine> {
    let pref = preferred.map(|s| s.trim().to_ascii_lowercase());
    let has_ng_native = find_in_path(&["ngspice.exe", "ngspice_con.exe", "ngspice"]);
    let has_ng_wsl = detect_ngspice_wsl();
    let has_lt = detect_ltspice_windows();

    match pref.as_deref() {
        Some("ngspice") => {
            if let Some(bin) = has_ng_native {
                Some(SpiceEngine::NgspiceNative { binary: bin })
            } else if has_ng_wsl {
                Some(SpiceEngine::NgspiceWsl { distro: None })
            } else {
                None
            }
        }
        Some("ltspice") => has_lt.map(|bin| SpiceEngine::LtspiceNative { binary: bin }),
        _ => {
            if let Some(bin) = has_ng_native {
                Some(SpiceEngine::NgspiceNative { binary: bin })
            } else if has_ng_wsl {
                Some(SpiceEngine::NgspiceWsl { distro: None })
            } else {
                has_lt.map(|bin| SpiceEngine::LtspiceNative { binary: bin })
            }
        }
    }
}

pub fn list_available_spice_engines() -> Vec<SpiceEngine> {
    let mut out = Vec::new();
    if let Some(bin) = find_in_path(&["ngspice.exe", "ngspice_con.exe", "ngspice"]) {
        out.push(SpiceEngine::NgspiceNative { binary: bin });
    }
    if detect_ngspice_wsl() {
        out.push(SpiceEngine::NgspiceWsl { distro: None });
    }
    if let Some(bin) = detect_ltspice_windows() {
        out.push(SpiceEngine::LtspiceNative { binary: bin });
    }
    out
}

use df_core::wsl::{strip_win_unc, win_path_to_wsl};

fn decode_text_auto(bytes: &[u8]) -> String {
    let is_utf16le =
        bytes.starts_with(&[0xFF, 0xFE]) || bytes.iter().take(64).filter(|&&b| b == 0).count() > 8;
    if is_utf16le {
        let slice = if bytes.starts_with(&[0xFF, 0xFE]) {
            &bytes[2..]
        } else {
            bytes
        };
        let u16s: Vec<u16> = slice
            .as_chunks::<2>()
            .0
            .iter()
            .map(|c| u16::from_le_bytes([c[0], c[1]]))
            .collect();
        String::from_utf16_lossy(&u16s)
    } else {
        String::from_utf8_lossy(bytes).to_string()
    }
}

/// Parses standard SPICE3 / LTspice ASCII `.raw` transient output.
pub fn parse_ascii_raw(bytes: &[u8]) -> Result<SpiceWaveform, String> {
    let text = decode_text_auto(bytes);
    let mut num_vars = 0usize;
    let mut var_names: Vec<String> = Vec::new();
    let mut in_vars = false;
    let mut values_offset: Option<usize> = None;

    let mut cursor = 0usize;
    for line in text.split_inclusive('\n') {
        let trimmed = line.trim();
        let lower = trimmed.to_ascii_lowercase();
        if lower.starts_with("no. variables:") {
            num_vars = trimmed
                .split(':')
                .nth(1)
                .and_then(|v| v.trim().parse::<usize>().ok())
                .unwrap_or(0);
        } else if lower == "variables:" {
            in_vars = true;
        } else if lower == "values:" {
            values_offset = Some(cursor + line.len());
            break;
        } else if in_vars {
            let toks: Vec<&str> = trimmed.split_whitespace().collect();
            if toks.len() >= 2 {
                var_names.push(toks[1].to_ascii_lowercase());
            }
        }
        cursor += line.len();
    }

    let offset = values_offset.ok_or("ASCII .raw missing 'Values:' section")?;
    if num_vars == 0 {
        num_vars = var_names.len();
    }
    if num_vars < 2 {
        return Err(format!("Unexpected variable count in .raw: {num_vars}"));
    }

    let time_idx = var_names.iter().position(|v| v == "time").unwrap_or(0);
    let vout_idx = var_names
        .iter()
        .position(|v| v.contains("v_out") || v.contains("vout"))
        .ok_or_else(|| format!("Output voltage node 'v_out' not found in {:?}", var_names))?;
    let isense_idx = var_names
        .iter()
        .position(|v| v.contains("vsense") || v.contains("idet"));

    let tokens: Vec<&str> = text[offset..].split_whitespace().collect();
    let stride = num_vars + 1;
    let n_pts = tokens.len() / stride;
    if n_pts < 2 {
        return Err("ASCII .raw contains fewer than 2 transient points".to_string());
    }

    let mut t_ns = Vec::with_capacity(n_pts);
    let mut current_ua = Vec::with_capacity(n_pts);
    let mut voltage_mv = Vec::with_capacity(n_pts);
    let mut peak_mv = 0.0_f64;

    for p in 0..n_pts {
        let base = p * stride;
        let t_s = tokens[base + 1 + time_idx]
            .parse::<f64>()
            .map_err(|e| format!("Bad time value at point {p}: {e}"))?;
        let v_v = tokens[base + 1 + vout_idx]
            .parse::<f64>()
            .map_err(|e| format!("Bad v_out value at point {p}: {e}"))?;
        let i_a = match isense_idx {
            Some(idx) => tokens[base + 1 + idx].parse::<f64>().unwrap_or(0.0),
            None => 0.0,
        };
        let v_mv = v_v * 1e3;
        if v_mv.abs() > peak_mv {
            peak_mv = v_mv.abs();
        }
        t_ns.push(t_s * 1e9);
        current_ua.push(i_a.abs() * 1e6);
        voltage_mv.push(v_mv);
    }

    Ok(SpiceWaveform {
        t_ns,
        current_ua,
        voltage_mv,
        peak_voltage_mv: peak_mv,
    })
}

/// Parses ngspice `wrdata` tabular output (`time v(v_out) i(vsense)`).
pub fn parse_ngspice_wrdata(text: &str) -> Result<SpiceWaveform, String> {
    let mut t_ns = Vec::new();
    let mut current_ua = Vec::new();
    let mut voltage_mv = Vec::new();
    let mut peak_mv = 0.0_f64;

    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let cols: Vec<f64> = trimmed
            .split_whitespace()
            .filter_map(|t| t.parse::<f64>().ok())
            .collect();
        if cols.len() < 2 {
            continue;
        }
        let t_s = cols[0];
        let v_v = cols[1];
        let i_a = if cols.len() == 3 {
            cols[2]
        } else if cols.len() >= 4 {
            cols[3]
        } else {
            0.0
        };
        let v_mv = v_v * 1e3;
        if v_mv.abs() > peak_mv {
            peak_mv = v_mv.abs();
        }
        t_ns.push(t_s * 1e9);
        current_ua.push(i_a.abs() * 1e6);
        voltage_mv.push(v_mv);
    }

    if t_ns.len() < 2 {
        return Err("ngspice wrdata output contains fewer than 2 numeric rows".to_string());
    }

    Ok(SpiceWaveform {
        t_ns,
        current_ua,
        voltage_mv,
        peak_voltage_mv: peak_mv,
    })
}

/// Builds a self-contained SPICE deck coupling a PWL detector pulse into a component subcircuit.
pub fn build_spice_deck(
    circuit: &LoadedComponent,
    pwl: &PwlPulse,
    params: &SpiceSimParams,
    for_ngspice: bool,
    wrdata_filename: &str,
) -> Result<String, String> {
    let subckt_src = circuit.spice_source.as_deref().ok_or_else(|| {
        format!(
            "Circuit component '{}' has no spice_file",
            circuit.manifest.id
        )
    })?;
    let subckt_name = circuit
        .spice_subcircuits
        .first()
        .map(|s| s.name.as_str())
        .ok_or_else(|| format!("No .subckt declaration found in '{}'", circuit.manifest.id))?;

    let bw_hz = params.bandwidth_mhz.max(0.5) * 1e6;
    let cf_f = 1.0 / (2.0 * PI * params.feedback_r_ohm * bw_hz);
    let temp_c = (params.temperature_k - 273.15).clamp(-200.0, 200.0);
    let t_stop = pwl.times_s.last().copied().unwrap_or(300e-9);
    let t_step = (t_stop / 400.0).clamp(0.1e-9, 5.0e-9);

    let mut deck = String::new();
    deck.push_str("* DetForge Studio Auto-Generated Multiphysics SPICE Deck\n");
    deck.push_str(&format!(".temp {temp_c:.2}\n"));
    deck.push_str(".option plotwinsize=0\n\n");
    deck.push_str(subckt_src.trim());
    deck.push_str("\n\n* Detector avalanche current PWL source + 0V current probe\n");
    deck.push_str("Idet det_src 0 PWL(");
    for (idx, (&t, &i)) in pwl.times_s.iter().zip(pwl.currents_a.iter()).enumerate() {
        if idx > 0 && idx % 4 == 0 {
            deck.push_str("\n+ ");
        }
        deck.push_str(&format!("{t:.6e} {i:.6e} "));
    }
    deck.push_str(")\n");
    deck.push_str("Vsense det_src det_in 0\n");
    deck.push_str(&format!(
        "Xamp det_in v_out 0 {subckt_name} RF={:.6e} CF={cf_f:.6e} VRAIL={:.4}\n",
        params.feedback_r_ohm, params.rail_v
    ));
    deck.push_str("Rload v_out 0 100k\n");

    if for_ngspice {
        deck.push_str(&format!(
            "\n.control\nset ngbehavior=ltpsa\nset wr_singlescale\ntran {t_step:.4e} {t_stop:.4e} 0 {t_step:.4e}\nwrdata {wrdata_filename} v(v_out) i(vsense)\nquit\n.endc\n.end\n"
        ));
    } else {
        deck.push_str(&format!(
            "\n.tran 0 {t_stop:.4e} 0 {t_step:.4e}\n.save V(v_out) I(Vsense)\n.end\n"
        ));
    }

    Ok(deck)
}

/// Executes one SPICE transient run on the selected engine and returns the parsed waveform.
pub fn run_single_spice_pulse(
    engine: &SpiceEngine,
    work_dir: &Path,
    tag: &str,
    circuit: &LoadedComponent,
    pwl: &PwlPulse,
    params: &SpiceSimParams,
) -> Result<(SpiceWaveform, PathBuf), String> {
    fs::create_dir_all(work_dir)
        .map_err(|e| format!("Cannot create SPICE work dir '{}': {e}", work_dir.display()))?;

    let deck_path = strip_win_unc(&work_dir.join(format!("{tag}.cir")));
    let wr_name = format!("{tag}_out.dat");
    let for_ng = matches!(
        engine,
        SpiceEngine::NgspiceNative { .. } | SpiceEngine::NgspiceWsl { .. }
    );
    let deck_text = build_spice_deck(circuit, pwl, params, for_ng, &wr_name)?;
    fs::write(&deck_path, deck_text)
        .map_err(|e| format!("Cannot write SPICE deck '{}': {e}", deck_path.display()))?;

    match engine {
        SpiceEngine::LtspiceNative { binary } => {
            let output = Command::new(binary)
                .args(["-b", "-ascii"])
                .arg(&deck_path)
                .output()
                .map_err(|e| format!("Failed launching LTspice '{}': {e}", binary.display()))?;
            let raw_path = deck_path.with_extension("raw");
            if !output.status.success() || !raw_path.is_file() {
                let log_path = deck_path.with_extension("log");
                let log_txt = fs::read(&log_path)
                    .map(|b| decode_text_auto(&b))
                    .unwrap_or_default();
                return Err(format!(
                    "LTspice batch run failed (status {:?}). Log:\n{}",
                    output.status.code(),
                    log_txt.trim()
                ));
            }
            let raw_bytes = fs::read(&raw_path)
                .map_err(|e| format!("Cannot read LTspice raw '{}': {e}", raw_path.display()))?;
            let wf = parse_ascii_raw(&raw_bytes)?;
            Ok((wf, deck_path))
        }
        SpiceEngine::NgspiceNative { binary } => {
            let output = Command::new(binary)
                .current_dir(work_dir)
                .args(["-b", &format!("{tag}.cir")])
                .output()
                .map_err(|e| format!("Failed launching ngspice '{}': {e}", binary.display()))?;
            let dat_path = work_dir.join(&wr_name);
            if !output.status.success() || !dat_path.is_file() {
                let stderr = String::from_utf8_lossy(&output.stderr);
                return Err(format!("ngspice failed: {stderr}"));
            }
            let txt = fs::read_to_string(&dat_path)
                .map_err(|e| format!("Cannot read ngspice output: {e}"))?;
            Ok((parse_ngspice_wrdata(&txt)?, deck_path))
        }
        SpiceEngine::NgspiceWsl { .. } => {
            let wsl_dir = win_path_to_wsl(work_dir)?;
            let cmd = format!("cd '{wsl_dir}' && ngspice -b '{tag}.cir'");
            let output = Command::new("wsl")
                .args(["-e", "bash", "-lc", &cmd])
                .output()
                .map_err(|e| format!("Failed launching WSL2 ngspice: {e}"))?;
            let dat_path = work_dir.join(&wr_name);
            if !output.status.success() || !dat_path.is_file() {
                let stderr = String::from_utf8_lossy(&output.stderr);
                return Err(format!("WSL2 ngspice failed: {stderr}"));
            }
            let txt = fs::read_to_string(&dat_path)
                .map_err(|e| format!("Cannot read WSL2 ngspice output: {e}"))?;
            Ok((parse_ngspice_wrdata(&txt)?, deck_path))
        }
    }
}

fn interp_transfer(anchors: &[(f64, f64)], q_pc: f64) -> f64 {
    if anchors.is_empty() || q_pc <= 0.0 {
        return 0.0;
    }
    if q_pc <= anchors[0].0 {
        let ratio = if anchors[0].0 > 0.0 {
            q_pc / anchors[0].0
        } else {
            0.0
        };
        return anchors[0].1 * ratio;
    }
    for w in anchors.windows(2) {
        if q_pc >= w[0].0 && q_pc <= w[1].0 {
            let dq = w[1].0 - w[0].0;
            if dq <= 1e-12 {
                return w[0].1;
            }
            let t = (q_pc - w[0].0) / dq;
            return w[0].1 + t * (w[1].1 - w[0].1);
        }
    }
    anchors.last().map_or(0.0, |a| a.1)
}

/// Laptop-friendly hybrid SPICE co-simulation:
/// Simulates quantile-spaced anchor pulses (including photopeak & max charge) in real SPICE
/// to capture exact nonlinear op-amp transfer & rail saturation, then maps all events cleanly.
pub fn run_spice_cosim(
    engine: &SpiceEngine,
    work_dir: &Path,
    sensor: &SensorArtifact,
    circuit: &LoadedComponent,
    params: &SpiceSimParams,
) -> Result<SpiceCoSimOutput, String> {
    let mut charges_pc: Vec<f64> = sensor
        .events
        .iter()
        .map(|e| e.total_charge_pc)
        .filter(|q| q.is_finite() && *q > 0.0)
        .collect();
    if charges_pc.is_empty() {
        return Err(
            "No positive-charge sensor events available for SPICE co-simulation".to_string(),
        );
    }
    charges_pc.sort_by(|a, b| a.total_cmp(b));

    let ref_tr_s = sensor.events.first().map(|e| e.tau_rise_ns).unwrap_or(2.0) * 1e-9;
    let ref_tf_s = sensor.events.first().map(|e| e.tau_fall_ns).unwrap_or(50.0) * 1e-9;

    let n_anchors = params.anchor_count.clamp(5, 16);
    let mut anchor_charges = Vec::with_capacity(n_anchors);
    for i in 0..n_anchors {
        let frac = (i as f64) / ((n_anchors - 1) as f64);
        let idx =
            ((frac * ((charges_pc.len() - 1) as f64)).round() as usize).min(charges_pc.len() - 1);
        let q = charges_pc[idx];
        if anchor_charges
            .last()
            .is_none_or(|&prev: &f64| (q - prev).abs() > 1e-6 * q.max(1.0))
        {
            anchor_charges.push(q);
        }
    }

    let mut transfer_pts: Vec<(f64, f64)> = Vec::with_capacity(anchor_charges.len());
    let mut max_charge_err_pct = 0.0_f64;
    let mut rep_wf: Option<SpiceWaveform> = None;
    let mut rep_deck_path = PathBuf::new();
    let rep_idx = (anchor_charges.len() * 3) / 4;

    for (idx, &q_pc) in anchor_charges.iter().enumerate() {
        let pwl = generate_pwl_pulse(q_pc * 1e-12, ref_tr_s, ref_tf_s);
        let err_pct = pwl.relative_charge_error * 100.0;
        if err_pct > max_charge_err_pct {
            max_charge_err_pct = err_pct;
        }
        let tag = format!("anchor_{idx:02}");
        let (wf, deck_path) =
            run_single_spice_pulse(engine, work_dir, &tag, circuit, &pwl, params)?;
        transfer_pts.push((q_pc, wf.peak_voltage_mv));
        if idx == rep_idx || rep_wf.is_none() {
            rep_wf = Some(wf);
            rep_deck_path = deck_path;
        }
    }

    let rep_wf = rep_wf.ok_or("No SPICE waveform was generated")?;
    let wf_csv_path = work_dir.join("waveform_sample.csv");
    let mut csv = String::from("time_ns,i_det_ua,v_out_mv\n");
    for ((&t, &i), &v) in rep_wf
        .t_ns
        .iter()
        .zip(rep_wf.current_ua.iter())
        .zip(rep_wf.voltage_mv.iter())
    {
        csv.push_str(&format!("{t:.4},{i:.4},{v:.4}\n"));
    }
    fs::write(&wf_csv_path, csv)
        .map_err(|e| format!("Cannot write waveform CSV '{}': {e}", wf_csv_path.display()))?;

    let bw_hz = params.bandwidth_mhz.max(0.5) * 1e6;
    let enbw_hz = 0.5 * PI * bw_hz;
    let noise_rms_mv =
        (4.0 * K_BOLTZMANN * params.temperature_k.max(4.0) * params.feedback_r_ohm * enbw_hz)
            .sqrt()
            * 1e3;

    let mut rng = Rng::new(params.seed ^ 0x51C3_BEEF);
    let clip_thresh_mv = params.rail_v * 1e3 * 0.92;
    let mut rail_clipped_events = 0usize;
    let mut peak_voltages_mv = Vec::with_capacity(sensor.events.len());

    for ev in &sensor.events {
        let v_clean = interp_transfer(&transfer_pts, ev.total_charge_pc);
        if v_clean >= clip_thresh_mv {
            rail_clipped_events += 1;
        }
        let v_noisy = (v_clean + rng.next_normal(0.0, noise_rms_mv)).max(0.0);
        peak_voltages_mv.push(v_noisy);
    }

    let electronics = ElectronicsArtifact {
        backend: format!("spice:{}", engine.label()),
        output_rail_mv: params.rail_v * 1e3,
        feedback_r_ohm: params.feedback_r_ohm,
        bandwidth_mhz: params.bandwidth_mhz,
        baseline_noise_rms_mv: noise_rms_mv,
        peak_voltages_mv,
        sample_t_ns: rep_wf.t_ns,
        sample_current_ua: rep_wf.current_ua,
        sample_voltage_mv: rep_wf.voltage_mv,
    };

    let summary = SpiceCoSimSummary {
        engine_used: engine.label().to_string(),
        anchors_simulated: transfer_pts.len(),
        max_pwl_charge_err_pct: max_charge_err_pct,
        rail_clipped_events,
        deck_path: strip_win_unc(&rep_deck_path).display().to_string(),
        waveform_csv_path: strip_win_unc(&wf_csv_path).display().to_string(),
    };

    Ok(SpiceCoSimOutput {
        electronics,
        summary,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pwl_pulse_conserves_charge_within_half_percent() {
        for (q, tr, tf) in [
            (2.0e-12, 1.5e-9, 45.0e-9),
            (500.0e-12, 5.0e-9, 5.0e-9),
            (10.0e-12, 0.57e-9, 2.5e-9),
        ] {
            let pwl = generate_pwl_pulse(q, tr, tf);
            assert!(
                pwl.relative_charge_error < 1e-4,
                "PWL charge error too high: {}",
                pwl.relative_charge_error
            );
        }
    }

    #[test]
    fn parses_ltspice_ascii_raw_utf8_and_utf16le() {
        let sample = "\
Title: * Test
Date: Sat Dec 05 2026
Plotname: Transient Analysis
Flags: real
No. Variables: 3
No. Points: 3
Variables:
\t0\ttime\ttime
\t1\tV(v_out)\tvoltage
\t2\tI(Vsense)\tcurrent
Values:
0\t\t0.000000e+000
\t0.000000e+000
\t0.000000e+000
1\t\t1.000000e-009
\t5.000000e-001
\t5.000000e-004
2\t\t2.000000e-009
\t1.250000e+000
\t1.250000e-003
";
        let wf8 = parse_ascii_raw(sample.as_bytes()).unwrap();
        assert_eq!(wf8.t_ns.len(), 3);
        assert!((wf8.peak_voltage_mv - 1250.0).abs() < 1e-6);

        let mut bytes16 = vec![0xFFu8, 0xFEu8];
        for unit in sample.encode_utf16() {
            bytes16.extend_from_slice(&unit.to_le_bytes());
        }
        let wf16 = parse_ascii_raw(&bytes16).unwrap();
        assert_eq!(wf16.t_ns.len(), 3);
        assert!((wf16.peak_voltage_mv - 1250.0).abs() < 1e-6);
    }

    #[test]
    fn parses_ngspice_wrdata_table() {
        let sample = "0.000e+00 0.000e+00 0.000e+00\n1.000e-09 4.500e-01 4.500e-04\n2.000e-09 9.000e-01 9.000e-04\n";
        let wf = parse_ngspice_wrdata(sample).unwrap();
        assert_eq!(wf.t_ns.len(), 3);
        assert!((wf.peak_voltage_mv - 900.0).abs() < 1e-6);
    }
}

#[cfg(test)]
mod q3_tests;
