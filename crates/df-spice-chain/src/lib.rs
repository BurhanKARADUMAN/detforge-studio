use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct ChainConfig {
    /// "corsi-sipm" | "s14160-sipm" | "r9880u-pmt" | "direct-pwl"
    #[serde(default = "default_sensor_model")]
    pub sensor_model: String,
    /// "auto" | "ltspice" | "behavioral"
    #[serde(default = "default_engine")]
    pub engine: String,
    /// Channel 1 total sensor pulse charge \[pC\].
    #[serde(default = "default_q1")]
    pub charge_ch1_pc: f64,
    /// Channel 2 total sensor pulse charge \[pC\].
    #[serde(default = "default_q2")]
    pub charge_ch2_pc: f64,
    /// True arrival delay t2 - t1 \[ns\].
    #[serde(default = "default_dt")]
    pub delta_t_ns: f64,
    /// Scintillator/sensor pulse rise time constant \[ns\].
    #[serde(default = "default_tr")]
    pub tau_rise_ns: f64,
    /// Scintillator/sensor pulse decay time constant \[ns\].
    #[serde(default = "default_td")]
    pub tau_decay_ns: f64,
    /// Front-end TIA feedback gain \[Ohm\].
    #[serde(default = "default_rf")]
    pub rf_ohm: f64,
    /// Front-end TIA -3 dB bandwidth \[MHz\].
    #[serde(default = "default_bw")]
    pub bw_mhz: f64,
    /// Supply rail V_cc \[V\] (TLV3601 & SN74LVC1G08: 3.3 V nominal).
    #[serde(default = "default_vcc")]
    pub vcc_v: f64,
    /// Comparator threshold V_th \[mV\].
    #[serde(default = "default_vth")]
    pub threshold_mv: f64,
    /// Baseline RMS electronic noise for jitter calculation \[mV\].
    #[serde(default = "default_noise")]
    pub noise_rms_mv: f64,
    /// Run 5-amplitude hardware time-walk & slew-rate jitter sweep.
    #[serde(default = "default_true")]
    pub run_timewalk: bool,
}

fn default_sensor_model() -> String {
    "corsi-sipm".to_string()
}
fn default_engine() -> String {
    "auto".to_string()
}
fn default_q1() -> f64 {
    250.0
}
fn default_q2() -> f64 {
    220.0
}
fn default_dt() -> f64 {
    2.0
}
fn default_tr() -> f64 {
    1.2
}
fn default_td() -> f64 {
    18.0
}
fn default_rf() -> f64 {
    150.0
}
fn default_bw() -> f64 {
    200.0
}
fn default_vcc() -> f64 {
    3.3
}
fn default_vth() -> f64 {
    150.0
}
fn default_noise() -> f64 {
    1.5
}
fn default_true() -> bool {
    true
}

impl Default for ChainConfig {
    fn default() -> Self {
        Self {
            sensor_model: default_sensor_model(),
            engine: default_engine(),
            charge_ch1_pc: default_q1(),
            charge_ch2_pc: default_q2(),
            delta_t_ns: default_dt(),
            tau_rise_ns: default_tr(),
            tau_decay_ns: default_td(),
            rf_ohm: default_rf(),
            bw_mhz: default_bw(),
            vcc_v: default_vcc(),
            threshold_mv: default_vth(),
            noise_rms_mv: default_noise(),
            run_timewalk: true,
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct ChannelMetrics {
    pub peak_mv: f64,
    pub t_analog_cross_ns: Option<f64>,
    pub t_comp_rise_ns: Option<f64>,
    pub prop_delay_ns: Option<f64>,
    pub tot_ns: f64,
    pub slew_mv_per_ns: f64,
    pub elec_jitter_ps: f64,
}

#[derive(Debug, Clone, Serialize)]
pub struct TimeWalkPoint {
    pub scale: f64,
    pub charge_pc: f64,
    pub peak_mv: f64,
    pub t_comp_rel_ns: Option<f64>,
    pub walk_ps: Option<f64>,
    pub tot_ns: f64,
    pub slew_mv_per_ns: f64,
    pub elec_jitter_ps: f64,
}

#[derive(Debug, Clone, Serialize)]
pub struct ChainReport {
    pub engine_used: String,
    pub sensor_model_used: String,
    pub comparator_model_used: String,
    pub and_gate_model_used: String,
    pub ch1: ChannelMetrics,
    pub ch2: ChannelMetrics,
    pub measured_dt_ns: Option<f64>,
    pub coinc_fired: bool,
    pub coinc_rise_ns: Option<f64>,
    pub coinc_width_ns: f64,
    pub and_prop_delay_ns: Option<f64>,
    pub timewalk_span_ps: Option<f64>,
    pub timewalk_points: Vec<TimeWalkPoint>,
    pub t_ns: Vec<f64>,
    pub v_amp1_mv: Vec<f64>,
    pub v_amp2_mv: Vec<f64>,
    pub v_comp1_v: Vec<f64>,
    pub v_comp2_v: Vec<f64>,
    pub v_coinc_v: Vec<f64>,
    pub threshold_mv: f64,
    pub vcc_v: f64,
    pub spice_deck: String,
    pub notes: Vec<String>,
}

struct VendorLibs {
    corsi_sipm: Option<PathBuf>,
    corsi_uses_voltage_ctrl: bool,
    s14160: Option<PathBuf>,
    r9880u: Option<PathBuf>,
    tlv3601: Option<PathBuf>,
    sn74lvc1g08: Option<PathBuf>,
}

fn discover_vendor_libs(root: &Path) -> VendorLibs {
    let check = |rel: &str| {
        let p = root.join(rel);
        if p.is_file() {
            Some(p)
        } else {
            None
        }
    };
    let corsi_sipm = check("library/user/user_sipm_corsi_nuvmt/spice/SiPM_Corsi_NUVMT.lib");
    let corsi_uses_voltage_ctrl = corsi_sipm
        .as_ref()
        .and_then(|p| fs::read_to_string(p).ok())
        .map(|txt| {
            let up = txt.to_ascii_uppercase();
            up.contains("V(I_AVAL_IN)")
        })
        .unwrap_or(false);
    VendorLibs {
        corsi_sipm,
        corsi_uses_voltage_ctrl,
        s14160: check("library/sensors/hamamatsu_s14160_3050hs/spice/s14160_equiv.lib"),
        r9880u: check("library/sensors/hamamatsu_r9880u_110/spice/r9880u_equiv.lib"),
        tlv3601: check("library/user/user_ti_tlv3601/spice/tlv3601.lib"),
        sn74lvc1g08: check("library/user/user_ti_sn74lvc1g08/spice/SN74LVC1G08.cir"),
    }
}

pub fn find_ltspice_exe() -> Option<PathBuf> {
    let mut candidates: Vec<PathBuf> = vec![
        PathBuf::from(r"C:\Program Files\ADI\LTspice\LTspice.exe"),
        PathBuf::from(r"C:\Program Files\LTC\LTspiceXVII\XVIIx64.exe"),
        PathBuf::from(r"C:\Program Files (x86)\LTC\LTspiceXVII\XVIIx64.exe"),
    ];
    if let Ok(local) = std::env::var("LOCALAPPDATA") {
        candidates.insert(
            0,
            PathBuf::from(local).join(r"Programs\ADI\LTspice\LTspice.exe"),
        );
    }
    for c in candidates {
        if c.is_file() {
            return Some(c);
        }
    }
    for name in ["LTspice.exe", "XVIIx64.exe"] {
        if let Ok(out) = Command::new("where").arg(name).output() {
            if out.status.success() {
                if let Some(first) = String::from_utf8_lossy(&out.stdout).lines().next() {
                    let p = PathBuf::from(first.trim());
                    if p.is_file() {
                        return Some(p);
                    }
                }
            }
        }
    }
    None
}

fn build_pwl_pairs(
    t_start_ns: f64,
    charge_pc: f64,
    tau_r_ns: f64,
    tau_d_ns: f64,
    window_ns: f64,
) -> Vec<(f64, f64)> {
    let tr = tau_r_ns.max(0.2);
    let td = tau_d_ns.max(tr + 0.5);
    let n_pts = 80usize;
    let dt = window_ns / (n_pts as f64);
    let mut raw = Vec::with_capacity(n_pts + 1);
    for i in 0..=n_pts {
        let local_t = (i as f64) * dt;
        let shape = (-local_t / td).exp() - (-local_t / tr).exp();
        raw.push((local_t, shape.max(0.0)));
    }
    let mut integral_ns = 0.0;
    for i in 1..raw.len() {
        integral_ns += 0.5 * (raw[i - 1].1 + raw[i].1) * (raw[i].0 - raw[i - 1].0);
    }
    let scale_a = if integral_ns > 1e-12 {
        (charge_pc.max(0.0) * 1e-12) / (integral_ns * 1e-9)
    } else {
        0.0
    };
    let mut pts = Vec::with_capacity(raw.len() + 2);
    if t_start_ns > 0.05 {
        pts.push((0.0, 0.0));
        pts.push(((t_start_ns - 0.05).max(0.0), 0.0));
    }
    for (lt, sh) in raw {
        pts.push((t_start_ns + lt, sh * scale_a));
    }
    pts
}

fn format_pwl_string(pts: &[(f64, f64)]) -> String {
    let mut s = String::from("PWL(");
    for (idx, (t_ns, val)) in pts.iter().enumerate() {
        if idx > 0 {
            s.push(' ');
        }
        s.push_str(&format!("{:.4}n {:.6e}", t_ns, val));
    }
    s.push(')');
    s
}

fn build_sensor_stage(
    ch: usize,
    pwl: &str,
    cfg: &ChainConfig,
    libs: &VendorLibs,
) -> (String, String, Option<PathBuf>) {
    let det_node = format!("det_in{ch}");
    match cfg.sensor_model.as_str() {
        "corsi-sipm" if libs.corsi_sipm.is_some() => {
            let src = if libs.corsi_uses_voltage_ctrl {
                format!("V_aval{ch} aval{ch} 0 {pwl}\n")
            } else {
                format!("I_aval{ch} 0 aval{ch} {pwl}\n")
            };
            let inst = format!("{src}X_SIPM{ch} {det_node} 0 aval{ch} SIPM_CORSI_EXT\n");
            (
                inst,
                "SiPM_Corsi_NUVMT.lib (SIPM_CORSI_EXT)".to_string(),
                libs.corsi_sipm.clone(),
            )
        }
        "s14160-sipm" if libs.s14160.is_some() => {
            let inst = format!(
                "I_aval{ch} 0 aval{ch} {pwl}\nX_SIPM{ch} {det_node} 0 aval{ch} HAMAMATSU_S14160_3050HS\n"
            );
            (
                inst,
                "s14160_equiv.lib (HAMAMATSU_S14160_3050HS)".to_string(),
                libs.s14160.clone(),
            )
        }
        "r9880u-pmt" if libs.r9880u.is_some() => {
            let inst = format!(
                "I_det{ch} 0 {det_node} {pwl}\nX_PMT{ch} {det_node} 0 HAMAMATSU_R9880U_110\n"
            );
            (
                inst,
                "r9880u_equiv.lib (HAMAMATSU_R9880U_110)".to_string(),
                libs.r9880u.clone(),
            )
        }
        _ => (
            format!("I_det{ch} 0 {det_node} {pwl}\nC_det{ch} {det_node} 0 15p\n"),
            "Direct PWL + 15 pF Junction".to_string(),
            None,
        ),
    }
}

fn build_dual_chain_deck(
    cfg: &ChainConfig,
    libs: &VendorLibs,
    t_stop_ns: f64,
) -> (String, String, String, String) {
    let t1: f64 = 15.0;
    let t2 = (15.0 + cfg.delta_t_ns).max(2.0);
    let win = (t_stop_ns - t1.max(t2)).clamp(40.0, 200.0);
    let pwl1 = format_pwl_string(&build_pwl_pairs(
        t1,
        cfg.charge_ch1_pc,
        cfg.tau_rise_ns,
        cfg.tau_decay_ns,
        win,
    ));
    let pwl2 = format_pwl_string(&build_pwl_pairs(
        t2,
        cfg.charge_ch2_pc,
        cfg.tau_rise_ns,
        cfg.tau_decay_ns,
        win,
    ));

    let (s1, s_label, s_inc) = build_sensor_stage(1, &pwl1, cfg, libs);
    let (s2, _, _) = build_sensor_stage(2, &pwl2, cfg, libs);

    let mut deck = String::new();
    deck.push_str("* DetForge Studio — Multi-Stage Vendor SPICE Chain\n");
    if let Some(p) = &s_inc {
        deck.push_str(&format!(".inc \"{}\"\n", p.display()));
    }
    let comp_label = if let Some(p) = &libs.tlv3601 {
        deck.push_str(&format!(".inc \"{}\"\n", p.display()));
        "TI tlv3601.lib (TLV3601)".to_string()
    } else {
        "Behavioral Comparator (2.5 ns)".to_string()
    };
    let and_label = if let Some(p) = &libs.sn74lvc1g08 {
        deck.push_str(&format!(".inc \"{}\"\n", p.display()));
        "TI SN74LVC1G08.cir (SN74LVC1G08)".to_string()
    } else {
        "Behavioral AND Gate (1.8 ns)".to_string()
    };

    deck.push_str(&format!(
        "\n.param RF={:.4} BW={:.4e} VCC={:.4} VTH={:.6}\n\
         V_VCC vcc 0 {{VCC}}\n\
         V_TH v_th 0 {{VTH}}\n\n\
         * Front-End Transimpedance Preamp (Virtual Ground + Single-Pole BW + Rail Clamp)\n\
         .subckt DF_CHAIN_TIA det_in v_out gnd PARAMS: RF=150 BW=200e6 RAIL=3.3\n\
         V_sense det_in gnd 0\n\
         B_raw n_raw gnd V=abs(I(V_sense))*{{RF}}\n\
         R_p n_raw n_filt 1k\n\
         C_p n_filt gnd {{1/(6.283185307*BW*1000)}}\n\
         B_clamp v_out gnd V=min(max(V(n_filt),0),{{RAIL}})\n\
         R_out v_out gnd 10k\n\
         .ends DF_CHAIN_TIA\n",
        cfg.rf_ohm,
        cfg.bw_mhz * 1e6,
        cfg.vcc_v,
        cfg.threshold_mv * 1e-3,
    ));

    if libs.tlv3601.is_none() {
        deck.push_str(
            "\n.subckt DF_COMP_BEHAV inp inn vpos vneg out\n\
             B_sw n_sw vneg V = V(vpos) * (0.5 + 0.5 * tanh((V(inp) - V(inn)) / 0.002))\n\
             R_d n_sw out 1k\n\
             C_d out vneg 2.5p\n\
             .ends DF_COMP_BEHAV\n",
        );
    }
    if libs.sn74lvc1g08.is_none() {
        deck.push_str(
            "\n.subckt DF_AND_BEHAV y a b vpos vneg\n\
             B_and n_a vneg V = V(vpos) * (0.5 + 0.5 * tanh((min(V(a), V(b)) - 0.5 * V(vpos)) / 0.05))\n\
             R_a n_a y 1k\n\
             C_a y vneg 1.8p\n\
             .ends DF_AND_BEHAV\n",
        );
    }

    deck.push_str("\n* Channel 1 & Channel 2 Sensor + Preamp\n");
    deck.push_str(&s1);
    deck.push_str("X_TIA1 det_in1 v_amp1 0 DF_CHAIN_TIA PARAMS: RF={RF} BW={BW} RAIL={VCC}\n");
    deck.push_str(&s2);
    deck.push_str("X_TIA2 det_in2 v_amp2 0 DF_CHAIN_TIA PARAMS: RF={RF} BW={BW} RAIL={VCC}\n");

    deck.push_str("\n* High-Speed Comparators + Coincidence AND Gate\n");
    if libs.tlv3601.is_some() {
        deck.push_str("X_COMP1 v_amp1 v_th vcc 0 v_comp1 TLV3601\n");
        deck.push_str("X_COMP2 v_amp2 v_th vcc 0 v_comp2 TLV3601\n");
    } else {
        deck.push_str("X_COMP1 v_amp1 v_th vcc 0 v_comp1 DF_COMP_BEHAV\n");
        deck.push_str("X_COMP2 v_amp2 v_th vcc 0 v_comp2 DF_COMP_BEHAV\n");
    }
    deck.push_str(
        "C_c1 v_comp1 0 2p\nR_c1 v_comp1 0 100k\nC_c2 v_comp2 0 2p\nR_c2 v_comp2 0 100k\n",
    );

    if libs.sn74lvc1g08.is_some() {
        deck.push_str("X_AND v_coinc v_comp1 v_comp2 vcc 0 SN74LVC1G08\n");
    } else {
        deck.push_str("X_AND v_coinc v_comp1 v_comp2 vcc 0 DF_AND_BEHAV\n");
    }
    deck.push_str("C_coinc v_coinc 0 2p\nR_coinc v_coinc 0 100k\n");
    deck.push_str(&format!(
        "\n.options plotwinsize=0 reltol=2e-3 abstol=1e-11 vntol=1e-5 trtol=7\n\
         .tran 0 {:.1}n 0 0.25n uic\n\
         .save V(v_amp1) V(v_amp2) V(v_comp1) V(v_comp2) V(v_coinc)\n\
         .end\n",
        t_stop_ns
    ));

    (deck, s_label, comp_label, and_label)
}

fn build_timewalk_deck(
    cfg: &ChainConfig,
    libs: &VendorLibs,
    scales: &[f64],
    spacing_ns: f64,
) -> String {
    let mut all_pts: Vec<(f64, f64)> = vec![(0.0, 0.0)];
    let pulse_win = (spacing_ns * 0.78).max(40.0);
    for (idx, &sc) in scales.iter().enumerate() {
        let t0 = 15.0 + (idx as f64) * spacing_ns;
        let seg = build_pwl_pairs(
            t0,
            cfg.charge_ch1_pc * sc,
            cfg.tau_rise_ns,
            cfg.tau_decay_ns,
            pulse_win,
        );
        for (t_ns, val) in seg {
            if all_pts.last().map(|p| t_ns > p.0 + 1e-4).unwrap_or(true) {
                all_pts.push((t_ns, val));
            }
        }
        let end_t = t0 + pulse_win + 0.5;
        if all_pts.last().map(|p| end_t > p.0 + 1e-4).unwrap_or(true) {
            all_pts.push((end_t, 0.0));
        }
    }
    let pwl = format_pwl_string(&all_pts);
    let (s1, _, s_inc) = build_sensor_stage(1, &pwl, cfg, libs);
    let t_stop = 25.0 + (scales.len() as f64) * spacing_ns;

    let mut deck = String::new();
    deck.push_str("* DetForge Studio — 5-Amplitude Hardware Time-Walk Sweep\n");
    if let Some(p) = &s_inc {
        deck.push_str(&format!(".inc \"{}\"\n", p.display()));
    }
    if let Some(p) = &libs.tlv3601 {
        deck.push_str(&format!(".inc \"{}\"\n", p.display()));
    }
    deck.push_str(&format!(
        ".param RF={:.4} BW={:.4e} VCC={:.4} VTH={:.6}\n\
         V_VCC vcc 0 {{VCC}}\n\
         V_TH v_th 0 {{VTH}}\n\
         .subckt DF_CHAIN_TIA det_in v_out gnd PARAMS: RF=150 BW=200e6 RAIL=3.3\n\
         V_sense det_in gnd 0\n\
         B_raw n_raw gnd V=abs(I(V_sense))*{{RF}}\n\
         R_p n_raw n_filt 1k\n\
         C_p n_filt gnd {{1/(6.283185307*BW*1000)}}\n\
         B_clamp v_out gnd V=min(max(V(n_filt),0),{{RAIL}})\n\
         R_out v_out gnd 10k\n\
         .ends DF_CHAIN_TIA\n",
        cfg.rf_ohm,
        cfg.bw_mhz * 1e6,
        cfg.vcc_v,
        cfg.threshold_mv * 1e-3,
    ));
    if libs.tlv3601.is_none() {
        deck.push_str(
            ".subckt DF_COMP_BEHAV inp inn vpos vneg out\n\
             B_sw n_sw vneg V = V(vpos) * (0.5 + 0.5 * tanh((V(inp) - V(inn)) / 0.002))\n\
             R_d n_sw out 1k\nC_d out vneg 2.5p\n.ends DF_COMP_BEHAV\n",
        );
    }
    deck.push_str(&s1);
    deck.push_str("X_TIA1 det_in1 v_amp1 0 DF_CHAIN_TIA PARAMS: RF={RF} BW={BW} RAIL={VCC}\n");
    if libs.tlv3601.is_some() {
        deck.push_str("X_COMP1 v_amp1 v_th vcc 0 v_comp1 TLV3601\n");
    } else {
        deck.push_str("X_COMP1 v_amp1 v_th vcc 0 v_comp1 DF_COMP_BEHAV\n");
    }
    deck.push_str(&format!(
        "C_c1 v_comp1 0 2p\nR_c1 v_comp1 0 100k\n\
         .options plotwinsize=0 reltol=2e-3 abstol=1e-11 vntol=1e-5 trtol=7\n\
         .tran 0 {:.1}n 0 0.25n uic\n\
         .save V(v_amp1) V(v_comp1)\n\
         .end\n",
        t_stop
    ));
    deck
}

pub fn decode_raw_text(bytes: &[u8]) -> Result<String, String> {
    if bytes.len() >= 2 && bytes[0] == 0xFF && bytes[1] == 0xFE {
        let u16s: Vec<u16> = bytes[2..]
            .as_chunks::<2>()
            .0
            .iter()
            .map(|&c| u16::from_le_bytes(c))
            .collect();
        String::from_utf16(&u16s).map_err(|e| format!("UTF-16LE decode error: {e}"))
    } else if bytes.len() >= 4 && bytes[1] == 0 && bytes[3] == 0 {
        let u16s: Vec<u16> = bytes
            .as_chunks::<2>()
            .0
            .iter()
            .map(|&c| u16::from_le_bytes(c))
            .collect();
        String::from_utf16(&u16s).map_err(|e| format!("UTF-16LE decode error: {e}"))
    } else {
        Ok(String::from_utf8_lossy(bytes).into_owned())
    }
}

pub fn parse_ltspice_ascii_raw_multi(text: &str) -> Result<HashMap<String, Vec<f64>>, String> {
    let mut vars: Vec<String> = Vec::new();
    let mut in_vars = false;
    let mut in_vals = false;
    let mut cols: Vec<Vec<f64>> = Vec::new();
    let mut current_row: Vec<f64> = Vec::new();

    for raw_line in text.lines() {
        let line = raw_line.trim();
        if line.is_empty() {
            continue;
        }
        if line.eq_ignore_ascii_case("Variables:") {
            in_vars = true;
            in_vals = false;
            continue;
        }
        if line.eq_ignore_ascii_case("Values:") {
            in_vars = false;
            in_vals = true;
            cols = vec![Vec::new(); vars.len()];
            continue;
        }
        if in_vars {
            let parts: Vec<&str> = line.split_whitespace().collect();
            if parts.len() >= 2 {
                vars.push(parts[1].to_ascii_lowercase());
            }
        } else if in_vals && !vars.is_empty() {
            let val_str = if current_row.is_empty() {
                line.split_whitespace().nth(1).unwrap_or(line)
            } else {
                line.split_whitespace().next().unwrap_or(line)
            };
            if let Ok(v) = val_str.parse::<f64>() {
                current_row.push(v);
                if current_row.len() == vars.len() {
                    for (ci, &val) in current_row.iter().enumerate() {
                        cols[ci].push(val);
                    }
                    current_row.clear();
                }
            }
        }
    }

    if vars.is_empty() || cols.is_empty() || cols[0].len() < 2 {
        return Err("LTspice ASCII .raw contained fewer than 2 transient points".to_string());
    }

    let mut out = HashMap::new();
    for (name, data) in vars.into_iter().zip(cols) {
        out.insert(name, data);
    }
    Ok(out)
}

fn run_ltspice_deck(
    exe: &Path,
    work_dir: &Path,
    stem: &str,
    deck: &str,
) -> Result<HashMap<String, Vec<f64>>, String> {
    fs::create_dir_all(work_dir).map_err(|e| e.to_string())?;
    let cir_path = work_dir.join(format!("{stem}.cir"));
    let raw_path = work_dir.join(format!("{stem}.raw"));
    let log_path = work_dir.join(format!("{stem}.log"));
    let _ = fs::remove_file(&raw_path);
    fs::write(&cir_path, deck).map_err(|e| e.to_string())?;

    let status = Command::new(exe)
        .args(["-b", "-ascii"])
        .arg(&cir_path)
        .current_dir(work_dir)
        .status()
        .map_err(|e| format!("Failed launching LTspice: {e}"))?;

    if !raw_path.is_file() {
        let log_snip = fs::read(&log_path)
            .ok()
            .and_then(|b| decode_raw_text(&b).ok())
            .map(|t| t.lines().take(25).collect::<Vec<_>>().join(" | "))
            .unwrap_or_else(|| format!("exit status: {status}"));
        return Err(format!("LTspice produced no .raw output ({log_snip})"));
    }

    let bytes = fs::read(&raw_path).map_err(|e| e.to_string())?;
    let text = decode_raw_text(&bytes)?;
    parse_ltspice_ascii_raw_multi(&text)
}

fn first_crossing(
    t_ns: &[f64],
    y: &[f64],
    thresh: f64,
    rising: bool,
    t_min: f64,
    t_max: f64,
) -> Option<f64> {
    for i in 1..t_ns.len() {
        if t_ns[i] < t_min || t_ns[i - 1] > t_max {
            continue;
        }
        let y0 = y[i - 1];
        let y1 = y[i];
        let crossed = if rising {
            y0 < thresh && y1 >= thresh
        } else {
            y0 >= thresh && y1 < thresh
        };
        if crossed {
            let dy = y1 - y0;
            let frac = if dy.abs() > 1e-12 {
                ((thresh - y0) / dy).clamp(0.0, 1.0)
            } else {
                0.0
            };
            return Some(t_ns[i - 1] + frac * (t_ns[i] - t_ns[i - 1]));
        }
    }
    None
}

fn slew_at_time(t_ns: &[f64], y_mv: &[f64], t_target: f64) -> f64 {
    for i in 1..t_ns.len() {
        if t_ns[i] >= t_target {
            let dt = (t_ns[i] - t_ns[i - 1]).max(1e-6);
            return ((y_mv[i] - y_mv[i - 1]) / dt).abs();
        }
    }
    0.0
}

fn analyze_channel(
    t_ns: &[f64],
    v_amp_mv: &[f64],
    v_comp_v: &[f64],
    cfg: &ChainConfig,
    t_min: f64,
    t_max: f64,
) -> ChannelMetrics {
    let mut peak_mv = 0.0_f64;
    for i in 0..t_ns.len() {
        if t_ns[i] >= t_min && t_ns[i] <= t_max {
            peak_mv = peak_mv.max(v_amp_mv[i]);
        }
    }
    let t_analog = first_crossing(t_ns, v_amp_mv, cfg.threshold_mv, true, t_min, t_max);
    let mid_v = 0.5 * cfg.vcc_v;
    let t_comp = first_crossing(t_ns, v_comp_v, mid_v, true, t_min, t_max);
    let t_fall =
        t_comp.and_then(|tr| first_crossing(t_ns, v_comp_v, mid_v, false, tr + 0.2, t_max));
    let tot_ns = match (t_comp, t_fall) {
        (Some(tr), Some(tf)) => (tf - tr).max(0.0),
        (Some(tr), None) => (t_max - tr).max(0.0),
        _ => 0.0,
    };
    let prop_delay_ns = match (t_analog, t_comp) {
        (Some(ta), Some(tc)) => Some(tc - ta),
        _ => None,
    };
    let slew_mv_per_ns = t_analog
        .map(|ta| slew_at_time(t_ns, v_amp_mv, ta))
        .unwrap_or(0.0);
    let elec_jitter_ps = if slew_mv_per_ns > 0.01 {
        (cfg.noise_rms_mv / slew_mv_per_ns) * 1e3
    } else {
        0.0
    };

    ChannelMetrics {
        peak_mv,
        t_analog_cross_ns: t_analog,
        t_comp_rise_ns: t_comp,
        prop_delay_ns,
        tot_ns,
        slew_mv_per_ns,
        elec_jitter_ps,
    }
}

fn downsample_vec(v: &[f64], max_pts: usize) -> Vec<f64> {
    if v.len() <= max_pts {
        return v.to_vec();
    }
    let stride = (v.len() as f64) / (max_pts as f64);
    (0..max_pts)
        .map(|i| v[((i as f64) * stride).floor() as usize])
        .collect()
}

fn run_behavioral_chain(cfg: &ChainConfig, deck: String, notes: Vec<String>) -> ChainReport {
    let t_stop = 140.0;
    let dt = 0.2;
    let n = (t_stop / dt) as usize + 1;
    let t_ns: Vec<f64> = (0..n).map(|i| (i as f64) * dt).collect();
    let tau_bw_ns = 1e9 / (2.0 * std::f64::consts::PI * (cfg.bw_mhz.max(1.0) * 1e6));
    let eval_amp = |t_start: f64, q_pc: f64| -> Vec<f64> {
        let tr = (cfg.tau_rise_ns.powi(2) + tau_bw_ns.powi(2))
            .sqrt()
            .max(0.3);
        let td = cfg.tau_decay_ns.max(tr + 1.0);
        let mut raw = vec![0.0; n];
        let mut integ = 0.0;
        for i in 0..n {
            if t_ns[i] > t_start {
                let lt = t_ns[i] - t_start;
                raw[i] = ((-lt / td).exp() - (-lt / tr).exp()).max(0.0);
                integ += raw[i] * dt;
            }
        }
        let scale_a = if integ > 1e-12 {
            (q_pc * 1e-12) / (integ * 1e-9)
        } else {
            0.0
        };
        raw.into_iter()
            .map(|r| (r * scale_a * cfg.rf_ohm * 1e3).min(cfg.vcc_v * 1e3))
            .collect()
    };

    let v_amp1_mv = eval_amp(15.0, cfg.charge_ch1_pc);
    let v_amp2_mv = eval_amp(15.0 + cfg.delta_t_ns, cfg.charge_ch2_pc);
    let comp_delay = 2.5;
    let and_delay = 1.8;

    let make_comp = |amp: &[f64]| -> Vec<f64> {
        let shift = (comp_delay / dt).round() as usize;
        (0..n)
            .map(|i| {
                let src = i.saturating_sub(shift);
                if amp[src] >= cfg.threshold_mv {
                    cfg.vcc_v
                } else {
                    0.0
                }
            })
            .collect()
    };
    let v_comp1_v = make_comp(&v_amp1_mv);
    let v_comp2_v = make_comp(&v_amp2_mv);
    let and_shift = (and_delay / dt).round() as usize;
    let v_coinc_v: Vec<f64> = (0..n)
        .map(|i| {
            let s = i.saturating_sub(and_shift);
            if v_comp1_v[s] > 0.5 * cfg.vcc_v && v_comp2_v[s] > 0.5 * cfg.vcc_v {
                cfg.vcc_v
            } else {
                0.0
            }
        })
        .collect();

    let ch1 = analyze_channel(&t_ns, &v_amp1_mv, &v_comp1_v, cfg, 0.0, t_stop);
    let ch2 = analyze_channel(&t_ns, &v_amp2_mv, &v_comp2_v, cfg, 0.0, t_stop);
    let measured_dt_ns = match (ch1.t_comp_rise_ns, ch2.t_comp_rise_ns) {
        (Some(a), Some(b)) => Some(b - a),
        _ => None,
    };
    let mid_v = 0.5 * cfg.vcc_v;
    let coinc_rise = first_crossing(&t_ns, &v_coinc_v, mid_v, true, 0.0, t_stop);
    let coinc_fall =
        coinc_rise.and_then(|r| first_crossing(&t_ns, &v_coinc_v, mid_v, false, r + 0.2, t_stop));
    let coinc_width_ns = match (coinc_rise, coinc_fall) {
        (Some(r), Some(f)) => (f - r).max(0.0),
        _ => 0.0,
    };
    let and_prop_delay_ns = match (ch1.t_comp_rise_ns, ch2.t_comp_rise_ns, coinc_rise) {
        (Some(a), Some(b), Some(c)) => Some(c - a.max(b)),
        _ => None,
    };

    let scales = [0.40, 0.65, 1.00, 1.60, 2.50];
    let mut tw_pts = Vec::new();
    for &sc in &scales {
        let amp = eval_amp(15.0, cfg.charge_ch1_pc * sc);
        let cmp = make_comp(&amp);
        let m = analyze_channel(&t_ns, &amp, &cmp, cfg, 0.0, t_stop);
        tw_pts.push(TimeWalkPoint {
            scale: sc,
            charge_pc: cfg.charge_ch1_pc * sc,
            peak_mv: m.peak_mv,
            t_comp_rel_ns: m.t_comp_rise_ns.map(|tc| tc - 15.0),
            walk_ps: None,
            tot_ns: m.tot_ns,
            slew_mv_per_ns: m.slew_mv_per_ns,
            elec_jitter_ps: m.elec_jitter_ps,
        });
    }
    let ref_t = tw_pts.iter().rev().find_map(|p| p.t_comp_rel_ns);
    for p in &mut tw_pts {
        if let (Some(tc), Some(rt)) = (p.t_comp_rel_ns, ref_t) {
            p.walk_ps = Some((tc - rt) * 1e3);
        }
    }
    let valid_walks: Vec<f64> = tw_pts.iter().filter_map(|p| p.walk_ps).collect();
    let timewalk_span_ps = if valid_walks.len() >= 2 {
        let lo = valid_walks.iter().copied().fold(f64::INFINITY, f64::min);
        let hi = valid_walks
            .iter()
            .copied()
            .fold(f64::NEG_INFINITY, f64::max);
        Some(hi - lo)
    } else {
        None
    };

    ChainReport {
        engine_used: "behavioral-chain".to_string(),
        sensor_model_used: "Behavioral SiPM/PMT Equivalent".to_string(),
        comparator_model_used: "Behavioral Comparator (2.5 ns)".to_string(),
        and_gate_model_used: "Behavioral AND Gate (1.8 ns)".to_string(),
        ch1,
        ch2,
        measured_dt_ns,
        coinc_fired: coinc_rise.is_some(),
        coinc_rise_ns: coinc_rise,
        coinc_width_ns,
        and_prop_delay_ns,
        timewalk_span_ps,
        timewalk_points: tw_pts,
        t_ns: downsample_vec(&t_ns, 360),
        v_amp1_mv: downsample_vec(&v_amp1_mv, 360),
        v_amp2_mv: downsample_vec(&v_amp2_mv, 360),
        v_comp1_v: downsample_vec(&v_comp1_v, 360),
        v_comp2_v: downsample_vec(&v_comp2_v, 360),
        v_coinc_v: downsample_vec(&v_coinc_v, 360),
        threshold_mv: cfg.threshold_mv,
        vcc_v: cfg.vcc_v,
        spice_deck: deck,
        notes,
    }
}

pub fn run_spice_chain(root: &Path, cfg: &ChainConfig) -> Result<ChainReport, String> {
    if cfg.charge_ch1_pc <= 0.0 || cfg.charge_ch2_pc <= 0.0 {
        return Err("charge_ch1_pc and charge_ch2_pc must be positive".to_string());
    }
    if cfg.rf_ohm <= 0.0 || cfg.bw_mhz <= 0.0 || cfg.vcc_v <= 0.5 {
        return Err("rf_ohm, bw_mhz, and vcc_v must be positive".to_string());
    }

    let libs = discover_vendor_libs(root);
    let t_stop = (120.0 + cfg.delta_t_ns.abs() + 3.0 * cfg.tau_decay_ns).clamp(120.0, 350.0);
    let (deck, s_label, comp_label, and_label) = build_dual_chain_deck(cfg, &libs, t_stop);

    let use_ltspice = match cfg.engine.to_ascii_lowercase().as_str() {
        "behavioral" => None,
        "ltspice" => {
            Some(find_ltspice_exe().ok_or("LTspice executable not found on this machine")?)
        }
        _ => find_ltspice_exe(),
    };

    let Some(ltspice) = use_ltspice else {
        return Ok(run_behavioral_chain(
            cfg,
            deck,
            vec!["Behavioral chain mode active (LTspice bypassed or unavailable).".to_string()],
        ));
    };

    let work_dir = root.join("cache").join("_spice_chain");
    let cols = run_ltspice_deck(&ltspice, &work_dir, "dual_chain", &deck)?;
    let t_s = cols
        .get("time")
        .ok_or("Missing time column in LTspice .raw")?;
    let t_ns: Vec<f64> = t_s.iter().map(|&v| v * 1e9).collect();
    let get_mv = |k: &str| -> Result<Vec<f64>, String> {
        cols.get(k)
            .map(|v| v.iter().map(|&x| x * 1e3).collect())
            .ok_or_else(|| format!("Missing node '{k}' in LTspice output"))
    };
    let get_v = |k: &str| -> Result<Vec<f64>, String> {
        cols.get(k)
            .cloned()
            .ok_or_else(|| format!("Missing node '{k}' in LTspice output"))
    };

    let v_amp1_mv = get_mv("v(v_amp1)")?;
    let v_amp2_mv = get_mv("v(v_amp2)")?;
    let v_comp1_v = get_v("v(v_comp1)")?;
    let v_comp2_v = get_v("v(v_comp2)")?;
    let v_coinc_v = get_v("v(v_coinc)")?;

    let ch1 = analyze_channel(&t_ns, &v_amp1_mv, &v_comp1_v, cfg, 0.0, t_stop);
    let ch2 = analyze_channel(&t_ns, &v_amp2_mv, &v_comp2_v, cfg, 0.0, t_stop);
    let measured_dt_ns = match (ch1.t_comp_rise_ns, ch2.t_comp_rise_ns) {
        (Some(a), Some(b)) => Some(b - a),
        _ => None,
    };
    let mid_v = 0.5 * cfg.vcc_v;
    let coinc_rise = first_crossing(&t_ns, &v_coinc_v, mid_v, true, 0.0, t_stop);
    let coinc_fall =
        coinc_rise.and_then(|r| first_crossing(&t_ns, &v_coinc_v, mid_v, false, r + 0.2, t_stop));
    let coinc_width_ns = match (coinc_rise, coinc_fall) {
        (Some(r), Some(f)) => (f - r).max(0.0),
        (Some(r), None) => (t_stop - r).max(0.0),
        _ => 0.0,
    };
    let and_prop_delay_ns = match (ch1.t_comp_rise_ns, ch2.t_comp_rise_ns, coinc_rise) {
        (Some(a), Some(b), Some(c)) => Some(c - a.max(b)),
        _ => None,
    };

    let mut notes = vec![format!(
        "Real LTspice transient verified: {} -> TIA({:.0} Ohm) -> {} -> {}.",
        s_label, cfg.rf_ohm, comp_label, and_label
    )];

    let mut timewalk_points = Vec::new();
    let mut timewalk_span_ps = None;
    if cfg.run_timewalk {
        let scales = [0.40, 0.65, 1.00, 1.60, 2.50];
        let spacing_ns = (6.0 * cfg.tau_decay_ns + 60.0).clamp(140.0, 320.0);
        let tw_deck = build_timewalk_deck(cfg, &libs, &scales, spacing_ns);
        match run_ltspice_deck(&ltspice, &work_dir, "timewalk_sweep", &tw_deck) {
            Ok(tw_cols) => {
                if let (Some(tw_ts), Some(tw_a), Some(tw_c)) = (
                    tw_cols.get("time"),
                    tw_cols.get("v(v_amp1)"),
                    tw_cols.get("v(v_comp1)"),
                ) {
                    let tw_tns: Vec<f64> = tw_ts.iter().map(|&v| v * 1e9).collect();
                    let tw_amv: Vec<f64> = tw_a.iter().map(|&v| v * 1e3).collect();
                    for (idx, &sc) in scales.iter().enumerate() {
                        let t0 = 15.0 + (idx as f64) * spacing_ns;
                        let t_end = t0 + spacing_ns * 0.92;
                        let m = analyze_channel(&tw_tns, &tw_amv, tw_c, cfg, t0 - 2.0, t_end);
                        timewalk_points.push(TimeWalkPoint {
                            scale: sc,
                            charge_pc: cfg.charge_ch1_pc * sc,
                            peak_mv: m.peak_mv,
                            t_comp_rel_ns: m.t_comp_rise_ns.map(|tc| tc - t0),
                            walk_ps: None,
                            tot_ns: m.tot_ns,
                            slew_mv_per_ns: m.slew_mv_per_ns,
                            elec_jitter_ps: m.elec_jitter_ps,
                        });
                    }
                    let ref_t = timewalk_points.iter().rev().find_map(|p| p.t_comp_rel_ns);
                    for p in &mut timewalk_points {
                        if let (Some(tc), Some(rt)) = (p.t_comp_rel_ns, ref_t) {
                            p.walk_ps = Some((tc - rt) * 1e3);
                        }
                    }
                    let valid: Vec<f64> =
                        timewalk_points.iter().filter_map(|p| p.walk_ps).collect();
                    if valid.len() >= 2 {
                        let lo = valid.iter().copied().fold(f64::INFINITY, f64::min);
                        let hi = valid.iter().copied().fold(f64::NEG_INFINITY, f64::max);
                        timewalk_span_ps = Some(hi - lo);
                    }
                }
            }
            Err(e) => notes.push(format!("Time-walk sweep skipped: {e}")),
        }
    }

    Ok(ChainReport {
        engine_used: "ltspice-win".to_string(),
        sensor_model_used: s_label,
        comparator_model_used: comp_label,
        and_gate_model_used: and_label,
        ch1,
        ch2,
        measured_dt_ns,
        coinc_fired: coinc_rise.is_some(),
        coinc_rise_ns: coinc_rise,
        coinc_width_ns,
        and_prop_delay_ns,
        timewalk_span_ps,
        timewalk_points,
        t_ns: downsample_vec(&t_ns, 420),
        v_amp1_mv: downsample_vec(&v_amp1_mv, 420),
        v_amp2_mv: downsample_vec(&v_amp2_mv, 420),
        v_comp1_v: downsample_vec(&v_comp1_v, 420),
        v_comp2_v: downsample_vec(&v_comp2_v, 420),
        v_coinc_v: downsample_vec(&v_coinc_v, 420),
        threshold_mv: cfg.threshold_mv,
        vcc_v: cfg.vcc_v,
        spice_deck: deck,
        notes,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn behavioral_chain_fires_coincidence_and_measures_timewalk() {
        let cfg = ChainConfig {
            engine: "behavioral".to_string(),
            charge_ch1_pc: 250.0,
            charge_ch2_pc: 220.0,
            delta_t_ns: 2.0,
            threshold_mv: 150.0,
            ..ChainConfig::default()
        };
        let rep = run_spice_chain(Path::new("."), &cfg).unwrap();
        assert!(rep.coinc_fired, "Expected hardware AND coincidence to fire");
        assert!(rep.coinc_width_ns > 5.0);
        let walk = rep.timewalk_span_ps.expect("Time-walk span expected");
        assert!(
            walk > 10.0,
            "Leading-edge comparator must exhibit positive time-walk, got {walk}"
        );
    }

    #[test]
    fn parses_multi_node_ascii_raw_utf8_and_utf16le() {
        let sample = "Title: test\nVariables:\n\t0\ttime\ttime\n\t1\tV(v_amp1)\tvoltage\n\t2\tV(v_coinc)\tvoltage\nValues:\n0\t0.0\n\t0.01\n\t0.0\n1\t1.0e-8\n\t0.5\n\t3.3\n";
        let cols = parse_ltspice_ascii_raw_multi(sample).unwrap();
        assert_eq!(cols["time"].len(), 2);
        assert!((cols["v(v_coinc)"][1] - 3.3).abs() < 1e-9);

        let mut u16_bytes = vec![0xFFu8, 0xFE];
        for cu in sample.encode_utf16() {
            u16_bytes.extend_from_slice(&cu.to_le_bytes());
        }
        let decoded = decode_raw_text(&u16_bytes).unwrap();
        let cols2 = parse_ltspice_ascii_raw_multi(&decoded).unwrap();
        assert_eq!(cols2["v(v_amp1)"].len(), 2);
    }
}
