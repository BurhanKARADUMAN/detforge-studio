pub mod expr;
#[cfg(test)]
mod expr_tests;
#[cfg(test)]
mod line_library_tests;
pub mod migrate;
pub mod pcb;
pub mod physics;
#[cfg(test)]
mod schema_api_tests;
pub mod validate;

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

pub use expr::{eval_expression, expression_identifiers, resolve_parameters};
pub use validate::{join_issues, resolve_parameters_detailed, ValidationIssue};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "kebab-case")]
pub enum FidelityLevel {
    #[default]
    Auto,
    Lod0,
    Lod1,
    Lod2,
    Lod3,
}

impl FidelityLevel {
    pub fn parse(s: &str) -> Result<Self, String> {
        match s.trim().to_ascii_lowercase().as_str() {
            "auto" => Ok(Self::Auto),
            "0" | "lod0" | "lod-0" => Ok(Self::Lod0),
            "1" | "lod1" | "lod-1" => Ok(Self::Lod1),
            "2" | "lod2" | "lod-2" => Ok(Self::Lod2),
            "3" | "lod3" | "lod-3" => Ok(Self::Lod3),
            other => Err(format!(
                "Unknown fidelity level: '{other}' (use auto|0|1|2|3)"
            )),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ParameterDef {
    pub expr: String,
    pub unit: String,
    #[serde(default)]
    pub description: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case")]
pub enum GeometryShape {
    Box {
        x_mm: String,
        y_mm: String,
        z_mm: String,
    },
    Cylinder {
        radius_mm: String,
        length_mm: String,
    },
    /// Regular hexagonal prism along z (a vertex on +x), centred on the beam axis.
    HexPrism {
        across_flats_mm: String,
        length_mm: String,
    },
    ExternalCad {
        format: String,
        path: String,
        unit: String,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GeometryNode {
    pub id: String,
    pub role: String,
    pub component_ref: Option<String>,
    pub shape: GeometryShape,
    #[serde(default)]
    pub position_mm: [f64; 3],
    #[serde(default)]
    pub rotation_deg: [f64; 3],
}

/// High-rate counting dead-time behavior for MCA readout.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "kebab-case")]
pub enum DeadTimeModel {
    #[default]
    None,
    NonParalyzable,
    Paralyzable,
}

impl DeadTimeModel {
    pub fn is_none(&self) -> bool {
        matches!(self, Self::None)
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::NonParalyzable => "non-paralyzable",
            Self::Paralyzable => "paralyzable",
        }
    }
}

fn default_mix_weight() -> f64 {
    1.0
}

/// One radioisotope component in a weighted multi-isotope mixture.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct IsotopeMixEntry {
    pub isotope: String,
    #[serde(default = "default_mix_weight")]
    pub weight: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SourceConfig {
    pub particle: String,
    /// Photon energy; ignored when `nuclide` is set.
    pub energy_kev: String,
    pub events: usize,
    #[serde(default = "default_seed")]
    pub seed: u64,
    /// Where the primaries start (default: pencil beam on the crystal axis).
    #[serde(default, skip_serializing_if = "SourceGeometry::is_pencil")]
    pub geometry: SourceGeometry,
    /// Gamma lines of a nuclide (`na22`, `cs137`, `co60`): one photon per primary, drawn by
    /// emission probability; replaces `energy_kev`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub nuclide: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub isotope: Option<String>,
    /// Optional weighted multi-isotope mixture (e.g. `Cs-137 + Co-60` or `Na-22 + Am-241`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub isotope_mix: Vec<IsotopeMixEntry>,
    /// Optional source activity \[Bq\] for high-rate dead-time and pulse pile-up modeling.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub activity_bq: Option<f64>,
    /// Optional source-to-detector distance \[mm\] (defaults to 50 mm when `activity_bq` is set).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub distance_mm: Option<f64>,
    /// Readout dead-time model (`"none" | "non-paralyzable" | "paralyzable"`).
    #[serde(default, skip_serializing_if = "DeadTimeModel::is_none")]
    pub dead_time_model: DeadTimeModel,
    /// Optional explicit readout dead time \tau \[ns\] (auto-derived when omitted).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dead_time_ns: Option<f64>,
    /// Optional explicit pulse pile-up resolving window \tau_p \[ns\] (auto-derived when omitted).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pileup_resolving_ns: Option<f64>,
}

#[derive(Debug, Clone, Copy, Serialize)]
pub struct IsotopeLine {
    pub energy_kev: f64,
    pub intensity: f64,
    pub label: &'static str,
}

#[derive(Debug, Clone, Copy, Serialize)]
pub struct IsotopeSpec {
    pub id: &'static str,
    pub display_name: &'static str,
    pub particle: &'static str,
    pub primary_energy_kev: f64,
    pub lines: &'static [IsotopeLine],
}

// Energies [keV] and absolute intensities [photons per decay] from ENSDF via IAEA LiveChart
// (benchmark j, validation/benchmarks/j_line_library_ensdf/lines_ensdf.csv). X-ray entries are
// group sums (K-alpha, K-beta, L) at the intensity-weighted group energy.
const CS137_LINES: &[IsotopeLine] = &[
    IsotopeLine {
        energy_kev: 661.657,
        intensity: 0.851,
        label: "Cs-137 γ (661.7 keV)",
    },
    IsotopeLine {
        energy_kev: 32.06,
        intensity: 0.0566,
        label: "Ba Kα X-rays (31.8–32.2 keV)",
    },
    IsotopeLine {
        energy_kev: 36.73,
        intensity: 0.0270,
        label: "Ba Kβ X-rays (36.5–37.3 keV)",
    },
];

const CO60_LINES: &[IsotopeLine] = &[
    IsotopeLine {
        energy_kev: 1173.228,
        intensity: 0.9985,
        label: "Co-60 γ₁ (1173.2 keV)",
    },
    IsotopeLine {
        energy_kev: 1332.492,
        intensity: 0.99983,
        label: "Co-60 γ₂ (1332.5 keV)",
    },
];

const NA22_LINES: &[IsotopeLine] = &[
    IsotopeLine {
        energy_kev: 511.0,
        intensity: 1.7991,
        label: "e⁺e⁻ Annihilation (511 keV, 2 per β⁺)",
    },
    IsotopeLine {
        energy_kev: 1274.537,
        intensity: 0.9994,
        label: "Ne-22* γ (1274.5 keV)",
    },
];

const AM241_LINES: &[IsotopeLine] = &[
    IsotopeLine {
        energy_kev: 59.541,
        intensity: 0.359,
        label: "Am-241 γ (59.5 keV)",
    },
    IsotopeLine {
        energy_kev: 17.136,
        intensity: 0.3664,
        label: "Np L X-rays (ENSDF aggregate at 17.1 keV)",
    },
];

const BA133_LINES: &[IsotopeLine] = &[
    IsotopeLine {
        energy_kev: 30.85,
        intensity: 0.928,
        label: "Cs Kα X-rays (30.6–31.0 keV)",
    },
    IsotopeLine {
        energy_kev: 35.32,
        intensity: 0.438,
        label: "Cs Kβ X-rays (35.1–35.8 keV)",
    },
    IsotopeLine {
        energy_kev: 80.998,
        intensity: 0.3295,
        label: "Ba-133 γ (81.0 keV)",
    },
    IsotopeLine {
        energy_kev: 276.399,
        intensity: 0.0716,
        label: "Ba-133 γ (276.4 keV)",
    },
    IsotopeLine {
        energy_kev: 302.851,
        intensity: 0.1834,
        label: "Ba-133 γ (302.9 keV)",
    },
    IsotopeLine {
        energy_kev: 356.013,
        intensity: 0.6205,
        label: "Ba-133 γ (356.0 keV)",
    },
    IsotopeLine {
        energy_kev: 383.849,
        intensity: 0.0894,
        label: "Ba-133 γ (383.8 keV)",
    },
];

const K40_LINES: &[IsotopeLine] = &[IsotopeLine {
    energy_kev: 1460.82,
    intensity: 0.1066,
    label: "K-40 EC γ (1460.8 keV)",
}];

const CO57_LINES: &[IsotopeLine] = &[
    IsotopeLine {
        energy_kev: 122.061,
        intensity: 0.856,
        label: "Co-57 γ₁ (122.1 keV)",
    },
    IsotopeLine {
        energy_kev: 136.474,
        intensity: 0.1068,
        label: "Co-57 γ₂ (136.5 keV)",
    },
    IsotopeLine {
        energy_kev: 14.413,
        intensity: 0.0916,
        label: "Co-57 γ₀ (14.4 keV)",
    },
];

const MUON_LINES: &[IsotopeLine] = &[];

static BUILTIN_ISOTOPES: &[IsotopeSpec] = &[
    IsotopeSpec {
        id: "Cs-137",
        display_name: "Cs-137 (661.7 keV + Ba K X-rays)",
        particle: "gamma",
        primary_energy_kev: 661.657,
        lines: CS137_LINES,
    },
    IsotopeSpec {
        id: "Co-60",
        display_name: "Co-60 (1173.2 & 1332.5 keV)",
        particle: "gamma",
        primary_energy_kev: 1332.492,
        lines: CO60_LINES,
    },
    IsotopeSpec {
        id: "Na-22",
        display_name: "Na-22 (511 & 1274.5 keV)",
        particle: "gamma",
        primary_energy_kev: 1274.537,
        lines: NA22_LINES,
    },
    IsotopeSpec {
        id: "Am-241",
        display_name: "Am-241 (59.5 keV + 17.8 keV Np-L)",
        particle: "gamma",
        primary_energy_kev: 59.541,
        lines: AM241_LINES,
    },
    IsotopeSpec {
        id: "Ba-133",
        display_name: "Ba-133 (31 / 81 / 303 / 356 / 384 keV)",
        particle: "gamma",
        primary_energy_kev: 356.013,
        lines: BA133_LINES,
    },
    IsotopeSpec {
        id: "Co-57",
        display_name: "Co-57 (14.4, 122.1 & 136.5 keV)",
        particle: "gamma",
        primary_energy_kev: 122.061,
        lines: CO57_LINES,
    },
    IsotopeSpec {
        id: "K-40",
        display_name: "K-40 (1460.8 keV Natural Background)",
        particle: "gamma",
        primary_energy_kev: 1460.82,
        lines: K40_LINES,
    },
    IsotopeSpec {
        id: "Cosmic-Muon",
        display_name: "Cosmic Muon (4 GeV = PDG mean at ground · cos²θ)",
        particle: "mu-",
        primary_energy_kev: 4_000_000.0,
        lines: MUON_LINES,
    },
];

pub fn builtin_isotopes() -> &'static [IsotopeSpec] {
    BUILTIN_ISOTOPES
}

pub fn lookup_isotope(id: &str) -> Option<&'static IsotopeSpec> {
    let key = id.trim();
    if key.is_empty() || key.eq_ignore_ascii_case("none") || key.eq_ignore_ascii_case("custom") {
        return None;
    }
    BUILTIN_ISOTOPES
        .iter()
        .find(|s| s.id.eq_ignore_ascii_case(key))
}

/// Source geometry relative to the crystal entrance face (the beam-side face, normal −z).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case", deny_unknown_fields)]
pub enum SourceGeometry {
    /// Pencil beam along +z on the axis x = y = 0.
    #[default]
    Pencil,
    /// Isotropic point source on the axis, `distance_mm` in front of the entrance face.
    Point { distance_mm: f64 },
    /// Isotropic disk source of radius `radius_mm` (uniform), `distance_mm` in front of the face.
    Disk { radius_mm: f64, distance_mm: f64 },
    /// Collimated parallel beam along +z, uniform over a disk of radius `radius_mm` on the axis.
    Beam { radius_mm: f64 },
}

impl SourceGeometry {
    pub fn is_pencil(&self) -> bool {
        matches!(self, SourceGeometry::Pencil)
    }
}

/// Nuclides with built-in gamma lines (`source.nuclide`).
pub const NUCLIDES: &[&str] = &["na22", "cs137", "co60"];

/// Library isotope id for a `source.nuclide` key (`"cs137"` → `"Cs-137"`), so that both source
/// fields share one line table (benchmark j7).
pub fn nuclide_isotope_id(nuclide: &str) -> Option<&'static str> {
    let key = nuclide.trim();
    let split = key.find(|c: char| c.is_ascii_digit())?;
    let (sym, mass) = key.split_at(split);
    let wanted = format!("{sym}-{mass}");
    BUILTIN_ISOTOPES
        .iter()
        .find(|s| s.id.eq_ignore_ascii_case(&wanted))
        .map(|s| s.id)
}

fn default_seed() -> u64 {
    2026
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SensorBinding {
    pub component_id: String,
    pub bias_v: String,
    #[serde(default = "default_light_collection")]
    pub optical_collection_eff: f64,
    /// Sensor temperature [K] (expression); default: `electronics.temperature_k`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub temperature_k: Option<String>,
    /// Component parameter overrides, name → expression (e.g. fitted values from calibration).
    /// Names must be parameters of the component or known optional sensor parameters.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub parameter_overrides: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub calibrated_dcr_kcps: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub calibrated_dcr_temp_coeff_per_k: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub calibrated_pmt_gain_at_v0_1e6: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub calibrated_pmt_hv_exponent: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub calibrated_pmt_tts_sigma_ns: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub calibrated_pmt_dcr_hz: Option<f64>,
}

/// Optional sensor model parameters that a component may omit (and a project may override).
pub const SENSOR_OPTIONAL_PARAMS: &[&str] = &[
    "breakdown_v",
    "nominal_overvoltage_v",
    "pde_saturation_voltage_v",
    "breakdown_temp_coeff_mv_per_k",
    "reference_temperature_k",
    "dark_count_rate_kcps",
    "dcr_doubling_temperature_k",
    "afterpulse_prob",
    "afterpulse_charge_weight",
    "integration_window_ns",
    "crosstalk_prob",
    "num_microcells",
    "gain",
    "gain_spread_sigma",
    "peak_pde_or_qe",
    "tau_rise_ns",
    "tau_fall_ns",
    "spe_resolution_sigma",
    "underamplified_fraction",
    "underamplified_mean_frac",
    "transit_time_spread_ns",
    "light_yield_scale",
];

fn default_light_collection() -> f64 {
    0.45
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ElectronicsConfig {
    pub circuit_component_id: String,
    pub feedback_r_ohm: String,
    pub bandwidth_mhz: String,
    #[serde(default = "default_temp_k")]
    pub temperature_k: String,
    #[serde(default = "default_spice_subset")]
    pub spice_event_subset: usize,
    #[serde(default = "default_rail_v")]
    pub rail_v: f64,
}

fn default_rail_v() -> f64 {
    3.3
}

fn default_temp_k() -> String {
    "300.0".to_string()
}

fn default_spice_subset() -> usize {
    50
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StudyConfig {
    #[serde(default)]
    pub fidelity: FidelityLevel,
    #[serde(default = "default_mca_bins")]
    pub mca_bins: usize,
    /// Timing model (leading edge / CFD time stamps, CTR).
    #[serde(default)]
    pub timing: TimingConfig,
}

fn default_mca_bins() -> usize {
    48
}

/// Settings of the timing stage (`6_timing`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TimingConfig {
    #[serde(default = "default_true")]
    pub enabled: bool,
    /// Leading-edge threshold [mV]; default max(5 σ_noise, 2 single-photoelectron amplitudes).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub le_threshold_mv: Option<f64>,
    #[serde(default = "default_cfd_fraction")]
    pub cfd_fraction: f64,
    /// At most this many events are timed (the first ones of the selection).
    #[serde(default = "default_timing_events")]
    pub max_events: usize,
    /// Time only photopeak events (fit mean ± 2σ); otherwise every event with a photoelectron.
    #[serde(default = "default_true")]
    pub photopeak_only: bool,
    /// Waveform sampling step [ns].
    #[serde(default = "default_timing_dt")]
    pub dt_ns: f64,
}

impl Default for TimingConfig {
    fn default() -> Self {
        TimingConfig {
            enabled: true,
            le_threshold_mv: None,
            cfd_fraction: default_cfd_fraction(),
            max_events: default_timing_events(),
            photopeak_only: true,
            dt_ns: default_timing_dt(),
        }
    }
}

fn default_true() -> bool {
    true
}
fn default_cfd_fraction() -> f64 {
    0.2
}
fn default_timing_events() -> usize {
    2000
}
fn default_timing_dt() -> f64 {
    0.01
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProjectFile {
    pub schema_version: String,
    pub name: String,
    #[serde(default)]
    pub description: String,
    pub parameters: BTreeMap<String, ParameterDef>,
    pub geometry: Vec<GeometryNode>,
    pub source: SourceConfig,
    pub scintillator_component_id: String,
    pub sensor: SensorBinding,
    pub electronics: ElectronicsConfig,
    pub study: StudyConfig,
    /// Optional FEM multiphysics (electrostatics, heat, structural); see [`physics`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub physics: Option<physics::PhysicsConfig>,
    /// Optional PCB board definition (stackup, outline, cutouts, design rules); see [`pcb`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pcb: Option<pcb::PcbBoardConfig>,
    /// Optional absorber / collimator stack between source and detector (source -> detector order).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub shielding_layers: Vec<ShieldLayer>,
}

/// Shielding / absorber material with NIST XCOM mass attenuation tables.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum ShieldMaterial {
    #[serde(rename = "Pb")]
    Pb,
    #[serde(rename = "W")]
    W,
    #[serde(rename = "Cu")]
    Cu,
    #[serde(rename = "Al")]
    Al,
    #[serde(rename = "Fe")]
    Fe,
    #[serde(rename = "HDPE")]
    Hdpe,
    #[serde(rename = "Water")]
    Water,
    #[serde(rename = "Concrete")]
    Concrete,
}

impl ShieldMaterial {
    pub const ALL: [ShieldMaterial; 8] = [
        ShieldMaterial::Pb,
        ShieldMaterial::W,
        ShieldMaterial::Cu,
        ShieldMaterial::Al,
        ShieldMaterial::Fe,
        ShieldMaterial::Hdpe,
        ShieldMaterial::Water,
        ShieldMaterial::Concrete,
    ];

    /// Short label used in the project JSON and UI.
    pub fn label(self) -> &'static str {
        match self {
            ShieldMaterial::Pb => "Pb",
            ShieldMaterial::W => "W",
            ShieldMaterial::Cu => "Cu",
            ShieldMaterial::Al => "Al",
            ShieldMaterial::Fe => "Fe",
            ShieldMaterial::Hdpe => "HDPE",
            ShieldMaterial::Water => "Water",
            ShieldMaterial::Concrete => "Concrete",
        }
    }

    /// Geant4 NIST material name used by the runner.
    pub fn g4_material(self) -> &'static str {
        match self {
            ShieldMaterial::Pb => "G4_Pb",
            ShieldMaterial::W => "G4_W",
            ShieldMaterial::Cu => "G4_Cu",
            ShieldMaterial::Al => "G4_Al",
            ShieldMaterial::Fe => "G4_Fe",
            ShieldMaterial::Hdpe => "G4_POLYETHYLENE",
            ShieldMaterial::Water => "G4_WATER",
            ShieldMaterial::Concrete => "G4_CONCRETE",
        }
    }

    /// Nominal density \[g/cm^3\] (NIST / Geant4 values).
    pub fn density_g_cm3(self) -> f64 {
        match self {
            ShieldMaterial::Pb => 11.35,
            ShieldMaterial::W => 19.30,
            ShieldMaterial::Cu => 8.96,
            ShieldMaterial::Al => 2.699,
            ShieldMaterial::Fe => 7.874,
            ShieldMaterial::Hdpe => 0.95,
            ShieldMaterial::Water => 1.0,
            ShieldMaterial::Concrete => 2.30,
        }
    }
}

/// One absorber slab. If `aperture_mm` is set and > 0 the slab is a collimator with a
/// circular on-axis hole of that diameter.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ShieldLayer {
    pub material: ShieldMaterial,
    pub thickness_mm: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub aperture_mm: Option<f64>,
}

impl ShieldLayer {
    pub fn validate(&self) -> Result<(), String> {
        if !self.thickness_mm.is_finite() || self.thickness_mm < 0.0 || self.thickness_mm > 5000.0 {
            return Err(format!(
                "Shield layer {} thickness must be within 0..5000 mm (got {})",
                self.material.label(),
                self.thickness_mm
            ));
        }
        if let Some(a) = self.aperture_mm {
            if !a.is_finite() || a < 0.0 {
                return Err(format!(
                    "Shield layer {} aperture must be >= 0 mm (got {a})",
                    self.material.label()
                ));
            }
        }
        Ok(())
    }
}

impl ProjectFile {
    /// Structural validation; on failure the error lists every issue as `path: message`.
    /// Use [`ProjectFile::validate_issues`] for the structured list.
    pub fn validate(&self) -> Result<BTreeMap<String, f64>, String> {
        let (resolved, issues) = self.validate_issues();
        if issues.is_empty() {
            Ok(resolved)
        } else {
            Err(join_issues(&issues))
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ComponentCategory {
    Sipm,
    Pmt,
    Scintillator,
    Semiconductor,
    Circuit,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ComponentManifest {
    pub schema_version: String,
    pub id: String,
    pub vendor: String,
    pub part_number: String,
    pub category: ComponentCategory,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub datasheet_ref: String,
    #[serde(default)]
    pub parameters: BTreeMap<String, f64>,
    #[serde(default)]
    pub tables: BTreeMap<String, String>,
    #[serde(default)]
    pub spice_file: Option<String>,
    #[serde(default)]
    pub geometry_file: Option<String>,
}
