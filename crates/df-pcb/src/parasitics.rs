//! PCB parasitic extraction, SPICE deck back-annotation, and TIA pulse-shape impact engine.
//!
//! Extracts distributed and lumped resistance (`R_dc`, `R_ac`), inductance (`L`), capacitance (`C`),
//! characteristic impedance (`Z_0`), propagation delay (`t_pd`), IPC-2152/IPC-2221 thermal current
//! capacity (ampacity), via barrel/pad parasitics, and inter-trace mutual coupling (`C_m`, `L_m`)
//! from a validated [`Board`], [`Placement`], and [`RoutedBoard`].
//!
//! Back-annotates extracted parasitics as lumped `π` / `T` / multi-section `π` RLC networks and
//! inter-net coupling capacitors into SPICE schematics/decks (`df-pcb` / `df-spice-bridge`
//! `build_spice_deck`), and evaluates the transient impact on a detector front-end transimpedance
//! amplifier (TIA) pulse via a built-in L-stable 2nd-order TR-BDF2 Modified Nodal Analysis (MNA)
//! circuit solver.
//!
//! All geometric inputs are in millimetres (`mm`), resistances in Ohms (`Ω`), inductances in
//! nanohenries (`nH`), capacitances in picofarads (`pF`), delays/times in nanoseconds (`ns`) or
//! picoseconds (`ps`), and voltages in millivolts (`mV`). No public function panics on malformed,
//! non-finite, or degenerate input.

use crate::board::{
    copper_layer_spans, dielectric_between_copper, sipm_tia_carrier_board,
    standard_4layer_fr4_stackup, Board, CopperRole, LayerSpan, DEFAULT_COPPER_CONDUCTIVITY_S_M,
};
use crate::model::{is_ground, Component, ComponentKind, Pin, Schematic};
use crate::netlist::{parse_netlist, write_netlist};
use crate::placement::{sipm_tia_carrier_placement_template, Placement};
use crate::router::{route_board, RoutedBoard, RouterConfig, TraceSegment, Via};
use df_core::{sha256_str, DfError, C_LIGHT};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::f64::consts::{E, PI, SQRT_2};
use std::fmt::Write as _;

/// Schema version tag for standalone `.dfpar.json` parasitic extraction & TIA impact files.
pub const PCB_PARASITIC_SCHEMA_VERSION: &str = "detforge.studio.pcb-parasitics/v1";

/// Vacuum permeability `μ_0` `[H/m]`.
const MU_0: f64 = 4.0 * PI * 1e-7;

/// Vacuum permittivity `ε_0 = 1 / (μ_0 c_0^2)` `[F/m]`.
const EPS_0: f64 = 1.0 / (MU_0 * C_LIGHT * C_LIGHT);

/// Free-space wave impedance `η_0 = μ_0 c_0` `[Ω]` (`≈ 376.7303 Ω`).
const ETA_0: f64 = MU_0 * C_LIGHT;

/// Linear temperature coefficient of resistivity for annealed copper at 20 °C `[1/K]`.
pub const COPPER_TEMP_COEFF_PER_K: f64 = 0.003_93;

/// Reference temperature for bulk copper conductivity `[°C]`.
pub const COPPER_REF_TEMP_C: f64 = 20.0;

/// Maximum number of cascaded π-sections per net.
pub const MAX_PI_SECTIONS: usize = 8;

/// Maximum transient timesteps allowed in the built-in MNA solver to bound CPU/RAM.
const MAX_MNA_STEPS: usize = 120_000;

fn default_true() -> bool {
    true
}

fn default_temperature_c() -> f64 {
    25.0
}

fn default_eval_frequency_hz() -> f64 {
    150.0e6
}

fn default_via_plating_mm() -> f64 {
    0.025
}

fn default_pad_capacitance_pf() -> f64 {
    0.10
}

fn default_max_coupling_distance_mm() -> f64 {
    3.0
}

fn default_delta_t_ampacity_c() -> f64 {
    10.0
}

fn default_charge_pc() -> f64 {
    10.0
}

fn default_tau_rise_ns() -> f64 {
    1.5
}

fn default_tau_fall_ns() -> f64 {
    40.0
}

fn default_feedback_r_ohm() -> f64 {
    1000.0
}

fn default_bandwidth_mhz() -> f64 {
    150.0
}

fn default_rail_v() -> f64 {
    3.3
}

fn default_open_loop_gain() -> f64 {
    10_000.0
}

fn default_amp_output_r_ohm() -> f64 {
    10.0
}

fn default_load_r_ohm() -> f64 {
    100_000.0
}

fn default_threshold_fraction() -> f64 {
    0.20
}

fn default_input_net() -> String {
    "det_in".to_string()
}

fn default_output_net() -> String {
    "v_out".to_string()
}

fn default_load_side_nets() -> Vec<String> {
    vec!["v_out".to_string(), "v_out_sma".to_string()]
}

// ---------------------------------------------------------------------------
// Configuration & schema types
// ---------------------------------------------------------------------------

/// Lumped RLC network topology used when back-annotating a net into SPICE.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case", deny_unknown_fields)]
pub enum LumpedModelKind {
    /// Single symmetric π-section: `C/2` — `R + L` — `C/2`.
    #[default]
    Pi,
    /// Single symmetric T-section: `R/2 + L/2` — `C` — `R/2 + L/2`.
    Tee,
    /// Cascaded uniform `N`-section π-ladder (`1..=8`) for electrically longer traces.
    MultiSectionPi { sections: usize },
}

impl LumpedModelKind {
    /// Returns the number of cascaded ladder sections (`1` for `Pi`/`Tee`, `sections` for `MultiSectionPi`).
    pub fn section_count(self) -> usize {
        match self {
            Self::Pi | Self::Tee => 1,
            Self::MultiSectionPi { sections } => sections.clamp(1, MAX_PI_SECTIONS),
        }
    }
}

/// Configuration controlling PCB parasitic extraction (`extract_parasitics`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ParasiticConfig {
    /// Ambient / copper operating temperature `[°C]` (default `25.0`, range `[-200, 250]`).
    #[serde(default = "default_temperature_c")]
    pub temperature_c: f64,
    /// Evaluation frequency `[Hz]` for AC skin-effect resistance `R_ac(f)` (default `150 MHz`).
    #[serde(default = "default_eval_frequency_hz")]
    pub eval_frequency_hz: f64,
    /// When `true`, SPICE back-annotation uses `R_ac(eval_frequency_hz)` instead of `R_dc` (default `false`).
    #[serde(default)]
    pub use_ac_resistance_in_spice: bool,
    /// Plated through-hole via copper barrel wall thickness `[mm]` (IPC-6012 Class 2 min `0.025 mm`).
    #[serde(default = "default_via_plating_mm")]
    pub via_plating_thickness_mm: f64,
    /// Nominal pad-to-reference capacitance `[pF]` per component pin on a net (default `0.10 pF`).
    #[serde(default = "default_pad_capacitance_pf")]
    pub pad_capacitance_pf: f64,
    /// Maximum edge-to-edge trace spacing `[mm]` considered for same-layer parallel coupling (default `3.0 mm`).
    #[serde(default = "default_max_coupling_distance_mm")]
    pub max_coupling_distance_mm: f64,
    /// Include broadside overlap capacitance between distinct-net traces on adjacent layers (default `true`).
    #[serde(default = "default_true")]
    pub include_broadside_coupling: bool,
    /// Allowed temperature rise `ΔT` `[°C]` for IPC-2152 / IPC-2221 ampacity calculation (default `10.0 °C`).
    #[serde(default = "default_delta_t_ampacity_c")]
    pub delta_t_ampacity_c: f64,
}

impl Default for ParasiticConfig {
    fn default() -> Self {
        Self {
            temperature_c: default_temperature_c(),
            eval_frequency_hz: default_eval_frequency_hz(),
            use_ac_resistance_in_spice: false,
            via_plating_thickness_mm: default_via_plating_mm(),
            pad_capacitance_pf: default_pad_capacitance_pf(),
            max_coupling_distance_mm: default_max_coupling_distance_mm(),
            include_broadside_coupling: true,
            delta_t_ampacity_c: default_delta_t_ampacity_c(),
        }
    }
}

impl ParasiticConfig {
    /// Validates all configuration parameters and returns structured field issues.
    pub fn issues(&self) -> Vec<DfError> {
        let mut out = Vec::new();
        if !self.temperature_c.is_finite() || !(-200.0..=250.0).contains(&self.temperature_c) {
            out.push(DfError::invalid(
                "config.temperature_c",
                format!("must be in [-200, 250] C (got {})", self.temperature_c),
            ));
        }
        if !self.eval_frequency_hz.is_finite() || self.eval_frequency_hz <= 0.0 {
            out.push(DfError::invalid(
                "config.eval_frequency_hz",
                format!("must be finite and > 0 Hz (got {})", self.eval_frequency_hz),
            ));
        }
        if !self.via_plating_thickness_mm.is_finite()
            || !(0.001..=0.5).contains(&self.via_plating_thickness_mm)
        {
            out.push(DfError::invalid(
                "config.via_plating_thickness_mm",
                format!(
                    "must be in [0.001, 0.5] mm (got {})",
                    self.via_plating_thickness_mm
                ),
            ));
        }
        if !self.pad_capacitance_pf.is_finite() || !(0.0..=100.0).contains(&self.pad_capacitance_pf)
        {
            out.push(DfError::invalid(
                "config.pad_capacitance_pf",
                format!("must be in [0, 100] pF (got {})", self.pad_capacitance_pf),
            ));
        }
        if !self.max_coupling_distance_mm.is_finite() || self.max_coupling_distance_mm < 0.0 {
            out.push(DfError::invalid(
                "config.max_coupling_distance_mm",
                format!(
                    "must be finite and >= 0 mm (got {})",
                    self.max_coupling_distance_mm
                ),
            ));
        }
        if !self.delta_t_ampacity_c.is_finite() || !(1.0..=150.0).contains(&self.delta_t_ampacity_c)
        {
            out.push(DfError::invalid(
                "config.delta_t_ampacity_c",
                format!("must be in [1, 150] C (got {})", self.delta_t_ampacity_c),
            ));
        }
        out
    }
}

/// Transmission-line cross-section model applied to a routed trace segment.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum TraceGeometryKind {
    /// Outer copper layer referenced to a return plane/layer (Hammerstad & Jensen 1980).
    Microstrip,
    /// Inner copper layer bounded by upper and lower reference layers (Cohn / Wadell).
    Stripline,
    /// Single-copper-layer board without return plane (Grover rectangular bar self-inductance).
    Isolated,
}

impl TraceGeometryKind {
    /// Turkish display label for reports.
    pub fn label_tr(self) -> &'static str {
        match self {
            Self::Microstrip => "Mikroşerit",
            Self::Stripline => "Stripline",
            Self::Isolated => "Yalıtılmış (tek katman)",
        }
    }

    /// English display label for reports.
    pub fn label_en(self) -> &'static str {
        match self {
            Self::Microstrip => "Microstrip",
            Self::Stripline => "Stripline",
            Self::Isolated => "Isolated (1-layer)",
        }
    }
}

/// Extracted RLC and transmission-line metrics for one routed trace segment.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TraceParasitic {
    pub net: String,
    pub layer: usize,
    pub layer_name: String,
    pub geometry: TraceGeometryKind,
    pub length_mm: f64,
    pub width_mm: f64,
    pub copper_thickness_mm: f64,
    /// Dielectric height to primary reference layer `[mm]` (`0.0` for isolated single-layer).
    pub ref_height_mm: f64,
    pub effective_epsilon_r: f64,
    pub z0_ohm: f64,
    pub delay_ps: f64,
    pub r_dc_ohm: f64,
    pub r_ac_ohm: f64,
    pub l_nh: f64,
    pub c_pf: f64,
    /// IPC-2152 / IPC-2221 current capacity `[A]` for `config.delta_t_ampacity_c`.
    pub ampacity_a: f64,
}

/// Per-layer transmission-line and thermal metrics for a single trace width on a board stackup,
/// used for live characteristic impedance (`Z_0`) and propagation delay readout during interactive
/// routing.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LayerTraceImpedance {
    pub layer: usize,
    pub layer_name: String,
    pub geometry: TraceGeometryKind,
    pub width_mm: f64,
    pub copper_thickness_mm: f64,
    /// Dielectric height to primary reference layer `[mm]` (`0.0` for isolated single-layer).
    pub ref_height_mm: f64,
    pub effective_epsilon_r: f64,
    pub z0_ohm: f64,
    pub delay_ps_per_mm: f64,
    pub c_pf_per_mm: f64,
    pub l_nh_per_mm: f64,
    pub r_dc_ohm_per_mm: f64,
    /// IPC-2152 / IPC-2221 current capacity `[A]` for `config.delta_t_ampacity_c`.
    pub ampacity_a: f64,
}

/// Extracted barrel and pad parasitics for one plated via.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ViaParasitic {
    pub net: String,
    pub position_mm: [f64; 2],
    pub from_layer: usize,
    pub to_layer: usize,
    pub barrel_length_mm: f64,
    pub drill_mm: f64,
    pub diameter_mm: f64,
    pub r_dc_ohm: f64,
    pub l_nh: f64,
    pub c_pf: f64,
}

/// Kind of geometric coupling between two distinct nets.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum CouplingKind {
    /// Parallel same-layer edge/fringing coupling.
    EdgeParallel,
    /// Overlapping adjacent-layer broadside capacitance.
    Broadside,
}

/// Extracted mutual coupling capacitance and inductance between two distinct non-ground nets.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CouplingParasitic {
    /// Canonical alphabetically first net name.
    pub net_a: String,
    /// Canonical alphabetically second net name.
    pub net_b: String,
    pub kind: CouplingKind,
    pub overlap_length_mm: f64,
    pub min_gap_mm: f64,
    pub mutual_c_pf: f64,
    pub mutual_l_nh: f64,
}

/// Aggregated lumped parasitics for one electrical net on the PCB.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NetParasitic {
    pub name: String,
    pub is_ground: bool,
    pub net_class: String,
    pub pin_count: usize,
    pub segment_count: usize,
    pub via_count: usize,
    pub total_length_mm: f64,
    pub total_r_dc_ohm: f64,
    pub total_r_ac_ohm: f64,
    pub total_l_nh: f64,
    pub trace_c_pf: f64,
    pub via_c_pf: f64,
    pub pad_c_pf: f64,
    pub total_c_pf: f64,
    /// Length-weighted average characteristic impedance `Z_0` `[Ω]`.
    pub effective_z0_ohm: f64,
    pub total_delay_ps: f64,
    /// Minimum segment current capacity `[A]` along this net (`None` if no traces).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min_ampacity_a: Option<f64>,
    /// Aggregated mutual coupling capacitance `[pF]` to other non-ground nets.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub coupling_to_nets_pf: BTreeMap<String, f64>,
}

/// Complete deterministic parasitic extraction output for one routed PCB.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ParasiticExtraction {
    pub board_name: String,
    pub copper_layers: usize,
    pub total_thickness_mm: f64,
    pub config: ParasiticConfig,
    pub copper_resistivity_ohm_m: f64,
    pub skin_depth_um: f64,
    pub traces: Vec<TraceParasitic>,
    pub vias: Vec<ViaParasitic>,
    pub couplings: Vec<CouplingParasitic>,
    pub nets: Vec<NetParasitic>,
}

impl ParasiticExtraction {
    /// Looks up extracted parasitics for a net name (case-insensitive).
    pub fn net(&self, name: &str) -> Option<&NetParasitic> {
        let needle = name.trim();
        self.nets
            .iter()
            .find(|n| n.name.eq_ignore_ascii_case(needle))
    }

    /// Returns total mutual coupling capacitance `[pF]` between two nets (case-insensitive).
    pub fn coupling_pf(&self, net_a: &str, net_b: &str) -> f64 {
        let a = net_a.trim();
        let b = net_b.trim();
        if a.eq_ignore_ascii_case(b) {
            return 0.0;
        }
        self.couplings
            .iter()
            .filter(|c| {
                (c.net_a.eq_ignore_ascii_case(a) && c.net_b.eq_ignore_ascii_case(b))
                    || (c.net_a.eq_ignore_ascii_case(b) && c.net_b.eq_ignore_ascii_case(a))
            })
            .map(|c| c.mutual_c_pf)
            .sum()
    }
}

// ---------------------------------------------------------------------------
// Analytical physics kernels (textbook formulas, unit-tested)
// ---------------------------------------------------------------------------

/// Copper bulk resistivity `ρ(T)` `[Ω·m]` adjusted from 20 °C using `α_Cu = 0.00393 K⁻¹`.
pub fn copper_resistivity_ohm_m(conductivity_20c_s_m: f64, temp_c: f64) -> Result<f64, String> {
    if !conductivity_20c_s_m.is_finite() || conductivity_20c_s_m <= 0.0 {
        return Err(format!(
            "copper conductivity must be finite and > 0 S/m (got {conductivity_20c_s_m})"
        ));
    }
    if !temp_c.is_finite() || !(-200.0..=250.0).contains(&temp_c) {
        return Err(format!(
            "temperature must be finite in [-200, 250] C (got {temp_c})"
        ));
    }
    let factor = (1.0 + COPPER_TEMP_COEFF_PER_K * (temp_c - COPPER_REF_TEMP_C)).max(0.05);
    Ok(factor / conductivity_20c_s_m)
}

/// Electromagnetic skin depth `δ = 1 / sqrt(π f μ_0 σ)` `[m]` in non-magnetic copper.
pub fn skin_depth_m(frequency_hz: f64, conductivity_s_m: f64) -> Result<f64, String> {
    if !frequency_hz.is_finite() || frequency_hz <= 0.0 {
        return Err(format!(
            "frequency must be finite and > 0 Hz (got {frequency_hz})"
        ));
    }
    if !conductivity_s_m.is_finite() || conductivity_s_m <= 0.0 {
        return Err(format!(
            "conductivity must be finite and > 0 S/m (got {conductivity_s_m})"
        ));
    }
    Ok(1.0 / (PI * frequency_hz * MU_0 * conductivity_s_m).sqrt())
}

/// Microstrip per-unit-length parameters returned by [`microstrip_hammerstad_jensen`].
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct TransmissionLineParams {
    pub z0_ohm: f64,
    pub effective_epsilon_r: f64,
    pub c_pf_per_mm: f64,
    pub l_nh_per_mm: f64,
    pub delay_ps_per_mm: f64,
}

fn hammerstad_z01(u: f64) -> f64 {
    let u = u.max(1e-6);
    let f_u = 6.0 + (2.0 * PI - 6.0) * (-(30.666 / u).powf(0.7528)).exp();
    (ETA_0 / (2.0 * PI)) * (f_u / u + (1.0 + (2.0 / u).powi(2)).sqrt()).ln()
}

fn hammerstad_eps_eff(u: f64, er: f64) -> f64 {
    if (er - 1.0).abs() <= 1e-12 {
        return 1.0;
    }
    let u = u.max(1e-6);
    let u4 = u.powi(4);
    let a = 1.0
        + (1.0 / 49.0) * ((u4 + (u / 52.0).powi(2)) / (u4 + 0.432)).ln()
        + (1.0 / 18.7) * (1.0 + (u / 18.1).powi(3)).ln();
    let b = 0.564 * ((er - 0.9) / (er + 3.0)).powf(0.053);
    0.5 * (er + 1.0) + 0.5 * (er - 1.0) * (1.0 + 10.0 / u).powf(-a * b)
}

/// Hammerstad & Jensen (1980) closed-form microstrip impedance, effective permittivity,
/// and quasi-TEM per-unit-length `C'`, `L'`, `t_pd'` with finite copper thickness correction.
///
/// Exact self-consistency identities hold:
/// - `sqrt(L' / C') == Z_0`
/// - `sqrt(L' * C') == sqrt(ε_eff) / c_0 == t_pd'`
pub fn microstrip_hammerstad_jensen(
    width_mm: f64,
    height_mm: f64,
    thickness_mm: f64,
    epsilon_r: f64,
) -> Result<TransmissionLineParams, String> {
    if !width_mm.is_finite() || width_mm <= 0.0 {
        return Err(format!("microstrip width must be > 0 mm (got {width_mm})"));
    }
    if !height_mm.is_finite() || height_mm <= 0.0 {
        return Err(format!(
            "microstrip dielectric height must be > 0 mm (got {height_mm})"
        ));
    }
    if !thickness_mm.is_finite() || thickness_mm < 0.0 {
        return Err(format!(
            "microstrip copper thickness must be >= 0 mm (got {thickness_mm})"
        ));
    }
    if !epsilon_r.is_finite() || !(1.0..=100.0).contains(&epsilon_r) {
        return Err(format!(
            "microstrip epsilon_r must be in [1, 100] (got {epsilon_r})"
        ));
    }

    let u0 = width_mm / height_mm;
    let th = thickness_mm / height_mm;
    let (u1, ur) = if th > 1e-9 {
        let arg = (6.517 * u0).sqrt();
        let coth = 1.0 / arg.tanh().max(1e-12);
        let du1 = (th / PI) * (1.0 + 4.0 * E / (th * coth * coth)).ln();
        let dur = 0.5 * (1.0 + 1.0 / (epsilon_r - 1.0).max(0.0).sqrt().cosh()) * du1;
        (u0 + du1, u0 + dur)
    } else {
        (u0, u0)
    };

    let z01_u1 = hammerstad_z01(u1);
    let z01_ur = hammerstad_z01(ur);
    let eps_base = hammerstad_eps_eff(ur, epsilon_r);
    let eps_eff = if (epsilon_r - 1.0).abs() <= 1e-12 {
        1.0
    } else {
        (eps_base * (z01_u1 / z01_ur).powi(2)).clamp(1.0, epsilon_r)
    };
    let z0 = z01_ur / eps_eff.sqrt();

    let t_pd_s_per_m = eps_eff.sqrt() / C_LIGHT;
    let c_f_per_m = t_pd_s_per_m / z0;
    let l_h_per_m = t_pd_s_per_m * z0;

    Ok(TransmissionLineParams {
        z0_ohm: z0,
        effective_epsilon_r: eps_eff,
        c_pf_per_mm: c_f_per_m * 1e9,
        l_nh_per_mm: l_h_per_m * 1e6,
        delay_ps_per_mm: t_pd_s_per_m * 1e9,
    })
}

/// Cohn / Wadell conformal-mapping stripline impedance and quasi-TEM per-unit-length `C'`, `L'`,
/// `t_pd'` for a trace of width `width_mm` and thickness `thickness_mm` situated at dielectric
/// distances `h1_mm` (above) and `h2_mm` (below) between two reference planes.
///
/// Exact self-consistency identities hold (`sqrt(L'/C') == Z_0`, `sqrt(L'C') == sqrt(ε_r)/c_0`).
pub fn stripline_cohn_wadell(
    width_mm: f64,
    h1_mm: f64,
    h2_mm: f64,
    thickness_mm: f64,
    epsilon_r: f64,
) -> Result<TransmissionLineParams, String> {
    if !width_mm.is_finite() || width_mm <= 0.0 {
        return Err(format!("stripline width must be > 0 mm (got {width_mm})"));
    }
    if !h1_mm.is_finite() || h1_mm <= 0.0 || !h2_mm.is_finite() || h2_mm <= 0.0 {
        return Err(format!(
            "stripline dielectric distances must be > 0 mm (got h1={h1_mm}, h2={h2_mm})"
        ));
    }
    if !thickness_mm.is_finite() || thickness_mm < 0.0 {
        return Err(format!(
            "stripline copper thickness must be >= 0 mm (got {thickness_mm})"
        ));
    }
    if !epsilon_r.is_finite() || !(1.0..=100.0).contains(&epsilon_r) {
        return Err(format!(
            "stripline epsilon_r must be in [1, 100] (got {epsilon_r})"
        ));
    }

    let b = h1_mm + h2_mm + thickness_mm;
    let b_clear = h1_mm + h2_mm;
    let ratio = width_mm / b_clear;

    // Corner fringing capacitance normalized by permittivity `C_f / ε` for a step of thickness `t`
    // in a channel of total height `b_loc` (Cohn 1955; tends smoothly to `(2/π) ln 2` as `t -> 0`).
    let corner_fringe_norm = |t: f64, b_loc: f64| -> f64 {
        let tb = (t / b_loc).clamp(0.0, 0.95);
        if tb <= 1e-9 {
            (2.0 / PI) * 2.0_f64.ln()
        } else {
            let inv = 1.0 / (1.0 - tb);
            (2.0 / PI) * (inv + 1.0).ln() - (tb / PI) * (inv * inv - 1.0).ln()
        }
    };

    let z0_air = if ratio >= 0.35 {
        // Wide-strip parallel-plate + 4-corner conformal fringing capacitance.
        let cf_top = corner_fringe_norm(thickness_mm, 2.0 * h1_mm + thickness_mm);
        let cf_bot = corner_fringe_norm(thickness_mm, 2.0 * h2_mm + thickness_mm);
        let c_norm = width_mm / h1_mm + width_mm / h2_mm + 2.0 * cf_top + 2.0 * cf_bot;
        ETA_0 / c_norm
    } else {
        // Narrow-strip equivalent circular conductor diameter `d_0` (Cohn 1955) with exact
        // conformal image factor `sin(π y / b)` for asymmetric offset `y = h1 + t/2`.
        let d0 = if thickness_mm <= 1e-9 {
            0.5 * width_mm
        } else {
            let tw = thickness_mm / width_mm;
            0.5 * width_mm * (1.0 + (tw / PI) * (1.0 + (4.0 * PI / tw).ln() + 0.51 * PI * tw * tw))
        };
        let y_center = h1_mm + 0.5 * thickness_mm;
        let sin_fac = (PI * y_center / b).sin().max(1e-6);
        let arg = ((4.0 * b / (PI * d0)) * sin_fac).max(1.05);
        (ETA_0 / (2.0 * PI)) * arg.ln()
    };

    let z0 = z0_air / epsilon_r.sqrt();
    let t_pd_s_per_m = epsilon_r.sqrt() / C_LIGHT;
    let c_f_per_m = t_pd_s_per_m / z0;
    let l_h_per_m = t_pd_s_per_m * z0;

    Ok(TransmissionLineParams {
        z0_ohm: z0,
        effective_epsilon_r: epsilon_r,
        c_pf_per_mm: c_f_per_m * 1e9,
        l_nh_per_mm: l_h_per_m * 1e6,
        delay_ps_per_mm: t_pd_s_per_m * 1e9,
    })
}

/// Input geometry for [`via_parasitics`].
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct ViaGeometryInput {
    pub drill_mm: f64,
    pub pad_diameter_mm: f64,
    pub clearance_mm: f64,
    pub barrel_length_mm: f64,
    pub plating_thickness_mm: f64,
    pub epsilon_r: f64,
    pub copper_resistivity_ohm_m: f64,
}

/// Extracted single-via RLC values returned by [`via_parasitics`].
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct ViaRlc {
    pub r_dc_ohm: f64,
    pub l_nh: f64,
    pub c_pf: f64,
}

/// Computes plated through-hole or blind via barrel DC resistance, Goldfarb-Pucel / Johnson-Graham
/// inductance, and coaxial barrel-to-antipad capacitance.
pub fn via_parasitics(input: &ViaGeometryInput) -> Result<ViaRlc, String> {
    if !input.drill_mm.is_finite() || input.drill_mm <= 0.0 {
        return Err(format!("via drill must be > 0 mm (got {})", input.drill_mm));
    }
    if !input.pad_diameter_mm.is_finite() || input.pad_diameter_mm < input.drill_mm {
        return Err(format!(
            "via pad diameter ({}) must be >= drill ({})",
            input.pad_diameter_mm, input.drill_mm
        ));
    }
    if !input.clearance_mm.is_finite() || input.clearance_mm <= 0.0 {
        return Err(format!(
            "via antipad clearance must be > 0 mm (got {})",
            input.clearance_mm
        ));
    }
    if !input.barrel_length_mm.is_finite() || input.barrel_length_mm <= 0.0 {
        return Err(format!(
            "via barrel length must be > 0 mm (got {})",
            input.barrel_length_mm
        ));
    }
    if !input.plating_thickness_mm.is_finite() || input.plating_thickness_mm <= 0.0 {
        return Err(format!(
            "via plating thickness must be > 0 mm (got {})",
            input.plating_thickness_mm
        ));
    }
    if !input.epsilon_r.is_finite() || !(1.0..=100.0).contains(&input.epsilon_r) {
        return Err(format!(
            "via dielectric epsilon_r must be in [1, 100] (got {})",
            input.epsilon_r
        ));
    }
    if !input.copper_resistivity_ohm_m.is_finite() || input.copper_resistivity_ohm_m <= 0.0 {
        return Err(format!(
            "copper resistivity must be > 0 Ohm*m (got {})",
            input.copper_resistivity_ohm_m
        ));
    }

    let d_m = input.drill_mm * 1e-3;
    let h_m = input.barrel_length_mm * 1e-3;
    let t_p = (input.plating_thickness_mm * 1e-3).min(0.49 * d_m);
    let area_m2 = PI * t_p * (d_m - t_p);
    let r_dc_ohm = input.copper_resistivity_ohm_m * h_m / area_m2;

    // Johnson & Graham / Goldfarb-Pucel barrel inductance.
    let l_h = (MU_0 * h_m / (2.0 * PI)) * ((4.0 * h_m / d_m).max(1.0).ln() + 1.0);
    let l_nh = l_h * 1e9;

    // Coaxial barrel-pad to antipad capacitance.
    let d_anti = input.pad_diameter_mm + 2.0 * input.clearance_mm;
    let c_f = 2.0 * PI * EPS_0 * input.epsilon_r * h_m / (d_anti / input.pad_diameter_mm).ln();
    let c_pf = c_f * 1e12;

    Ok(ViaRlc {
        r_dc_ohm,
        l_nh,
        c_pf,
    })
}

/// Conservative IPC-2152 universal / IPC-2221 trace thermal current capacity (ampacity) `[A]`.
///
/// Uses `I = k * ΔT^0.44 * A_mil2^0.725` with `k = 0.048` for external copper layers and
/// `k = 0.024` for internal layers (matches the conservative IPC-2152 universal chart without
/// adjacent copper-plane credit within ~15% for standard 1–2 oz FR-4 traces).
pub fn ipc2152_ampacity_a(
    width_mm: f64,
    thickness_mm: f64,
    delta_t_c: f64,
    is_internal: bool,
) -> Result<f64, String> {
    if !width_mm.is_finite() || width_mm <= 0.0 {
        return Err(format!("trace width must be > 0 mm (got {width_mm})"));
    }
    if !thickness_mm.is_finite() || thickness_mm <= 0.0 {
        return Err(format!(
            "copper thickness must be > 0 mm (got {thickness_mm})"
        ));
    }
    if !delta_t_c.is_finite() || delta_t_c <= 0.0 {
        return Err(format!("delta_t_c must be > 0 C (got {delta_t_c})"));
    }
    let area_mil2 = (width_mm * thickness_mm) / (0.0254 * 0.0254);
    let k = if is_internal { 0.024 } else { 0.048 };
    Ok(k * delta_t_c.powf(0.44) * area_mil2.powf(0.725))
}

// ---------------------------------------------------------------------------
// Board-level parasitic extraction
// ---------------------------------------------------------------------------

struct LayerElectrics {
    span: LayerSpan,
    geometry: TraceGeometryKind,
    ref_height_mm: f64,
    h2_mm: f64,
    epsilon_r: f64,
    is_internal: bool,
    conductivity_s_m: f64,
}

fn build_layer_electrics(board: &Board) -> Vec<LayerElectrics> {
    let cu_spans = copper_layer_spans(board.stackup());
    let n_cu = cu_spans.len();
    let mut out = Vec::with_capacity(n_cu);

    for (idx, span) in cu_spans.iter().enumerate() {
        let is_internal = n_cu >= 3 && idx > 0 && idx + 1 < n_cu;
        let cond = span
            .conductivity_s_m
            .filter(|c| c.is_finite() && *c > 0.0)
            .unwrap_or(DEFAULT_COPPER_CONDUCTIVITY_S_M);

        if n_cu <= 1 {
            out.push(LayerElectrics {
                span: span.clone(),
                geometry: TraceGeometryKind::Isolated,
                ref_height_mm: 0.0,
                h2_mm: 0.0,
                epsilon_r: 4.4,
                is_internal: false,
                conductivity_s_m: cond,
            });
            continue;
        }

        if is_internal {
            // Choose nearest plane above and below (falling back to immediate adjacent copper).
            let upper = (0..idx)
                .rev()
                .find(|&j| cu_spans[j].role == Some(CopperRole::Plane))
                .unwrap_or(idx - 1);
            let lower = ((idx + 1)..n_cu)
                .find(|&j| cu_spans[j].role == Some(CopperRole::Plane))
                .unwrap_or(idx + 1);
            let d_up = dielectric_between_copper(board.stackup(), upper, idx).ok();
            let d_lo = dielectric_between_copper(board.stackup(), idx, lower).ok();
            let (h1, er1) = d_up
                .map(|d| (d.thickness_mm, d.effective_epsilon_r))
                .unwrap_or((0.2, 4.4));
            let (h2, er2) = d_lo
                .map(|d| (d.thickness_mm, d.effective_epsilon_r))
                .unwrap_or((0.2, 4.4));
            let er_avg = (h1 + h2) / (h1 / er1 + h2 / er2);
            out.push(LayerElectrics {
                span: span.clone(),
                geometry: TraceGeometryKind::Stripline,
                ref_height_mm: h1,
                h2_mm: h2,
                epsilon_r: er_avg,
                is_internal: true,
                conductivity_s_m: cond,
            });
        } else {
            // Outer copper layer: prefer nearest Plane copper layer, else nearest adjacent copper.
            let ref_idx = (0..n_cu)
                .filter(|&j| j != idx)
                .min_by_key(|&j| {
                    let is_plane = cu_spans[j].role == Some(CopperRole::Plane);
                    let dist = idx.abs_diff(j);
                    (usize::from(!is_plane), dist)
                })
                .unwrap_or(if idx == 0 { 1 } else { idx - 1 });
            let d = dielectric_between_copper(board.stackup(), idx, ref_idx).ok();
            let (h, er) = d
                .map(|d| (d.thickness_mm, d.effective_epsilon_r))
                .unwrap_or((1.5, 4.4));
            out.push(LayerElectrics {
                span: span.clone(),
                geometry: TraceGeometryKind::Microstrip,
                ref_height_mm: h,
                h2_mm: 0.0,
                epsilon_r: er,
                is_internal: false,
                conductivity_s_m: cond,
            });
        }
    }

    out
}

/// Computes per-layer characteristic impedance (`Z_0`), effective permittivity, propagation
/// delay per mm, distributed `L'`/`C'`/`R_dc'`, and IPC-2152 ampacity for a single trace width
/// across every copper layer of `board`.
///
/// Uses the exact same Hammerstad-Jensen microstrip, Cohn-Wadell stripline, and IPC-2152
/// kernels as [`extract_parasitics`].
pub fn trace_impedance_by_layer(
    board: &Board,
    width_mm: f64,
    config: &ParasiticConfig,
) -> Result<Vec<LayerTraceImpedance>, Vec<DfError>> {
    let mut errors = config.issues();
    if !width_mm.is_finite() || !(0.01..=100.0).contains(&width_mm) {
        errors.push(DfError::invalid(
            "trace_width_mm",
            format!("must be finite in [0.01, 100.0] mm (got {width_mm})"),
        ));
    }
    if board.copper_layer_count() == 0 {
        errors.push(DfError::invalid(
            "board.stackup",
            "board stackup has no copper layers",
        ));
    }
    if !errors.is_empty() {
        return Err(errors);
    }

    let layers = build_layer_electrics(board);
    let mut out = Vec::with_capacity(layers.len());
    for (idx, le) in layers.iter().enumerate() {
        let rho = copper_resistivity_ohm_m(le.conductivity_s_m, config.temperature_c)
            .map_err(|m| vec![DfError::invalid("config.temperature_c", m)])?;
        let t_mm = le.span.thickness_mm.max(1e-6);
        let tl = match le.geometry {
            TraceGeometryKind::Microstrip => {
                microstrip_hammerstad_jensen(width_mm, le.ref_height_mm, t_mm, le.epsilon_r)
                    .map_err(|m| vec![DfError::invalid("trace_width_mm", m)])?
            }
            TraceGeometryKind::Stripline => {
                stripline_cohn_wadell(width_mm, le.ref_height_mm, le.h2_mm, t_mm, le.epsilon_r)
                    .map_err(|m| vec![DfError::invalid("trace_width_mm", m)])?
            }
            TraceGeometryKind::Isolated => {
                let ref_len_mm = 10.0;
                let (z0, eps_eff, l_nh, c_pf) =
                    isolated_trace_rlc(ref_len_mm, width_mm, t_mm, le.epsilon_r);
                TransmissionLineParams {
                    z0_ohm: z0,
                    effective_epsilon_r: eps_eff,
                    c_pf_per_mm: c_pf / ref_len_mm,
                    l_nh_per_mm: l_nh / ref_len_mm,
                    delay_ps_per_mm: (eps_eff.sqrt() / C_LIGHT) * 1e9,
                }
            }
        };
        let r_dc_ohm_per_mm = (rho * 1e3) / (width_mm * t_mm);
        let ampacity_a =
            ipc2152_ampacity_a(width_mm, t_mm, config.delta_t_ampacity_c, le.is_internal)
                .map_err(|m| vec![DfError::invalid("trace_width_mm", m)])?;
        out.push(LayerTraceImpedance {
            layer: idx,
            layer_name: le.span.name.clone(),
            geometry: le.geometry,
            width_mm,
            copper_thickness_mm: t_mm,
            ref_height_mm: le.ref_height_mm,
            effective_epsilon_r: tl.effective_epsilon_r,
            z0_ohm: tl.z0_ohm,
            delay_ps_per_mm: tl.delay_ps_per_mm,
            c_pf_per_mm: tl.c_pf_per_mm,
            l_nh_per_mm: tl.l_nh_per_mm,
            r_dc_ohm_per_mm,
            ampacity_a,
        });
    }
    Ok(out)
}

fn isolated_trace_rlc(
    length_mm: f64,
    width_mm: f64,
    thickness_mm: f64,
    er: f64,
) -> (f64, f64, f64, f64) {
    let l_m = length_mm * 1e-3;
    let w_m = width_mm * 1e-3;
    let t_m = thickness_mm * 1e-3;
    // Grover rectangular bar self-inductance.
    let wt = (w_m + t_m).max(1e-9);
    let ratio = (2.0 * l_m / wt).max(1.0);
    let l_h = (MU_0 * l_m / (2.0 * PI)) * (ratio.ln() + 0.5 + 0.2235 * wt / l_m.max(1e-9));
    let l_nh = (l_h * 1e9).max(0.0);
    let eps_eff = 0.5 * (er + 1.0);
    let t_pd_s = l_m * eps_eff.sqrt() / C_LIGHT;
    let l_per_m = l_h / l_m.max(1e-12);
    let c_per_m = (eps_eff / (C_LIGHT * C_LIGHT)) / l_per_m.max(1e-12);
    let c_pf = c_per_m * l_m * 1e12;
    let z0 = (l_per_m / c_per_m.max(1e-18)).sqrt();
    (z0, eps_eff, l_nh, c_pf.max(0.0) + 0.0 * t_pd_s)
}

fn trace_ac_resistance(
    length_m: f64,
    width_m: f64,
    thickness_m: f64,
    rho_ohm_m: f64,
    delta_m: f64,
) -> (f64, f64) {
    let r_dc = rho_ohm_m * length_m / (width_m * thickness_m);
    let r_hf = rho_ohm_m * length_m / (delta_m * 2.0 * (width_m + thickness_m));
    let r_ac = r_dc.hypot(r_hf);
    (r_dc, r_ac)
}

fn canonical_pair(a: &str, b: &str) -> (String, String) {
    if a.to_ascii_lowercase() <= b.to_ascii_lowercase() {
        (a.to_string(), b.to_string())
    } else {
        (b.to_string(), a.to_string())
    }
}

/// Computes parallel overlap length `[mm]` and center-to-center perpendicular distance `[mm]`
/// if two segments are nearly parallel (`|cos θ| >= cos(5°)`).
fn parallel_overlap(a0: [f64; 2], a1: [f64; 2], b0: [f64; 2], b1: [f64; 2]) -> Option<(f64, f64)> {
    let dax = a1[0] - a0[0];
    let day = a1[1] - a0[1];
    let la = dax.hypot(day);
    let dbx = b1[0] - b0[0];
    let dby = b1[1] - b0[1];
    let lb = dbx.hypot(dby);
    if la <= 1e-9 || lb <= 1e-9 {
        return None;
    }
    let ux = dax / la;
    let uy = day / la;
    let vx = dbx / lb;
    let vy = dby / lb;
    // Require segments to be parallel within 5 degrees (`cos(5°) ≈ 0.99619`).
    if (ux * vx + uy * vy).abs() < 0.996 {
        return None;
    }
    // Project b onto a's axis.
    let t0 = (b0[0] - a0[0]) * ux + (b0[1] - a0[1]) * uy;
    let t1 = (b1[0] - a0[0]) * ux + (b1[1] - a0[1]) * uy;
    let b_min = t0.min(t1);
    let b_max = t0.max(t1);
    let ov_start = 0.0_f64.max(b_min);
    let ov_end = la.min(b_max);
    let overlap = ov_end - ov_start;
    if overlap <= 1e-6 {
        return None;
    }
    // Average perpendicular distance along the overlap midpoint.
    let mid_b = [0.5 * (b0[0] + b1[0]), 0.5 * (b0[1] + b1[1])];
    let perp = ((mid_b[0] - a0[0]) * (-uy) + (mid_b[1] - a0[1]) * ux).abs();
    Some((overlap, perp))
}

/// Computes axis-aligned bounding-box intersection area `[mm^2]` between two trace rectangles
/// for broadside coupling estimation on adjacent layers.
fn broadside_overlap_area_mm2(a: &TraceSegment, b: &TraceSegment) -> f64 {
    let ax0 = a.start_mm[0].min(a.end_mm[0]) - 0.5 * a.width_mm;
    let ax1 = a.start_mm[0].max(a.end_mm[0]) + 0.5 * a.width_mm;
    let ay0 = a.start_mm[1].min(a.end_mm[1]) - 0.5 * a.width_mm;
    let ay1 = a.start_mm[1].max(a.end_mm[1]) + 0.5 * a.width_mm;

    let bx0 = b.start_mm[0].min(b.end_mm[0]) - 0.5 * b.width_mm;
    let bx1 = b.start_mm[0].max(b.end_mm[0]) + 0.5 * b.width_mm;
    let by0 = b.start_mm[1].min(b.end_mm[1]) - 0.5 * b.width_mm;
    let by1 = b.start_mm[1].max(b.end_mm[1]) + 0.5 * b.width_mm;

    let dx = (ax1.min(bx1) - ax0.max(bx0)).max(0.0);
    let dy = (ay1.min(by1) - ay0.max(by0)).max(0.0);
    dx * dy
}

fn cmp_f64_total(a: f64, b: f64) -> std::cmp::Ordering {
    a.total_cmp(&b)
}

/// Extracts trace, via, pad, and inter-trace mutual R/L/C parasitics from a routed PCB.
///
/// Output ordering is fully deterministic and invariant to input trace/via/net permutation.
/// Returns structured `Vec<DfError>` on invalid configuration or malformed/non-finite geometry
/// without panicking.
pub fn extract_parasitics(
    board: &Board,
    placement: &Placement,
    routed: &RoutedBoard,
    config: &ParasiticConfig,
) -> Result<ParasiticExtraction, Vec<DfError>> {
    let mut errors = config.issues();
    let n_cu = board.copper_layer_count();
    if n_cu == 0 {
        errors.push(DfError::invalid(
            "board.stackup",
            "board stackup has no copper layers",
        ));
    }

    for (i, t) in routed.traces.iter().enumerate() {
        if !t.start_mm[0].is_finite()
            || !t.start_mm[1].is_finite()
            || !t.end_mm[0].is_finite()
            || !t.end_mm[1].is_finite()
            || !t.width_mm.is_finite()
            || t.width_mm <= 0.0
        {
            errors.push(DfError::invalid(
                format!("routed.traces[{i}]"),
                "trace coordinates and width_mm must be finite with width_mm > 0",
            ));
        }
        if t.layer >= n_cu {
            errors.push(DfError::invalid(
                format!("routed.traces[{i}].layer"),
                format!(
                    "copper layer index {} out of bounds (board has {n_cu})",
                    t.layer
                ),
            ));
        }
    }

    for (i, v) in routed.vias.iter().enumerate() {
        if !v.position_mm[0].is_finite()
            || !v.position_mm[1].is_finite()
            || !v.drill_mm.is_finite()
            || v.drill_mm <= 0.0
            || !v.diameter_mm.is_finite()
            || v.diameter_mm < v.drill_mm
        {
            errors.push(DfError::invalid(
                format!("routed.vias[{i}]"),
                "via position, drill_mm > 0, and diameter_mm >= drill_mm must be finite",
            ));
        }
        let (lo, hi) = v.layer_span();
        if hi >= n_cu || lo == hi {
            errors.push(DfError::invalid(
                format!("routed.vias[{i}]"),
                format!("via layer span ({lo}..={hi}) invalid for board with {n_cu} copper layers"),
            ));
        }
    }

    if !errors.is_empty() {
        return Err(errors);
    }

    let layers = build_layer_electrics(board);
    let base_cond = layers
        .first()
        .map(|l| l.conductivity_s_m)
        .unwrap_or(DEFAULT_COPPER_CONDUCTIVITY_S_M);
    let base_rho = copper_resistivity_ohm_m(base_cond, config.temperature_c)
        .map_err(|m| vec![DfError::invalid("config.temperature_c", m)])?;
    let base_delta_m = skin_depth_m(config.eval_frequency_hz, 1.0 / base_rho)
        .map_err(|m| vec![DfError::invalid("config.eval_frequency_hz", m)])?;

    // Canonicalize input traces & vias for bit-exact permutation determinism.
    let mut sorted_traces: Vec<TraceSegment> = routed
        .traces
        .iter()
        .map(|t| {
            let mut seg = t.clone();
            if (seg.start_mm[0], seg.start_mm[1]) > (seg.end_mm[0], seg.end_mm[1]) {
                std::mem::swap(&mut seg.start_mm, &mut seg.end_mm);
            }
            seg
        })
        .collect();
    sorted_traces.sort_by(|a, b| {
        a.net
            .to_ascii_lowercase()
            .cmp(&b.net.to_ascii_lowercase())
            .then_with(|| a.layer.cmp(&b.layer))
            .then_with(|| cmp_f64_total(a.start_mm[0], b.start_mm[0]))
            .then_with(|| cmp_f64_total(a.start_mm[1], b.start_mm[1]))
            .then_with(|| cmp_f64_total(a.end_mm[0], b.end_mm[0]))
            .then_with(|| cmp_f64_total(a.end_mm[1], b.end_mm[1]))
            .then_with(|| cmp_f64_total(a.width_mm, b.width_mm))
    });

    let mut sorted_vias: Vec<Via> = routed.vias.clone();
    sorted_vias.sort_by(|a, b| {
        a.net
            .to_ascii_lowercase()
            .cmp(&b.net.to_ascii_lowercase())
            .then_with(|| a.layer_span().cmp(&b.layer_span()))
            .then_with(|| cmp_f64_total(a.position_mm[0], b.position_mm[0]))
            .then_with(|| cmp_f64_total(a.position_mm[1], b.position_mm[1]))
            .then_with(|| cmp_f64_total(a.drill_mm, b.drill_mm))
            .then_with(|| cmp_f64_total(a.diameter_mm, b.diameter_mm))
    });

    // Extract per-segment trace parasitics.
    let mut trace_results: Vec<TraceParasitic> = Vec::with_capacity(sorted_traces.len());
    for seg in &sorted_traces {
        let len_mm = seg.length_mm();
        let le = &layers[seg.layer];
        let t_cu_mm = le.span.thickness_mm.max(1e-6);
        let rho =
            copper_resistivity_ohm_m(le.conductivity_s_m, config.temperature_c).unwrap_or(base_rho);
        let delta_m = skin_depth_m(config.eval_frequency_hz, 1.0 / rho).unwrap_or(base_delta_m);

        let (r_dc, r_ac) = if len_mm > 1e-12 {
            trace_ac_resistance(
                len_mm * 1e-3,
                seg.width_mm * 1e-3,
                t_cu_mm * 1e-3,
                rho,
                delta_m,
            )
        } else {
            (0.0, 0.0)
        };

        let (z0, eps_eff, l_nh, c_pf, delay_ps) = match le.geometry {
            TraceGeometryKind::Microstrip => {
                let tl = microstrip_hammerstad_jensen(
                    seg.width_mm,
                    le.ref_height_mm,
                    t_cu_mm,
                    le.epsilon_r,
                )
                .map_err(|m| vec![DfError::invalid("trace", m)])?;
                (
                    tl.z0_ohm,
                    tl.effective_epsilon_r,
                    tl.l_nh_per_mm * len_mm,
                    tl.c_pf_per_mm * len_mm,
                    tl.delay_ps_per_mm * len_mm,
                )
            }
            TraceGeometryKind::Stripline => {
                let tl = stripline_cohn_wadell(
                    seg.width_mm,
                    le.ref_height_mm,
                    le.h2_mm,
                    t_cu_mm,
                    le.epsilon_r,
                )
                .map_err(|m| vec![DfError::invalid("trace", m)])?;
                (
                    tl.z0_ohm,
                    tl.effective_epsilon_r,
                    tl.l_nh_per_mm * len_mm,
                    tl.c_pf_per_mm * len_mm,
                    tl.delay_ps_per_mm * len_mm,
                )
            }
            TraceGeometryKind::Isolated => {
                let (z0, eps_eff, l_nh, c_pf) =
                    isolated_trace_rlc(len_mm, seg.width_mm, t_cu_mm, le.epsilon_r);
                let delay_ps = (len_mm * 1e-3) * eps_eff.sqrt() / C_LIGHT * 1e12;
                (z0, eps_eff, l_nh, c_pf, delay_ps)
            }
        };

        let ampacity_a = ipc2152_ampacity_a(
            seg.width_mm,
            t_cu_mm,
            config.delta_t_ampacity_c,
            le.is_internal,
        )
        .map_err(|m| vec![DfError::invalid("trace", m)])?;

        trace_results.push(TraceParasitic {
            net: seg.net.clone(),
            layer: seg.layer,
            layer_name: le.span.name.clone(),
            geometry: le.geometry,
            length_mm: len_mm,
            width_mm: seg.width_mm,
            copper_thickness_mm: t_cu_mm,
            ref_height_mm: le.ref_height_mm,
            effective_epsilon_r: eps_eff,
            z0_ohm: z0,
            delay_ps,
            r_dc_ohm: r_dc,
            r_ac_ohm: r_ac,
            l_nh,
            c_pf,
            ampacity_a,
        });
    }

    // Extract per-via parasitics.
    let mut via_results: Vec<ViaParasitic> = Vec::with_capacity(sorted_vias.len());
    for v in &sorted_vias {
        let (lo, hi) = v.layer_span();
        let top_z = layers[lo].span.z_top_mm;
        let bot_z = layers[hi].span.z_bottom_mm;
        let barrel_mm = (top_z - bot_z).abs().max(0.05);
        let er = dielectric_between_copper(board.stackup(), lo, hi)
            .map(|d| d.effective_epsilon_r)
            .unwrap_or(4.4);
        let eff = board.effective_rules_for_net(&v.net);
        let rlc = via_parasitics(&ViaGeometryInput {
            drill_mm: v.drill_mm,
            pad_diameter_mm: v.diameter_mm,
            clearance_mm: eff.clearance_mm.max(0.10),
            barrel_length_mm: barrel_mm,
            plating_thickness_mm: config.via_plating_thickness_mm,
            epsilon_r: er,
            copper_resistivity_ohm_m: base_rho,
        })
        .map_err(|m| vec![DfError::invalid("via", m)])?;

        via_results.push(ViaParasitic {
            net: v.net.clone(),
            position_mm: v.position_mm,
            from_layer: lo,
            to_layer: hi,
            barrel_length_mm: barrel_mm,
            drill_mm: v.drill_mm,
            diameter_mm: v.diameter_mm,
            r_dc_ohm: rlc.r_dc_ohm,
            l_nh: rlc.l_nh,
            c_pf: rlc.c_pf,
        });
    }

    // Build ground-net lookup from placement + standard SPICE ground names.
    let mut ground_nets: BTreeSet<String> = BTreeSet::new();
    for n in &placement.nets {
        if n.is_ground || is_ground(&n.name) {
            ground_nets.insert(n.name.to_ascii_lowercase());
        }
    }
    let is_gnd_net =
        |name: &str| is_ground(name) || ground_nets.contains(&name.to_ascii_lowercase());

    // Extract inter-trace mutual coupling (same-layer parallel + optional adjacent-layer broadside).
    let mut couplings: Vec<CouplingParasitic> = Vec::new();
    for i in 0..sorted_traces.len() {
        let sa = &sorted_traces[i];
        if is_gnd_net(&sa.net) {
            continue;
        }
        let pa = &trace_results[i];
        for j in (i + 1)..sorted_traces.len() {
            let sb = &sorted_traces[j];
            if is_gnd_net(&sb.net) || sa.net.eq_ignore_ascii_case(&sb.net) {
                continue;
            }
            let pb = &trace_results[j];
            if sa.layer == sb.layer && config.max_coupling_distance_mm > 0.0 {
                if let Some((ov_mm, s_cc_mm)) =
                    parallel_overlap(sa.start_mm, sa.end_mm, sb.start_mm, sb.end_mm)
                {
                    let edge_gap_mm = s_cc_mm - 0.5 * (sa.width_mm + sb.width_mm);
                    if edge_gap_mm > 1e-6 && edge_gap_mm <= config.max_coupling_distance_mm {
                        let le = &layers[sa.layer];
                        let h_eff_mm = if le.ref_height_mm > 0.0 {
                            le.ref_height_mm
                        } else {
                            1.5
                        };
                        let ov_m = ov_mm * 1e-3;
                        // Image-method mutual inductance over reference plane `[H/m]`.
                        let lm_per_m =
                            (MU_0 / (4.0 * PI)) * (1.0 + (2.0 * h_eff_mm / s_cc_mm).powi(2)).ln();
                        let la_per_m = (pa.l_nh * 1e-9) / pa.length_mm.max(1e-6) * 1e3;
                        let lb_per_m = (pb.l_nh * 1e-9) / pb.length_mm.max(1e-6) * 1e3;
                        let ca_per_m = (pa.c_pf * 1e-12) / pa.length_mm.max(1e-6) * 1e3;
                        let cb_per_m = (pb.c_pf * 1e-12) / pb.length_mm.max(1e-6) * 1e3;

                        let k_l =
                            (lm_per_m / (la_per_m * lb_per_m).sqrt().max(1e-18)).clamp(0.0, 0.90);
                        let mutual_l_nh = k_l * (la_per_m * lb_per_m).sqrt() * ov_m * 1e9;

                        // Quasi-TEM fringing + direct copper sidewall capacitance.
                        let eps_gap = 0.5 * (pa.effective_epsilon_r + pb.effective_epsilon_r);
                        let c_sidewall_per_m =
                            EPS_0 * eps_gap * (le.span.thickness_mm / edge_gap_mm);
                        let c_fringe_per_m = k_l * (ca_per_m * cb_per_m).sqrt();
                        let c_max_per_m = 0.85 * ca_per_m.min(cb_per_m);
                        let cm_per_m = (c_fringe_per_m + c_sidewall_per_m).min(c_max_per_m);
                        let mutual_c_pf = cm_per_m * ov_m * 1e12;

                        if mutual_c_pf > 1e-6 || mutual_l_nh > 1e-6 {
                            let (net_a, net_b) = canonical_pair(&sa.net, &sb.net);
                            couplings.push(CouplingParasitic {
                                net_a,
                                net_b,
                                kind: CouplingKind::EdgeParallel,
                                overlap_length_mm: ov_mm,
                                min_gap_mm: edge_gap_mm,
                                mutual_c_pf,
                                mutual_l_nh,
                            });
                        }
                    }
                }
            } else if config.include_broadside_coupling && sa.layer.abs_diff(sb.layer) == 1 {
                let area_mm2 = broadside_overlap_area_mm2(sa, sb);
                if area_mm2 > 1e-6 {
                    if let Ok(diel) = dielectric_between_copper(board.stackup(), sa.layer, sb.layer)
                    {
                        let c_f = EPS_0 * diel.effective_epsilon_r * (area_mm2 * 1e-6)
                            / (diel.thickness_mm * 1e-3);
                        let c_pf = c_f * 1e12;
                        if c_pf > 1e-6 {
                            let (net_a, net_b) = canonical_pair(&sa.net, &sb.net);
                            couplings.push(CouplingParasitic {
                                net_a,
                                net_b,
                                kind: CouplingKind::Broadside,
                                overlap_length_mm: area_mm2.sqrt(),
                                min_gap_mm: diel.thickness_mm,
                                mutual_c_pf: c_pf,
                                mutual_l_nh: 0.0,
                            });
                        }
                    }
                }
            }
        }
    }

    // Aggregate per-net parasitics deterministically in sorted net order.
    let mut net_names: BTreeMap<String, String> = BTreeMap::new();
    let mut pin_counts: BTreeMap<String, usize> = BTreeMap::new();
    for n in &placement.nets {
        let key = n.name.to_ascii_lowercase();
        net_names
            .entry(key.clone())
            .or_insert_with(|| n.name.clone());
        pin_counts.insert(key, n.pins.len());
    }
    for t in &trace_results {
        net_names
            .entry(t.net.to_ascii_lowercase())
            .or_insert_with(|| t.net.clone());
    }
    for v in &via_results {
        net_names
            .entry(v.net.to_ascii_lowercase())
            .or_insert_with(|| v.net.clone());
    }

    let mut nets: Vec<NetParasitic> = Vec::with_capacity(net_names.len());
    for (key, display_name) in net_names {
        let gnd = is_gnd_net(&display_name);
        let eff = board.effective_rules_for_net(&display_name);
        let pins = pin_counts.get(&key).copied().unwrap_or(0);

        let mut seg_cnt = 0usize;
        let mut total_len = 0.0_f64;
        let mut r_dc = 0.0_f64;
        let mut r_ac = 0.0_f64;
        let mut l_nh = 0.0_f64;
        let mut trace_c_pf = 0.0_f64;
        let mut delay_ps = 0.0_f64;
        let mut z0_weighted = 0.0_f64;
        let mut min_amp: Option<f64> = None;

        for t in &trace_results {
            if t.net.to_ascii_lowercase() == key {
                seg_cnt += 1;
                total_len += t.length_mm;
                r_dc += t.r_dc_ohm;
                r_ac += t.r_ac_ohm;
                l_nh += t.l_nh;
                trace_c_pf += t.c_pf;
                delay_ps += t.delay_ps;
                z0_weighted += t.z0_ohm * t.length_mm;
                min_amp = Some(match min_amp {
                    Some(cur) => cur.min(t.ampacity_a),
                    None => t.ampacity_a,
                });
            }
        }

        let mut via_cnt = 0usize;
        let mut via_c_pf = 0.0_f64;
        for v in &via_results {
            if v.net.to_ascii_lowercase() == key {
                via_cnt += 1;
                r_dc += v.r_dc_ohm;
                r_ac += v.r_dc_ohm;
                l_nh += v.l_nh;
                via_c_pf += v.c_pf;
            }
        }

        let pad_c_pf = if gnd {
            0.0
        } else {
            (pins as f64) * config.pad_capacitance_pf
        };
        let total_c_pf = trace_c_pf + via_c_pf + pad_c_pf;
        let effective_z0 = if total_len > 1e-12 {
            z0_weighted / total_len
        } else {
            0.0
        };

        let mut coupling_map: BTreeMap<String, f64> = BTreeMap::new();
        for c in &couplings {
            if c.net_a.to_ascii_lowercase() == key {
                *coupling_map.entry(c.net_b.clone()).or_insert(0.0) += c.mutual_c_pf;
            } else if c.net_b.to_ascii_lowercase() == key {
                *coupling_map.entry(c.net_a.clone()).or_insert(0.0) += c.mutual_c_pf;
            }
        }

        nets.push(NetParasitic {
            name: display_name,
            is_ground: gnd,
            net_class: eff.class_name,
            pin_count: pins,
            segment_count: seg_cnt,
            via_count: via_cnt,
            total_length_mm: total_len,
            total_r_dc_ohm: r_dc,
            total_r_ac_ohm: r_ac,
            total_l_nh: l_nh,
            trace_c_pf,
            via_c_pf,
            pad_c_pf,
            total_c_pf,
            effective_z0_ohm: effective_z0,
            total_delay_ps: delay_ps,
            min_ampacity_a: min_amp,
            coupling_to_nets_pf: coupling_map,
        });
    }

    Ok(ParasiticExtraction {
        board_name: board.config().name.clone(),
        copper_layers: n_cu,
        total_thickness_mm: board.total_thickness_mm(),
        config: config.clone(),
        copper_resistivity_ohm_m: base_rho,
        skin_depth_um: base_delta_m * 1e6,
        traces: trace_results,
        vias: via_results,
        couplings,
        nets,
    })
}

// ---------------------------------------------------------------------------
// SPICE schematic & deck back-annotation
// ---------------------------------------------------------------------------

/// Options controlling how extracted PCB parasitics are injected into a SPICE schematic/deck.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BackAnnotationOptions {
    /// Lumped RLC ladder topology injected per matched net (default `Pi`).
    #[serde(default)]
    pub lumped_model: LumpedModelKind,
    /// Inject inter-net mutual coupling capacitors `C_par_coup_*` (default `true`).
    #[serde(default = "default_true")]
    pub include_coupling: bool,
    /// Also back-annotate ground nets (`0` / `gnd`) when present (default `false`).
    #[serde(default)]
    pub include_ground_nets: bool,
    /// Optional mapping from SPICE net name → PCB net name (matched case-insensitively).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub net_aliases: BTreeMap<String, String>,
    /// SPICE nets whose original name must remain on the load/output side so `.save V(v_out)`
    /// and `wrdata ... v(v_out)` continue to probe the load-side voltage directly.
    #[serde(default = "default_load_side_nets")]
    pub load_side_nets: Vec<String>,
    /// Optional explicit sensor/source shunt capacitance `[pF]` attached to the input net
    /// (e.g., SiPM terminal capacitance `C_det`; default `0.0 pF` = trace/via/pad parasitics only).
    #[serde(default)]
    pub source_shunt_c_pf: f64,
    /// Net name receiving `source_shunt_c_pf` when `> 0` (default `"det_in"`).
    #[serde(default = "default_input_net")]
    pub source_shunt_net: String,
}

impl Default for BackAnnotationOptions {
    fn default() -> Self {
        Self {
            lumped_model: LumpedModelKind::Pi,
            include_coupling: true,
            include_ground_nets: false,
            net_aliases: BTreeMap::new(),
            load_side_nets: default_load_side_nets(),
            source_shunt_c_pf: 0.0,
            source_shunt_net: default_input_net(),
        }
    }
}

impl BackAnnotationOptions {
    /// Validates options and returns structured field issues.
    pub fn issues(&self) -> Vec<DfError> {
        let mut out = Vec::new();
        if let LumpedModelKind::MultiSectionPi { sections } = self.lumped_model {
            if !(1..=MAX_PI_SECTIONS).contains(&sections) {
                out.push(DfError::invalid(
                    "options.lumped_model.sections",
                    format!("must be in 1..={MAX_PI_SECTIONS} (got {sections})"),
                ));
            }
        }
        if !self.source_shunt_c_pf.is_finite() || self.source_shunt_c_pf < 0.0 {
            out.push(DfError::invalid(
                "options.source_shunt_c_pf",
                format!(
                    "must be finite and >= 0 pF (got {})",
                    self.source_shunt_c_pf
                ),
            ));
        }
        out
    }
}

/// Record of one parasitic SPICE element injected during back-annotation.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct InjectedSpiceElement {
    pub refdes: String,
    pub kind: ComponentKind,
    pub node_a: String,
    pub node_b: String,
    pub value_spice: String,
    pub source_net: String,
}

/// Complete result of back-annotating extracted PCB parasitics into a SPICE deck/schematic.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BackAnnotatedDeck {
    pub baseline_schematic: Schematic,
    pub annotated_schematic: Schematic,
    pub annotated_deck_text: String,
    pub deck_sha256: String,
    pub matched_nets: Vec<String>,
    pub unmatched_pcb_nets: Vec<String>,
    /// Mapping from original SPICE net name → amplifier/subcircuit-side split node name.
    pub amp_side_nodes: BTreeMap<String, String>,
    pub injected_elements: Vec<InjectedSpiceElement>,
}

fn sanitize_spice_ident(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        if ch.is_ascii_alphanumeric() || ch == '_' {
            out.push(ch);
        } else {
            out.push('_');
        }
    }
    if out.is_empty() {
        "net".to_string()
    } else {
        out
    }
}

fn unique_refdes(used: &mut BTreeSet<String>, base: &str) -> String {
    let mut cand = base.to_string();
    let mut idx = 2usize;
    while !used.insert(cand.to_ascii_uppercase()) {
        cand = format!("{base}_{idx}");
        idx += 1;
    }
    cand
}

fn unique_node(used: &mut BTreeSet<String>, base: &str) -> String {
    let mut cand = base.to_string();
    let mut idx = 2usize;
    while !used.insert(cand.to_ascii_lowercase()) {
        cand = format!("{base}_{idx}");
        idx += 1;
    }
    cand
}

fn format_spice_value(v: f64) -> String {
    format!("{v:.6e}")
}

fn is_source_component(c: &Component) -> bool {
    matches!(
        c.kind,
        ComponentKind::CurrentSource | ComponentKind::VoltageSource
    )
}

/// Back-annotates extracted PCB trace/via/pad/coupling parasitics into a parsed [`Schematic`].
///
/// For each matched non-ground net:
/// - Splits the net between the upstream driver and downstream receiver (`X*` subcircuit or load)
///   with a lumped `Pi`, `Tee`, or `MultiSectionPi` RLC network.
/// - For nets listed in `options.load_side_nets` (by default `v_out`, `v_out_sma`), keeps the
///   original net name on the load side and moves the `X*` amplifier output pin to `v_out_pcb`,
///   preserving `.save V(v_out)` / `wrdata ... v(v_out)` compatibility with `ngspice` and `LTspice`.
/// - Injects mutual coupling capacitors `C_par_coup_*` between distinct matched nets when enabled.
pub fn back_annotate_schematic(
    schematic: &Schematic,
    extraction: &ParasiticExtraction,
    options: &BackAnnotationOptions,
) -> Result<BackAnnotatedDeck, Vec<DfError>> {
    let issues = options.issues();
    if !issues.is_empty() {
        return Err(issues);
    }

    let mut annotated = schematic.clone();
    if annotated.title.is_empty() {
        annotated.title = "DetForge PCB Parasitic Back-Annotated SPICE Deck".to_string();
    } else {
        annotated.title = format!("{} [PCB Parasitics Back-Annotated]", annotated.title);
    }

    let mut used_refdes: BTreeSet<String> = annotated
        .components
        .iter()
        .map(|c| c.refdes.to_ascii_uppercase())
        .collect();
    let mut used_nodes: BTreeSet<String> = annotated
        .nets()
        .into_iter()
        .map(|n| n.name.to_ascii_lowercase())
        .collect();

    let mut injected: Vec<InjectedSpiceElement> = Vec::new();
    let mut matched_nets: Vec<String> = Vec::new();
    let mut matched_pcb_keys: BTreeSet<String> = BTreeSet::new();
    let mut amp_side_nodes: BTreeMap<String, String> = BTreeMap::new();

    // Map lowercase alias → PCB net name.
    let alias_map: BTreeMap<String, String> = options
        .net_aliases
        .iter()
        .map(|(k, v)| (k.to_ascii_lowercase(), v.clone()))
        .collect();

    let spice_nets = schematic.nets();
    for snet in &spice_nets {
        if snet.is_ground && !options.include_ground_nets {
            continue;
        }
        let lookup_name = alias_map
            .get(&snet.name.to_ascii_lowercase())
            .map(String::as_str)
            .unwrap_or(snet.name.as_str());
        let Some(pnet) = extraction.net(lookup_name) else {
            continue;
        };
        if pnet.is_ground && !options.include_ground_nets {
            continue;
        }

        let r_tot = if extraction.config.use_ac_resistance_in_spice {
            pnet.total_r_ac_ohm
        } else {
            pnet.total_r_dc_ohm
        };
        let l_tot_h = pnet.total_l_nh * 1e-9;
        let c_tot_f = pnet.total_c_pf * 1e-12;

        let has_series = r_tot >= 1e-6 || l_tot_h >= 1e-15;
        let has_shunt = c_tot_f >= 1e-18;
        if !has_series && !has_shunt {
            continue;
        }

        matched_nets.push(snet.name.clone());
        matched_pcb_keys.insert(pnet.name.to_ascii_lowercase());

        let safe_net = sanitize_spice_ident(&snet.name);
        let keep_load_side_name = options
            .load_side_nets
            .iter()
            .any(|n| n.eq_ignore_ascii_case(&snet.name));

        // Decide whether we can split this net between two sides (requires >= 2 pins).
        let can_split = has_series && snet.pins.len() >= 2;
        if can_split {
            let split_node = unique_node(&mut used_nodes, &format!("{safe_net}_pcb"));
            let has_subckt = annotated.components.iter().any(|c| {
                c.kind == ComponentKind::Subcircuit
                    && c.pins
                        .iter()
                        .any(|p| p.net.eq_ignore_ascii_case(&snet.name))
            });
            let has_source = annotated.components.iter().any(|c| {
                is_source_component(c)
                    && c.pins
                        .iter()
                        .any(|p| p.net.eq_ignore_ascii_case(&snet.name))
            });

            // Rewire pins on one side of the net to `split_node`.
            let mut moved_any = false;
            if keep_load_side_name && has_subckt {
                // Move subcircuit (amplifier output) pins to `split_node`, keeping load on `snet.name`.
                for comp in &mut annotated.components {
                    if comp.kind == ComponentKind::Subcircuit {
                        for pin in &mut comp.pins {
                            if pin.net.eq_ignore_ascii_case(&snet.name) {
                                pin.net = split_node.clone();
                                moved_any = true;
                            }
                        }
                    }
                }
            } else if has_source && has_subckt {
                // Keep sources/probes on `snet.name`, move subcircuit/non-source receivers to `split_node`.
                for comp in &mut annotated.components {
                    if !is_source_component(comp) {
                        for pin in &mut comp.pins {
                            if pin.net.eq_ignore_ascii_case(&snet.name) {
                                pin.net = split_node.clone();
                                moved_any = true;
                            }
                        }
                    }
                }
            } else {
                // General fallback: move the last component pin on this net to `split_node`.
                'outer: for comp in annotated.components.iter_mut().rev() {
                    for pin in &mut comp.pins {
                        if pin.net.eq_ignore_ascii_case(&snet.name) {
                            pin.net = split_node.clone();
                            moved_any = true;
                            break 'outer;
                        }
                    }
                }
            }

            if moved_any {
                let (port_a, port_b) = if keep_load_side_name {
                    (split_node.clone(), snet.name.clone())
                } else {
                    (snet.name.clone(), split_node.clone())
                };
                amp_side_nodes.insert(snet.name.clone(), split_node);

                inject_lumped_network(
                    &mut annotated.components,
                    &mut used_refdes,
                    &mut used_nodes,
                    &mut injected,
                    &snet.name,
                    &safe_net,
                    &port_a,
                    &port_b,
                    r_tot,
                    l_tot_h,
                    c_tot_f,
                    options.lumped_model,
                );
            } else if has_shunt {
                amp_side_nodes.insert(snet.name.clone(), snet.name.clone());
                push_cap(
                    &mut annotated.components,
                    &mut used_refdes,
                    &mut injected,
                    &format!("C_par_{safe_net}"),
                    &snet.name,
                    "0",
                    c_tot_f,
                    &snet.name,
                );
            }
        } else if has_shunt {
            amp_side_nodes.insert(snet.name.clone(), snet.name.clone());
            push_cap(
                &mut annotated.components,
                &mut used_refdes,
                &mut injected,
                &format!("C_par_{safe_net}"),
                &snet.name,
                "0",
                c_tot_f,
                &snet.name,
            );
        }

        // Optional explicit source/sensor shunt capacitance (e.g., SiPM terminal C_det).
        if options.source_shunt_c_pf > 0.0
            && snet.name.eq_ignore_ascii_case(&options.source_shunt_net)
        {
            push_cap(
                &mut annotated.components,
                &mut used_refdes,
                &mut injected,
                &format!("C_par_src_{safe_net}"),
                &snet.name,
                "0",
                options.source_shunt_c_pf * 1e-12,
                &snet.name,
            );
        }
    }

    // Inject aggregated inter-net coupling capacitors between distinct matched nets.
    if options.include_coupling {
        let mut pair_caps: BTreeMap<(String, String), f64> = BTreeMap::new();
        for c in &extraction.couplings {
            // Map PCB net names back to matched SPICE net names if present.
            let sa = find_spice_net_for_pcb(&matched_nets, &alias_map, &c.net_a);
            let sb = find_spice_net_for_pcb(&matched_nets, &alias_map, &c.net_b);
            if let (Some(na), Some(nb)) = (sa, sb) {
                if !na.eq_ignore_ascii_case(&nb) {
                    let key = canonical_pair(&na, &nb);
                    *pair_caps.entry(key).or_insert(0.0) += c.mutual_c_pf;
                }
            }
        }
        for ((na, nb), c_pf) in pair_caps {
            let c_f = c_pf * 1e-12;
            if c_f >= 1e-18 {
                let node_a = amp_side_nodes
                    .get(&na)
                    .cloned()
                    .unwrap_or_else(|| na.clone());
                let node_b = amp_side_nodes
                    .get(&nb)
                    .cloned()
                    .unwrap_or_else(|| nb.clone());
                let base = format!(
                    "C_par_coup_{}_{}",
                    sanitize_spice_ident(&na),
                    sanitize_spice_ident(&nb)
                );
                push_cap(
                    &mut annotated.components,
                    &mut used_refdes,
                    &mut injected,
                    &base,
                    &node_a,
                    &node_b,
                    c_f,
                    &format!("{na}<->{nb}"),
                );
            }
        }
    }

    let unmatched_pcb_nets: Vec<String> = extraction
        .nets
        .iter()
        .filter(|n| !n.is_ground && !matched_pcb_keys.contains(&n.name.to_ascii_lowercase()))
        .map(|n| n.name.clone())
        .collect();

    let annotated_deck_text = write_netlist(&annotated);
    let deck_sha256 = sha256_str(&annotated_deck_text);

    Ok(BackAnnotatedDeck {
        baseline_schematic: schematic.clone(),
        annotated_schematic: annotated,
        annotated_deck_text,
        deck_sha256,
        matched_nets,
        unmatched_pcb_nets,
        amp_side_nodes,
        injected_elements: injected,
    })
}

/// Parses `deck_text` using `df_pcb::parse_netlist` and back-annotates extracted PCB parasitics.
pub fn back_annotate_spice_deck(
    deck_text: &str,
    extraction: &ParasiticExtraction,
    options: &BackAnnotationOptions,
) -> Result<BackAnnotatedDeck, Vec<DfError>> {
    let schematic = parse_netlist(deck_text).map_err(|e| {
        vec![DfError::invalid(
            "deck_text",
            format!("invalid SPICE deck: {e}"),
        )]
    })?;
    back_annotate_schematic(&schematic, extraction, options)
}

fn find_spice_net_for_pcb(
    matched_spice_nets: &[String],
    alias_map: &BTreeMap<String, String>,
    pcb_net: &str,
) -> Option<String> {
    for sn in matched_spice_nets {
        let mapped = alias_map
            .get(&sn.to_ascii_lowercase())
            .map(String::as_str)
            .unwrap_or(sn.as_str());
        if mapped.eq_ignore_ascii_case(pcb_net) {
            return Some(sn.clone());
        }
    }
    None
}

#[allow(clippy::too_many_arguments)]
fn push_cap(
    comps: &mut Vec<Component>,
    used_refdes: &mut BTreeSet<String>,
    injected: &mut Vec<InjectedSpiceElement>,
    base_refdes: &str,
    node_a: &str,
    node_b: &str,
    c_f: f64,
    source_net: &str,
) {
    let refdes = unique_refdes(used_refdes, base_refdes);
    let val = format_spice_value(c_f);
    comps.push(Component {
        refdes: refdes.clone(),
        kind: ComponentKind::Capacitor,
        pins: vec![
            Pin {
                name: "1".to_string(),
                net: node_a.to_string(),
            },
            Pin {
                name: "2".to_string(),
                net: node_b.to_string(),
            },
        ],
        value: val.clone(),
        subckt: None,
    });
    injected.push(InjectedSpiceElement {
        refdes,
        kind: ComponentKind::Capacitor,
        node_a: node_a.to_string(),
        node_b: node_b.to_string(),
        value_spice: val,
        source_net: source_net.to_string(),
    });
}

#[allow(clippy::too_many_arguments)]
fn push_res(
    comps: &mut Vec<Component>,
    used_refdes: &mut BTreeSet<String>,
    injected: &mut Vec<InjectedSpiceElement>,
    base_refdes: &str,
    node_a: &str,
    node_b: &str,
    r_ohm: f64,
    source_net: &str,
) {
    let refdes = unique_refdes(used_refdes, base_refdes);
    let val = format_spice_value(r_ohm);
    comps.push(Component {
        refdes: refdes.clone(),
        kind: ComponentKind::Resistor,
        pins: vec![
            Pin {
                name: "1".to_string(),
                net: node_a.to_string(),
            },
            Pin {
                name: "2".to_string(),
                net: node_b.to_string(),
            },
        ],
        value: val.clone(),
        subckt: None,
    });
    injected.push(InjectedSpiceElement {
        refdes,
        kind: ComponentKind::Resistor,
        node_a: node_a.to_string(),
        node_b: node_b.to_string(),
        value_spice: val,
        source_net: source_net.to_string(),
    });
}

#[allow(clippy::too_many_arguments)]
fn push_ind(
    comps: &mut Vec<Component>,
    used_refdes: &mut BTreeSet<String>,
    injected: &mut Vec<InjectedSpiceElement>,
    base_refdes: &str,
    node_a: &str,
    node_b: &str,
    l_h: f64,
    source_net: &str,
) {
    let refdes = unique_refdes(used_refdes, base_refdes);
    let val = format_spice_value(l_h);
    comps.push(Component {
        refdes: refdes.clone(),
        kind: ComponentKind::Inductor,
        pins: vec![
            Pin {
                name: "1".to_string(),
                net: node_a.to_string(),
            },
            Pin {
                name: "2".to_string(),
                net: node_b.to_string(),
            },
        ],
        value: val.clone(),
        subckt: None,
    });
    injected.push(InjectedSpiceElement {
        refdes,
        kind: ComponentKind::Inductor,
        node_a: node_a.to_string(),
        node_b: node_b.to_string(),
        value_spice: val,
        source_net: source_net.to_string(),
    });
}

#[allow(clippy::too_many_arguments)]
fn inject_series_rl(
    comps: &mut Vec<Component>,
    used_refdes: &mut BTreeSet<String>,
    used_nodes: &mut BTreeSet<String>,
    injected: &mut Vec<InjectedSpiceElement>,
    source_net: &str,
    safe_net: &str,
    suffix: &str,
    node_a: &str,
    node_b: &str,
    r_ohm: f64,
    l_h: f64,
) {
    let has_r = r_ohm >= 1e-6;
    let has_l = l_h >= 1e-15;
    match (has_r, has_l) {
        (true, true) => {
            let mid = unique_node(used_nodes, &format!("{safe_net}_rl{suffix}"));
            push_res(
                comps,
                used_refdes,
                injected,
                &format!("R_par_{safe_net}{suffix}"),
                node_a,
                &mid,
                r_ohm,
                source_net,
            );
            push_ind(
                comps,
                used_refdes,
                injected,
                &format!("L_par_{safe_net}{suffix}"),
                &mid,
                node_b,
                l_h,
                source_net,
            );
        }
        (true, false) => {
            push_res(
                comps,
                used_refdes,
                injected,
                &format!("R_par_{safe_net}{suffix}"),
                node_a,
                node_b,
                r_ohm,
                source_net,
            );
        }
        (false, true) => {
            push_ind(
                comps,
                used_refdes,
                injected,
                &format!("L_par_{safe_net}{suffix}"),
                node_a,
                node_b,
                l_h,
                source_net,
            );
        }
        (false, false) => {}
    }
}

#[allow(clippy::too_many_arguments)]
fn inject_lumped_network(
    comps: &mut Vec<Component>,
    used_refdes: &mut BTreeSet<String>,
    used_nodes: &mut BTreeSet<String>,
    injected: &mut Vec<InjectedSpiceElement>,
    source_net: &str,
    safe_net: &str,
    port_a: &str,
    port_b: &str,
    r_tot: f64,
    l_tot_h: f64,
    c_tot_f: f64,
    model: LumpedModelKind,
) {
    match model {
        LumpedModelKind::Tee => {
            let mid = unique_node(used_nodes, &format!("{safe_net}_tmid"));
            inject_series_rl(
                comps,
                used_refdes,
                used_nodes,
                injected,
                source_net,
                safe_net,
                "_1",
                port_a,
                &mid,
                0.5 * r_tot,
                0.5 * l_tot_h,
            );
            if c_tot_f >= 1e-18 {
                push_cap(
                    comps,
                    used_refdes,
                    injected,
                    &format!("C_par_{safe_net}_mid"),
                    &mid,
                    "0",
                    c_tot_f,
                    source_net,
                );
            }
            inject_series_rl(
                comps,
                used_refdes,
                used_nodes,
                injected,
                source_net,
                safe_net,
                "_2",
                &mid,
                port_b,
                0.5 * r_tot,
                0.5 * l_tot_h,
            );
        }
        LumpedModelKind::Pi | LumpedModelKind::MultiSectionPi { .. } => {
            let n_sec = model.section_count();
            let r_sec = r_tot / (n_sec as f64);
            let l_sec = l_tot_h / (n_sec as f64);
            let c_half = 0.5 * c_tot_f / (n_sec as f64);

            // Build section boundary nodes: [port_a, s1, ..., s_{n-1}, port_b].
            let mut nodes = Vec::with_capacity(n_sec + 1);
            nodes.push(port_a.to_string());
            for k in 1..n_sec {
                nodes.push(unique_node(used_nodes, &format!("{safe_net}_s{k}")));
            }
            nodes.push(port_b.to_string());

            for k in 0..n_sec {
                let sfx = if n_sec == 1 {
                    String::new()
                } else {
                    format!("_s{}", k + 1)
                };
                if c_half >= 1e-18 {
                    if k == 0 {
                        push_cap(
                            comps,
                            used_refdes,
                            injected,
                            &format!("C_par_{safe_net}_a"),
                            &nodes[0],
                            "0",
                            c_half,
                            source_net,
                        );
                    } else {
                        // Adjacent π halves merge into one shunt capacitor `c_tot / n_sec`.
                        push_cap(
                            comps,
                            used_refdes,
                            injected,
                            &format!("C_par_{safe_net}_n{k}"),
                            &nodes[k],
                            "0",
                            2.0 * c_half,
                            source_net,
                        );
                    }
                }
                inject_series_rl(
                    comps,
                    used_refdes,
                    used_nodes,
                    injected,
                    source_net,
                    safe_net,
                    &sfx,
                    &nodes[k],
                    &nodes[k + 1],
                    r_sec,
                    l_sec,
                );
            }
            if c_half >= 1e-18 {
                push_cap(
                    comps,
                    used_refdes,
                    injected,
                    &format!("C_par_{safe_net}_b"),
                    &nodes[n_sec],
                    "0",
                    c_half,
                    source_net,
                );
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Built-in TR-BDF2 MNA transient circuit solver for TIA pulse-shape impact
// ---------------------------------------------------------------------------

type VcvsStamp = (
    Option<usize>,
    Option<usize>,
    Option<usize>,
    Option<usize>,
    f64,
    usize,
);

/// Dense linear DAE `C * dx/dt + G * x = b(t)` stamped by MNA elements.
struct MnaCircuit {
    n_nodes: usize,
    n_branches: usize,
    resistors: Vec<(Option<usize>, Option<usize>, f64)>,
    capacitors: Vec<(Option<usize>, Option<usize>, f64)>,
    inductors: Vec<(Option<usize>, Option<usize>, f64, usize)>,
    vcvs: Vec<VcvsStamp>,
}

impl MnaCircuit {
    fn new() -> Self {
        Self {
            n_nodes: 0,
            n_branches: 0,
            resistors: Vec::new(),
            capacitors: Vec::new(),
            inductors: Vec::new(),
            vcvs: Vec::new(),
        }
    }

    fn add_node(&mut self) -> usize {
        let id = self.n_nodes;
        self.n_nodes += 1;
        id
    }

    fn add_resistor(&mut self, a: Option<usize>, b: Option<usize>, r_ohm: f64) {
        if r_ohm.is_finite() && r_ohm > 0.0 {
            self.resistors.push((a, b, 1.0 / r_ohm));
        }
    }

    fn add_capacitor(&mut self, a: Option<usize>, b: Option<usize>, c_f: f64) {
        if c_f.is_finite() && c_f > 0.0 {
            self.capacitors.push((a, b, c_f));
        }
    }

    fn add_inductor(&mut self, a: Option<usize>, b: Option<usize>, l_h: f64) {
        if l_h.is_finite() && l_h > 0.0 {
            let br = self.n_branches;
            self.n_branches += 1;
            self.inductors.push((a, b, l_h, br));
        }
    }

    fn add_vcvs(
        &mut self,
        out_p: Option<usize>,
        out_n: Option<usize>,
        ctrl_p: Option<usize>,
        ctrl_n: Option<usize>,
        gain: f64,
    ) {
        let br = self.n_branches;
        self.n_branches += 1;
        self.vcvs.push((out_p, out_n, ctrl_p, ctrl_n, gain, br));
    }

    fn dim(&self) -> usize {
        self.n_nodes + self.n_branches
    }

    /// Assembles dense `(G, C)` matrices of size `dim x dim` in row-major order.
    fn assemble(&self) -> (Vec<f64>, Vec<f64>) {
        let n = self.dim();
        let mut g = vec![0.0_f64; n * n];
        let mut c = vec![0.0_f64; n * n];

        let stamp = |mat: &mut [f64], r: Option<usize>, col: Option<usize>, val: f64| {
            if let (Some(ri), Some(ci)) = (r, col) {
                mat[ri * n + ci] += val;
            }
        };

        for &(a, b, cond) in &self.resistors {
            stamp(&mut g, a, a, cond);
            stamp(&mut g, b, b, cond);
            stamp(&mut g, a, b, -cond);
            stamp(&mut g, b, a, -cond);
        }
        for &(a, b, cap) in &self.capacitors {
            stamp(&mut c, a, a, cap);
            stamp(&mut c, b, b, cap);
            stamp(&mut c, a, b, -cap);
            stamp(&mut c, b, a, -cap);
        }
        for &(a, b, ind, br) in &self.inductors {
            let k = Some(self.n_nodes + br);
            stamp(&mut g, a, k, 1.0);
            stamp(&mut g, b, k, -1.0);
            stamp(&mut g, k, a, 1.0);
            stamp(&mut g, k, b, -1.0);
            stamp(&mut c, k, k, -ind);
        }
        for &(op, on, cp, cn, gain, br) in &self.vcvs {
            let k = Some(self.n_nodes + br);
            stamp(&mut g, op, k, 1.0);
            stamp(&mut g, on, k, -1.0);
            stamp(&mut g, k, op, 1.0);
            stamp(&mut g, k, on, -1.0);
            stamp(&mut g, k, cp, -gain);
            stamp(&mut g, k, cn, gain);
        }

        (g, c)
    }
}

/// LU factorization with partial pivoting for small dense systems (`n <= 40`).
struct DenseLu {
    n: usize,
    lu: Vec<f64>,
    piv: Vec<usize>,
}

impl DenseLu {
    fn factorize(n: usize, mat: &[f64]) -> Result<Self, String> {
        let mut lu = mat.to_vec();
        let mut piv: Vec<usize> = (0..n).collect();

        for k in 0..n {
            let mut max_row = k;
            let mut max_val = lu[k * n + k].abs();
            for i in (k + 1)..n {
                let v = lu[i * n + k].abs();
                if v > max_val {
                    max_val = v;
                    max_row = i;
                }
            }
            if !max_val.is_finite() || max_val < 1e-18 {
                return Err(format!(
                    "singular MNA matrix at pivot {k} (|pivot| = {max_val:.3e})"
                ));
            }
            if max_row != k {
                piv.swap(k, max_row);
                for j in 0..n {
                    lu.swap(k * n + j, max_row * n + j);
                }
            }
            let diag = lu[k * n + k];
            for i in (k + 1)..n {
                let mult = lu[i * n + k] / diag;
                lu[i * n + k] = mult;
                for j in (k + 1)..n {
                    lu[i * n + j] -= mult * lu[k * n + j];
                }
            }
        }

        Ok(Self { n, lu, piv })
    }

    fn solve(&self, rhs: &[f64], out: &mut [f64]) {
        let n = self.n;
        for i in 0..n {
            out[i] = rhs[self.piv[i]];
        }
        for i in 1..n {
            let mut sum = out[i];
            for j in 0..i {
                sum -= self.lu[i * n + j] * out[j];
            }
            out[i] = sum;
        }
        for i in (0..n).rev() {
            let mut sum = out[i];
            for j in (i + 1)..n {
                sum -= self.lu[i * n + j] * out[j];
            }
            out[i] = sum / self.lu[i * n + i];
        }
    }
}

fn mat_vec_mul(n: usize, mat: &[f64], x: &[f64], out: &mut [f64]) {
    for (i, dst) in out.iter_mut().enumerate().take(n) {
        let mut s = 0.0_f64;
        let row = i * n;
        for (j, &xj) in x.iter().enumerate().take(n) {
            s += mat[row + j] * xj;
        }
        *dst = s;
    }
}

/// Exact charge-conserving bi-exponential detector avalanche current `[A]` at time `t_s >= 0`.
fn bi_exp_current(t_s: f64, q_c: f64, tau_r_s: f64, tau_f_s: f64) -> f64 {
    if t_s <= 0.0 || q_c <= 0.0 {
        return 0.0;
    }
    let dt = tau_f_s - tau_r_s;
    if dt.abs() < 1e-12 * tau_f_s.max(tau_r_s) {
        let tau = 0.5 * (tau_r_s + tau_f_s);
        q_c * (t_s / (tau * tau)) * (-t_s / tau).exp()
    } else {
        (q_c / dt) * ((-t_s / tau_f_s).exp() - (-t_s / tau_r_s).exp())
    }
}

/// Input parameters for TIA transient pulse-shape impact simulation ([`simulate_tia_pulse_impact`]).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TiaPulseParams {
    /// Total integrated detector pulse charge `[pC]` (default `10.0 pC`).
    #[serde(default = "default_charge_pc")]
    pub charge_pc: f64,
    /// Detector current rise time constant `τ_r` `[ns]` (default `1.5 ns`).
    #[serde(default = "default_tau_rise_ns")]
    pub tau_rise_ns: f64,
    /// Detector current decay time constant `τ_f` `[ns]` (default `40.0 ns`).
    #[serde(default = "default_tau_fall_ns")]
    pub tau_fall_ns: f64,
    /// TIA feedback resistance `R_f` `[Ω]` (default `1000.0 Ω`).
    #[serde(default = "default_feedback_r_ohm")]
    pub feedback_r_ohm: f64,
    /// TIA nominal -3 dB feedback bandwidth `[MHz]` (`C_f = 1 / (2π R_f BW)`, default `150.0 MHz`).
    #[serde(default = "default_bandwidth_mhz")]
    pub bandwidth_mhz: f64,
    /// Output rail clamp `[V]` (default `3.3 V`).
    #[serde(default = "default_rail_v")]
    pub rail_v: f64,
    /// Op-amp open-loop DC gain `A_0` (default `10_000`, matches `DF_TIA_FAST`).
    #[serde(default = "default_open_loop_gain")]
    pub amp_open_loop_gain: f64,
    /// Op-amp output buffer resistance `[Ω]` (default `10.0 Ω`, matches `DF_TIA_FAST`).
    #[serde(default = "default_amp_output_r_ohm")]
    pub amp_output_r_ohm: f64,
    /// Optional finite op-amp gain-bandwidth product `[MHz]` (`None` = wideband `DF_TIA_FAST` match;
    /// e.g. `Some(1000.0)` models a real 1 GHz GBW SiPM TIA op-amp such as OPA847/LMH6629).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub amp_gbw_mhz: Option<f64>,
    /// Output load resistance `[Ω]` (default `100 kΩ`, matches `build_spice_deck`).
    #[serde(default = "default_load_r_ohm")]
    pub load_r_ohm: f64,
    /// Optional output load capacitance `[pF]` (e.g., probe/ADC input, default `0.0 pF`).
    #[serde(default)]
    pub load_c_pf: f64,
    /// Optional sensor junction/terminal capacitance `[pF]` at the input node (e.g., `50.0 pF` for
    /// a SiPM; default `0.0 pF` isolates PCB trace/via/pad parasitics alone).
    #[serde(default)]
    pub sensor_c_pf: f64,
    /// Leading-edge timing threshold as a fraction of baseline peak `(0.05..=0.80, default 0.20)`.
    #[serde(default = "default_threshold_fraction")]
    pub threshold_fraction: f64,
    /// Lumped RLC ladder topology used in the MNA model (default `Pi`).
    #[serde(default)]
    pub lumped_model: LumpedModelKind,
    /// Extracted PCB net name for the TIA input summing path (default `"det_in"`).
    #[serde(default = "default_input_net")]
    pub input_net: String,
    /// Extracted PCB net name for the TIA output path (default `"v_out"`).
    #[serde(default = "default_output_net")]
    pub output_net: String,
}

impl Default for TiaPulseParams {
    fn default() -> Self {
        Self {
            charge_pc: default_charge_pc(),
            tau_rise_ns: default_tau_rise_ns(),
            tau_fall_ns: default_tau_fall_ns(),
            feedback_r_ohm: default_feedback_r_ohm(),
            bandwidth_mhz: default_bandwidth_mhz(),
            rail_v: default_rail_v(),
            amp_open_loop_gain: default_open_loop_gain(),
            amp_output_r_ohm: default_amp_output_r_ohm(),
            amp_gbw_mhz: None,
            load_r_ohm: default_load_r_ohm(),
            load_c_pf: 0.0,
            sensor_c_pf: 0.0,
            threshold_fraction: default_threshold_fraction(),
            lumped_model: LumpedModelKind::Pi,
            input_net: default_input_net(),
            output_net: default_output_net(),
        }
    }
}

impl TiaPulseParams {
    /// Validates all TIA pulse parameters and returns structured field issues.
    pub fn issues(&self) -> Vec<DfError> {
        let mut out = Vec::new();
        if !self.charge_pc.is_finite() || self.charge_pc <= 0.0 {
            out.push(DfError::invalid(
                "tia.charge_pc",
                format!("must be finite and > 0 pC (got {})", self.charge_pc),
            ));
        }
        if !self.tau_rise_ns.is_finite() || self.tau_rise_ns < 0.05 {
            out.push(DfError::invalid(
                "tia.tau_rise_ns",
                format!("must be finite and >= 0.05 ns (got {})", self.tau_rise_ns),
            ));
        }
        if !self.tau_fall_ns.is_finite() || self.tau_fall_ns < 0.2 {
            out.push(DfError::invalid(
                "tia.tau_fall_ns",
                format!("must be finite and >= 0.2 ns (got {})", self.tau_fall_ns),
            ));
        }
        if !self.feedback_r_ohm.is_finite() || self.feedback_r_ohm <= 0.0 {
            out.push(DfError::invalid(
                "tia.feedback_r_ohm",
                format!("must be finite and > 0 Ohm (got {})", self.feedback_r_ohm),
            ));
        }
        if !self.bandwidth_mhz.is_finite() || self.bandwidth_mhz < 0.5 {
            out.push(DfError::invalid(
                "tia.bandwidth_mhz",
                format!("must be finite and >= 0.5 MHz (got {})", self.bandwidth_mhz),
            ));
        }
        if !self.rail_v.is_finite() || self.rail_v <= 0.0 {
            out.push(DfError::invalid(
                "tia.rail_v",
                format!("must be finite and > 0 V (got {})", self.rail_v),
            ));
        }
        if !self.amp_open_loop_gain.is_finite() || self.amp_open_loop_gain < 10.0 {
            out.push(DfError::invalid(
                "tia.amp_open_loop_gain",
                format!("must be finite and >= 10 (got {})", self.amp_open_loop_gain),
            ));
        }
        if !self.amp_output_r_ohm.is_finite() || self.amp_output_r_ohm <= 0.0 {
            out.push(DfError::invalid(
                "tia.amp_output_r_ohm",
                format!("must be finite and > 0 Ohm (got {})", self.amp_output_r_ohm),
            ));
        }
        if let Some(gbw) = self.amp_gbw_mhz {
            if !gbw.is_finite() || gbw <= 0.0 {
                out.push(DfError::invalid(
                    "tia.amp_gbw_mhz",
                    format!("must be finite and > 0 MHz (got {gbw})"),
                ));
            }
        }
        if !self.load_r_ohm.is_finite() || self.load_r_ohm <= 0.0 {
            out.push(DfError::invalid(
                "tia.load_r_ohm",
                format!("must be finite and > 0 Ohm (got {})", self.load_r_ohm),
            ));
        }
        if !self.load_c_pf.is_finite() || self.load_c_pf < 0.0 {
            out.push(DfError::invalid(
                "tia.load_c_pf",
                format!("must be finite and >= 0 pF (got {})", self.load_c_pf),
            ));
        }
        if !self.sensor_c_pf.is_finite() || self.sensor_c_pf < 0.0 {
            out.push(DfError::invalid(
                "tia.sensor_c_pf",
                format!("must be finite and >= 0 pF (got {})", self.sensor_c_pf),
            ));
        }
        if !self.threshold_fraction.is_finite() || !(0.05..=0.80).contains(&self.threshold_fraction)
        {
            out.push(DfError::invalid(
                "tia.threshold_fraction",
                format!("must be in [0.05, 0.80] (got {})", self.threshold_fraction),
            ));
        }
        if let LumpedModelKind::MultiSectionPi { sections } = self.lumped_model {
            if !(1..=MAX_PI_SECTIONS).contains(&sections) {
                out.push(DfError::invalid(
                    "tia.lumped_model.sections",
                    format!("must be in 1..={MAX_PI_SECTIONS} (got {sections})"),
                ));
            }
        }
        out
    }

    /// Nominal feedback capacitance `C_f = 1 / (2π R_f BW)` `[pF]`.
    pub fn feedback_c_pf(&self) -> f64 {
        1.0e12 / (2.0 * PI * self.feedback_r_ohm * self.bandwidth_mhz * 1e6)
    }
}

/// Quantitative pulse-shape metrics extracted from one transient TIA waveform.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PulseShapeMetrics {
    pub peak_mv: f64,
    pub t_peak_ns: f64,
    pub rise_time_10_90_ns: f64,
    pub fall_time_90_10_ns: f64,
    pub fwhm_ns: f64,
    /// Positive peak excess over `reference_peak_mv` `[%]` (`0.0` when `<= reference_peak_mv`).
    pub overshoot_pct: f64,
    /// Maximum negative post-pulse undershoot relative to `peak_mv` `[%]`.
    pub undershoot_pct: f64,
    /// Leading-edge crossing time at `threshold_mv` `[ns]`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub t_threshold_ns: Option<f64>,
    /// Constant-fraction (50% of this waveform's own peak) rising-edge crossing time `[ns]`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub t_cfd_50_ns: Option<f64>,
    /// Rising slew rate `dV/dt` at the threshold crossing `[mV/ns]`.
    pub slew_rate_mv_per_ns: f64,
    /// Integrated pulse area `∫ V_out(t) dt` `[mV·ns]`.
    pub area_mv_ns: f64,
    /// True if the waveform reached or exceeded the amplifier rail limit.
    pub rail_clipped: bool,
}

/// Severity classification of PCB parasitic impact on the TIA pulse shape.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ParasiticImpactSeverity {
    /// `< 1%` peak shift, `< 5%` rise-time shift, `< 1%` undershoot, `< 50 ps` CFD shift.
    Negligible,
    /// `< 5%` peak shift, `< 15%` rise-time shift, `< 5%` undershoot.
    Moderate,
    /// Exceeds moderate limits; PCB layout or stackup remediation is recommended.
    Significant,
}

impl ParasiticImpactSeverity {
    /// Turkish display label.
    pub fn label_tr(self) -> &'static str {
        match self {
            Self::Negligible => "İhmal edilebilir",
            Self::Moderate => "Orta düzey",
            Self::Significant => "Belirgin (iyileştirme önerilir)",
        }
    }

    /// English display label.
    pub fn label_en(self) -> &'static str {
        match self {
            Self::Negligible => "Negligible",
            Self::Moderate => "Moderate",
            Self::Significant => "Significant (remediation recommended)",
        }
    }
}

/// Optional external SPICE (`ngspice` / `LTspice`) cross-verification summary attached to a report.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SpiceVerificationResult {
    pub engine_used: String,
    pub baseline_peak_mv: f64,
    pub parasitic_peak_mv: f64,
    pub delta_peak_pct: f64,
    pub baseline_rise_time_10_90_ns: f64,
    pub parasitic_rise_time_10_90_ns: f64,
    pub mna_vs_spice_baseline_peak_err_pct: f64,
    pub mna_vs_spice_parasitic_peak_err_pct: f64,
    pub deck_sha256: String,
}

/// Complete comparative TIA pulse-shape impact report (baseline vs. PCB-parasitic circuit).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TiaPulseImpactReport {
    pub board_name: String,
    pub solver_backend: String,
    pub tia_params: TiaPulseParams,
    /// Input-path lumped parasitics applied (`R [Ω], L [nH], C [pF]`).
    pub input_net_rlc: [f64; 3],
    /// Output-path lumped parasitics applied (`R [Ω], L [nH], C [pF]`).
    pub output_net_rlc: [f64; 3],
    /// Extracted mutual feedback coupling capacitance `C_fb_coup(det_in ↔ v_out)` `[pF]`.
    pub feedback_coupling_c_pf: f64,
    /// Nominal feedback capacitance `C_f` `[pF]`.
    pub nominal_cf_pf: f64,
    /// Effective feedback capacitance `C_f + C_fb_coup` `[pF]`.
    pub effective_cf_pf: f64,
    /// Estimated effective TIA feedback bandwidth `[MHz]` after `C_fb_coup`.
    pub effective_bw_mhz: f64,
    pub delta_bw_pct: f64,
    pub threshold_mv: f64,
    pub baseline: PulseShapeMetrics,
    pub parasitic: PulseShapeMetrics,
    pub delta_peak_pct: f64,
    pub delta_t_peak_ns: f64,
    pub delta_rise_time_ns: f64,
    pub delta_rise_time_pct: f64,
    pub delta_fwhm_ns: f64,
    /// Leading-edge timing shift `t_thresh(parasitic) - t_thresh(baseline)` `[ps]`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timing_shift_ps: Option<f64>,
    /// CFD 50% timing shift `t_cfd(parasitic) - t_cfd(baseline)` `[ps]`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cfd_shift_ps: Option<f64>,
    /// Electronic timing-jitter multiplier `slew_baseline / slew_parasitic` (`> 1` means worse jitter).
    pub jitter_multiplier: f64,
    /// Area ratio `area_parasitic / area_baseline` (charge conservation check, ideal `≈ 1.0`).
    pub area_ratio: f64,
    pub severity: ParasiticImpactSeverity,
    pub recommendations_tr: Vec<String>,
    pub recommendations_en: Vec<String>,
    /// Downsampled transient waveform grid `[ns]` and baseline/parasitic voltages `[mV]`.
    pub sample_t_ns: Vec<f64>,
    pub sample_baseline_mv: Vec<f64>,
    pub sample_parasitic_mv: Vec<f64>,
    /// Optional real external SPICE (`ngspice`/`LTspice`) verification summary.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub spice_verification: Option<SpiceVerificationResult>,
}

/// Versioned `.dfpar.json` standalone file envelope combining extraction + TIA impact report.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ParasiticReportFile {
    pub schema_version: String,
    pub extraction: ParasiticExtraction,
    pub tia_impact: TiaPulseImpactReport,
}

fn find_crossing(
    t_ns: &[f64],
    v_mv: &[f64],
    level: f64,
    rising: bool,
    start_idx: usize,
) -> Option<f64> {
    if t_ns.len() < 2 || start_idx + 1 >= t_ns.len() {
        return None;
    }
    for i in (start_idx + 1)..t_ns.len() {
        let y0 = v_mv[i - 1];
        let y1 = v_mv[i];
        let crossed = if rising {
            y0 < level && y1 >= level
        } else {
            y0 >= level && y1 < level
        };
        if crossed {
            let dy = y1 - y0;
            let frac = if dy.abs() > 1e-12 {
                ((level - y0) / dy).clamp(0.0, 1.0)
            } else {
                0.0
            };
            return Some(t_ns[i - 1] + frac * (t_ns[i] - t_ns[i - 1]));
        }
    }
    None
}

fn slew_at(t_ns: &[f64], v_mv: &[f64], t_target: f64) -> f64 {
    for i in 1..t_ns.len() {
        if t_ns[i] >= t_target {
            let dt = (t_ns[i] - t_ns[i - 1]).max(1e-9);
            return ((v_mv[i] - v_mv[i - 1]) / dt).abs();
        }
    }
    0.0
}

/// Computes standardized pulse-shape metrics from any `(t_ns, v_mv)` transient waveform
/// (usable on both built-in TR-BDF2 MNA outputs and external `ngspice`/`LTspice` waveforms).
pub fn analyze_waveform_metrics(
    t_ns: &[f64],
    v_mv: &[f64],
    threshold_mv: f64,
    reference_peak_mv: Option<f64>,
    rail_mv: f64,
) -> PulseShapeMetrics {
    if t_ns.len() < 2 || t_ns.len() != v_mv.len() {
        return PulseShapeMetrics {
            peak_mv: 0.0,
            t_peak_ns: 0.0,
            rise_time_10_90_ns: 0.0,
            fall_time_90_10_ns: 0.0,
            fwhm_ns: 0.0,
            overshoot_pct: 0.0,
            undershoot_pct: 0.0,
            t_threshold_ns: None,
            t_cfd_50_ns: None,
            slew_rate_mv_per_ns: 0.0,
            area_mv_ns: 0.0,
            rail_clipped: false,
        };
    }

    // Determine dominant polarity so inverted SPICE waveforms work cleanly too.
    let max_pos = v_mv.iter().copied().fold(0.0_f64, f64::max);
    let min_neg = v_mv.iter().copied().fold(0.0_f64, f64::min);
    let sign = if min_neg.abs() > max_pos { -1.0 } else { 1.0 };
    let oriented: Vec<f64> = v_mv.iter().map(|&v| v * sign).collect();

    let mut peak_idx = 0usize;
    let mut peak_mv = oriented[0];
    for (i, &val) in oriented.iter().enumerate() {
        if val > peak_mv {
            peak_mv = val;
            peak_idx = i;
        }
    }
    let t_peak_ns = t_ns[peak_idx];

    let min_after_peak = oriented[peak_idx..].iter().copied().fold(0.0_f64, f64::min);
    let undershoot_pct = if peak_mv > 1e-9 && min_after_peak < 0.0 {
        100.0 * (-min_after_peak) / peak_mv
    } else {
        0.0
    };
    let overshoot_pct = match reference_peak_mv {
        Some(ref_pk) if ref_pk > 1e-9 && peak_mv > ref_pk => 100.0 * (peak_mv - ref_pk) / ref_pk,
        _ => 0.0,
    };

    let t10_rise = find_crossing(t_ns, &oriented, 0.10 * peak_mv, true, 0);
    let t90_rise = find_crossing(t_ns, &oriented, 0.90 * peak_mv, true, 0);
    let rise_time_10_90_ns = match (t10_rise, t90_rise) {
        (Some(a), Some(b)) => (b - a).max(0.0),
        _ => 0.0,
    };

    let t90_fall = find_crossing(t_ns, &oriented, 0.90 * peak_mv, false, peak_idx);
    let t10_fall = find_crossing(t_ns, &oriented, 0.10 * peak_mv, false, peak_idx);
    let fall_time_90_10_ns = match (t90_fall, t10_fall) {
        (Some(a), Some(b)) => (b - a).max(0.0),
        _ => 0.0,
    };

    let t50_rise = find_crossing(t_ns, &oriented, 0.50 * peak_mv, true, 0);
    let t50_fall = find_crossing(t_ns, &oriented, 0.50 * peak_mv, false, peak_idx);
    let fwhm_ns = match (t50_rise, t50_fall) {
        (Some(a), Some(b)) => (b - a).max(0.0),
        _ => 0.0,
    };

    let t_threshold_ns = if threshold_mv > 0.0 && threshold_mv < peak_mv {
        find_crossing(t_ns, &oriented, threshold_mv, true, 0)
    } else {
        None
    };
    let slew_rate_mv_per_ns = t_threshold_ns
        .map(|tt| slew_at(t_ns, &oriented, tt))
        .unwrap_or(0.0);

    let area_mv_ns: f64 = t_ns
        .windows(2)
        .zip(oriented.windows(2))
        .map(|(tw, vw)| 0.5 * (vw[0] + vw[1]) * (tw[1] - tw[0]))
        .sum();

    let rail_clipped = rail_mv > 0.0 && peak_mv >= rail_mv * 0.995;

    PulseShapeMetrics {
        peak_mv,
        t_peak_ns,
        rise_time_10_90_ns,
        fall_time_90_10_ns,
        fwhm_ns,
        overshoot_pct,
        undershoot_pct,
        t_threshold_ns,
        t_cfd_50_ns: t50_rise,
        slew_rate_mv_per_ns,
        area_mv_ns,
        rail_clipped,
    }
}

fn stamp_mna_lumped_ladder(
    ckt: &mut MnaCircuit,
    port_a: usize,
    port_b: usize,
    r_tot: f64,
    l_tot_h: f64,
    c_tot_f: f64,
    model: LumpedModelKind,
) {
    let stamp_rl = |c: &mut MnaCircuit, na: usize, nb: usize, r: f64, l: f64| {
        let has_r = r >= 1e-6;
        let has_l = l >= 1e-15;
        match (has_r, has_l) {
            (true, true) => {
                let mid = c.add_node();
                c.add_resistor(Some(na), Some(mid), r);
                c.add_inductor(Some(mid), Some(nb), l);
            }
            (true, false) => c.add_resistor(Some(na), Some(nb), r),
            (false, true) => c.add_inductor(Some(na), Some(nb), l),
            (false, false) => c.add_resistor(Some(na), Some(nb), 1e-6),
        }
    };

    match model {
        LumpedModelKind::Tee => {
            let mid = ckt.add_node();
            stamp_rl(ckt, port_a, mid, 0.5 * r_tot, 0.5 * l_tot_h);
            ckt.add_capacitor(Some(mid), None, c_tot_f);
            stamp_rl(ckt, mid, port_b, 0.5 * r_tot, 0.5 * l_tot_h);
        }
        LumpedModelKind::Pi | LumpedModelKind::MultiSectionPi { .. } => {
            let n_sec = model.section_count();
            let r_sec = r_tot / (n_sec as f64);
            let l_sec = l_tot_h / (n_sec as f64);
            let c_half = 0.5 * c_tot_f / (n_sec as f64);

            let mut nodes = Vec::with_capacity(n_sec + 1);
            nodes.push(port_a);
            for _ in 1..n_sec {
                nodes.push(ckt.add_node());
            }
            nodes.push(port_b);

            for k in 0..n_sec {
                ckt.add_capacitor(Some(nodes[k]), None, c_half);
                stamp_rl(ckt, nodes[k], nodes[k + 1], r_sec, l_sec);
                ckt.add_capacitor(Some(nodes[k + 1]), None, c_half);
            }
        }
    }
}

/// Runs the L-stable 2nd-order TR-BDF2 MNA transient solver for the TIA + RLC network using a
/// two-stage grid: a fine step `dt_fine_s` covering the rising edge, peak, and initial ringing
/// `[0, t_fine_s]`, followed by `dt_coarse_s` across the slow exponential tail `(t_fine_s, t_stop_s]`.
/// Because TR-BDF2 is a self-starting one-step method, changing step size at `t_fine_s` is exact
/// to second order without restart error.
#[allow(clippy::too_many_arguments)]
fn run_tia_mna_transient(
    params: &TiaPulseParams,
    in_rlc: [f64; 3],
    out_rlc: [f64; 3],
    c_fb_coup_pf: f64,
    t_fine_s: f64,
    dt_fine_s: f64,
    t_stop_s: f64,
    dt_coarse_s: f64,
) -> Result<(Vec<f64>, Vec<f64>), String> {
    let mut ckt = MnaCircuit::new();

    let n_det_src = ckt.add_node();
    if params.sensor_c_pf > 0.0 {
        ckt.add_capacitor(Some(n_det_src), None, params.sensor_c_pf * 1e-12);
    }

    let has_in_series = in_rlc[0] >= 1e-6 || in_rlc[1] * 1e-9 >= 1e-15;
    let n_det_amp = if has_in_series {
        let dst = ckt.add_node();
        stamp_mna_lumped_ladder(
            &mut ckt,
            n_det_src,
            dst,
            in_rlc[0],
            in_rlc[1] * 1e-9,
            in_rlc[2] * 1e-12,
            params.lumped_model,
        );
        dst
    } else {
        if in_rlc[2] > 0.0 {
            ckt.add_capacitor(Some(n_det_src), None, in_rlc[2] * 1e-12);
        }
        n_det_src
    };

    // High-gain inverting stage (matches `DF_TIA_FAST`, with optional finite GBW dominant pole).
    let n_raw = ckt.add_node();
    ckt.add_vcvs(
        Some(n_raw),
        None,
        None,
        Some(n_det_amp),
        params.amp_open_loop_gain,
    );

    let n_ol = if let Some(gbw_mhz) = params.amp_gbw_mhz {
        let r_ol = 10_000.0;
        let c_ol = params.amp_open_loop_gain / (2.0 * PI * gbw_mhz * 1e6 * r_ol);
        let node = ckt.add_node();
        ckt.add_resistor(Some(n_raw), Some(node), r_ol);
        ckt.add_capacitor(Some(node), None, c_ol);
        node
    } else {
        n_raw
    };

    // Unity-gain output buffer + output resistance `Rout` (default 10 Ohm).
    let n_buf = ckt.add_node();
    ckt.add_vcvs(Some(n_buf), None, Some(n_ol), None, 1.0);
    let n_vout_amp = ckt.add_node();
    ckt.add_resistor(Some(n_buf), Some(n_vout_amp), params.amp_output_r_ohm);

    // Feedback network `Rf || (Cf + C_fb_coup)` and input bias resistor `Rin = 10 Meg`.
    let cf_total_f = (params.feedback_c_pf() + c_fb_coup_pf.max(0.0)) * 1e-12;
    ckt.add_resistor(Some(n_det_amp), Some(n_vout_amp), params.feedback_r_ohm);
    ckt.add_capacitor(Some(n_det_amp), Some(n_vout_amp), cf_total_f);
    ckt.add_resistor(Some(n_det_amp), None, 10.0e6);

    // Output PCB trace parasitics connecting `n_vout_amp` → `n_vout_load`.
    let has_out_series = out_rlc[0] >= 1e-6 || out_rlc[1] * 1e-9 >= 1e-15;
    let n_vout_load = if has_out_series {
        let dst = ckt.add_node();
        stamp_mna_lumped_ladder(
            &mut ckt,
            n_vout_amp,
            dst,
            out_rlc[0],
            out_rlc[1] * 1e-9,
            out_rlc[2] * 1e-12,
            params.lumped_model,
        );
        dst
    } else {
        if out_rlc[2] > 0.0 {
            ckt.add_capacitor(Some(n_vout_amp), None, out_rlc[2] * 1e-12);
        }
        n_vout_amp
    };

    // Load resistor and optional load capacitance.
    ckt.add_resistor(Some(n_vout_load), None, params.load_r_ohm);
    if params.load_c_pf > 0.0 {
        ckt.add_capacitor(Some(n_vout_load), None, params.load_c_pf * 1e-12);
    }

    let dim = ckt.dim();
    let (g_mat, c_mat) = ckt.assemble();

    if !t_fine_s.is_finite()
        || t_fine_s < 0.0
        || !dt_fine_s.is_finite()
        || dt_fine_s <= 0.0
        || !t_stop_s.is_finite()
        || t_stop_s <= 0.0
        || !dt_coarse_s.is_finite()
        || dt_coarse_s <= 0.0
    {
        return Err(
            "MNA transient schedule must have finite positive timesteps and t_stop".to_string(),
        );
    }

    // Build two-stage schedule (fine rising-edge/peak window + coarser exponential tail).
    // Never truncate silently before `t_stop_s`: return an explicit error if `MAX_MNA_STEPS`
    // cannot cover the requested window at `(dt_fine_s, dt_coarse_s)`.
    let n_fine_f = (t_fine_s / dt_fine_s).ceil();
    if !n_fine_f.is_finite() || n_fine_f > MAX_MNA_STEPS as f64 {
        return Err(format!(
            "MNA fine-stage step count ({n_fine_f:.0}) exceeds MAX_MNA_STEPS ({MAX_MNA_STEPS})"
        ));
    }
    let n_fine = (n_fine_f as usize).max(10);
    let t_split_s = (n_fine as f64) * dt_fine_s;
    let n_coarse = if t_split_s < t_stop_s {
        let n_coarse_f = ((t_stop_s - t_split_s) / dt_coarse_s).ceil();
        let rem_steps = MAX_MNA_STEPS.saturating_sub(n_fine);
        if !n_coarse_f.is_finite() || n_coarse_f > rem_steps as f64 {
            return Err(format!(
                "MNA step budget exceeded ({n_fine} fine + {n_coarse_f:.0} coarse > MAX_MNA_STEPS={MAX_MNA_STEPS}) before reaching t_stop={t_stop_s:.3e} s"
            ));
        }
        n_coarse_f as usize
    } else {
        0
    };
    let mut stages = Vec::with_capacity(2);
    stages.push((0.0_f64, dt_fine_s, n_fine));
    if n_coarse > 0 {
        stages.push((t_split_s, dt_coarse_s, n_coarse));
    }

    let gamma = 2.0 - SQRT_2;
    let q_c = params.charge_pc * 1e-12;
    let tau_r_s = params.tau_rise_ns * 1e-9;
    let tau_f_s = params.tau_fall_ns * 1e-9;
    let rail_mv = params.rail_v * 1e3;

    let mut x = vec![0.0_f64; dim];
    let mut x_g = vec![0.0_f64; dim];
    let mut x_next = vec![0.0_f64; dim];
    let mut cx = vec![0.0_f64; dim];
    let mut gx = vec![0.0_f64; dim];
    let mut cg = vec![0.0_f64; dim];
    let mut rhs = vec![0.0_f64; dim];
    let mut m_mat = vec![0.0_f64; dim * dim];

    let mut t_ns = Vec::with_capacity(n_fine + n_coarse + 1);
    let mut v_mv = Vec::with_capacity(n_fine + n_coarse + 1);
    t_ns.push(0.0);
    v_mv.push(0.0);

    let mut global_step = 0usize;
    for (t_stage_start, dt_s, n_steps) in stages {
        // TR-BDF2 with γ = 2 - sqrt(2): single constant LHS matrix `M = G + α C` per stage.
        let alpha = 2.0 / (gamma * dt_s);
        let beta_g = 1.0 / (gamma * (1.0 - gamma) * dt_s);
        let beta_n = (1.0 - gamma) / (gamma * dt_s);

        for i in 0..(dim * dim) {
            m_mat[i] = g_mat[i] + alpha * c_mat[i];
        }
        let lu = DenseLu::factorize(dim, &m_mat)?;

        for step in 0..n_steps {
            let t0 = t_stage_start + (step as f64) * dt_s;
            let tg = t0 + gamma * dt_s;
            let t1 = t0 + dt_s;

            // Detector current source `Idet det_src 0` pulls `+i(t)` out of `n_det_src` → `b = -i(t)`.
            let i0 = bi_exp_current(t0, q_c, tau_r_s, tau_f_s);
            let ig = bi_exp_current(tg, q_c, tau_r_s, tau_f_s);
            let i1 = bi_exp_current(t1, q_c, tau_r_s, tau_f_s);

            // Stage 1 (Trapezoidal to t0 + γ dt):
            // M * x_g = α * C * x - G * x + b(t0) + b(tg)
            mat_vec_mul(dim, &c_mat, &x, &mut cx);
            mat_vec_mul(dim, &g_mat, &x, &mut gx);
            for k in 0..dim {
                rhs[k] = alpha * cx[k] - gx[k];
            }
            rhs[n_det_src] -= i0 + ig;
            lu.solve(&rhs, &mut x_g);

            // Stage 2 (BDF2 to t0 + dt):
            // M * x_next = C * (β_g * x_g - β_n * x) + b(t1)
            mat_vec_mul(dim, &c_mat, &x_g, &mut cg);
            for k in 0..dim {
                rhs[k] = beta_g * cg[k] - beta_n * cx[k];
            }
            rhs[n_det_src] -= i1;
            lu.solve(&rhs, &mut x_next);

            std::mem::swap(&mut x, &mut x_next);

            let v_out_mv = (x[n_vout_load] * 1e3).clamp(-rail_mv, rail_mv);
            if !v_out_mv.is_finite() {
                return Err(format!("non-finite MNA voltage at step {global_step}"));
            }
            t_ns.push(t1 * 1e9);
            v_mv.push(v_out_mv);
            global_step += 1;
        }
    }

    let t_end_s = t_ns.last().copied().unwrap_or(0.0) * 1e-9;
    if t_end_s < t_stop_s * (1.0 - 1e-9) {
        return Err(format!(
            "MNA transient ended early at t={t_end_s:.6e} s before t_stop={t_stop_s:.6e} s"
        ));
    }

    Ok((t_ns, v_mv))
}

/// Analytic estimate of the TIA pulse peak time `[s]` from `tau_rise`, `tau_fall`, and `bandwidth`.
fn estimate_tia_t_peak_s(params: &TiaPulseParams) -> f64 {
    let tau_r_s = params.tau_rise_ns * 1e-9;
    let tau_f_s = params.tau_fall_ns * 1e-9;
    let tau_fb_s = 1.0 / (2.0 * PI * params.bandwidth_mhz * 1e6);
    let t_peak_biexp = if (tau_f_s - tau_r_s).abs() < 1e-12 * tau_f_s.max(tau_r_s) {
        tau_r_s
    } else {
        (tau_r_s * tau_f_s / (tau_f_s - tau_r_s)) * (tau_f_s / tau_r_s).ln()
    };
    t_peak_biexp + tau_fb_s
}

/// Selects the two-stage solver schedule `(t_fine_s, dt_fine_s, dt_coarse_s)` resolving both
/// the detector rising edge and the fastest lumped RLC resonance on either the input or output net.
fn choose_tia_timesteps(
    params: &TiaPulseParams,
    in_rlc: [f64; 3],
    out_rlc: [f64; 3],
    t_stop_s: f64,
    dt_scale: f64,
) -> (f64, f64, f64) {
    let tau_r_s = params.tau_rise_ns * 1e-9;
    let tau_f_s = params.tau_fall_ns * 1e-9;
    let tau_fb_s = 1.0 / (2.0 * PI * params.bandwidth_mhz * 1e6);
    let t_peak_est = estimate_tia_t_peak_s(params);

    let t_fine_s = (4.0 * t_peak_est)
        .max(t_peak_est + 12.0e-9)
        .max(10.0 * tau_r_s)
        .min(t_stop_s);

    let mut dt_fine_base = (tau_r_s / 300.0)
        .min(tau_fb_s / 200.0)
        .clamp(0.5e-12, 50.0e-12);

    // Resolve the fastest lumped LC section on both input (`det_in`) and output (`v_out`) paths.
    let n_sec = params.lumped_model.section_count() as f64;
    for &(l_nh, c_pf, extra_c_pf) in &[
        (in_rlc[1], in_rlc[2], params.sensor_c_pf),
        (out_rlc[1], out_rlc[2], params.load_c_pf),
    ] {
        let l_sec = (l_nh * 1e-9) / n_sec;
        let c_half = (0.5 * c_pf * 1e-12) / n_sec;
        let c_min = if c_half > 1e-16 {
            c_half
        } else {
            (c_pf + extra_c_pf) * 1e-12
        };
        if l_sec > 1e-13 && c_min > 1e-16 {
            let t_res = 2.0 * PI * (l_sec * c_min).sqrt();
            if t_res > 0.0 {
                dt_fine_base = dt_fine_base.min(t_res / 40.0);
            }
        }
    }

    // Reserve distinct step budgets for the fine edge stage and coarse tail stage so that
    // dt, dt/2, and dt/4 runs all reach `t_stop_s` within `MAX_MNA_STEPS` without truncating.
    let fine_limit = if t_fine_s >= t_stop_s {
        MAX_MNA_STEPS.saturating_sub(1)
    } else {
        (MAX_MNA_STEPS * 4) / 5
    };
    let coarse_reserved = MAX_MNA_STEPS.saturating_sub(fine_limit).max(1);

    let base_floor = (t_fine_s / ((fine_limit as f64) * 0.22)).max(0.5e-12);
    dt_fine_base = dt_fine_base.max(base_floor);

    let tail_s = (t_stop_s - t_fine_s).max(0.0);
    let coarse_base_floor = if tail_s > 0.0 {
        tail_s / ((coarse_reserved as f64) * 0.22)
    } else {
        dt_fine_base
    };
    let dt_coarse_base = (tau_f_s / 160.0)
        .min((t_stop_s / 400.0).max(dt_fine_base))
        .max(dt_fine_base)
        .max(coarse_base_floor);

    let scale = dt_scale.clamp(0.05, 4.0);
    let fine_cap = (t_fine_s / ((fine_limit.saturating_sub(1).max(1)) as f64)).max(0.1e-12);
    let dt_fine_s = (dt_fine_base * scale).max(fine_cap);

    let n_fine_est = ((t_fine_s / dt_fine_s).ceil() as usize).max(10);
    let t_split_s = (n_fine_est as f64) * dt_fine_s;
    let dt_coarse_s = if t_split_s < t_stop_s {
        let rem_steps = MAX_MNA_STEPS.saturating_sub(n_fine_est).max(1);
        let coarse_cap = (t_stop_s - t_split_s) / ((rem_steps.saturating_sub(1).max(1)) as f64);
        (dt_coarse_base * scale).max(dt_fine_s).max(coarse_cap)
    } else {
        (dt_coarse_base * scale).max(dt_fine_s)
    };

    (t_fine_s, dt_fine_s, dt_coarse_s)
}

/// Builds a deterministic parameter-only sampling grid `[ns]` with <= 25–50 ps spacing across the
/// rising edge and zoomed peak window, plus a compact tail representation. Depending only on
/// `params` ensures 2-layer and 4-layer reports share identical sample timestamps.
fn sample_pulse_grid_ns(params: &TiaPulseParams, t_stop_s: f64) -> Vec<f64> {
    let t_stop_ns = t_stop_s * 1e9;
    let t_peak_ns = estimate_tia_t_peak_s(params) * 1e9;
    let t_edge_ns = (2.0 * t_peak_ns)
        .max(6.0 * params.tau_rise_ns)
        .min(t_stop_ns);
    let t_zoom_ns = (4.5 * t_peak_ns)
        .max(t_peak_ns + 16.0)
        .clamp(t_edge_ns, t_stop_ns);

    let mut out = Vec::with_capacity(960);
    out.push(0.0);

    // Region 1: rising edge & peak neighbourhood (target <= 25 ps, guaranteed <= 50 ps on normal pulses).
    if t_edge_ns > 0.0 {
        let n1 = ((t_edge_ns / 0.025).ceil() as usize).clamp(40, 1200);
        for k in 1..=n1 {
            out.push(t_edge_ns * (k as f64) / (n1 as f64));
        }
    }

    // Region 2: zoomed plot window after peak (target <= 50 ps).
    if t_zoom_ns > t_edge_ns + 1e-9 {
        let span = t_zoom_ns - t_edge_ns;
        let n2 = ((span / 0.050).ceil() as usize).clamp(20, 600);
        for k in 1..=n2 {
            out.push(t_edge_ns + span * (k as f64) / (n2 as f64));
        }
    }

    // Region 3: slow exponential decay tail.
    if t_stop_ns > t_zoom_ns + 1e-9 {
        let span = t_stop_ns - t_zoom_ns;
        let n3 = 160usize;
        for k in 1..=n3 {
            out.push(t_zoom_ns + span * (k as f64) / (n3 as f64));
        }
    }

    out
}

/// Linearly interpolates two waveforms `(a_src, b_src)` sampled on monotonically increasing
/// `t_src` onto monotonically increasing target timestamps `t_dst`.
fn interpolate_pair(
    t_src: &[f64],
    a_src: &[f64],
    b_src: &[f64],
    t_dst: &[f64],
) -> (Vec<f64>, Vec<f64>, Vec<f64>) {
    if t_src.is_empty() || t_dst.is_empty() {
        return (Vec::new(), Vec::new(), Vec::new());
    }
    let mut ot = Vec::with_capacity(t_dst.len());
    let mut oa = Vec::with_capacity(t_dst.len());
    let mut ob = Vec::with_capacity(t_dst.len());
    let last = t_src.len() - 1;
    let mut idx = 0usize;

    for &tq in t_dst {
        while idx + 1 < t_src.len() && t_src[idx + 1] < tq {
            idx += 1;
        }
        ot.push(tq);
        if idx >= last {
            oa.push(a_src[last]);
            ob.push(b_src[last]);
        } else {
            let dt = t_src[idx + 1] - t_src[idx];
            let frac = if dt.abs() > 1e-15 {
                ((tq - t_src[idx]) / dt).clamp(0.0, 1.0)
            } else {
                0.0
            };
            oa.push(a_src[idx] + frac * (a_src[idx + 1] - a_src[idx]));
            ob.push(b_src[idx] + frac * (b_src[idx + 1] - b_src[idx]));
        }
    }

    (ot, oa, ob)
}

/// Simulates baseline (ideal) vs. PCB-parasitic TIA transient pulse response using the built-in
/// TR-BDF2 MNA solver and generates a complete [`TiaPulseImpactReport`].
pub fn simulate_tia_pulse_impact(
    extraction: &ParasiticExtraction,
    params: &TiaPulseParams,
) -> Result<TiaPulseImpactReport, Vec<DfError>> {
    simulate_tia_pulse_impact_with_dt_scale(extraction, params, 1.0)
}

fn simulate_tia_pulse_impact_with_dt_scale(
    extraction: &ParasiticExtraction,
    params: &TiaPulseParams,
    dt_scale: f64,
) -> Result<TiaPulseImpactReport, Vec<DfError>> {
    let issues = params.issues();
    if !issues.is_empty() {
        return Err(issues);
    }

    let in_rlc = extraction
        .net(&params.input_net)
        .map(|n| {
            let r = if extraction.config.use_ac_resistance_in_spice {
                n.total_r_ac_ohm
            } else {
                n.total_r_dc_ohm
            };
            [r, n.total_l_nh, n.total_c_pf]
        })
        .unwrap_or([0.0, 0.0, 0.0]);

    let out_rlc = extraction
        .net(&params.output_net)
        .map(|n| {
            let r = if extraction.config.use_ac_resistance_in_spice {
                n.total_r_ac_ohm
            } else {
                n.total_r_dc_ohm
            };
            [r, n.total_l_nh, n.total_c_pf]
        })
        .unwrap_or([0.0, 0.0, 0.0]);

    let c_fb_coup_pf = extraction.coupling_pf(&params.input_net, &params.output_net);

    let tau_r_s = params.tau_rise_ns * 1e-9;
    let tau_f_s = params.tau_fall_ns * 1e-9;
    let t_stop_s = (8.0 * tau_f_s + 5.0 * tau_r_s).clamp(50e-9, 20e-6);

    let (t_fine_s, dt_fine_s, dt_coarse_s) =
        choose_tia_timesteps(params, in_rlc, out_rlc, t_stop_s, dt_scale);

    let (t_base, v_base) = run_tia_mna_transient(
        params,
        [0.0; 3],
        [0.0; 3],
        0.0,
        t_fine_s,
        dt_fine_s,
        t_stop_s,
        dt_coarse_s,
    )
    .map_err(|m| vec![DfError::invalid("mna.baseline", m)])?;
    let (_t_par, v_par) = run_tia_mna_transient(
        params,
        in_rlc,
        out_rlc,
        c_fb_coup_pf,
        t_fine_s,
        dt_fine_s,
        t_stop_s,
        dt_coarse_s,
    )
    .map_err(|m| vec![DfError::invalid("mna.parasitic", m)])?;

    let rail_mv = params.rail_v * 1e3;
    let prelim_peak = v_base.iter().copied().fold(0.0_f64, |a, v| a.max(v.abs()));
    let threshold_mv = prelim_peak * params.threshold_fraction;

    let baseline = analyze_waveform_metrics(&t_base, &v_base, threshold_mv, None, rail_mv);
    let parasitic = analyze_waveform_metrics(
        &t_base,
        &v_par,
        threshold_mv,
        Some(baseline.peak_mv),
        rail_mv,
    );

    let delta_peak_pct = if baseline.peak_mv > 1e-9 {
        100.0 * (parasitic.peak_mv - baseline.peak_mv) / baseline.peak_mv
    } else {
        0.0
    };
    let delta_t_peak_ns = parasitic.t_peak_ns - baseline.t_peak_ns;
    let delta_rise_time_ns = parasitic.rise_time_10_90_ns - baseline.rise_time_10_90_ns;
    let delta_rise_time_pct = if baseline.rise_time_10_90_ns > 1e-9 {
        100.0 * delta_rise_time_ns / baseline.rise_time_10_90_ns
    } else {
        0.0
    };
    let delta_fwhm_ns = parasitic.fwhm_ns - baseline.fwhm_ns;
    let timing_shift_ps = match (baseline.t_threshold_ns, parasitic.t_threshold_ns) {
        (Some(tb), Some(tp)) => Some((tp - tb) * 1e3),
        _ => None,
    };
    let cfd_shift_ps = match (baseline.t_cfd_50_ns, parasitic.t_cfd_50_ns) {
        (Some(tb), Some(tp)) => Some((tp - tb) * 1e3),
        _ => None,
    };
    let jitter_multiplier = if parasitic.slew_rate_mv_per_ns > 1e-9 {
        baseline.slew_rate_mv_per_ns / parasitic.slew_rate_mv_per_ns
    } else {
        1.0
    };
    let area_ratio = if baseline.area_mv_ns.abs() > 1e-9 {
        parasitic.area_mv_ns / baseline.area_mv_ns
    } else {
        1.0
    };

    let nominal_cf_pf = params.feedback_c_pf();
    let effective_cf_pf = nominal_cf_pf + c_fb_coup_pf;
    let effective_bw_mhz = 1.0e6 / (2.0 * PI * params.feedback_r_ohm * effective_cf_pf);
    let delta_bw_pct = 100.0 * (effective_bw_mhz - params.bandwidth_mhz) / params.bandwidth_mhz;

    let max_cfd_ps = cfd_shift_ps.map(f64::abs).unwrap_or(0.0);
    let severity = if delta_peak_pct.abs() < 1.0
        && delta_rise_time_pct.abs() < 5.0
        && parasitic.undershoot_pct < 1.0
        && parasitic.overshoot_pct < 1.0
        && max_cfd_ps < 50.0
    {
        ParasiticImpactSeverity::Negligible
    } else if delta_peak_pct.abs() < 5.0
        && delta_rise_time_pct.abs() < 15.0
        && parasitic.undershoot_pct < 5.0
        && parasitic.overshoot_pct < 5.0
    {
        ParasiticImpactSeverity::Moderate
    } else {
        ParasiticImpactSeverity::Significant
    };

    let (recommendations_tr, recommendations_en) = build_tia_recommendations(
        extraction,
        params,
        in_rlc,
        out_rlc,
        c_fb_coup_pf,
        delta_peak_pct,
        delta_rise_time_pct,
        parasitic.overshoot_pct,
        parasitic.undershoot_pct,
        severity,
        max_cfd_ps,
    );

    let sample_grid = sample_pulse_grid_ns(params, t_stop_s);
    let (sample_t_ns, sample_baseline_mv, sample_parasitic_mv) =
        interpolate_pair(&t_base, &v_base, &v_par, &sample_grid);

    Ok(TiaPulseImpactReport {
        board_name: extraction.board_name.clone(),
        solver_backend: "built-in-tr-bdf2-mna".to_string(),
        tia_params: params.clone(),
        input_net_rlc: in_rlc,
        output_net_rlc: out_rlc,
        feedback_coupling_c_pf: c_fb_coup_pf,
        nominal_cf_pf,
        effective_cf_pf,
        effective_bw_mhz,
        delta_bw_pct,
        threshold_mv,
        baseline,
        parasitic,
        delta_peak_pct,
        delta_t_peak_ns,
        delta_rise_time_ns,
        delta_rise_time_pct,
        delta_fwhm_ns,
        timing_shift_ps,
        cfd_shift_ps,
        jitter_multiplier,
        area_ratio,
        severity,
        recommendations_tr,
        recommendations_en,
        sample_t_ns,
        sample_baseline_mv,
        sample_parasitic_mv,
        spice_verification: None,
    })
}

#[allow(clippy::too_many_arguments)]
fn build_tia_recommendations(
    extraction: &ParasiticExtraction,
    params: &TiaPulseParams,
    in_rlc: [f64; 3],
    out_rlc: [f64; 3],
    c_fb_coup_pf: f64,
    delta_peak_pct: f64,
    delta_rise_time_pct: f64,
    overshoot_pct: f64,
    undershoot_pct: f64,
    severity: ParasiticImpactSeverity,
    max_cfd_ps: f64,
) -> (Vec<String>, Vec<String>) {
    let mut tr = Vec::new();
    let mut en = Vec::new();

    let cf_nom = params.feedback_c_pf();
    if c_fb_coup_pf > 0.05 * cf_nom {
        tr.push(format!(
            "`{}` ↔ `{}` arasındaki parazitik geri besleme kapasitesi ({c_fb_coup_pf:.3} pF) nominal C_f ({cf_nom:.3} pF) değerinin %{:.1}'ini aşıyor: iki izi paralel yürütmeyin ve aralarına toprak koruma izi (guard trace) koyun.",
            params.input_net,
            params.output_net,
            100.0 * c_fb_coup_pf / cf_nom
        ));
        en.push(format!(
            "Parasitic feedback coupling between `{}` and `{}` ({c_fb_coup_pf:.3} pF) exceeds {:.1}% of nominal C_f ({cf_nom:.3} pF): avoid parallel routing and insert a grounded guard trace.",
            params.input_net,
            params.output_net,
            100.0 * c_fb_coup_pf / cf_nom
        ));
    }

    if in_rlc[1] > 10.0 || overshoot_pct >= 2.0 || undershoot_pct >= 2.0 {
        tr.push(format!(
            "`{}` giriş hattı indüktansı ({:.2} nH) darbe tepesinde çınlama/aşma (aşma %{overshoot_pct:.2}, alt aşma %{undershoot_pct:.2}) riskini artırıyor: SiPM anodunu TIA eviren girişine (< 10 mm) yaklaştırın veya küçük seri sönümleme direnci (5–22 Ω) ekleyin.",
            params.input_net, in_rlc[1]
        ));
        en.push(format!(
            "Input trace inductance on `{}` ({:.2} nH) promotes ringing (overshoot {overshoot_pct:.2}%, undershoot {undershoot_pct:.2}%): shorten the SiPM-to-TIA summing node (< 10 mm) or add a small series damping resistor (5–22 Ohm).",
            params.input_net, in_rlc[1]
        ));
    }

    if extraction.copper_layers <= 2 && (in_rlc[1] > 8.0 || c_fb_coup_pf > 0.05) {
        tr.push(
            "2 katmanlı 1.6 mm FR-4 yığınında dönüş düzlemi uzaklığı (1.5 mm) yüksek iz indüktansı ve yan-komşu kuplajı büyütüyor; 4 katmanlı yığına (0.20 mm prepreg + kesintisiz In1.GND) geçiş L' ve kuplajı belirgin biçimde azaltır."
                .to_string(),
        );
        en.push(
            "A 2-layer 1.6 mm FR-4 stackup has a distant return plane (1.5 mm), elevating inductance and lateral crosstalk; moving to a 4-layer stackup (0.20 mm prepreg over continuous In1.GND) substantially reduces L' and coupling."
                .to_string(),
        );
    }

    if out_rlc[2] > 5.0 || delta_rise_time_pct.abs() >= 10.0 || delta_peak_pct.abs() >= 3.0 {
        tr.push(format!(
            "`{}` çıkış hattı parazitik yükü (C={:.2} pF, L={:.2} nH) yükselme süresini %{delta_rise_time_pct:+.2} ve tepeyi %{delta_peak_pct:+.2} etkiliyor: çıkış yolunu kısaltın ve 50 Ω kaynak sonlandırma direncini TIA çıkış pinine hemen bitişik yerleştirin.",
            params.output_net, out_rlc[2], out_rlc[1]
        ));
        en.push(format!(
            "Output trace load on `{}` (C={:.2} pF, L={:.2} nH) shifts rise time by {delta_rise_time_pct:+.2}% and peak by {delta_peak_pct:+.2}%: shorten the output run and place the 50 Ohm series termination adjacent to the TIA output pin.",
            params.output_net, out_rlc[2], out_rlc[1]
        ));
    }

    if tr.is_empty() && severity != ParasiticImpactSeverity::Negligible {
        // no single layout rule fired, but the summed effect is above the negligible band:
        // say so instead of calling it negligible
        tr.push(format!(
            "Tek bir yerleşim kuralı tetiklenmedi, ancak toplam etki ihmal edilebilir sınırın üzerinde (tepe %{delta_peak_pct:+.2}, yükselme %{delta_rise_time_pct:+.2}, aşma %{overshoot_pct:.2}, CFD {max_cfd_ps:.0} ps): bu kaymanın zamanlama bütçesine sığdığını kontrol edin."
        ));
        en.push(format!(
            "No single layout rule fired, but the combined effect is above the negligible band (peak {delta_peak_pct:+.2}%, rise {delta_rise_time_pct:+.2}%, overshoot {overshoot_pct:.2}%, CFD {max_cfd_ps:.0} ps): check that this shift fits the timing budget."
        ));
    }

    if tr.is_empty() {
        tr.push(
            "Çıkarılan PCB parazitiklerinin TIA darbe tepesi, yükselme süresi ve zamanlama üzerindeki etkisi ihmal edilebilir sınırlar içindedir; mevcut yerleşim ve yığın uygundur."
                .to_string(),
        );
        en.push(
            "Extracted PCB parasitics have negligible impact on TIA peak amplitude, rise time, and timing; the current layout and stackup are suitable."
                .to_string(),
        );
    }

    (tr, en)
}

impl TiaPulseImpactReport {
    /// Attaches an external SPICE (`ngspice`/`LTspice`) cross-verification result.
    pub fn attach_spice_verification(&mut self, verification: SpiceVerificationResult) {
        self.spice_verification = Some(verification);
    }

    /// Serializes extraction + TIA impact report as pretty-printed `.dfpar.json`.
    pub fn to_file_json_pretty(&self, extraction: &ParasiticExtraction) -> Result<String, String> {
        let file = ParasiticReportFile {
            schema_version: PCB_PARASITIC_SCHEMA_VERSION.to_string(),
            extraction: extraction.clone(),
            tia_impact: self.clone(),
        };
        let mut s = serde_json::to_string_pretty(&file)
            .map_err(|e| format!("Failed serializing PCB parasitic report: {e}"))?;
        s.push('\n');
        Ok(s)
    }

    /// Parses and validates a standalone `.dfpar.json` report file.
    pub fn from_file_json(text: &str) -> Result<ParasiticReportFile, String> {
        let file: ParasiticReportFile =
            serde_json::from_str(text).map_err(|e| format!("Invalid .dfpar.json file: {e}"))?;
        if file.schema_version != PCB_PARASITIC_SCHEMA_VERSION {
            return Err(format!(
                "schema_version: unsupported PCB parasitic schema_version '{}' \
                 (expected '{PCB_PARASITIC_SCHEMA_VERSION}')",
                file.schema_version
            ));
        }
        Ok(file)
    }

    /// Renders a comprehensive Turkish Markdown report including extracted net R/L/C table,
    /// TIA pulse-shape impact comparison, optional SPICE verification, and recommendations.
    pub fn to_markdown_tr(&self, extraction: &ParasiticExtraction) -> String {
        let mut out = String::new();
        let _ = writeln!(
            out,
            "# PCB Parazitik Çıkarma ve TIA Darbe Şekli Etki Raporu — {}\n",
            self.board_name
        );
        let _ = writeln!(
            out,
            "- **Katman yığını:** {} bakır katmanı · toplam kalınlık `{:.2} mm` · çalışma sıcaklığı `{:.1} °C` · değerlendirme frekansı `{:.1} MHz`",
            extraction.copper_layers,
            extraction.total_thickness_mm,
            extraction.config.temperature_c,
            extraction.config.eval_frequency_hz * 1e-6
        );
        let _ = writeln!(
            out,
            "- **Bakır özdirenç / deri derinliği:** `ρ = {:.3e} Ω·m` · `δ = {:.2} µm`",
            extraction.copper_resistivity_ohm_m, extraction.skin_depth_um
        );
        let _ = writeln!(
            out,
            "- **TIA modeli:** `R_f = {:.1} Ω`, `BW = {:.1} MHz` (`C_f = {:.3} pF`), `Q = {:.2} pC`, `τ_r = {:.2} ns`, `τ_f = {:.1} ns`, `C_det = {:.1} pF`, `R_load = {:.1} Ω`, çözücü `{}`",
            self.tia_params.feedback_r_ohm,
            self.tia_params.bandwidth_mhz,
            self.nominal_cf_pf,
            self.tia_params.charge_pc,
            self.tia_params.tau_rise_ns,
            self.tia_params.tau_fall_ns,
            self.tia_params.sensor_c_pf,
            self.tia_params.load_r_ohm,
            self.solver_backend
        );
        let _ = writeln!(
            out,
            "- **Genel değerlendirme:** **{}**\n",
            self.severity.label_tr()
        );

        let _ = writeln!(out, "## 1. Net bazlı çıkarılan parazitik tablosu\n");
        let _ = writeln!(
            out,
            "| Net | Sınıf | Uzunluk (mm) | İz / Via | R_dc (mΩ) | R_ac (mΩ) | L (nH) | C_top (pF) | Z_0 (Ω) | Gecikme (ps) | I_max (A) |"
        );
        let _ = writeln!(
            out,
            "|---|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|"
        );
        for net in &extraction.nets {
            let amp_str = net
                .min_ampacity_a
                .map(|a| format!("{a:.2}"))
                .unwrap_or_else(|| "—".to_string());
            let _ = writeln!(
                out,
                "| `{}` | `{}` | {:.2} | {} / {} | {:.2} | {:.2} | {:.3} | {:.3} | {:.1} | {:.1} | {} |",
                net.name,
                net.net_class,
                net.total_length_mm,
                net.segment_count,
                net.via_count,
                net.total_r_dc_ohm * 1e3,
                net.total_r_ac_ohm * 1e3,
                net.total_l_nh,
                net.total_c_pf,
                net.effective_z0_ohm,
                net.total_delay_ps,
                amp_str
            );
        }
        let _ = writeln!(out);

        let _ = writeln!(
            out,
            "## 2. TIA darbe şekline etkisi (temel vs parazitikli)\n"
        );
        let _ = writeln!(
            out,
            "- Giriş hattı (`{}`): `R = {:.3} Ω`, `L = {:.3} nH`, `C = {:.3} pF`",
            self.tia_params.input_net,
            self.input_net_rlc[0],
            self.input_net_rlc[1],
            self.input_net_rlc[2]
        );
        let _ = writeln!(
            out,
            "- Çıkış hattı (`{}`): `R = {:.3} Ω`, `L = {:.3} nH`, `C = {:.3} pF`",
            self.tia_params.output_net,
            self.output_net_rlc[0],
            self.output_net_rlc[1],
            self.output_net_rlc[2]
        );
        let _ = writeln!(
            out,
            "- Geri besleme kuplajı (`{}` ↔ `{}`): `C_fb,par = {:.4} pF` → `C_f,eff = {:.4} pF`, `BW_eff = {:.2} MHz` (`{:+.2}%`)\n",
            self.tia_params.input_net,
            self.tia_params.output_net,
            self.feedback_coupling_c_pf,
            self.effective_cf_pf,
            self.effective_bw_mhz,
            self.delta_bw_pct
        );

        let _ = writeln!(out, "| Metrik | Temel (ideal) | Parazitikli | Fark |");
        let _ = writeln!(out, "|---|---:|---:|---:|");
        let _ = writeln!(
            out,
            "| Tepe genliği (mV) | {:.3} | {:.3} | {:+.3}% |",
            self.baseline.peak_mv, self.parasitic.peak_mv, self.delta_peak_pct
        );
        let _ = writeln!(
            out,
            "| Tepe zamanı t_peak (ns) | {:.3} | {:.3} | {:+.3} ns |",
            self.baseline.t_peak_ns, self.parasitic.t_peak_ns, self.delta_t_peak_ns
        );
        let _ = writeln!(
            out,
            "| Yükselme süresi %10–%90 (ns) | {:.3} | {:.3} | {:+.3} ns ({:+.2}%) |",
            self.baseline.rise_time_10_90_ns,
            self.parasitic.rise_time_10_90_ns,
            self.delta_rise_time_ns,
            self.delta_rise_time_pct
        );
        let _ = writeln!(
            out,
            "| Düşme süresi %90–%10 (ns) | {:.3} | {:.3} | {:+.3} ns |",
            self.baseline.fall_time_90_10_ns,
            self.parasitic.fall_time_90_10_ns,
            self.parasitic.fall_time_90_10_ns - self.baseline.fall_time_90_10_ns
        );
        let _ = writeln!(
            out,
            "| Darbe genişliği FWHM (ns) | {:.3} | {:.3} | {:+.3} ns |",
            self.baseline.fwhm_ns, self.parasitic.fwhm_ns, self.delta_fwhm_ns
        );
        let _ = writeln!(
            out,
            "| Aşma / Alt aşma (%) | {:.2}% / {:.2}% | {:.2}% / {:.2}% | — |",
            self.baseline.overshoot_pct,
            self.baseline.undershoot_pct,
            self.parasitic.overshoot_pct,
            self.parasitic.undershoot_pct
        );
        let timing_str = self
            .timing_shift_ps
            .map(|ps| format!("{ps:+.1} ps"))
            .unwrap_or_else(|| "—".to_string());
        let cfd_str = self
            .cfd_shift_ps
            .map(|ps| format!("{ps:+.1} ps"))
            .unwrap_or_else(|| "—".to_string());
        let _ = writeln!(
            out,
            "| Öncül kenar eşiği ({:.1} mV) kayması | — | — | {} |",
            self.threshold_mv, timing_str
        );
        let _ = writeln!(out, "| CFD %50 zamanlama kayması | — | — | {} |", cfd_str);
        let _ = writeln!(
            out,
            "| Eğim (mV/ns) / Jitter çarpanı | {:.2} | {:.2} | ×{:.4} |",
            self.baseline.slew_rate_mv_per_ns,
            self.parasitic.slew_rate_mv_per_ns,
            self.jitter_multiplier
        );
        let _ = writeln!(
            out,
            "| Darbe alanı (mV·ns) / Yük korunumu | {:.2} | {:.2} | {:.4} |\n",
            self.baseline.area_mv_ns, self.parasitic.area_mv_ns, self.area_ratio
        );

        let _ = writeln!(
            out,
            "## 3. Dış SPICE (ngspice / LTspice) çapraz doğrulaması\n"
        );
        if let Some(sv) = &self.spice_verification {
            let _ = writeln!(
                out,
                "- **Motor:** `{}` · **Deck SHA-256:** `{}`",
                sv.engine_used, sv.deck_sha256
            );
            let _ = writeln!(
                out,
                "- **SPICE tepe:** temel `{:.3} mV` → parazitikli `{:.3} mV` (`{:+.3}%`)",
                sv.baseline_peak_mv, sv.parasitic_peak_mv, sv.delta_peak_pct
            );
            let _ = writeln!(
                out,
                "- **SPICE %10–%90 yükselme süresi:** temel `{:.3} ns` → parazitikli `{:.3} ns`",
                sv.baseline_rise_time_10_90_ns, sv.parasitic_rise_time_10_90_ns
            );
            let _ = writeln!(
                out,
                "- **Yerleşik TR-BDF2 MNA vs SPICE tepe sapması:** temel `{:.3}%`, parazitikli `{:.3}%`\n",
                sv.mna_vs_spice_baseline_peak_err_pct, sv.mna_vs_spice_parasitic_peak_err_pct
            );
        } else {
            let _ = writeln!(
                out,
                "Dış SPICE (ngspice / LTspice) çapraz koşusu bu rapora eklenmedi (**ÖLÇÜLMEDİ**).\n"
            );
        }

        let _ = writeln!(out, "## 4. Tasarım önerileri\n");
        for rec in &self.recommendations_tr {
            let _ = writeln!(out, "- {rec}");
        }
        out
    }

    /// Renders an English Markdown summary report.
    pub fn to_markdown_en(&self, extraction: &ParasiticExtraction) -> String {
        let mut out = String::new();
        let _ = writeln!(
            out,
            "# PCB Parasitic Extraction & TIA Pulse-Shape Impact Report — {}\n",
            self.board_name
        );
        let _ = writeln!(
            out,
            "- **Stackup:** {} copper layers · thickness `{:.2} mm` · T = `{:.1} °C` · f_eval = `{:.1} MHz`",
            extraction.copper_layers,
            extraction.total_thickness_mm,
            extraction.config.temperature_c,
            extraction.config.eval_frequency_hz * 1e-6
        );
        let _ = writeln!(
            out,
            "- **Assessment:** **{}** · solver `{}`\n",
            self.severity.label_en(),
            self.solver_backend
        );
        let _ = writeln!(out, "| Metric | Baseline | Parasitic | Delta |");
        let _ = writeln!(out, "|---|---:|---:|---:|");
        let _ = writeln!(
            out,
            "| Peak amplitude (mV) | {:.3} | {:.3} | {:+.3}% |",
            self.baseline.peak_mv, self.parasitic.peak_mv, self.delta_peak_pct
        );
        let _ = writeln!(
            out,
            "| Rise time 10-90% (ns) | {:.3} | {:.3} | {:+.3} ns ({:+.2}%) |",
            self.baseline.rise_time_10_90_ns,
            self.parasitic.rise_time_10_90_ns,
            self.delta_rise_time_ns,
            self.delta_rise_time_pct
        );
        let _ = writeln!(
            out,
            "| FWHM (ns) | {:.3} | {:.3} | {:+.3} ns |",
            self.baseline.fwhm_ns, self.parasitic.fwhm_ns, self.delta_fwhm_ns
        );
        let _ = writeln!(
            out,
            "| Overshoot / Undershoot (%) | {:.2}% / {:.2}% | {:.2}% / {:.2}% | — |",
            self.baseline.overshoot_pct,
            self.baseline.undershoot_pct,
            self.parasitic.overshoot_pct,
            self.parasitic.undershoot_pct
        );
        let _ = writeln!(
            out,
            "| Effective TIA BW (MHz) | {:.2} | {:.2} | {:+.2}% |\n",
            self.tia_params.bandwidth_mhz, self.effective_bw_mhz, self.delta_bw_pct
        );
        if let Some(sv) = &self.spice_verification {
            let _ = writeln!(
                out,
                "External SPICE (`{}`): baseline `{:.3} mV`, parasitic `{:.3} mV` (MNA err `{:.3}%` / `{:.3}%`).\n",
                sv.engine_used,
                sv.baseline_peak_mv,
                sv.parasitic_peak_mv,
                sv.mna_vs_spice_baseline_peak_err_pct,
                sv.mna_vs_spice_parasitic_peak_err_pct
            );
        } else {
            let _ = writeln!(out, "External SPICE verification: NOT EVALUATED.\n");
        }
        for rec in &self.recommendations_en {
            let _ = writeln!(out, "- {rec}");
        }
        out
    }
}

// ---------------------------------------------------------------------------
// Ready-to-use SiPM + Fast TIA parasitic benchmark fixture
// ---------------------------------------------------------------------------

/// Complete 2-layer vs. 4-layer SiPM + Fast TIA parasitic benchmark bundle.
#[derive(Debug, Clone)]
pub struct SipmTiaParasiticBenchmark {
    pub board_2layer: Board,
    pub board_4layer: Board,
    pub placement: Placement,
    pub routed_2layer: RoutedBoard,
    pub routed_4layer: RoutedBoard,
    pub extraction_2layer: ParasiticExtraction,
    pub extraction_4layer: ParasiticExtraction,
    pub impact_2layer: TiaPulseImpactReport,
    pub impact_4layer: TiaPulseImpactReport,
}

/// Routes the LYSO SiPM + Fast TIA carrier on both the standard 2-layer FR-4 stackup and a
/// 4-layer FR-4 stackup (`0.20 mm` prepreg over `In1.GND`), extracts parasitics for both,
/// and evaluates TIA pulse-shape impact under identical front-end parameters.
pub fn sipm_tia_parasitic_benchmark(
    config: &ParasiticConfig,
    tia_params: &TiaPulseParams,
) -> Result<SipmTiaParasiticBenchmark, Vec<DfError>> {
    let board_2layer = sipm_tia_carrier_board()?;
    let placement = sipm_tia_carrier_placement_template()?;

    let mut cfg_4l = board_2layer.config().clone();
    cfg_4l.name = "LYSO SiPM + Fast TIA 4-Layer Carrier".to_string();
    cfg_4l.stackup = standard_4layer_fr4_stackup();
    let board_4layer = Board::new(cfg_4l)?;

    let routed_2layer = route_board(&board_2layer, &placement, &RouterConfig::astar())?;
    let mut cfg_route_4l = RouterConfig::astar();
    cfg_route_4l.routable_layers = vec![0, 3];
    let routed_4layer = route_board(&board_4layer, &placement, &cfg_route_4l)?;

    let extraction_2layer = extract_parasitics(&board_2layer, &placement, &routed_2layer, config)?;
    let extraction_4layer = extract_parasitics(&board_4layer, &placement, &routed_4layer, config)?;

    let impact_2layer = simulate_tia_pulse_impact(&extraction_2layer, tia_params)?;
    let impact_4layer = simulate_tia_pulse_impact(&extraction_4layer, tia_params)?;

    Ok(SipmTiaParasiticBenchmark {
        board_2layer,
        board_4layer,
        placement,
        routed_2layer,
        routed_4layer,
        extraction_2layer,
        extraction_4layer,
        impact_2layer,
        impact_4layer,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tia_cfd_and_le_timing_shifts_converge_under_dt_halving() {
        let cfg = ParasiticConfig::default();
        let board_2l = sipm_tia_carrier_board().expect("2-layer carrier");
        let placement = sipm_tia_carrier_placement_template().expect("placement");
        let mut cfg_4l = board_2l.config().clone();
        cfg_4l.stackup = standard_4layer_fr4_stackup();
        let board_4l = Board::new(cfg_4l).expect("4-layer carrier");

        let routed_2l = route_board(&board_2l, &placement, &RouterConfig::astar()).expect("2L");
        let mut r4 = RouterConfig::astar();
        r4.routable_layers = vec![0, 3];
        let routed_4l = route_board(&board_4l, &placement, &r4).expect("4L");

        let ext_2l = extract_parasitics(&board_2l, &placement, &routed_2l, &cfg).expect("ext 2L");
        let ext_4l = extract_parasitics(&board_4l, &placement, &routed_4l, &cfg).expect("ext 4L");

        let param_sets = [
            ("default", TiaPulseParams::default()),
            (
                "sipm_45pf_1ghz",
                TiaPulseParams {
                    sensor_c_pf: 45.0,
                    amp_gbw_mhz: Some(1000.0),
                    ..TiaPulseParams::default()
                },
            ),
        ];

        for (tag, tia) in &param_sets {
            for (board_tag, ext) in [("2layer", &ext_2l), ("4layer", &ext_4l)] {
                let r1 = simulate_tia_pulse_impact_with_dt_scale(ext, tia, 1.0).expect("dt");
                let r2 = simulate_tia_pulse_impact_with_dt_scale(ext, tia, 0.5).expect("dt/2");
                let r4 = simulate_tia_pulse_impact_with_dt_scale(ext, tia, 0.25).expect("dt/4");

                let le1 = r1.timing_shift_ps.expect("le dt");
                let le2 = r2.timing_shift_ps.expect("le dt/2");
                let le4 = r4.timing_shift_ps.expect("le dt/4");
                let cfd1 = r1.cfd_shift_ps.expect("cfd dt");
                let cfd2 = r2.cfd_shift_ps.expect("cfd dt/2");
                let cfd4 = r4.cfd_shift_ps.expect("cfd dt/4");

                assert!(
                    (le1 - le2).abs() < 1.0 && (le2 - le4).abs() < 1.0 && (le1 - le4).abs() < 1.0,
                    "[{tag}/{board_tag}] LE timing shift did not converge within 1 ps: \
                     dt={le1:.4} ps, dt/2={le2:.4} ps, dt/4={le4:.4} ps"
                );
                assert!(
                    (cfd1 - cfd2).abs() < 1.0
                        && (cfd2 - cfd4).abs() < 1.0
                        && (cfd1 - cfd4).abs() < 1.0,
                    "[{tag}/{board_tag}] CFD timing shift did not converge within 1 ps: \
                     dt={cfd1:.4} ps, dt/2={cfd2:.4} ps, dt/4={cfd4:.4} ps"
                );

                // Plot waveform must keep <= 50 ps (0.05 ns) resolution across the entire rising edge.
                let t_peak = r1.baseline.t_peak_ns.max(r1.parasitic.t_peak_ns);
                let mut edge_samples = 0usize;
                for w in r1.sample_t_ns.windows(2) {
                    if w[1] <= t_peak {
                        let dt_ns = w[1] - w[0];
                        assert!(
                            dt_ns > 0.0 && dt_ns <= 0.050001,
                            "[{tag}/{board_tag}] rising-edge sample spacing {dt_ns:.4} ns > 0.05 ns at t={:.3} ns",
                            w[1]
                        );
                        edge_samples += 1;
                    }
                }
                assert!(
                    edge_samples >= 50,
                    "[{tag}/{board_tag}] expected dense rising-edge samples, got {edge_samples}"
                );
            }
        }
    }

    #[test]
    fn run_tia_mna_transient_errors_when_step_budget_exceeded() {
        let params = TiaPulseParams {
            tau_fall_ns: 3000.0,
            ..TiaPulseParams::default()
        };

        // Coarse stage requires ~400_000 steps (> MAX_MNA_STEPS): must error, not silently truncate.
        let coarse_err = run_tia_mna_transient(
            &params, [0.0; 3], [0.0; 3], 0.0, 10.0e-9, 1.0e-12, 20.0e-6, 50.0e-12,
        )
        .expect_err("coarse step overflow must return Err instead of silently truncating");
        assert!(
            coarse_err.contains("MAX_MNA_STEPS"),
            "unexpected coarse overflow error: {coarse_err}"
        );

        // Fine stage alone exceeds MAX_MNA_STEPS: must error explicitly.
        let fine_err = run_tia_mna_transient(
            &params, [0.0; 3], [0.0; 3], 0.0, 1.0e-6, 1.0e-12, 20.0e-6, 10.0e-9,
        )
        .expect_err("fine step overflow must return Err");
        assert!(
            fine_err.contains("MAX_MNA_STEPS"),
            "unexpected fine overflow error: {fine_err}"
        );
    }

    #[test]
    fn long_tau_fall_reaches_t_stop_and_converges_under_dt_halving() {
        let board = sipm_tia_carrier_board().expect("2-layer carrier");
        let placement = sipm_tia_carrier_placement_template().expect("placement");
        let routed = route_board(&board, &placement, &RouterConfig::astar()).expect("route");
        let ext = extract_parasitics(&board, &placement, &routed, &ParasiticConfig::default())
            .expect("ext");

        // Long tau_fall (3000 ns) hits the 20 us t_stop clamp; dt, dt/2, dt/4 must all reach t_stop
        // without flat-filling the tail or corrupting fall_time / FWHM / area.
        let long_tia = TiaPulseParams {
            tau_rise_ns: 1.5,
            tau_fall_ns: 3000.0,
            ..TiaPulseParams::default()
        };
        let r1 = simulate_tia_pulse_impact_with_dt_scale(&ext, &long_tia, 1.0).expect("dt");
        let r2 = simulate_tia_pulse_impact_with_dt_scale(&ext, &long_tia, 0.5).expect("dt/2");
        let r4 = simulate_tia_pulse_impact_with_dt_scale(&ext, &long_tia, 0.25).expect("dt/4");

        let expected_fall_ns = 3000.0 * 9.0_f64.ln();
        let expected_fwhm_ns = 3000.0 * 2.0_f64.ln();
        for (label, rep) in [("dt", &r1), ("dt/2", &r2), ("dt/4", &r4)] {
            let t_last = *rep.sample_t_ns.last().expect("non-empty sample_t_ns");
            assert!(
                (t_last - 20_000.0).abs() < 1e-3,
                "[{label}] expected sample_t_ns to reach 20000 ns, got {t_last}"
            );
            // Tail must keep decaying across the final samples rather than flat-filling.
            let n = rep.sample_parasitic_mv.len();
            assert!(
                rep.sample_parasitic_mv[n - 1] < rep.sample_parasitic_mv[n - 6],
                "[{label}] parasitic tail flat-filled: v[last]={:.6}, v[last-5]={:.6}",
                rep.sample_parasitic_mv[n - 1],
                rep.sample_parasitic_mv[n - 6]
            );
            assert!(
                (rep.parasitic.fall_time_90_10_ns - expected_fall_ns).abs() / expected_fall_ns
                    < 0.03,
                "[{label}] fall_time_90_10_ns={:.2} vs expected ~{expected_fall_ns:.2}",
                rep.parasitic.fall_time_90_10_ns
            );
            assert!(
                (rep.parasitic.fwhm_ns - expected_fwhm_ns).abs() / expected_fwhm_ns < 0.03,
                "[{label}] fwhm_ns={:.2} vs expected ~{expected_fwhm_ns:.2}",
                rep.parasitic.fwhm_ns
            );
            assert!(
                (rep.area_ratio - 1.0).abs() < 0.01,
                "[{label}] area_ratio={:.5} drifted from 1.0",
                rep.area_ratio
            );
        }

        let fall_rel = (r1.parasitic.fall_time_90_10_ns - r4.parasitic.fall_time_90_10_ns).abs()
            / r4.parasitic.fall_time_90_10_ns;
        let area_rel =
            (r1.parasitic.area_mv_ns - r4.parasitic.area_mv_ns).abs() / r4.parasitic.area_mv_ns;
        assert!(
            fall_rel < 0.005,
            "fall_time_90_10_ns did not converge across dt..dt/4: rel={fall_rel:.5}"
        );
        assert!(
            area_rel < 0.005,
            "area_mv_ns did not converge across dt..dt/4: rel={area_rel:.5}"
        );

        // Extreme regimes: very long tau_fall (10 us, clamped to 20 us) and very short tau_fall
        // (0.25 ns, clamped to 50 ns) must also finish within budget at dt/4.
        for (tau_r, tau_f, expected_t_stop_ns) in [(1.5, 10_000.0, 20_000.0), (0.05, 0.25, 50.0)] {
            let p = TiaPulseParams {
                tau_rise_ns: tau_r,
                tau_fall_ns: tau_f,
                ..TiaPulseParams::default()
            };
            let rep = simulate_tia_pulse_impact_with_dt_scale(&ext, &p, 0.25)
                .expect("extreme tau_fall must succeed at dt/4");
            let t_last = *rep.sample_t_ns.last().expect("non-empty");
            assert!(
                (t_last - expected_t_stop_ns).abs() < 1e-3,
                "tau_f={tau_f}: expected t_last={expected_t_stop_ns}, got {t_last}"
            );
        }
    }
}
