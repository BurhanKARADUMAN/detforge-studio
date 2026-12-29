//! `POST /api/chain/v1`: one flow from the detector to the board.
//!
//! crystal + SiPM + coupling → LOD-0 study (`df-orchestrator`: noise, timing) → single-cell pulse
//! through the preamplifier (`df-spice-chain`, behavioral mode) → parasitics of the input net of a
//! `detforge.pcb/v2` document (`df-pcb`) → pulse, rise time, noise and timing with the board.
//!
//! The board acts between the SiPM and the ideal virtual ground of the preamplifier. The cell
//! current feeds the capacitance `C` of the input node and reaches the amplifier through the
//! trace `R` and `L`:
//!
//! `L C y'' + R C y' + y = x`  (`x`: pulse without a board, `y`: pulse with it)
//!
//! `C` is the SiPM terminal capacitance plus the sensor-side half of the net capacitance (the
//! `Pi` model of `df-pcb`; the amplifier-side half sits on the virtual ground). Without a board, or
//! with `L = R = 0`, `y = x` exactly and the numbers are those of the engines above.
//!
//! The timing engine has no RLC input. With a board it runs again with the sensor rise constant
//! that gives the same 10-90 % single-cell rise time; ringing and amplitude change are not in it.
//!
//! The timing block always carries [`BlindTestWarning`]: the field is not optional and the
//! request has no switch for it (unknown fields are rejected).

use crate::pcb_doc_api::DocApiResult;
use df_core::{DfError, ErrorKind};
use df_orchestrator::{HardwareSummary, Orchestrator, RunOptions, StudyData, StudyReport};
use df_pcb::{analyze_waveform_metrics, extract_parasitics, ParasiticConfig, PcbDoc};
use df_schema::{ComponentCategory, FidelityLevel, ProjectFile};
use df_spice_chain::{run_spice_chain, ChainConfig};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::path::Path;

pub const CHAIN_SCHEMA: &str = "detforge.chain/v1";

const ENGINE_PREAMP: &str = "df-spice-chain";
const ENGINE_TIMING: &str = "df-engine-lod0 (6_timing)";
const ENGINE_ELECTRONICS: &str = "df-engine-lod0 (4_electronics)";
const ENGINE_SENSOR: &str = "df-engine-lod0 (3_sensor)";
const ENGINE_PCB: &str = "df-pcb (extract_parasitics)";
const ENGINE_BOARD: &str = "df-server (chain_api RLC)";

/// Elementary charge \[C\] (exact SI value).
const E_CHARGE_C: f64 = 1.602_176_634e-19;
/// Steps per sample interval when the board response is evaluated.
const SUBSTEPS: usize = 16;

type ApiError = (u16, Vec<DfError>);

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ChainRequest {
    pub crystal: CrystalSel,
    pub sensor: SensorSel,
    pub coupling: CouplingSel,
    pub preamp: PreampSel,
    #[serde(default)]
    pub source: SourceSel,
    /// Optional board; without it the result is that of the existing engines.
    #[serde(default)]
    pub pcb: Option<PcbSel>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CrystalSel {
    pub component_id: String,
    /// Box crystal; the sensor reads the x-y face.
    pub size_mm: [f64; 3],
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SensorSel {
    pub component_id: String,
    pub bias_v: f64,
    pub temperature_k: f64,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CouplingSel {
    /// Fraction of the scintillation photons that reaches the sensor face.
    pub optical_collection_eff: f64,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PreampSel {
    pub rf_ohm: f64,
    pub bw_mhz: f64,
    pub vcc_v: f64,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct SourceSel {
    pub energy_kev: f64,
    pub events: usize,
    pub seed: u64,
}

impl Default for SourceSel {
    fn default() -> Self {
        Self {
            energy_kev: 511.0,
            events: 5000,
            seed: 2026,
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PcbSel {
    /// `detforge.pcb/v2` document.
    pub doc: Value,
    /// Net between the SiPM and the preamplifier input.
    pub input_net: String,
}

/// Text in both interface languages.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Text {
    pub tr: String,
    pub en: String,
}

fn text(tr: impl Into<String>, en: impl Into<String>) -> Text {
    Text {
        tr: tr.into(),
        en: en.into(),
    }
}

/// One result: value, unit, where it comes from and which engine produced it.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Quantity<T> {
    pub value: T,
    pub unit: &'static str,
    pub source: Text,
    pub engine: &'static str,
}

fn quantity<T>(value: T, unit: &'static str, engine: &'static str, source: Text) -> Quantity<T> {
    Quantity {
        value,
        unit,
        source,
        engine,
    }
}

/// Lumped parasitics between the SiPM and the preamplifier input.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct InputParasitics {
    pub r_ohm: f64,
    pub l_nh: f64,
    pub c_net_pf: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct BoardBlock {
    pub board_name: String,
    pub input_net: String,
    pub trace_length: Quantity<f64>,
    pub inductance: Quantity<f64>,
    pub capacitance: Quantity<f64>,
    pub resistance: Quantity<f64>,
    pub sensor_capacitance: Quantity<f64>,
    /// `R/2 sqrt(C/L)`; `null` without inductance.
    pub damping_ratio: Quantity<Option<f64>>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct BlindTest {
    pub id: &'static str,
    pub status: &'static str,
    /// Range of `(prediction - measurement) / measurement` for the 2x2x3 mm crystals \[%\].
    pub deviation_2x2x3_pct: [f64; 2],
    pub n_points_2x2x3: usize,
    pub source: &'static str,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct BlindTestWarning {
    pub code: &'static str,
    pub severity: &'static str,
    pub can_be_disabled: bool,
    /// `mostly_optimistic`: the predicted CTR was smaller (better) than the measured one in most
    /// points of the blind tests, not in all.
    pub small_crystal_bias: &'static str,
    pub message: Text,
    pub blind_tests: [BlindTest; 4],
}

/// Recorded outcome of the four blind tests of the timing model.
pub fn blind_test_warning() -> BlindTestWarning {
    BlindTestWarning {
        code: "TIMING_BLIND_TESTS_FAILED",
        severity: "fail",
        can_be_disabled: false,
        small_crystal_bias: "mostly_optimistic",
        message: text(
            "Zamanlama modeli dört kör sınamada da KALDI (KS.1: FAIL, KS.4: FAIL, KS.6: FAIL, KS.9: FAIL). \
             İlk üçünde küçük kristalde (2x2x3 mm) iyimserdi: CTR'yi ölçülenden düşük öngördü (KS.1'de \
             %12-24, KS.4'te %20-30, KS.6'da %2-16). KS.9'da hata iki yönlüydü: küçük kristalde %8 düşükten \
             %17 yükseğe, 20 mm kristalde %11-28 yüksek. Buradaki değeri ölçeceğiniz CTR saymayın; \
             tasarımları karşılaştırmak için kullanın. Bu uç optik geçiş süresini de katmaz; bunun etkisi \
             ÖLÇÜLMEDİ.",
            "The timing model FAILED all four blind tests (KS.1: FAIL, KS.4: FAIL, KS.6: FAIL, KS.9: FAIL). \
             In the first three it was optimistic for small crystals (2x2x3 mm): it predicted a lower CTR \
             than measured (by 12-24 % in KS.1, 20-30 % in KS.4, 2-16 % in KS.6). In KS.9 the error went \
             both ways: from 8 % too low to 17 % too high for small crystals, and 11-28 % too high for \
             20 mm crystals. Do not take the value shown here as the CTR you will measure; use it to \
             compare designs. This endpoint also leaves out the optical transit time; that effect is NOT \
             MEASURED.",
        ),
        blind_tests: [
            BlindTest {
                id: "KS.1",
                status: "FAIL",
                deviation_2x2x3_pct: [-24.4, -12.0],
                n_points_2x2x3: 10,
                source: "validation/MEASURED_R3.md, KS.3; DOI 10.1088/1361-6560/ab63b4",
            },
            BlindTest {
                id: "KS.4",
                status: "FAIL",
                deviation_2x2x3_pct: [-30.1, -20.0],
                n_points_2x2x3: 2,
                source: "validation/MEASURED_R3.md, KS.5 (commit 316da9e); DOI 10.1109/trpms.2024.3518479",
            },
            BlindTest {
                id: "KS.6",
                status: "FAIL",
                deviation_2x2x3_pct: [-15.9, -1.6],
                n_points_2x2x3: 5,
                source: "validation/MEASURED_R3.md, KS.7; DOI 10.1088/1361-6560/ace8ee",
            },
            BlindTest {
                id: "KS.9",
                status: "FAIL",
                deviation_2x2x3_pct: [-8.3, 17.1],
                n_points_2x2x3: 4,
                source: "validation/ks9/KS9_RAPOR.md; arXiv:2506.11655",
            },
        ],
    }
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct TimingBlock {
    /// Coincidence time resolution of two identical detectors, leading edge / constant fraction,
    /// computed by `df-engine-lod0::timing::spread` as `√2 · 2.3548 · s` (Gaussian-scaled sample
    /// standard deviation after iterative 5σ clipping, not histogram half-maximum).
    pub ctr_leading_edge_fwhm: Quantity<Option<f64>>,
    pub ctr_cfd_fwhm: Quantity<Option<f64>>,
    /// Distribution-free (leave-one-out jackknife) MC statistical 1-sigma uncertainty of
    /// `ctr_*_fwhm` on the 5σ-clipped timestamps, accounting for sample kurtosis / non-Gaussian
    /// tails; excludes systematic model error.
    pub ctr_leading_edge_stat_sigma: Quantity<Option<f64>>,
    pub ctr_cfd_stat_sigma: Quantity<Option<f64>>,
    pub leading_edge_threshold: Quantity<Option<f64>>,
    pub warning: BlindTestWarning,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ResultBlock {
    pub single_cell_t: Quantity<Vec<f64>>,
    pub single_cell_v: Quantity<Vec<f64>>,
    pub single_cell_charge: Quantity<f64>,
    pub single_cell_peak: Quantity<f64>,
    pub rise_time_10_90: Quantity<f64>,
    /// Shift of the 50 % point of the rising edge caused by the board.
    pub board_delay: Quantity<f64>,
    pub noise_rms: Quantity<f64>,
    pub timing: TimingBlock,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ChainResponse {
    pub schema: &'static str,
    pub result: ResultBlock,
    /// Same chain without the board, for comparison; `null` when no board was given.
    pub without_board: Option<ResultBlock>,
    pub board: Option<BoardBlock>,
    pub notes: Vec<Text>,
}

fn err(code: u16, msg: impl Into<String>) -> ApiError {
    (
        code,
        vec![DfError::new(ErrorKind::from_http_status(code), msg)],
    )
}

fn invalid(field: &str, tr: impl std::fmt::Display, en: impl std::fmt::Display) -> ApiError {
    (
        422,
        vec![DfError::invalid(field, format!("EN: {en} TR: {tr}"))],
    )
}

/// Response of `L C y'' + R C y' + y = x` to `x` given at the times `t_ns` (linear in between),
/// starting at rest. Exact for that input, so any step is stable. Units: ns, Ohm, nH, pF.
fn rlc_response(t_ns: &[f64], x: &[f64], r_ohm: f64, l_nh: f64, c_pf: f64) -> Vec<f64> {
    let lc = l_nh * c_pf * 1e-3;
    let rc = r_ohm * c_pf * 1e-3;
    if lc <= 0.0 && rc <= 0.0 {
        return x.to_vec();
    }
    let Some(&x0) = x.first() else {
        return Vec::new();
    };
    let (mut y, mut dy) = (x0, 0.0);
    let mut out = Vec::with_capacity(x.len());
    out.push(y);
    for i in 1..x.len() {
        let h = t_ns[i] - t_ns[i - 1];
        if h <= 0.0 {
            out.push(y);
            continue;
        }
        let slope = (x[i] - x[i - 1]) / h;
        // particular solution x(t) - slope RC; the rest decays freely
        let e = y - (x[i - 1] - slope * rc);
        let particular = x[i] - slope * rc;
        if lc <= 0.0 {
            y = particular + e * (-h / rc).exp();
            out.push(y);
            continue;
        }
        let de = dy - slope;
        let w2 = 1.0 / lc;
        let a = 0.5 * rc / lc;
        let disc = a * a - w2;
        let q = disc.abs().sqrt();
        let (e1, de1) = if disc < 0.0 || q * h < 1e-7 {
            // sin(qh)/q -> h for a vanishing q: critical damping needs no branch of its own
            let (s, c) = if q * h < 1e-7 {
                (h, 1.0)
            } else {
                ((q * h).sin() / q, (q * h).cos())
            };
            let d = (-a * h).exp();
            (
                d * (e * c + (de + a * e) * s),
                d * (de * c - (w2 * e + a * de) * s),
            )
        } else {
            let slow = -w2 / (a + q);
            let fast = -(a + q);
            let k_slow = (de - fast * e) / (slow - fast);
            let k_fast = e - k_slow;
            let (ds, df) = (k_slow * (slow * h).exp(), k_fast * (fast * h).exp());
            (ds + df, slow * ds + fast * df)
        };
        y = particular + e1;
        dy = slope + de1;
        out.push(y);
    }
    out
}

/// Inserts `SUBSTEPS - 1` linearly interpolated points into every interval.
fn refine(t: &[f64], x: &[f64]) -> (Vec<f64>, Vec<f64>) {
    let mut ft = Vec::with_capacity(t.len() * SUBSTEPS);
    let mut fx = Vec::with_capacity(t.len() * SUBSTEPS);
    for i in 1..t.len() {
        for k in 0..SUBSTEPS {
            let f = k as f64 / SUBSTEPS as f64;
            ft.push(t[i - 1] + f * (t[i] - t[i - 1]));
            fx.push(x[i - 1] + f * (x[i] - x[i - 1]));
        }
    }
    ft.extend(t.last());
    fx.extend(x.last());
    (ft, fx)
}

/// Single-cell pulse of the preamplifier model.
#[derive(Debug, Clone, PartialEq)]
struct Pulse {
    t_ns: Vec<f64>,
    v_mv: Vec<f64>,
    peak_mv: f64,
    rise_ns: f64,
    t50_ns: f64,
}

fn shape(t: &[f64], v: &[f64]) -> (f64, f64, f64) {
    let m = analyze_waveform_metrics(t, v, 0.0, None, 0.0);
    (
        m.peak_mv,
        m.rise_time_10_90_ns,
        m.t_cfd_50_ns.unwrap_or(0.0),
    )
}

fn preamp_pulse(root: &Path, cfg: &ChainConfig) -> Result<Pulse, ApiError> {
    let rep = run_spice_chain(root, cfg).map_err(|e| err(400, e))?;
    let (_, rise_ns, t50_ns) = shape(&rep.t_ns, &rep.v_amp1_mv);
    Ok(Pulse {
        peak_mv: rep.ch1.peak_mv,
        t_ns: rep.t_ns,
        v_mv: rep.v_amp1_mv,
        rise_ns,
        t50_ns,
    })
}

/// The pulse after the input parasitics; the unchanged input when they are zero.
fn with_board(p: &Pulse, par: &InputParasitics, sensor_c_pf: f64) -> Result<Pulse, ApiError> {
    if !par.r_ohm.is_finite()
        || !par.l_nh.is_finite()
        || !par.c_net_pf.is_finite()
        || !sensor_c_pf.is_finite()
        || par.r_ohm < 0.0
        || par.l_nh < 0.0
        || par.c_net_pf < 0.0
        || sensor_c_pf < 0.0
    {
        return Err(invalid(
            "pcb.doc",
            "kart parazitleri ve algılayıcı sığası sonlu ve negatif olmamalıdır.",
            "board parasitics and sensor capacitance must be finite and non-negative.",
        ));
    }
    if p.t_ns.len() != p.v_mv.len()
        || !p.peak_mv.is_finite()
        || !p.rise_ns.is_finite()
        || !p.t50_ns.is_finite()
        || !p.t_ns.iter().all(|v| v.is_finite())
        || !p.v_mv.iter().all(|v| v.is_finite())
    {
        return Err(invalid(
            "pcb.doc",
            "giriş darbe dalga biçimi sonlu olmayan değerler içeriyor.",
            "the input pulse waveform contains non-finite values.",
        ));
    }
    if par.r_ohm == 0.0 && par.l_nh == 0.0 {
        return Ok(p.clone());
    }
    let (ft, fx) = refine(&p.t_ns, &p.v_mv);
    let c = sensor_c_pf + 0.5 * par.c_net_pf;
    let fy = rlc_response(&ft, &fx, par.r_ohm, par.l_nh, c);
    if !fy.iter().all(|v| v.is_finite()) {
        return Err(invalid(
            "pcb.doc",
            "kart RLC yanıtı sonlu olmayan bir dalga biçimi üretti.",
            "the board RLC response produced a non-finite waveform.",
        ));
    }
    let (peak_in, _, _) = shape(&ft, &fx);
    let (peak_out, rise_ns, t50_ns) = shape(&ft, &fy);
    if !peak_in.is_finite() || !peak_out.is_finite() || !rise_ns.is_finite() || !t50_ns.is_finite()
    {
        return Err(invalid(
            "pcb.doc",
            "kart RLC yanıtı sonlu olmayan darbe ölçütleri üretti.",
            "the board RLC response produced non-finite pulse metrics.",
        ));
    }
    let peak_mv = if peak_in > 0.0 {
        let scaled = p.peak_mv * (peak_out / peak_in);
        if !scaled.is_finite() {
            return Err(invalid(
                "pcb.doc",
                "kartlı darbe tepe değeri sonlu değil.",
                "the pulse peak with the board is not finite.",
            ));
        }
        scaled
    } else if peak_out == 0.0 {
        0.0
    } else {
        return Err(invalid(
            "pcb.doc",
            "sıfır genlikli giriş dalgasından tanımsız tepe oranı oluştu.",
            "a zero-amplitude input waveform produced an undefined peak ratio.",
        ));
    };
    Ok(Pulse {
        t_ns: p.t_ns.clone(),
        v_mv: fy.iter().step_by(SUBSTEPS).copied().collect(),
        // the engine takes its peak on the full grid, the waveform is a subset of it
        peak_mv,
        rise_ns,
        t50_ns,
    })
}

fn equivalent_tau_rise_with(
    initial_tau_ns: f64,
    target_ns: f64,
    mut rise: impl FnMut(f64) -> Result<f64, ApiError>,
) -> Result<f64, ApiError> {
    if !initial_tau_ns.is_finite() || initial_tau_ns <= 0.0 {
        return Err(invalid(
            "sensor.tau_rise_ns",
            "algılayıcı yükselme sabiti sonlu ve pozitif olmalıdır.",
            "sensor rise time constant must be finite and positive.",
        ));
    }
    if !target_ns.is_finite() || target_ns <= 0.0 {
        return Err(invalid(
            "pcb.doc",
            "hedef 10-90 yükselme süresi sonlu ve pozitif olmalıdır.",
            "target 10-90 rise time must be finite and positive.",
        ));
    }
    let mut eval_rise = |tau: f64| -> Result<f64, ApiError> {
        let r = rise(tau)?;
        if !r.is_finite() || r < 0.0 {
            return Err(invalid(
                "pcb.doc",
                "eşdeğer yükselme süresi hesaplanamadı (sonlu olmayan darbe ölçütü).",
                "could not compute equivalent rise time (non-finite pulse metric).",
            ));
        }
        Ok(r)
    };
    let mut lo = initial_tau_ns;
    let base_rise = eval_rise(lo)?;
    if target_ns < base_rise {
        return Err(invalid(
            "pcb.doc",
            "hedef 10-90 yükselme süresi kartsız değerden kısa; eşdeğer sabit kurulamaz.",
            "target 10-90 rise time is shorter than the bare value; no equivalent tau.",
        ));
    }
    if target_ns == base_rise {
        return Ok(lo);
    }
    let mut hi = lo;
    let mut rise_hi = base_rise;
    while rise_hi < target_ns {
        lo = hi;
        hi *= 2.0;
        if !hi.is_finite() || hi > 1e3 {
            return Err(invalid(
                "pcb.doc",
                "giriş netinin parazitleri darbeyi modelin penceresinden uzun yapıyor.",
                "the parasitics of the input net stretch the pulse beyond the model window.",
            ));
        }
        rise_hi = eval_rise(hi)?;
    }
    for _ in 0..40 {
        let mid = 0.5 * (lo + hi);
        if eval_rise(mid)? < target_ns {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    Ok(hi)
}

/// Sensor rise constant with which the preamplifier model gives the rise time `target_ns`.
fn equivalent_tau_rise(root: &Path, cfg: &ChainConfig, target_ns: f64) -> Result<f64, ApiError> {
    equivalent_tau_rise_with(cfg.tau_rise_ns, target_ns, |tau| {
        let c = ChainConfig {
            tau_rise_ns: tau,
            ..cfg.clone()
        };
        Ok(preamp_pulse(root, &c)?.rise_ns)
    })
}

/// LOD-0 project of the request, the same input `/api/run` takes.
fn project(req: &ChainRequest) -> Result<ProjectFile, ApiError> {
    let [x, y, z] = req.crystal.size_mm.map(|v| v.to_string());
    serde_json::from_value(json!({
        "schema_version": "detforge.studio.project/v1",
        "name": "chain/v1",
        "parameters": {},
        "geometry": [{
            "id": "crystal",
            "role": "scintillator",
            "component_ref": req.crystal.component_id,
            "shape": { "kind": "box", "x_mm": x, "y_mm": y, "z_mm": z },
            "position_mm": [0.0, 0.0, 0.0],
            "rotation_deg": [0.0, 0.0, 0.0]
        }],
        "source": {
            "particle": "gamma",
            "energy_kev": req.source.energy_kev.to_string(),
            "events": req.source.events,
            "seed": req.source.seed
        },
        "scintillator_component_id": req.crystal.component_id,
        "sensor": {
            "component_id": req.sensor.component_id,
            "bias_v": req.sensor.bias_v.to_string(),
            "optical_collection_eff": req.coupling.optical_collection_eff
        },
        "electronics": {
            "circuit_component_id": "circuit.tia_fast_ideal",
            "feedback_r_ohm": req.preamp.rf_ohm.to_string(),
            "bandwidth_mhz": req.preamp.bw_mhz.to_string(),
            "temperature_k": req.sensor.temperature_k.to_string(),
            "rail_v": req.preamp.vcc_v
        },
        "study": { "fidelity": "lod0" }
    }))
    .map_err(|e| err(400, format!("chain project: {e}")))
}

fn run_study(
    root: &Path,
    catalog: &df_catalog::Catalog,
    project: &ProjectFile,
) -> Result<(StudyReport, StudyData), ApiError> {
    Orchestrator::new(root.join("cache"), HardwareSummary::default())
        .run_detailed(
            project,
            catalog,
            &RunOptions {
                lod_override: Some(FidelityLevel::Lod0),
                spice_preference: Some("behavioral".to_string()),
            },
            &mut (),
        )
        .map_err(|e| err(400, e))
}

/// Replicates the iterative 5σ clipping of `df_engine_lod0::timing::spread` so statistical
/// uncertainty is evaluated on the exact clipped timestamp set behind `ctr_fwhm_ps`.
fn clipped_timestamps(ts: &[f64]) -> Option<Vec<f64>> {
    if ts.len() < 10 || !ts.iter().all(|v| v.is_finite()) {
        return None;
    }
    let mut sel: Vec<f64> = ts.to_vec();
    for _ in 0..10 {
        let n = sel.len() as f64;
        let mean = sel.iter().sum::<f64>() / n;
        let sd = (sel.iter().map(|t| (t - mean).powi(2)).sum::<f64>() / (n - 1.0)).sqrt();
        let next: Vec<f64> = ts
            .iter()
            .copied()
            .filter(|t| (t - mean).abs() <= 5.0 * sd)
            .collect();
        if next.len() == sel.len() || next.len() < 10 {
            break;
        }
        sel = next;
    }
    Some(sel)
}

/// Distribution-free (leave-one-out jackknife) 1σ MC statistical uncertainty \[ps\] of
/// `CTR = √2 · 2.3548 · s` computed by `df_engine_lod0::timing::spread` from timestamps `ts` \[ns\].
///
/// Unlike the Gaussian-only formula `CTR / sqrt(2(n-1))`, the jackknife includes the sample
/// fourth moment (kurtosis), so it does not underestimate uncertainty on skewed or heavy-tailed
/// arrival-time distributions while matching `CTR / sqrt(2(n-1))` for Gaussian samples.
fn ctr_jackknife_stat_sigma_ps(ts: &[f64]) -> Option<f64> {
    let sel = clipped_timestamps(ts)?;
    let n = sel.len();
    if n < 3 {
        return None;
    }
    let nf = n as f64;
    let mean = sel.iter().sum::<f64>() / nf;
    let ss: f64 = sel.iter().map(|&t| (t - mean).powi(2)).sum();
    if !ss.is_finite() {
        return None;
    }
    if ss == 0.0 {
        return Some(0.0);
    }
    let scale = std::f64::consts::SQRT_2 * 2.3548 * 1e3;
    let factor = nf / (nf - 1.0);
    let denom = (n - 2) as f64;
    let mut leave_out = Vec::with_capacity(n);
    for &t in &sel {
        let d = t - mean;
        let ss_i = (ss - factor * d * d).max(0.0);
        leave_out.push(scale * (ss_i / denom).sqrt());
    }
    let jack_mean = leave_out.iter().sum::<f64>() / nf;
    let jack_ss: f64 = leave_out.iter().map(|&v| (v - jack_mean).powi(2)).sum();
    let se = (((nf - 1.0) / nf) * jack_ss).sqrt();
    se.is_finite().then_some(se)
}

/// Parasitics of `sel.input_net`, its trace length and the board name.
fn board_parasitics(sel: &PcbSel) -> Result<(InputParasitics, f64, String), ApiError> {
    let doc: PcbDoc = serde_json::from_value(sel.doc.clone())
        .map_err(|e| err(400, format!("invalid pcb.doc: {e}")))?;
    let (board, mut placement, mut routed) = doc.to_legacy_pipeline().map_err(|e| (422, e))?;
    // Only this net matters; the coupling scan of the extraction is quadratic in the traces.
    placement
        .nets
        .retain(|n| n.name.eq_ignore_ascii_case(&sel.input_net));
    routed
        .traces
        .retain(|t| t.net.eq_ignore_ascii_case(&sel.input_net));
    routed
        .vias
        .retain(|v| v.net.eq_ignore_ascii_case(&sel.input_net));
    if placement.nets.is_empty() {
        return Err(invalid(
            "pcb.input_net",
            "bu adda, pedi olan bir net kartta yok.",
            "the board has no net of this name with a pad on it.",
        ));
    }
    if routed.traces.is_empty() {
        return Err(invalid(
            "pcb.input_net",
            "net yönlendirilmemiş; iz olmadan parazit hesaplanamaz.",
            "the net is not routed; parasitics need a trace.",
        ));
    }
    let cfg = ParasiticConfig::default();
    let ext = extract_parasitics(&board, &placement, &routed, &cfg).map_err(|e| (422, e))?;
    let net = ext
        .net(&sel.input_net)
        .ok_or_else(|| err(500, "input net missing from the extraction"))?;
    let r_ohm = if cfg.use_ac_resistance_in_spice {
        net.total_r_ac_ohm
    } else {
        net.total_r_dc_ohm
    };
    Ok((
        InputParasitics {
            r_ohm,
            l_nh: net.total_l_nh,
            c_net_pf: net.total_c_pf,
        },
        net.total_length_mm,
        ext.board_name.clone(),
    ))
}

fn result_block(
    pulse: &Pulse,
    base: &Pulse,
    charge_pc: f64,
    study: &StudyReport,
    study_data: &StudyData,
    board: bool,
) -> ResultBlock {
    let pulse_engine = if board { ENGINE_BOARD } else { ENGINE_PREAMP };
    let pulse_source = || {
        if board {
            text(
                "df-spice-chain darbesi, giriş netinin RLC yanıtından geçirildi",
                "df-spice-chain pulse passed through the RLC response of the input net",
            )
        } else {
            text(
                "df-spice-chain davranışsal ön yükselteç, tek hücre yükü",
                "df-spice-chain behavioral preamplifier, charge of one cell",
            )
        }
    };
    let t = study.timing.as_ref();
    let le_spread = t.and_then(|t| t.leading_edge.as_ref());
    let cfd_spread = t.and_then(|t| t.cfd.as_ref());
    let le_ts: Vec<f64> = study_data
        .timing
        .as_ref()
        .map(|ta| ta.events.iter().filter_map(|e| e.t_le_ns).collect())
        .unwrap_or_default();
    let cfd_ts: Vec<f64> = study_data
        .timing
        .as_ref()
        .map(|ta| ta.events.iter().filter_map(|e| e.t_cfd_ns).collect())
        .unwrap_or_default();
    let stat_sigma_qty = |val: Option<f64>, n: usize, ts: &[f64], kind_tr: &str, kind_en: &str| {
        let sigma = val
            .filter(|v| v.is_finite() && n > 2)
            .and_then(|_| ctr_jackknife_stat_sigma_ps(ts));
        quantity(
            sigma,
            "ps",
            ENGINE_TIMING,
            text(
                format!(
                    "{kind_tr} MC istatistiksel belirsizliği (5σ kırpılmış örnek σ'dan \
                     √2·2,3548·σ CTR üzerinde dağılımdan bağımsız jackknife 1σ, n={n} olay; \
                     sistematik model sapması hariç)"
                ),
                format!(
                    "{kind_en} MC statistical uncertainty (distribution-free jackknife 1σ on \
                     CTR = √2·2.3548·σ of 5σ-clipped sample SD, n={n} events; systematic model \
                     bias excluded)"
                ),
            ),
        )
    };
    let timing_source = |tr: &str, en: &str| {
        if board {
            text(
                format!("{tr}; kart, eşdeğer algılayıcı yükselme sabitiyle katıldı"),
                format!("{en}; board included as an equivalent sensor rise constant"),
            )
        } else {
            text(tr, en)
        }
    };
    ResultBlock {
        single_cell_t: quantity(pulse.t_ns.clone(), "ns", ENGINE_PREAMP, pulse_source()),
        single_cell_v: quantity(pulse.v_mv.clone(), "mV", pulse_engine, pulse_source()),
        single_cell_charge: quantity(
            charge_pc,
            "pC",
            ENGINE_SENSOR,
            text(
                "SiPM kazancı (katalog, verilen besleme ve sıcaklıkta) x e",
                "SiPM gain (catalog, at the given bias and temperature) x e",
            ),
        ),
        single_cell_peak: quantity(pulse.peak_mv, "mV", pulse_engine, pulse_source()),
        rise_time_10_90: quantity(pulse.rise_ns, "ns", pulse_engine, pulse_source()),
        board_delay: quantity(
            (pulse.t50_ns - base.t50_ns) * 1e3,
            "ps",
            ENGINE_BOARD,
            text(
                "Yükselen kenarın %50 noktası, kartlı eksi kartsız",
                "50 % point of the rising edge, with board minus without",
            ),
        ),
        noise_rms: quantity(
            study.analysis.baseline_noise_rms_mv,
            "mV",
            ENGINE_ELECTRONICS,
            text(
                "Geri besleme direncinin ısıl gürültüsü; yükselteç gerilim gürültüsü ve kartın \
                 gürültüye katkısı modelde yok (ÖLÇÜLMEDİ)",
                "Thermal noise of the feedback resistor; amplifier voltage noise and the board's \
                 effect on the noise are not modelled (NOT MEASURED)",
            ),
        ),
        timing: TimingBlock {
            ctr_leading_edge_fwhm: quantity(
                le_spread.map(|s| s.ctr_fwhm_ps),
                "ps",
                ENGINE_TIMING,
                timing_source(
                    "Benzetim, sabit eşik (5σ kırpılmış örnek σ'dan √2·2,3548·σ Gauss \
                     ölçeklemesi)",
                    "Simulation, fixed threshold (Gaussian scaling √2·2.3548·σ from 5σ-clipped \
                     sample SD)",
                ),
            ),
            ctr_cfd_fwhm: quantity(
                cfd_spread.map(|s| s.ctr_fwhm_ps),
                "ps",
                ENGINE_TIMING,
                timing_source(
                    "Benzetim, sabit oran (5σ kırpılmış örnek σ'dan √2·2,3548·σ Gauss \
                     ölçeklemesi)",
                    "Simulation, constant fraction (Gaussian scaling √2·2.3548·σ from 5σ-clipped \
                     sample SD)",
                ),
            ),
            ctr_leading_edge_stat_sigma: stat_sigma_qty(
                le_spread.map(|s| s.ctr_fwhm_ps),
                le_spread.map_or(0, |s| s.n),
                &le_ts,
                "Sabit eşik",
                "Leading-edge",
            ),
            ctr_cfd_stat_sigma: stat_sigma_qty(
                cfd_spread.map(|s| s.ctr_fwhm_ps),
                cfd_spread.map_or(0, |s| s.n),
                &cfd_ts,
                "Sabit oran",
                "CFD",
            ),
            leading_edge_threshold: quantity(
                t.map(|t| t.le_threshold_mv),
                "mV",
                ENGINE_TIMING,
                text(
                    "5 sigma gürültü ile 2 tek hücre genliğinin büyüğü",
                    "larger of 5 sigma noise and 2 single-cell amplitudes",
                ),
            ),
            warning: blind_test_warning(),
        },
    }
}

/// Runs the chain. `parasitics` replaces the document extraction (limit tests).
fn evaluate(
    root: &Path,
    req: &ChainRequest,
    parasitics: Option<InputParasitics>,
) -> Result<ChainResponse, ApiError> {
    let catalog = crate::load_catalog_cached(root).map_err(|e| err(400, e))?;
    let crystal = catalog
        .get(&req.crystal.component_id)
        .map_err(|e| err(400, e))?;
    if crystal.manifest.category != ComponentCategory::Scintillator {
        return Err(invalid(
            "crystal.component_id",
            "bu bileşen sintilatör değil.",
            "this component is not a scintillator.",
        ));
    }
    let sensor = catalog
        .get(&req.sensor.component_id)
        .map_err(|e| err(400, e))?;
    if sensor.manifest.category != ComponentCategory::Sipm {
        return Err(invalid(
            "sensor.component_id",
            "bu bileşen SiPM değil.",
            "this component is not a SiPM.",
        ));
    }
    let param = |name: &str| {
        let v = sensor.manifest.parameters.get(name).copied();
        v.filter(|v| *v > 0.0).ok_or_else(|| {
            invalid(
                "sensor.component_id",
                format!("katalogda {name} yok; değer uydurulmaz."),
                format!("the catalog entry has no {name}; no value is invented."),
            )
        })
    };

    let board = match (&req.pcb, parasitics) {
        (_, Some(p)) => Some((p, 0.0, String::new())),
        (Some(sel), None) => Some(board_parasitics(sel)?),
        (None, None) => None,
    };

    let mut proj = project(req)?;
    let (study, study_data) = run_study(root, &catalog, &proj)?;
    let gain = study
        .sensor_operating_point
        .as_ref()
        .map_or(0.0, |o| o.gain);
    let charge_pc = gain * E_CHARGE_C * 1e12;
    if charge_pc.is_nan() || charge_pc <= 0.0 {
        return Err(invalid(
            "sensor.bias_v",
            "besleme kırılma geriliminin üstünde değil; hücre yükü sıfır.",
            "the bias is not above the breakdown voltage; the cell charge is zero.",
        ));
    }
    let cfg = ChainConfig {
        sensor_model: "direct-pwl".to_string(),
        engine: "behavioral".to_string(),
        charge_ch1_pc: charge_pc,
        charge_ch2_pc: charge_pc,
        delta_t_ns: 0.0,
        tau_rise_ns: param("tau_rise_ns")?,
        tau_decay_ns: param("tau_fall_ns")?,
        rf_ohm: req.preamp.rf_ohm,
        bw_mhz: req.preamp.bw_mhz,
        vcc_v: req.preamp.vcc_v,
        noise_rms_mv: study.analysis.baseline_noise_rms_mv,
        run_timewalk: false,
        ..ChainConfig::default()
    };
    let base = preamp_pulse(root, &cfg)?;

    let mut notes = Vec::new();
    if !sensor
        .manifest
        .parameters
        .contains_key("transit_time_spread_ns")
    {
        notes.push(text(
            "Katalogda bu SiPM için tek foton zaman saçılımı (SPTR) yok; zamanlama onu sıfır alır, \
             CTR olduğundan iyi çıkar.",
            "The catalog has no single-photon time resolution (SPTR) for this SiPM; the timing \
             takes it as zero, so the CTR comes out too good.",
        ));
    }

    let Some((par, length_mm, board_name)) = board else {
        return Ok(ChainResponse {
            schema: CHAIN_SCHEMA,
            result: result_block(&base, &base, charge_pc, &study, &study_data, false),
            without_board: None,
            board: None,
            notes,
        });
    };

    let sensor_c_pf = param("terminal_capacitance_pf")?;
    let pulse = with_board(&base, &par, sensor_c_pf)?;
    let board_run = if pulse.rise_ns > base.rise_ns {
        let tau = equivalent_tau_rise(root, &cfg, pulse.rise_ns)?;
        proj.sensor
            .parameter_overrides
            .insert("tau_rise_ns".to_string(), tau.to_string());
        Some(run_study(root, &catalog, &proj)?)
    } else {
        None
    };
    let (board_study, board_data) = match &board_run {
        Some((s, d)) => (s, d),
        None => (&study, &study_data),
    };

    let c_pf = sensor_c_pf + 0.5 * par.c_net_pf;
    let damping = (par.l_nh > 0.0).then(|| 0.5 * par.r_ohm * (c_pf * 1e-3 / par.l_nh).sqrt());
    notes.push(text(
        "Net parazitleri netteki bütün izlerin ve viaların toplamıdır; yan kollar da sayılır, bu \
         yüzden dallanan nette üst sınırdır.",
        "The net parasitics sum every trace and via of the net; stubs count too, so for a \
         branching net they are an upper limit.",
    ));
    if damping.is_some_and(|z| z < 1.0) {
        notes.push(text(
            "Giriş devresi az sönümlü: darbe çınlar. Ön yükselteç modelinin giriş direnci sıfırdır; \
             gerçek yükseltecin giriş direnci ve SiPM'in iç direnci çınlamayı azaltır.",
            "The input circuit is underdamped: the pulse rings. The preamplifier model has zero \
             input resistance; the input resistance of a real amplifier and the internal \
             resistance of the SiPM reduce the ringing.",
        ));
    }
    if pulse.rise_ns < base.rise_ns {
        notes.push(text(
            "Çınlama kenarı dikleştiriyor: kartlı 10-90 yükselme süresi kartsızdan kısa. Bu bir \
             zamanlama kazancı sayılmaz; zamanlama kartsız değerde bırakıldı, kartın etkisi \
             ÖLÇÜLMEDİ.",
            "Ringing makes the edge steeper: the 10-90 rise time with the board is shorter than \
             without it. This is not counted as a timing gain; the timing keeps its value without \
             the board, the effect of the board is NOT MEASURED.",
        ));
    }
    let extracted = || {
        text(
            "PCB belgesi, giriş netinin izleri ve viaları",
            "PCB document, traces and vias of the input net",
        )
    };
    let block = BoardBlock {
        board_name,
        input_net: req
            .pcb
            .as_ref()
            .map_or_else(String::new, |p| p.input_net.clone()),
        trace_length: quantity(length_mm, "mm", ENGINE_PCB, extracted()),
        inductance: quantity(par.l_nh, "nH", ENGINE_PCB, extracted()),
        capacitance: quantity(par.c_net_pf, "pF", ENGINE_PCB, extracted()),
        resistance: quantity(par.r_ohm, "Ohm", ENGINE_PCB, extracted()),
        sensor_capacitance: quantity(
            sensor_c_pf,
            "pF",
            "df-catalog",
            text(
                format!("Katalog: {}", sensor.manifest.datasheet_ref),
                format!("Catalog: {}", sensor.manifest.datasheet_ref),
            ),
        ),
        damping_ratio: quantity(
            damping,
            "1",
            ENGINE_BOARD,
            text("R/2 x kök(C/L)", "R/2 x sqrt(C/L)"),
        ),
    };
    Ok(ChainResponse {
        schema: CHAIN_SCHEMA,
        result: result_block(&pulse, &base, charge_pc, board_study, board_data, true),
        without_board: Some(result_block(
            &base,
            &base,
            charge_pc,
            &study,
            &study_data,
            false,
        )),
        board: Some(block),
        notes,
    })
}

/// `POST /api/chain/v1`.
pub fn handle(root: &Path, body: &str) -> DocApiResult {
    let req: ChainRequest = serde_json::from_str(body)
        .map_err(|e| err(400, format!("invalid /api/chain/v1 JSON: {e}")))?;
    let resp = evaluate(root, &req, None)?;
    serde_json::to_value(resp).map_err(|e| err(500, e.to_string()))
}

#[cfg(test)]
#[path = "chain_api_tests.rs"]
mod tests;
