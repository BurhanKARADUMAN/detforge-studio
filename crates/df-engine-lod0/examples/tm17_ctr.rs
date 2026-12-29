//! TM.17a (POST-HOC): evaluates the four Geant4 RealSurface 2.2 DAVIS LUT candidates locked in
//! `validation/tm17/criteria_tm17.json` (plus 0.10 / 0.40 mm cover-window thickness sensitivity
//! for the diagnostic candidate). Library sources (`crates/df-optics/src`,
//! `crates/df-engine-lod0/src`) are unchanged.
//!
//! Selection uses KS.1 + KS.4 only and writes `validation/tm17/selection_tm17.json` without
//! reading the KS.6 measurement. Audit runs afterward on KS.6 only, never alters the selection,
//! and writes `validation/tm17/results_tm17.json`.
//!
//!   cargo run --release -p df-optics --example tm17_lce
//!   cargo run --release -p df-engine-lod0 --example tm17_ctr -- all
//!   cargo run --release -p df-engine-lod0 --example tm17_ctr -- check
//!   cargo run --release -p df-engine-lod0 --example tm17_ctr -- select
//!   cargo run --release -p df-engine-lod0 --example tm17_ctr -- audit
use df_core::Rng;
use df_engine_lod0::doi::{depth_slice, flight_ns, mean_depth_mm, sample_depth_mm};
use df_engine_lod0::timing::{
    run_timing_sensor_scan, spread, ArrivalMix, AvalancheNoise, OpticalTransit, TimingParams,
};
use df_engine_lod0::{SensorArtifact, SensorPulseEvent};
use rayon::prelude::*;
use serde_json::{json, Map, Value};
use std::f64::consts::PI;
use std::path::Path;
use std::process::ExitCode;

const FWHM_PER_SIGMA: f64 = 2.354_820_045;
/// Charge of one avalanche [pC] at gain 1e6; cancels out because thresholds/noise are relative.
const Q_PC: f64 = 1e6 * 1.602e-19 * 1e12;
const CRITERIA: &str = "validation/tm17/criteria_tm17.json";
const CHECKS: &str = "validation/tm17/checks_tm17.json";
const SELECTION: &str = "validation/tm17/selection_tm17.json";
const RESULTS: &str = "validation/tm17/results_tm17.json";

/// Gundacker 2020 (primary, Sect. 3.5 & 4.2): 7 prompt photons (390-750 nm), weighted PDE 0.42,
/// and 30% extra Gaussian amplitude fluctuation on top of Poisson.
const CHERENKOV_PHOTONS: f64 = 7.0;
const CHERENKOV_PDE: f64 = 0.42;
const CHERENKOV_REL_SD: f64 = 0.30;

/// Broadcom NUV-MT 40 um direct CT interpolated to 15.5 V OV (Avgitas 2026 primary, Sect. 5.4).
const CT_NUV_MT_15V5: f64 = 0.265 + (15.5 - 12.0) / 4.0 * (0.348 - 0.265);

/// All four registered TM.17 candidates in locked order (1..=4).
const CANDIDATES: [&str; 4] = [
    "davis_polished_teflon_only",
    "davis_rough_teflon_only",
    "davis_polished_plus_sourced_ct",
    "davis_polished_plus_window_ct_diag",
];

/// Diagnostic cover-window thickness sensitivity runs (0.10 and 0.40 mm around 0.20 mm nominal).
const SENSITIVITY_RUNS: [&str; 2] = [
    "davis_polished_plus_window_ct_diag_t0.10",
    "davis_polished_plus_window_ct_diag_t0.40",
];

/// Convert prompt optical crosstalk probability `P_CT` in `[0, 1)` into the Borel branching
/// parameter `lambda = -ln(1 - P_CT)`, rejecting negative, `>= 1`, non-finite, or unstable
/// (`lambda > 0.9`) inputs.
fn prompt_ct_prob_to_lambda(p_ct: f64) -> Result<f64, String> {
    if !p_ct.is_finite() || !(0.0..1.0).contains(&p_ct) {
        return Err(format!(
            "prompt crosstalk probability must be finite and in [0, 1), got {p_ct}"
        ));
    }
    if p_ct == 0.0 {
        return Ok(0.0);
    }
    let lambda = -(-p_ct).ln_1p();
    if !lambda.is_finite() || lambda > 0.9 {
        return Err(format!(
            "crosstalk lambda={lambda} from p_ct={p_ct} exceeds stability bound 0.9"
        ));
    }
    Ok(lambda)
}

fn f64_field(v: &Value, k: &str) -> Result<f64, String> {
    v.get(k)
        .and_then(Value::as_f64)
        .filter(|x| x.is_finite())
        .ok_or_else(|| format!("missing or non-finite numeric field '{k}'"))
}

fn u64_field(v: &Value, k: &str) -> Result<u64, String> {
    v.get(k)
        .and_then(Value::as_u64)
        .ok_or_else(|| format!("missing unsigned integer field '{k}'"))
}

fn str_field<'a>(v: &'a Value, k: &str) -> Result<&'a str, String> {
    v.get(k)
        .and_then(Value::as_str)
        .ok_or_else(|| format!("missing string field '{k}'"))
}

fn f64_list(v: &Value) -> Result<Vec<f64>, String> {
    let arr = v
        .as_array()
        .ok_or_else(|| "expected JSON array of numbers".to_string())?;
    arr.iter()
        .map(|x| {
            x.as_f64()
                .filter(|n| n.is_finite())
                .ok_or_else(|| "non-numeric or non-finite array element".to_string())
        })
        .collect()
}

fn read_json(p: &str) -> Result<Value, String> {
    let bytes = std::fs::read(p).map_err(|e| format!("failed to read '{p}': {e}"))?;
    serde_json::from_slice(&bytes).map_err(|e| format!("invalid JSON in '{p}': {e}"))
}

fn write_json(p: &str, v: &Value) -> Result<(), String> {
    if let Some(parent) = Path::new(p).parent().filter(|d| !d.as_os_str().is_empty()) {
        std::fs::create_dir_all(parent)
            .map_err(|e| format!("failed to create dir '{}': {e}", parent.display()))?;
    }
    let text =
        serde_json::to_string_pretty(v).map_err(|e| format!("failed to serialize '{p}': {e}"))?;
    std::fs::write(p, text + "\n").map_err(|e| format!("failed to write '{p}': {e}"))
}

/// splitmix64 finalizer over two words (matches TM.10 / TM.14 / TM.15).
fn mix64(a: u64, b: u64) -> u64 {
    let mut z = a
        .wrapping_add(b.wrapping_mul(0x9E37_79B9_7F4A_7C15))
        .wrapping_add(0x9E37_79B9_7F4A_7C15);
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^ (z >> 31)
}

type Hist = Vec<(f64, f64)>;

#[derive(Clone)]
struct State {
    slices: Vec<(f64, Hist)>,
    length_mm: f64,
}

fn load_state(path: &str, length_mm: f64) -> Result<State, String> {
    let v = read_json(path)?;
    let arr = v
        .get("slices")
        .and_then(Value::as_array)
        .ok_or_else(|| format!("missing slices array in '{path}'"))?;
    if arr.is_empty() {
        return Err(format!("empty slices array in '{path}'"));
    }
    let mut slices = Vec::with_capacity(arr.len());
    for s in arr {
        let lce = f64_field(s, "lce")?;
        let hist_arr = s
            .get("transit_hist")
            .and_then(Value::as_array)
            .ok_or_else(|| format!("missing transit_hist in '{path}'"))?;
        let mut hist = Vec::with_capacity(hist_arr.len());
        for b in hist_arr {
            let pair = b
                .as_array()
                .ok_or_else(|| format!("invalid transit_hist entry in '{path}'"))?;
            let t = pair
                .first()
                .and_then(Value::as_f64)
                .filter(|x| x.is_finite())
                .ok_or_else(|| format!("invalid transit_hist time in '{path}'"))?;
            let c = pair
                .get(1)
                .and_then(Value::as_f64)
                .filter(|x| x.is_finite() && *x >= 0.0)
                .ok_or_else(|| format!("invalid transit_hist count in '{path}'"))?;
            hist.push((t, c));
        }
        slices.push((lce, hist));
    }
    Ok(State { slices, length_mm })
}

/// Local empirical optical-transit sampler matching `OpticalTransit::from_hist` / `sample`.
#[derive(Clone)]
struct LocalTransit {
    centers_ns: Vec<f64>,
    cdf: Vec<f64>,
    width_ns: f64,
}

impl LocalTransit {
    fn from_hist(hist: &[(f64, f64)]) -> Result<Self, String> {
        if hist.is_empty() {
            return Ok(Self {
                centers_ns: Vec::new(),
                cdf: Vec::new(),
                width_ns: 0.0,
            });
        }
        if hist.len() < 2 {
            return Err("transit histogram needs at least 2 bins".to_string());
        }
        let width_ns = hist[1].0 - hist[0].0;
        if !width_ns.is_finite() || width_ns <= 0.0 {
            return Err(format!("invalid histogram bin width: {width_ns}"));
        }
        let centers_ns: Vec<f64> = hist.iter().map(|h| h.0).collect();
        let mut cum = Vec::with_capacity(hist.len());
        let mut acc = 0.0;
        for h in hist {
            acc += h.1;
            cum.push(acc);
        }
        if !acc.is_finite() || acc <= 0.0 {
            return Err("empty transit histogram total count".to_string());
        }
        let cdf = cum.iter().map(|c| (c / acc).min(1.0)).collect();
        Ok(Self {
            centers_ns,
            cdf,
            width_ns,
        })
    }

    fn max_ns(&self) -> f64 {
        self.centers_ns
            .last()
            .map_or(0.0, |c| c + 0.5 * self.width_ns)
    }

    fn sample(&self, rng: &mut Rng) -> f64 {
        if self.cdf.is_empty() {
            return 0.0;
        }
        let u = rng.next_f64();
        let i = self
            .cdf
            .partition_point(|&c| c <= u)
            .min(self.cdf.len() - 1);
        (self.centers_ns[i] - 0.5 * self.width_ns + rng.next_f64() * self.width_ns).max(0.0)
    }
}

/// Exact replica of `df_engine_lod0::timing::Chain` for per-event fluctuated prompt photons
/// (`cherenkov_fluct30`) and 20 GS/s post-filter decimation (`chain_ks1_20gs`).
struct LocalChain {
    dt: f64,
    n: usize,
    a_f: f64,
    a_r: f64,
    norm: f64,
    alpha: f64,
    r_ohm: f64,
    noise_w_mv: f64,
}

impl LocalChain {
    fn new(p: &TimingParams, horizon_ns: f64) -> Self {
        let dt = p.dt_ns.max(1e-4);
        let mut tf = p.sensor_fall_ns.max(1e-3);
        let tr = p.sensor_rise_ns.max(1e-3);
        if (tf - tr).abs() < 1e-6 * tf {
            tf *= 1.0 + 1e-4;
        }
        let tau_e = 1e3 / (2.0 * PI * p.bandwidth_mhz.max(0.5));
        let alpha = dt / (tau_e + dt);
        Self {
            dt,
            n: (horizon_ns / dt).ceil() as usize + 1,
            a_f: (-dt / tf).exp(),
            a_r: (-dt / tr).exp(),
            norm: 1.0 / (tf - tr),
            alpha,
            r_ohm: p.feedback_r_ohm,
            noise_w_mv: p.noise_rms_mv * ((2.0 - alpha) / alpha).sqrt(),
        }
    }

    fn waveform(&self, times: &[f64], q_c: f64, rng: Option<&mut Rng>, buf: &mut Vec<f64>) {
        buf.clear();
        buf.resize(self.n, 0.0);
        for &t in times {
            let x = t / self.dt;
            if x < 0.0 || x >= (self.n - 1) as f64 {
                continue;
            }
            let i = x as usize;
            let w = x - i as f64;
            buf[i] += 1.0 - w;
            buf[i + 1] += w;
        }
        let k = q_c * self.norm * 1e9 * self.r_ohm * 1e3;
        let (mut yf, mut yr, mut v, mut nv) = (0.0, 0.0, 0.0, 0.0);
        let mut rng = rng;
        for s in buf.iter_mut() {
            yf = self.a_f * yf + *s;
            yr = self.a_r * yr + *s;
            v += self.alpha * (k * (yf - yr) - v);
            if let Some(r) = rng.as_deref_mut() {
                nv += self.alpha * (r.next_normal(0.0, self.noise_w_mv) - nv);
            }
            *s = v + nv;
        }
    }
}

/// First upward crossing on decimated samples `phase, phase + stride, ...` with linear
/// interpolation. `stride == 1, phase == 0` reproduces `df_engine_lod0::timing::crossing`.
fn crossing_strided(v: &[f64], level: f64, dt: f64, stride: usize, phase: usize) -> Option<f64> {
    let s = stride.max(1);
    let mut prev_idx: Option<usize> = None;
    let mut idx = phase.min(s - 1);
    while idx < v.len() {
        let cur = v[idx];
        if cur >= level {
            let Some(p) = prev_idx else {
                return Some(idx as f64 * dt);
            };
            let a = v[p];
            let frac = if (cur - a).abs() > 0.0 {
                (level - a) / (cur - a)
            } else {
                0.0
            };
            return Some((p as f64 + frac * s as f64) * dt);
        }
        prev_idx = Some(idx);
        idx += s;
    }
    None
}

fn extend_crosstalk(rng: &mut Rng, lambda: f64, times: &mut Vec<f64>) {
    if lambda <= 0.0 {
        return;
    }
    let mut i = 0;
    while i < times.len() {
        let t = times[i];
        for _ in 0..rng.next_poisson(lambda) {
            times.push(t);
        }
        i += 1;
    }
}

#[derive(Clone)]
struct Cfg {
    ly: f64,
    pde: f64,
    sptr_fwhm_ps: f64,
    decay: Vec<(f64, f64)>,
    rise: Vec<(f64, f64)>,
    sensor_rise_ns: f64,
    bandwidth_mhz: f64,
    noise: f64,
    mu_mm: f64,
    dt_ns: f64,
    crosstalk_p: f64,
    cherenkov_mean_at_lce1: f64,
    sample_stride: usize,
}

#[derive(Clone)]
struct Point {
    id: String,
    set: &'static str,
    geom_tag: &'static str,
    dev_tag: String,
    table: String,
    length_mm: f64,
    cfg: Cfg,
    seed: u64,
    locked_events: usize,
    recorded_ps: f64,
}

fn decay_of(cr: &Value) -> Result<Vec<(f64, f64)>, String> {
    let taus = f64_list(&cr["tau_d_ns"])?;
    let fracs = f64_list(&cr["frac"])?;
    if taus.len() != fracs.len() || taus.is_empty() {
        return Err("mismatched or empty decay components".to_string());
    }
    Ok(taus.into_iter().zip(fracs).collect())
}

/// Points of KS.1 and KS.4 (`ks6 == false`) or KS.6, without opening any measured CTR file.
fn load_points(root: &str, ks6: bool) -> Result<Vec<Point>, String> {
    let r = |p: &str| read_json(&format!("{root}{p}"));
    let r12 = r("validation/tm12/runs_tm12.json")?;
    let fixed = r("validation/tm4/criteria_tm4.json")?["fixed"].clone();
    let xcom = r("validation/tm8/xcom_lyso.json")?;
    let mu_xcom = f64_field(&xcom["mu_per_cm"], "total_with_coherent")? / 10.0;
    let bw = f64_field(&fixed, "bandwidth_mhz")?;
    let dt = f64_field(&fixed, "dt_ns")?;

    let make_base = |cr: &Value, pde: f64, sptr: f64, mu_mm: f64| -> Result<Cfg, String> {
        Ok(Cfg {
            ly: f64_field(cr, "ly_ph_per_mev")?,
            pde,
            sptr_fwhm_ps: sptr,
            decay: decay_of(cr)?,
            rise: vec![(f64_field(cr, "tau_r_ps")? * 1e-3, 1.0)],
            sensor_rise_ns: 0.2,
            bandwidth_mhz: bw,
            noise: 4.0 / 130.0,
            mu_mm,
            dt_ns: dt,
            crosstalk_p: 0.0,
            cherenkov_mean_at_lce1: 0.0,
            sample_stride: 1,
        })
    };

    let mut out = Vec::new();
    if ks6 {
        let k = r("validation/ks6/criteria_ks6.json")?;
        let locked = r("validation/ks6/post_lock_limits_ks6.json")?;
        let locked_pts = locked
            .get("points")
            .and_then(Value::as_array)
            .ok_or_else(|| "missing locked points in post_lock_limits_ks6.json".to_string())?;
        let pts = k
            .get("points")
            .and_then(Value::as_array)
            .ok_or_else(|| "missing points in criteria_ks6.json".to_string())?;
        let seed = u64_field(&k, "seed")?;
        let locked_events = f64_field(&k["uncertainty"], "events_centre")? as usize;
        for p in pts {
            let id = str_field(p, "id")?;
            let dev = str_field(p, "device")?;
            let geom = str_field(p, "geom")?;
            let d = &k["devices"][dev];
            let cr = &k["crystals"][geom];
            let rec = locked_pts
                .iter()
                .find(|x| x.get("id").and_then(Value::as_str) == Some(id))
                .ok_or_else(|| format!("missing locked KS.6 centre for {id}"))?;
            let active = f64_list(&d["active_mm"])?;
            let half = f64_list(&cr["half_sizes_mm"])?;
            if active.is_empty() || half.len() < 3 {
                return Err(format!("invalid KS.6 geometry for {id}"));
            }
            let pde = f64_field(d, "pde")?;
            let sptr = f64_field(d, "sptr_fwhm_ps")?;
            out.push(Point {
                id: id.to_string(),
                set: "KS.6",
                geom_tag: if geom == "G2x2x3" { "KS6G3" } else { "KS6G20" },
                dev_tag: format!("{:.0}", active[0]),
                table: format!("target/ks6/optics_{geom}_full.json"),
                length_mm: 2.0 * half[2],
                cfg: make_base(cr, pde, sptr, mu_xcom)?,
                seed,
                locked_events,
                recorded_ps: f64_field(rec, "locked_centre_ps")?,
            });
        }
        return Ok(out);
    }

    let k1 = r("validation/ks1/criteria_ks1.json")?;
    let k1_pts = k1
        .get("points")
        .and_then(Value::as_array)
        .ok_or_else(|| "missing points in criteria_ks1.json".to_string())?;
    let k1_seed = u64_field(&k1, "seed")?;
    let events_ks1 = u64_field(&r12, "events_ks1")? as usize;
    for (i, p) in k1_pts.iter().enumerate() {
        let id = str_field(p, "id")?;
        let geom = str_field(p, "geom")?;
        let cr = &k1["crystals"][str_field(p, "crystal")?];
        let half = f64_list(&k1["geometry"][geom]["half_sizes_mm"])?;
        if half.len() < 3 {
            return Err(format!("invalid KS.1 geometry for {id}"));
        }
        let pde = f64_field(p, "pde")?;
        let sptr = f64_field(p, "sptr_fwhm_ps")?;
        out.push(Point {
            id: id.to_string(),
            set: "KS.1",
            geom_tag: if geom == "G3" { "KS1G3" } else { "KS1G20" },
            dev_tag: "full".to_string(),
            table: format!("target/tm12/KS1{geom}_published_full.json"),
            length_mm: 2.0 * half[2],
            cfg: make_base(cr, pde, sptr, mu_xcom)?,
            seed: mix64(k1_seed, i as u64 + 1),
            locked_events: events_ks1,
            recorded_ps: f64_field(&r12["ks1"][id]["published"], "ctr_ps")?,
        });
    }

    let k4 = r("validation/ks4/criteria_ks4.json")?;
    let cr4 = &k4["crystal_lgso"];
    let k4_pts = k4
        .get("points")
        .and_then(Value::as_array)
        .ok_or_else(|| "missing points in criteria_ks4.json".to_string())?;
    let k4_seed = u64_field(&k4, "seed")?;
    let events_ks4 = u64_field(&r12, "events_ks4")? as usize;
    let pde4 = f64_field(&k4["setup"], "pde_420nm_at_12V_overvoltage")?;
    let mu4 = f64_field(cr4, "mu_per_cm")? / 10.0;
    for p in k4_pts {
        let id = str_field(p, "id")?;
        let dev = str_field(p, "device")?;
        let geom = str_field(p, "geom")?;
        let job = if geom == "G2x2x3" { "KS4G3" } else { "KS4G20" };
        let half = f64_list(&k4["geometry"][geom]["half_sizes_mm"])?;
        if half.len() < 3 {
            return Err(format!("invalid KS.4 geometry for {id}"));
        }
        let sptr4 = f64_field(&k4["setup"]["devices"][dev], "sptr_fwhm_ps")?;
        out.push(Point {
            id: id.to_string(),
            set: "KS.4",
            geom_tag: job,
            dev_tag: dev.to_string(),
            table: format!("target/tm12/{job}_published_{dev}.json"),
            length_mm: 2.0 * half[2],
            cfg: make_base(cr4, pde4, sptr4, mu4)?,
            seed: k4_seed,
            locked_events: events_ks4,
            recorded_ps: f64_field(&r12["ks4"][id]["published_window"], "ctr_ps")?,
        });
    }
    Ok(out)
}

struct Ctx {
    thr: Vec<f64>,
    energy_mev: f64,
    sensor_fall_ns: f64,
    feedback_r_ohm: f64,
    cfd_fraction: f64,
}

fn load_context(root: &str, thr: Vec<f64>) -> Result<Ctx, String> {
    let fixed = &read_json(&format!("{root}validation/tm4/criteria_tm4.json"))?["fixed"];
    Ok(Ctx {
        thr,
        energy_mev: f64_field(fixed, "energy_mev")?,
        sensor_fall_ns: f64_field(fixed, "sensor_fall_ns")?,
        feedback_r_ohm: f64_field(fixed, "feedback_r_ohm")?,
        cfd_fraction: f64_field(fixed, "cfd_fraction")?,
    })
}

fn timing_params(c: &Cfg, cx: &Ctx, noise_mv: f64) -> TimingParams {
    TimingParams {
        scint_rise_ns: c.rise[0].0,
        scint_decay_ns: c.decay[0].0,
        transit_sigma_ns: c.sptr_fwhm_ps * 1e-3 / FWHM_PER_SIGMA,
        sensor_rise_ns: c.sensor_rise_ns,
        sensor_fall_ns: cx.sensor_fall_ns,
        feedback_r_ohm: cx.feedback_r_ohm,
        bandwidth_mhz: c.bandwidth_mhz,
        noise_rms_mv: noise_mv,
        le_threshold_mv: None,
        cfd_fraction: cx.cfd_fraction,
        dt_ns: c.dt_ns,
    }
}

type ScanStamps = Vec<Vec<Option<f64>>>;
type ScanOutput = (ScanStamps, f64);

/// Standard `df-engine-lod0` scan (bit-identical to TM.12 / TM.14 / TM.15 when extensions are off).
fn library_scan(
    c: &Cfg,
    cx: &Ctx,
    n: &[u64],
    tr: &OpticalTransit,
    noise_mv: f64,
    seed: u64,
) -> Result<ScanOutput, String> {
    let mix = ArrivalMix::new(c.rise.clone(), 0.0)?.with_decay(c.decay.clone())?;
    let event = |(i, &cnt): (usize, &u64)| SensorPulseEvent {
        event_id: i,
        n_optical_photons: cnt,
        n_fired_or_pe: cnt,
        total_charge_pc: cnt as f64 * Q_PC,
        tau_rise_ns: c.sensor_rise_ns,
        tau_fall_ns: cx.sensor_fall_ns,
    };
    let s = SensorArtifact {
        sensor_id: "tm17".to_string(),
        effective_qe_or_pde: c.pde,
        operating_point: None,
        effective_gain: 1e6,
        tts_sigma_ns: 0.0,
        events: n.iter().enumerate().map(event).collect(),
    };
    let p = timing_params(c, cx, noise_mv);
    let idx: Vec<usize> = (0..n.len()).collect();
    let av = AvalancheNoise {
        crosstalk_lambda: prompt_ct_prob_to_lambda(c.crosstalk_p)?,
        ..Default::default()
    };
    let r = run_timing_sensor_scan(&s, &idx, "tm17", &p, tr, &mix, &av, &cx.thr, seed)?;
    Ok((r.t_le_scan_ns, r.artifact.summary.single_pe_amplitude_mv))
}

/// Custom scan supporting per-event fluctuated prompt photons (`cherenkov_fluct30`) and
/// post-filter decimated sampling (`sample_stride > 1`, 50 ps = 20 GS/s). Matches `library_scan`
/// to machine precision when both extensions are off.
fn custom_scan(
    c: &Cfg,
    cx: &Ctx,
    n_scint: &[u64],
    n_prompt: &[u64],
    tr: &LocalTransit,
    noise_mv: f64,
    seed: u64,
) -> Result<ScanOutput, String> {
    let mix = ArrivalMix::new(c.rise.clone(), 0.0)?.with_decay(c.decay.clone())?;
    let p = timing_params(c, cx, noise_mv);
    let decay_max = mix.decay.iter().fold(p.scint_decay_ns, |a, d| a.max(d.0));
    let horizon = 3.0 * (decay_max + mix.max_rise_ns() + p.sensor_fall_ns)
        + tr.max_ns()
        + 6.0 * p.transit_sigma_ns
        + 5.0e3 / (2.0 * PI * p.bandwidth_mhz.max(0.5));
    let chain = LocalChain::new(&p, horizon.clamp(5.0, 2000.0));
    let q_c = Q_PC * 1e-12;
    let mut single_buf = Vec::new();
    chain.waveform(&[0.0], q_c, None, &mut single_buf);
    let spe_amp = single_buf.iter().copied().fold(0.0, f64::max);
    let scan_mv: Vec<f64> = cx.thr.iter().map(|k| k * spe_amp).collect();
    let ct_lambda = prompt_ct_prob_to_lambda(c.crosstalk_p)?;
    let stride = c.sample_stride.max(1);

    let out: ScanStamps = n_scint
        .par_iter()
        .zip(n_prompt.par_iter())
        .enumerate()
        .map_init(
            || (Vec::new(), Vec::new()),
            |(times, buf): &mut (Vec<f64>, Vec<f64>), (k, (&ns, &np))| {
                let mut rng = Rng::stream(seed ^ 0x7131_96A1, k as u64);
                times.clear();
                for _ in 0..ns {
                    let mut t = mix.sample(&mut rng, p.scint_decay_ns);
                    if p.transit_sigma_ns > 0.0 {
                        t += rng.next_normal(0.0, p.transit_sigma_ns);
                    }
                    t += tr.sample(&mut rng);
                    times.push(t + 6.0 * p.transit_sigma_ns);
                }
                if np > 0 {
                    let mut prng = Rng::stream(seed ^ 0xC4E2_E4C0, k as u64);
                    for _ in 0..np {
                        let mut t = 0.0;
                        if p.transit_sigma_ns > 0.0 {
                            t += prng.next_normal(0.0, p.transit_sigma_ns);
                        }
                        t += tr.sample(&mut prng);
                        times.push(t + 6.0 * p.transit_sigma_ns);
                    }
                }
                if ct_lambda > 0.0 {
                    let mut crng = Rng::stream(seed ^ 0x5C0B_A7E1, k as u64);
                    extend_crosstalk(&mut crng, ct_lambda, times);
                }
                chain.waveform(times, q_c, Some(&mut rng), buf);
                let phase = if stride > 1 {
                    let mut drng = Rng::stream(seed ^ 0x2065_5050, k as u64);
                    (drng.next_u64() as usize) % stride
                } else {
                    0
                };
                scan_mv
                    .iter()
                    .map(|&th| crossing_strided(buf, th, chain.dt, stride, phase))
                    .collect()
            },
        )
        .collect();
    Ok((out, spe_amp))
}

struct Stamps {
    t: Vec<Vec<f64>>,
    mean_pe: f64,
    mean_depth_mm: f64,
}

fn stamps(c: &Cfg, st: &State, events: usize, seed: u64, cx: &Ctx) -> Result<Stamps, String> {
    let quiet = Cfg {
        crosstalk_p: 0.0,
        cherenkov_mean_at_lce1: 0.0,
        sample_stride: 1,
        ..c.clone()
    };
    let instant = OpticalTransit::instant();
    let (_, spe_amp) = library_scan(&quiet, cx, &[1], &instant, 0.0, 1)?;
    let noise = c.noise * spe_amp;
    let nslice = st.slices.len();
    let mut rng = Rng::new(mix64(seed, 0));
    let mut ch_rng = Rng::new(mix64(seed, 0xC4E0_3000));
    let mut by_slice: Vec<Vec<(u64, u64, f64)>> = vec![Vec::new(); nslice];
    let (mut pe, mut depth) = (0.0, 0.0);
    for _ in 0..events {
        let d = sample_depth_mm(rng.next_f64(), c.mu_mm, st.length_mm);
        let k = depth_slice(d, st.length_mm, nslice);
        let lce = st.slices[k].0;
        let ns = rng.next_poisson(cx.energy_mev * c.ly * lce * c.pde);
        let np = if c.cherenkov_mean_at_lce1 > 0.0 {
            let scale = (1.0 + CHERENKOV_REL_SD * ch_rng.next_normal(0.0, 1.0)).max(0.0);
            ch_rng.next_poisson(c.cherenkov_mean_at_lce1 * lce * scale)
        } else {
            0
        };
        pe += (ns + np) as f64;
        depth += d;
        by_slice[k].push((ns, np, flight_ns(d)));
    }
    let use_custom = c.cherenkov_mean_at_lce1 > 0.0 || c.sample_stride > 1;
    let mut out = vec![Vec::new(); cx.thr.len()];
    for (k, evs) in by_slice.iter().enumerate().filter(|(_, e)| !e.is_empty()) {
        let ns: Vec<u64> = evs.iter().map(|e| e.0).collect();
        let h = &st.slices[k].1;
        let slice_seed = mix64(seed, k as u64 + 1);
        let r = if use_custom {
            let np: Vec<u64> = evs.iter().map(|e| e.1).collect();
            let tr = LocalTransit::from_hist(h)?;
            custom_scan(c, cx, &ns, &np, &tr, noise, slice_seed)?.0
        } else {
            let tr = if h.is_empty() {
                instant.clone()
            } else {
                OpticalTransit::from_hist(h)?
            };
            library_scan(c, cx, &ns, &tr, noise, slice_seed)?.0
        };
        for (&(_, _, off), ts) in evs.iter().zip(&r) {
            for (o, t) in out.iter_mut().zip(ts) {
                if let Some(t) = t {
                    o.push(t + off);
                }
            }
        }
    }
    Ok(Stamps {
        t: out,
        mean_pe: pe / events as f64,
        mean_depth_mm: depth / events as f64,
    })
}

fn ctr_sd(t: &[f64]) -> Option<f64> {
    spread(t).map(|v| v.ctr_fwhm_ps)
}

/// Gaussian fit to the coincidence time-difference histogram (matches TM.14 / TM.15).
fn ctr_gauss_fit(t: &[f64]) -> Option<f64> {
    let sd = ctr_sd(t)? / FWHM_PER_SIGMA;
    if !sd.is_finite() || sd <= 0.0 {
        return None;
    }
    let mut rng = Rng::new(0x9A55);
    let w = sd / 10.0;
    let mut h = vec![0.0_f64; 50];
    for (i, a) in t.iter().enumerate() {
        for _ in 0..8 {
            let j = (rng.next_f64() * t.len() as f64) as usize;
            let k = ((a - t[j]).abs() * 1e3 / w) as usize;
            if i != j && k < h.len() {
                h[k] += 1.0;
            }
        }
    }
    let cost = |s: f64| {
        let g = |k: usize| (-0.5 * ((k as f64 + 0.5) * w / s).powi(2)).exp();
        let (mut hg, mut gg, mut hh) = (0.0, 0.0, 0.0);
        for (k, y) in h.iter().enumerate() {
            let gk = g(k);
            hg += y * gk;
            gg += gk * gk;
            hh += y * y;
        }
        if gg <= 0.0 {
            f64::INFINITY
        } else {
            hh - hg * hg / gg
        }
    };
    let (mut lo, mut hi) = (0.3 * sd, 1.5 * sd);
    for _ in 0..60 {
        let (a, b) = (lo + 0.382 * (hi - lo), lo + 0.618 * (hi - lo));
        if cost(a) < cost(b) {
            hi = b;
        } else {
            lo = a;
        }
    }
    Some(FWHM_PER_SIGMA * 0.5 * (lo + hi))
}

type Metric = fn(&[f64]) -> Option<f64>;

fn evaluate(c: &Cfg, st: &State, events: usize, seed: u64, cx: &Ctx) -> Result<Value, String> {
    let sel = stamps(c, st, events, mix64(seed, 0x5E1E_C7ED), cx)?;
    let ev = stamps(c, st, events, seed, cx)?;
    let read_as = |m: Metric, label: &str| -> Result<(f64, f64), String> {
        let ctr = |s: &Stamps, k: usize| m(&s.t[k]).filter(|_| 2 * s.t[k].len() > events);
        let best_k = (0..cx.thr.len())
            .filter_map(|k| ctr(&sel, k).map(|v| (k, v)))
            .min_by(|a, b| a.1.total_cmp(&b.1))
            .ok_or_else(|| format!("no selectable threshold for {label}"))?
            .0;
        let val = ctr(&ev, best_k)
            .ok_or_else(|| format!("no evaluable CTR at threshold index {best_k} for {label}"))?;
        Ok((val, cx.thr[best_k]))
    };
    let (sd_ctr, sd_thr) = read_as(ctr_sd, "ctr_sd")?;
    let (fit_ctr, fit_thr) = read_as(ctr_gauss_fit, "ctr_gauss_fit")?;
    Ok(json!({
        "ctr_ps": sd_ctr,
        "thr_spe": sd_thr,
        "fit_ctr_ps": fit_ctr,
        "fit_thr_spe": fit_thr,
        "mean_pe": ev.mean_pe,
    }))
}

fn uses_fit(name: &str) -> bool {
    matches!(
        name,
        "davis_polished_plus_sourced_ct"
            | "davis_polished_plus_window_ct_diag"
            | "davis_polished_plus_window_ct_diag_t0.10"
            | "davis_polished_plus_window_ct_diag_t0.40"
    )
}

fn apply_ks1_chain(p: &Point, c: &mut Cfg) {
    if p.set == "KS.1" {
        c.sensor_rise_ns = 0.4;
        c.bandwidth_mhz = 1500.0;
        c.noise = 1.07 / 40.0;
        c.sample_stride = 5;
    }
}

fn apply_cherenkov(p: &Point, c: &mut Cfg) {
    if p.set == "KS.4" {
        return;
    }
    let bare_gain = if matches!(p.id.as_str(), "P8" | "P10" | "P11") {
        1.1
    } else {
        1.0
    };
    c.cherenkov_mean_at_lce1 = CHERENKOV_PHOTONS * CHERENKOV_PDE * bare_gain;
}

fn apply_lyso_two_rise(p: &Point, c: &mut Cfg) {
    if p.id == "P9" {
        c.rise = vec![(0.008, 0.83), (0.304, 0.17)];
    }
}

fn ct_sourced_only(p: &Point) -> f64 {
    if p.set == "KS.4" {
        CT_NUV_MT_15V5
    } else {
        0.0
    }
}

fn ct_diag_low_vov(p: &Point) -> f64 {
    match (p.set, p.id.as_str()) {
        ("KS.4", _) => CT_NUV_MT_15V5,
        ("KS.1", "P1") => 0.06,
        ("KS.1", "P7" | "P8" | "P9" | "P10" | "P11") => 0.23,
        ("KS.6", "E3" | "E20") => 0.23,
        _ => 0.0,
    }
}

fn davis_full_table(p: &Point, surface: &str) -> String {
    format!("target/tm17/{}_{surface}_full.json", p.geom_tag)
}

fn davis_window_table(p: &Point, thickness_mm: f64) -> String {
    let t = format!("{thickness_mm:.2}");
    match p.set {
        "KS.1" => match p.id.as_str() {
            "P1" => format!("target/tm17/KS1G3_PolishedTeflon_win_a3_t{t}_n1.41.json"),
            "P2" => format!("target/tm17/KS1G3_PolishedTeflon_win_a3_t{t}_n1.57.json"),
            "P3" | "P4" => format!("target/tm17/KS1G3_PolishedTeflon_win_a3_t{t}_n1.54.json"),
            "P5" => format!("target/tm17/KS1G3_PolishedTeflon_win_a3_t{t}_n1.53.json"),
            "P6" => format!("target/tm17/KS1G3_PolishedTeflon_win_a4_t{t}_n1.52.json"),
            "P7" => format!("target/tm17/KS1G3_PolishedTeflon_win_a4_t{t}_n1.42.json"),
            _ => davis_full_table(p, "PolishedTeflon"),
        },
        "KS.4" => format!(
            "target/tm17/{}_PolishedTeflon_win_{}_t{t}_n1.52.json",
            p.geom_tag, p.dev_tag
        ),
        _ => format!(
            "target/tm17/{}_PolishedTeflon_win_a{}_t{t}_n1.52.json",
            p.geom_tag, p.dev_tag
        ),
    }
}

fn apply_candidate(name: &str, p: &Point) -> Result<(Cfg, String), String> {
    let mut c = p.cfg.clone();
    let table = match name {
        "davis_polished_teflon_only" => davis_full_table(p, "PolishedTeflon"),
        "davis_rough_teflon_only" => davis_full_table(p, "RoughTeflon"),
        "davis_polished_plus_sourced_ct" => {
            apply_lyso_two_rise(p, &mut c);
            apply_cherenkov(p, &mut c);
            apply_ks1_chain(p, &mut c);
            c.crosstalk_p = ct_sourced_only(p);
            if p.id == "P7" {
                "target/tm17/KS1G3_PolishedTeflon_resin_n1.42_full.json".to_string()
            } else {
                davis_full_table(p, "PolishedTeflon")
            }
        }
        "davis_polished_plus_window_ct_diag" => {
            apply_lyso_two_rise(p, &mut c);
            apply_cherenkov(p, &mut c);
            apply_ks1_chain(p, &mut c);
            c.crosstalk_p = ct_diag_low_vov(p);
            davis_window_table(p, 0.20)
        }
        "davis_polished_plus_window_ct_diag_t0.10" => {
            apply_lyso_two_rise(p, &mut c);
            apply_cherenkov(p, &mut c);
            apply_ks1_chain(p, &mut c);
            c.crosstalk_p = ct_diag_low_vov(p);
            davis_window_table(p, 0.10)
        }
        "davis_polished_plus_window_ct_diag_t0.40" => {
            apply_lyso_two_rise(p, &mut c);
            apply_cherenkov(p, &mut c);
            apply_ks1_chain(p, &mut c);
            c.crosstalk_p = ct_diag_low_vov(p);
            davis_window_table(p, 0.40)
        }
        other => return Err(format!("unknown TM.17 candidate: '{other}'")),
    };
    Ok((c, table))
}

fn all_run_names() -> Vec<&'static str> {
    let mut names = Vec::with_capacity(CANDIDATES.len() + SENSITIVITY_RUNS.len());
    names.extend_from_slice(&CANDIDATES);
    names.extend_from_slice(&SENSITIVITY_RUNS);
    names
}

fn run_candidates(pts: &[Point], cr: &Value, names: &[&str]) -> Result<Value, String> {
    let thr = f64_list(&cr["base"]["thresholds_spe"])?;
    let cx = load_context("", thr)?;
    let events = f64_field(&cr["base"], "events")? as usize;
    let tm8 = read_json("validation/tm8/criteria_tm8.json")?;
    let locked_thr = f64_list(&tm8["estimator"]["threshold_scan_spe"])?;
    let locked_cx = load_context("", locked_thr)?;
    std::fs::create_dir_all("target/tm17/cache")
        .map_err(|e| format!("failed to create target/tm17/cache: {e}"))?;

    let mut out = Map::new();
    for p in pts {
        let cache_path = format!("target/tm17/cache/{}.json", p.id);
        let mut runs = if Path::new(&cache_path).is_file() {
            let kept = read_json(&cache_path)?;
            if kept.get("criteria") == Some(cr) {
                kept["runs"].clone()
            } else {
                json!(null)
            }
        } else {
            json!(null)
        };

        let mut changed = false;
        if runs.is_null() {
            let st = load_state(&p.table, p.length_mm)?;
            let locked_eval = evaluate(&p.cfg, &st, p.locked_events, p.seed, &locked_cx)?;
            let got = f64_field(&locked_eval, "ctr_ps")?;
            if (got - p.recorded_ps).abs() >= 1e-6 {
                return Err(format!(
                    "{}: locked base centre not reproduced: {got} vs {}",
                    p.id, p.recorded_ps
                ));
            }
            let base = evaluate(&p.cfg, &st, events, p.seed, &cx)?;
            println!("{} base {}", p.id, base);
            runs = json!({"base": base, "recorded_ps": p.recorded_ps});
            changed = true;
        }

        for &name in names {
            if !runs[name].is_null() {
                continue;
            }
            let (cfg, table) = apply_candidate(name, p)?;
            if !Path::new(&table).is_file() {
                return Err(format!(
                    "missing TM.17 optical table '{table}' for {}/{name}; run tm17_lce first",
                    p.id
                ));
            }
            let st = load_state(&table, p.length_mm)?;
            runs[name] = evaluate(&cfg, &st, events, p.seed, &cx)?;
            println!("{} {name} {}", p.id, runs[name]);
            changed = true;
        }

        if changed {
            write_json(&cache_path, &json!({"criteria": cr, "runs": runs}))?;
        }
        out.insert(p.id.clone(), runs);
    }
    Ok(Value::Object(out))
}

fn median(v: &[f64]) -> Result<f64, String> {
    if v.is_empty() {
        return Err("cannot compute median of empty slice".to_string());
    }
    if v.iter().any(|x| !x.is_finite()) {
        return Err("non-finite value in median".to_string());
    }
    let mut sorted = v.to_vec();
    sorted.sort_by(f64::total_cmp);
    Ok(0.5 * (sorted[(sorted.len() - 1) / 2] + sorted[sorted.len() / 2]))
}

fn max_abs(v: &[f64]) -> Result<f64, String> {
    if v.is_empty() {
        return Err("cannot compute max_abs of empty slice".to_string());
    }
    if v.iter().any(|x| !x.is_finite()) {
        return Err("non-finite value in max_abs".to_string());
    }
    Ok(v.iter().fold(0.0_f64, |a, x| a.max(x.abs())))
}

fn med_abs(v: &[f64]) -> Result<f64, String> {
    let abs_vals: Vec<f64> = v.iter().copied().map(f64::abs).collect();
    median(&abs_vals)
}

fn load_measured(files: &[&str]) -> Result<Map<String, Value>, String> {
    let mut out = Map::new();
    for path in files {
        let doc = read_json(path)?;
        let pts = doc
            .get("points")
            .and_then(Value::as_array)
            .ok_or_else(|| format!("missing points in '{path}'"))?;
        for p in pts {
            let id = str_field(p, "id")?.to_string();
            let val = f64_field(p, "measured_ps")?;
            out.insert(id, json!(val));
        }
    }
    Ok(out)
}

fn is_long(id: &str) -> bool {
    id == "P11" || id == "S3" || id.ends_with("20")
}

fn column(runs: &Value, name: &str) -> Result<Vec<(String, f64)>, String> {
    let key = if uses_fit(name) {
        "fit_ctr_ps"
    } else {
        "ctr_ps"
    };
    let map = runs
        .as_object()
        .ok_or_else(|| "runs must be a JSON object".to_string())?;
    let mut col = Vec::with_capacity(map.len());
    for (id, r) in map {
        let entry = r
            .get(name)
            .ok_or_else(|| format!("missing run '{name}' for point '{id}'"))?;
        col.push((id.clone(), f64_field(entry, key)?));
    }
    Ok(col)
}

fn score(
    runs: &Value,
    name: &str,
    meas: &Map<String, Value>,
    pairs: &[(&str, &str)],
) -> Result<Value, String> {
    let col = column(runs, name)?;
    let base = column(runs, "base")?;
    let mut dev = Vec::with_capacity(col.len());
    for (id, val) in &col {
        let m = meas
            .get(id)
            .and_then(Value::as_f64)
            .filter(|x| x.is_finite() && *x > 0.0)
            .ok_or_else(|| format!("missing positive measured value for '{id}'"))?;
        dev.push((id.clone(), val / m - 1.0));
    }

    let short_dev: Vec<f64> = dev.iter().filter(|d| !is_long(&d.0)).map(|d| d.1).collect();
    let long_dev: Vec<f64> = dev.iter().filter(|d| is_long(&d.0)).map(|d| d.1).collect();
    let all_dev: Vec<f64> = dev.iter().map(|d| d.1).collect();

    let change_vals = |want_long: bool| -> Result<f64, String> {
        let v: Vec<f64> = col
            .iter()
            .zip(&base)
            .filter(|(c, _)| is_long(&c.0) == want_long)
            .map(|(c, b)| c.1 / b.1 - 1.0)
            .collect();
        median(&v)
    };

    let factor_of = |id: &str| -> Result<f64, String> {
        dev.iter()
            .find(|x| x.0 == id)
            .map(|x| 1.0 + x.1)
            .ok_or_else(|| format!("missing point '{id}' for length ratio"))
    };

    let mut ratio_map = Map::new();
    let mut ratio_vals = Vec::with_capacity(pairs.len());
    for &(long_id, short_id) in pairs {
        let r_dev = factor_of(long_id)? / factor_of(short_id)? - 1.0;
        ratio_map.insert(format!("{long_id}/{short_id}"), json!(r_dev));
        ratio_vals.push(r_dev);
    }

    let rel_dev_map: Map<String, Value> = dev.iter().map(|(k, v)| (k.clone(), json!(v))).collect();

    Ok(json!({
        "rel_dev": rel_dev_map,
        "median_abs": med_abs(&all_dev)?,
        "max_abs": max_abs(&all_dev)?,
        "short_median": median(&short_dev)?,
        "short_median_abs": med_abs(&short_dev)?,
        "short_max_abs": max_abs(&short_dev)?,
        "long_median": median(&long_dev)?,
        "long_max_abs": max_abs(&long_dev)?,
        "short_change": change_vals(false)?,
        "long_change": change_vals(true)?,
        "length_ratio_dev": ratio_map,
        "length_ratio_median_abs": med_abs(&ratio_vals)?,
        "length_ratio_max_abs": max_abs(&ratio_vals)?,
        "length_ratio_within_15pct": ratio_vals.iter().filter(|x| x.abs() <= 0.15).count(),
    }))
}

fn selection_rules(s: &Value, base: &Value) -> Result<Value, String> {
    let s1 = f64_field(s, "short_median_abs")? <= 0.10 && f64_field(s, "short_max_abs")? <= 0.20;
    let s2 = f64_field(s, "long_max_abs")? <= 0.10;
    let s3 = f64_field(s, "length_ratio_max_abs")? <= 0.15;
    let s4 = f64_field(s, "median_abs")? < f64_field(base, "median_abs")?;
    Ok(json!({"S1": s1, "S2": s2, "S3": s3, "S4": s4}))
}

fn audit_rules(s: &Value, base: &Value) -> Result<Value, String> {
    let a1 = f64_field(s, "median_abs")? < f64_field(base, "median_abs")?;
    let a2 = f64_field(s, "max_abs")? <= f64_field(base, "max_abs")?;
    let w_cur = f64_field(s, "length_ratio_within_15pct")?;
    let w_base = f64_field(base, "length_ratio_within_15pct")?;
    let m_cur = f64_field(s, "length_ratio_median_abs")?;
    let m_base = f64_field(base, "length_ratio_median_abs")?;
    let a3 = w_cur >= w_base && m_cur < m_base;
    Ok(json!({"A1": a1, "A2": a2, "A3": a3}))
}

fn all_true(v: &Value) -> Result<bool, String> {
    let obj = v
        .as_object()
        .ok_or_else(|| "rules must be a JSON object".to_string())?;
    Ok(!obj.is_empty() && obj.values().all(|x| *x == json!(true)))
}

fn size_note(change: f64) -> &'static str {
    if change < 0.0 {
        "TERS_YON"
    } else if change < 0.05 {
        "KUCUK"
    } else {
        "YETERLI_BUYUKLUK"
    }
}

fn qualifies_for_proposal(sourced: bool, sel_passed: bool, aud_passed: bool) -> bool {
    sourced && sel_passed && aud_passed
}

fn run_checks() -> Result<Value, String> {
    let pts = load_points("", false)?;
    let p7 = pts
        .iter()
        .find(|p| p.id == "P7")
        .ok_or_else(|| "missing P7 point".to_string())?;
    let p11 = pts
        .iter()
        .find(|p| p.id == "P11")
        .ok_or_else(|| "missing P11 point".to_string())?;
    let cx = load_context("", vec![0.5, 1.0, 2.0])?;
    let st7 = load_state(&p7.table, p7.length_mm)?;
    let tr_lib = OpticalTransit::from_hist(&st7.slices[0].1)?;
    let tr_loc = LocalTransit::from_hist(&st7.slices[0].1)?;
    let n = [4000u64; 64];
    let zeros = [0u64; 64];
    let instant = OpticalTransit::instant();
    let (_, spe1) = library_scan(&p7.cfg, &cx, &[1], &instant, 0.0, 1)?;
    let noise_mv = p7.cfg.noise * spe1;
    let (a, spe_a) = library_scan(&p7.cfg, &cx, &n, &tr_lib, noise_mv, 42)?;
    let (b, spe_b) = custom_scan(&p7.cfg, &cx, &n, &zeros, &tr_loc, noise_mv, 42)?;
    let mut max_diff_ns = 0.0_f64;
    for (ea, eb) in a.iter().zip(&b) {
        for (ta, tb) in ea.iter().zip(eb) {
            if let (Some(x), Some(y)) = (ta, tb) {
                max_diff_ns = max_diff_ns.max((x - y).abs());
            }
        }
    }
    let st11 = load_state(&p11.table, p11.length_mm)?;
    let s11 = stamps(&p11.cfg, &st11, 24_000, 5, &cx)?;
    let depth_ratio = s11.mean_depth_mm / mean_depth_mm(p11.cfg.mu_mm, p11.length_mm);
    let spe_rel_diff = (spe_a - spe_b).abs() / spe_a;
    let custom_ok = max_diff_ns < 1e-12 && (spe_a - spe_b).abs() < 1e-12;
    let depth_ok = (depth_ratio - 1.0).abs() <= 0.01;
    let checks = json!({
        "custom_matches_library_spe_rel_diff": spe_rel_diff,
        "custom_matches_library_max_stamp_diff_ns": max_diff_ns,
        "custom_matches_library_ok": custom_ok,
        "p11_depth_ratio": depth_ratio,
        "p11_depth_ok": depth_ok,
        "all_ok": custom_ok && depth_ok,
    });
    let out = json!({"task": "TM.17", "checks": checks});
    write_json(CHECKS, &out)?;
    if !(custom_ok && depth_ok) {
        return Err(format!(
            "equivalence check failed: max_diff_ns={max_diff_ns}, spe_rel_diff={spe_rel_diff}, \
             depth_ratio={depth_ratio}"
        ));
    }
    println!(
        "checks PASS: max_stamp_diff={max_diff_ns:.2e} ns, spe_rel_diff={spe_rel_diff:.2e}, \
         p11_depth_ratio={depth_ratio:.4}"
    );
    Ok(out["checks"].clone())
}

fn run_select() -> Result<Value, String> {
    let cr = read_json(CRITERIA)?;
    let pts = load_points("", false)?;
    let names = all_run_names();
    let runs = run_candidates(&pts, &cr, &names)?;
    let meas = load_measured(&[
        "validation/ks1/comparison_ks1.json",
        "validation/ks4/comparison_ks4.json",
    ])?;
    let pairs = [("P11", "P10"), ("S3", "S2")];
    let base = score(&runs, "base", &meas, &pairs)?;

    let mut cands = Map::new();
    let mut passed = Vec::new();
    for name in CANDIDATES {
        let mut s = score(&runs, name, &meas, &pairs)?;
        let sourced = cr["candidates"][name]["sourced"].clone();
        let rules = selection_rules(&s, &base)?;
        let ok = all_true(&rules)?;
        let short_change = f64_field(&s, "short_change")?;
        s["sourced"] = sourced;
        s["rules"] = rules;
        s["size"] = json!(size_note(short_change));
        s["passed"] = json!(ok);
        println!(
            "select {name}: short {:+.3} ({:+.3}) long {:+.3} ({:+.3}) {} {}",
            f64_field(&s, "short_median")?,
            short_change,
            f64_field(&s, "long_median")?,
            f64_field(&s, "long_change")?,
            s["rules"],
            s["size"]
        );
        if ok {
            passed.push(name);
        }
        cands.insert(name.to_string(), s);
    }

    let mut sens = Map::new();
    for (tag, run_name) in [
        ("t0.10", "davis_polished_plus_window_ct_diag_t0.10"),
        ("t0.20", "davis_polished_plus_window_ct_diag"),
        ("t0.40", "davis_polished_plus_window_ct_diag_t0.40"),
    ] {
        let mut s = score(&runs, run_name, &meas, &pairs)?;
        let rules = selection_rules(&s, &base)?;
        s["passed"] = json!(all_true(&rules)?);
        s["rules"] = rules;
        s["sourced"] = json!(false);
        sens.insert(tag.to_string(), s);
    }

    let doc = json!({
        "task": "TM.17",
        "stage": "TM.17a",
        "status": "POST-HOC secim: yalniz KS.1 ve KS.4; KS.6 olcumu okunmadi",
        "criteria": cr,
        "base": base,
        "candidates": cands,
        "passed": passed,
        "window_thickness_sensitivity": sens,
        "runs": runs,
    });
    write_json(SELECTION, &doc)?;
    Ok(doc)
}

fn run_audit(checks_opt: Option<Value>) -> Result<Value, String> {
    let cr = read_json(CRITERIA)?;
    let sel = read_json(SELECTION)?;
    if sel.get("criteria") != Some(&cr) {
        return Err("selection_tm17.json was produced with different criteria".to_string());
    }
    let audit_ids = cr["split"]["audit"]
        .as_array()
        .ok_or_else(|| "missing split.audit in criteria_tm17.json".to_string())?;
    let mut pts = load_points("", true)?;
    pts.retain(|p| audit_ids.contains(&json!(p.id)));
    if pts.len() != audit_ids.len() {
        return Err(format!(
            "audit point count mismatch: got {}, expected {}",
            pts.len(),
            audit_ids.len()
        ));
    }

    let names = all_run_names();
    let runs = run_candidates(&pts, &cr, &names)?;
    let meas = load_measured(&["validation/ks6/comparison_ks6.json"])?;
    let pairs = [
        ("A20", "A3"),
        ("B20", "B3"),
        ("C20", "C3"),
        ("D20", "D3"),
        ("E20", "E3"),
    ];
    let base = score(&runs, "base", &meas, &pairs)?;

    let mut cands = Map::new();
    let mut proposal = Vec::new();
    for name in CANDIDATES {
        let mut s = score(&runs, name, &meas, &pairs)?;
        let rules = audit_rules(&s, &base)?;
        let aud_ok = all_true(&rules)?;
        s["rules"] = rules;
        s["passed"] = json!(aud_ok);
        let picked = &sel["candidates"][name];
        let sel_ok = picked["passed"] == json!(true);
        let sourced = picked["sourced"] == json!(true);
        if qualifies_for_proposal(sourced, sel_ok, aud_ok) {
            proposal.push(name);
        }
        println!(
            "audit  {name}: short {:+.3} ({:+.3}) long {:+.3} ({:+.3}) {} sel={sel_ok} src={sourced}",
            f64_field(&s, "short_median")?,
            f64_field(&s, "short_change")?,
            f64_field(&s, "long_median")?,
            f64_field(&s, "long_change")?,
            s["rules"]
        );
        cands.insert(name.to_string(), s);
    }

    let mut audit_sens = Map::new();
    for (tag, run_name) in [
        ("t0.10", "davis_polished_plus_window_ct_diag_t0.10"),
        ("t0.20", "davis_polished_plus_window_ct_diag"),
        ("t0.40", "davis_polished_plus_window_ct_diag_t0.40"),
    ] {
        let mut s = score(&runs, run_name, &meas, &pairs)?;
        let rules = audit_rules(&s, &base)?;
        s["passed"] = json!(all_true(&rules)?);
        s["rules"] = rules;
        s["sourced"] = json!(false);
        audit_sens.insert(tag.to_string(), s);
    }

    let verdict = if proposal.is_empty() {
        "BULUNAMADI".to_string()
    } else {
        proposal.join(", ")
    };
    println!("verdict: {verdict}");

    let checks = match checks_opt {
        Some(v) => v,
        None if Path::new(CHECKS).is_file() => read_json(CHECKS)?["checks"].clone(),
        None => json!(null),
    };

    let out = json!({
        "task": "TM.17",
        "stage": "TM.17a",
        "post_hoc": true,
        "status": "POST-HOC tani, dogrulama degildir; KS.1, KS.4 ve KS.6 FAIL kalir, kutuphane kaynaklari degismedi",
        "ks6_weakness": cr["split"]["ks6_weakness"],
        "cumulative_candidate_count": cr["cumulative_candidate_count"],
        "verdict": verdict,
        "proposal": proposal,
        "checks": checks,
        "selection": {
            "base": sel["base"],
            "candidates": sel["candidates"],
            "passed": sel["passed"],
        },
        "audit": {
            "base": base,
            "candidates": cands,
        },
        "window_thickness_sensitivity": {
            "thicknesses_mm": [0.10, 0.20, 0.40],
            "note": "VARSAYIM pencere kalinligi duyarlilik bandi (yalniz TANI, sourced=false)",
            "selection": sel["window_thickness_sensitivity"],
            "audit": audit_sens,
        },
        "runs_ks1_ks4": sel["runs"],
        "runs_ks6": runs,
    });
    write_json(RESULTS, &out)?;
    println!("wrote {RESULTS}");
    Ok(out)
}

fn run() -> Result<(), String> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let cmd = args.first().map_or("all", String::as_str);
    if args.len() > 1 {
        return Err(format!("unexpected extra arguments: {:?}", &args[1..]));
    }
    match cmd {
        "check" => {
            run_checks()?;
            Ok(())
        }
        "select" => {
            run_select()?;
            Ok(())
        }
        "audit" => {
            run_audit(None)?;
            Ok(())
        }
        "all" => {
            let checks = run_checks()?;
            run_select()?;
            run_audit(Some(checks))?;
            Ok(())
        }
        other => Err(format!(
            "unknown tm17_ctr command '{other}'; expected one of: all, check, select, audit"
        )),
    }
}

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("tm17_ctr error: {e}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn root() -> String {
        format!("{}/../../", env!("CARGO_MANIFEST_DIR"))
    }

    #[test]
    fn prompt_ct_prob_to_lambda_valid_zero_and_invalid_rejected() -> Result<(), String> {
        assert_eq!(prompt_ct_prob_to_lambda(0.0)?, 0.0);
        for p in [0.06, 0.23, CT_NUV_MT_15V5, 0.50] {
            let lam = prompt_ct_prob_to_lambda(p)?;
            let want = -(1.0 - p).ln();
            assert!((lam - want).abs() < 1e-12, "p={p}: {lam} vs {want}");
        }
        for bad in [-1.0, -1e-9, 1.0, 1.2, 0.70] {
            assert!(prompt_ct_prob_to_lambda(bad).is_err(), "p_ct={bad}");
        }
        for bad in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
            assert!(prompt_ct_prob_to_lambda(bad).is_err(), "p_ct={bad}");
        }
        Ok(())
    }

    #[test]
    fn candidate_list_and_limits_match_criteria_tm17_and_tm15() -> Result<(), String> {
        let cr17 = read_json(&format!("{}{CRITERIA}", root()))?;
        let cr15 = read_json(&format!("{}validation/tm15/criteria_tm15.json", root()))?;
        let map = cr17["candidates"]
            .as_object()
            .ok_or_else(|| "missing candidates object".to_string())?;
        assert_eq!(map.len(), CANDIDATES.len());
        let expected_sourced = [true, true, true, false];
        for (idx, (&name, &want_src)) in CANDIDATES.iter().zip(&expected_sourced).enumerate() {
            let entry = &map[name];
            assert_eq!(entry["order"].as_u64(), Some((idx + 1) as u64), "{name}");
            assert_eq!(entry["sourced"].as_bool(), Some(want_src), "{name}");
        }
        assert_eq!(
            cr17["base"]["thresholds_spe"],
            cr15["base"]["thresholds_spe"]
        );
        assert_eq!(cr17["base"]["events"], cr15["base"]["events"]);
        assert_eq!(cr17["split"]["selection"], cr15["split"]["selection"]);
        assert_eq!(cr17["split"]["audit"], cr15["split"]["audit"]);
        assert_eq!(cr17["refute"]["selection"], cr15["refute"]["selection"]);
        assert_eq!(cr17["refute"]["audit"], cr15["refute"]["audit"]);
        Ok(())
    }

    #[test]
    fn selection_and_audit_gates_enforce_exact_boundaries() -> Result<(), String> {
        let base_sel = json!({"median_abs": 0.14});
        let pass_sel = json!({
            "short_median_abs": 0.10,
            "short_max_abs": 0.20,
            "long_max_abs": 0.10,
            "length_ratio_max_abs": 0.15,
            "median_abs": 0.139,
        });
        let r = selection_rules(&pass_sel, &base_sel)?;
        assert!(all_true(&r)?);

        for (field, bad_val, expected_fail_key) in [
            ("short_median_abs", 0.1001, "S1"),
            ("short_max_abs", 0.2001, "S1"),
            ("long_max_abs", 0.1001, "S2"),
            ("length_ratio_max_abs", 0.1501, "S3"),
            ("median_abs", 0.14, "S4"),
        ] {
            let mut mutated = pass_sel.clone();
            mutated[field] = json!(bad_val);
            let rules = selection_rules(&mutated, &base_sel)?;
            assert_eq!(rules[expected_fail_key], json!(false), "{field}");
            assert!(!all_true(&rules)?, "{field}");
        }

        let base_aud = json!({
            "median_abs": 0.064,
            "max_abs": 0.153,
            "length_ratio_within_15pct": 1,
            "length_ratio_median_abs": 0.193,
        });
        let pass_aud = json!({
            "median_abs": 0.063,
            "max_abs": 0.153,
            "length_ratio_within_15pct": 1,
            "length_ratio_median_abs": 0.192,
        });
        let ar = audit_rules(&pass_aud, &base_aud)?;
        assert!(all_true(&ar)?);

        for (field, bad_val, expected_fail_key) in [
            ("median_abs", 0.064, "A1"),
            ("max_abs", 0.154, "A2"),
            ("length_ratio_within_15pct", 0.0, "A3"),
            ("length_ratio_median_abs", 0.193, "A3"),
        ] {
            let mut mutated = pass_aud.clone();
            mutated[field] = json!(bad_val);
            let rules = audit_rules(&mutated, &base_aud)?;
            assert_eq!(rules[expected_fail_key], json!(false), "{field}");
            assert!(!all_true(&rules)?, "{field}");
        }

        assert!(qualifies_for_proposal(true, true, true));
        assert!(!qualifies_for_proposal(false, true, true));
        assert!(!qualifies_for_proposal(true, false, true));
        assert!(!qualifies_for_proposal(true, true, false));
        Ok(())
    }

    #[test]
    fn scoring_computes_exact_deviations_ratios_and_size_labels() -> Result<(), String> {
        let runs = json!({
            "P10": {
                "base": {"ctr_ps": 50.0, "fit_ctr_ps": 50.0},
                "davis_polished_teflon_only": {"ctr_ps": 55.0, "fit_ctr_ps": 55.0},
            },
            "P11": {
                "base": {"ctr_ps": 110.0, "fit_ctr_ps": 110.0},
                "davis_polished_teflon_only": {"ctr_ps": 100.0, "fit_ctr_ps": 100.0},
            },
            "S2": {
                "base": {"ctr_ps": 60.0, "fit_ctr_ps": 60.0},
                "davis_polished_teflon_only": {"ctr_ps": 66.0, "fit_ctr_ps": 66.0},
            },
            "S3": {
                "base": {"ctr_ps": 110.0, "fit_ctr_ps": 110.0},
                "davis_polished_teflon_only": {"ctr_ps": 105.0, "fit_ctr_ps": 105.0},
            },
        });
        let mut meas = Map::new();
        meas.insert("P10".to_string(), json!(60.0));
        meas.insert("P11".to_string(), json!(100.0));
        meas.insert("S2".to_string(), json!(66.0));
        meas.insert("S3".to_string(), json!(100.0));

        let sc = score(
            &runs,
            "davis_polished_teflon_only",
            &meas,
            &[("P11", "P10"), ("S3", "S2")],
        )?;
        assert!((f64_field(&sc["rel_dev"], "S2")? - 0.0).abs() < 1e-12);
        assert!((f64_field(&sc["rel_dev"], "P11")? - 0.0).abs() < 1e-12);
        assert!((f64_field(&sc["rel_dev"], "S3")? - 0.05).abs() < 1e-12);
        // P11/P10 factor = 1.0 / (55/60) - 1 = 60/55 - 1 = 1/11.
        let p11_p10 = f64_field(&sc["length_ratio_dev"], "P11/P10")?;
        assert!((p11_p10 - (1.0 / 11.0)).abs() < 1e-12);
        assert_eq!(sc["length_ratio_within_15pct"], json!(2));
        assert!((f64_field(&sc, "short_change")? - 0.10).abs() < 1e-12);
        assert_eq!(size_note(-0.01), "TERS_YON");
        assert_eq!(size_note(0.02), "KUCUK");
        assert_eq!(size_note(0.05), "YETERLI_BUYUKLUK");
        Ok(())
    }

    #[test]
    fn custom_scan_matches_library_scan_when_extensions_disabled() -> Result<(), String> {
        let pts = load_points(&root(), false)?;
        let p = pts
            .iter()
            .find(|x| x.id == "P7")
            .ok_or_else(|| "missing P7".to_string())?;
        let cx = load_context(&root(), vec![0.5, 1.0, 2.0])?;
        let hist: Hist = (0..20)
            .map(|i| (0.005 + i as f64 * 0.01, (20 - i) as f64))
            .collect();
        let tr_lib = OpticalTransit::from_hist(&hist)?;
        let tr_loc = LocalTransit::from_hist(&hist)?;
        let n = [800u64; 24];
        let zeros = [0u64; 24];
        let (a, spe_a) = library_scan(&p.cfg, &cx, &n, &tr_lib, 0.5, 17)?;
        let (b, spe_b) = custom_scan(&p.cfg, &cx, &n, &zeros, &tr_loc, 0.5, 17)?;
        assert!((spe_a - spe_b).abs() < 1e-12, "{spe_a} vs {spe_b}");
        for (ea, eb) in a.iter().zip(&b) {
            for (ta, tb) in ea.iter().zip(eb) {
                match (ta, tb) {
                    (Some(x), Some(y)) => assert!((x - y).abs() < 1e-12, "{x} vs {y}"),
                    (None, None) => {}
                    _ => return Err(format!("crossing mismatch: {ta:?} vs {tb:?}")),
                }
            }
        }
        Ok(())
    }

    #[test]
    fn strided_crossing_recovers_exact_linear_ramp() -> Result<(), String> {
        let v: Vec<f64> = (0..100).map(|i| 2.0 * (i as f64 * 0.01)).collect();
        for phase in 0..5 {
            let t = crossing_strided(&v, 0.50, 0.01, 5, phase)
                .ok_or_else(|| format!("phase {phase} did not cross"))?;
            assert!((t - 0.25).abs() < 1e-12, "phase {phase}: {t}");
        }
        Ok(())
    }

    #[test]
    fn candidate_table_paths_match_tm17_lce_naming() -> Result<(), String> {
        let mut pts = load_points(&root(), false)?;
        pts.extend(load_points(&root(), true)?);
        assert_eq!(pts.len(), 24);
        for p in &pts {
            for name in all_run_names() {
                let (cfg, table) = apply_candidate(name, p)?;
                assert!(table.starts_with("target/tm17/"), "{}: {table}", p.id);
                assert!(table.ends_with(".json"), "{}: {table}", p.id);
                let lam = prompt_ct_prob_to_lambda(cfg.crosstalk_p)?;
                assert!((0.0..=0.9).contains(&lam), "{}/{name}: {lam}", p.id);
            }
        }
        Ok(())
    }
}
