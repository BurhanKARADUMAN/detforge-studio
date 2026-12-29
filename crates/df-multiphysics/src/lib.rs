pub mod czt_3d;
pub use czt_3d::{run_czt_3d_simulation, Czt3dReport, Czt3dRequest, IrradiationSide};

use df_core::TabulatedCurve;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::OnceLock;
use std::time::Instant;

// ============================================================================
// 1. Full External Engine Capability Discovery
// ============================================================================

#[derive(Debug, Clone, Serialize)]
pub struct EngineEntry {
    pub id: String,
    pub name: String,
    pub available: bool,
    pub optional: bool,
    pub license_kind: String, // "open-source" | "commercial"
    pub status_text: String,
    pub version: String,
    pub path: String,
    pub capabilities: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct EngineSuiteReport {
    pub made_by: String,
    pub studio_version: String,
    pub engines: Vec<EngineEntry>,
}

pub fn find_comsol_batch() -> Option<PathBuf> {
    let mut candidates = vec![
        PathBuf::from(r"C:\Program Files\COMSOL\COMSOL62\Multiphysics\bin\win64\comsolbatch.exe"),
        PathBuf::from(r"C:\Program Files\COMSOL\COMSOL61\Multiphysics\bin\win64\comsolbatch.exe"),
        PathBuf::from(r"C:\Program Files\COMSOL\COMSOL60\Multiphysics\bin\win64\comsolbatch.exe"),
    ];
    if let Ok(custom) = std::env::var("COMSOL_BATCH") {
        if !custom.trim().is_empty() {
            candidates.insert(0, PathBuf::from(custom));
        }
    }
    for c in candidates {
        if c.is_file() {
            return Some(c);
        }
    }
    if let Ok(out) = Command::new("where").arg("comsolbatch.exe").output() {
        if out.status.success() {
            if let Some(line) = String::from_utf8_lossy(&out.stdout).lines().next() {
                let p = PathBuf::from(line.trim());
                if p.is_file() {
                    return Some(p);
                }
            }
        }
    }
    None
}

pub fn find_ltspice_win() -> Option<PathBuf> {
    let mut candidates = vec![
        PathBuf::from(r"C:\Program Files\ADI\LTspice\LTspice.exe"),
        PathBuf::from(r"C:\Program Files\LTC\LTspiceXVII\XVIIx64.exe"),
    ];
    if let Ok(local) = std::env::var("LOCALAPPDATA") {
        candidates.insert(
            0,
            PathBuf::from(local).join(r"Programs\ADI\LTspice\LTspice.exe"),
        );
    }
    candidates.into_iter().find(|p| p.is_file())
}

fn wsl_probe(cmd: &str) -> Option<String> {
    let out = Command::new("wsl")
        .args(["-e", "bash", "-lc", cmd])
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let s = String::from_utf8_lossy(&out.stdout).trim().to_string();
    if s.is_empty() {
        None
    } else {
        Some(s)
    }
}

pub fn windows_path_to_wsl(p: &Path) -> String {
    let s = p.to_string_lossy().replace('\\', "/");
    if s.len() >= 2 && s.as_bytes()[1] == b':' {
        let drive = (s.as_bytes()[0] as char).to_ascii_lowercase();
        format!("/mnt/{drive}{}", &s[2..])
    } else {
        s
    }
}

pub fn discover_engine_suite(root: &Path) -> EngineSuiteReport {
    let allow_commercial = std::env::var("DETFORGE_DISABLE_COMMERCIAL")
        .map(|v| v.trim() != "1" && !v.eq_ignore_ascii_case("true"))
        .unwrap_or(true);
    discover_engine_suite_with_opts(root, allow_commercial)
}

pub fn discover_engine_suite_with_opts(root: &Path, allow_commercial: bool) -> EngineSuiteReport {
    let g4_runner = root.join("runners/g4-runner/build/df-g4-runner");
    let g4_ver =
        wsl_probe("source /usr/local/bin/geant4.sh 2>/dev/null && geant4-config --version || true");
    let g4_ok = g4_runner.is_file() && g4_ver.is_some();

    let lt_exe = if allow_commercial {
        find_ltspice_win()
    } else {
        None
    };
    let comsol_exe = if allow_commercial {
        find_comsol_batch()
    } else {
        None
    };
    let root_bin = wsl_probe(
        "which root 2>/dev/null || ([ -x /snap/bin/root ] && echo /snap/bin/root) || true",
    );
    let root_ver = if root_bin.is_some() {
        wsl_probe("root-config --version 2>/dev/null || echo 'CERN ROOT (WSL2)'")
            .unwrap_or_else(|| "CERN ROOT (WSL2)".to_string())
    } else {
        "not installed (optional)".to_string()
    };
    let ngspice_bin = wsl_probe("which ngspice 2>/dev/null || true");

    let engines = vec![
        EngineEntry {
            id: "geant4".to_string(),
            name: "Geant4 Monte Carlo (WSL2)".to_string(),
            available: g4_ok,
            optional: true,
            license_kind: "open-source".to_string(),
            status_text: if g4_ok {
                "READY".to_string()
            } else {
                "Not installed (optional · LOD-0 built-in active)".to_string()
            },
            version: g4_ver.unwrap_or_else(|| "not installed (optional)".to_string()),
            path: g4_runner.display().to_string(),
            capabilities: vec![
                "G4EmStandardPhysics_option4".to_string(),
                "G4OpticalPhysics (PTFE/ESR surface)".to_string(),
                "G4TessellatedSolid (.stl auto-center)".to_string(),
                "CERN .root & 3D Track Export".to_string(),
            ],
        },
        EngineEntry {
            id: "ngspice".to_string(),
            name: "ngspice Open-Source SPICE (Default Open Path)".to_string(),
            available: ngspice_bin.is_some(),
            optional: true,
            license_kind: "open-source".to_string(),
            status_text: if ngspice_bin.is_some() {
                "READY".to_string()
            } else {
                "Not installed (optional · behavioral SPICE active)".to_string()
            },
            version: if ngspice_bin.is_some() {
                "WSL2 ngspice".to_string()
            } else {
                "optional (behavioral fallback active)".to_string()
            },
            path: ngspice_bin.unwrap_or_default(),
            capabilities: vec![
                "Open-Source Default SPICE Path".to_string(),
                "Charge-Conserving PWL Co-Sim".to_string(),
            ],
        },
        EngineEntry {
            id: "ltspice".to_string(),
            name: "LTspice Circuit Solver (Optional Commercial)".to_string(),
            available: lt_exe.is_some(),
            optional: true,
            license_kind: "commercial".to_string(),
            status_text: if lt_exe.is_some() {
                "READY (optional)".to_string()
            } else {
                "Not installed (optional)".to_string()
            },
            version: if lt_exe.is_some() {
                "LTspice Win64".to_string()
            } else {
                "not installed (optional)".to_string()
            },
            path: lt_exe
                .as_ref()
                .map(|p| p.display().to_string())
                .unwrap_or_default(),
            capabilities: vec![
                "Optional Vendor Model Co-Sim".to_string(),
                "SiPM_Corsi_NUVMT.lib / TI TLV3601".to_string(),
                "5-Point Hardware Time-Walk".to_string(),
            ],
        },
        EngineEntry {
            id: "comsol".to_string(),
            name: "COMSOL Multiphysics Batch (Optional Commercial)".to_string(),
            available: comsol_exe.is_some(),
            optional: true,
            license_kind: "commercial".to_string(),
            status_text: if comsol_exe.is_some() {
                "READY (optional)".to_string()
            } else {
                "Not installed (optional · imported/planar fields active)".to_string()
            },
            version: if comsol_exe.is_some() {
                "6.1 (win64)".to_string()
            } else {
                "not installed (optional)".to_string()
            },
            path: comsol_exe
                .as_ref()
                .map(|p| p.display().to_string())
                .unwrap_or_default(),
            capabilities: vec![
                "Optional Headless .mph Batch Solve".to_string(),
                "3D E(x,y,z) & Weighting Potential Grid".to_string(),
                "Works offline with imported .txt / planar fields".to_string(),
            ],
        },
        EngineEntry {
            id: "root".to_string(),
            name: "CERN ROOT Analysis (WSL2)".to_string(),
            available: root_bin.is_some(),
            optional: true,
            license_kind: "open-source".to_string(),
            status_text: if root_bin.is_some() {
                "READY".to_string()
            } else {
                "Not installed (optional)".to_string()
            },
            version: root_ver,
            path: root_bin.unwrap_or_default(),
            capabilities: vec![
                "Native TTree Branch Inspection".to_string(),
                "Integer-Centered 1 keV/bin Spectroscopy".to_string(),
                "Publication Canvas PNG Export".to_string(),
            ],
        },
    ];

    EngineSuiteReport {
        made_by: "Burhan Karaduman".to_string(),
        studio_version: env!("CARGO_PKG_VERSION").to_string(),
        engines,
    }
}

// ============================================================================
// 2. COMSOL 6.1 Headless Batch Runner (.mph -> Solve & Export)
// ============================================================================

#[derive(Debug, Clone, Deserialize)]
pub struct ComsolBatchRequest {
    pub mph_path: String,
    #[serde(default)]
    pub study_tag: Option<String>,
    #[serde(default)]
    pub threads: Option<usize>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ComsolBatchReport {
    pub comsol_exe: String,
    pub input_mph: String,
    pub output_mph: String,
    pub elapsed_ms: f64,
    pub success: bool,
    pub log_tail: String,
}

pub fn run_comsol_batch(
    root: &Path,
    req: &ComsolBatchRequest,
) -> Result<ComsolBatchReport, String> {
    let exe = find_comsol_batch().ok_or("COMSOL 6.1 comsolbatch.exe not found on this machine")?;
    let in_path = {
        let raw = PathBuf::from(&req.mph_path);
        if raw.is_absolute() {
            raw
        } else {
            root.join(raw)
        }
    };
    if !in_path.is_file() {
        return Err(format!("COMSOL .mph file not found: {}", in_path.display()));
    }
    let out_dir = root.join("cache").join("_comsol_batch");
    fs::create_dir_all(&out_dir).map_err(|e| e.to_string())?;
    let stem = in_path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("model");
    let out_mph = out_dir.join(format!("{stem}_solved.mph"));
    let log_file = out_dir.join(format!("{stem}_batch.log"));

    let t0 = Instant::now();
    let mut cmd = Command::new(&exe);
    cmd.args(["-inputfile"])
        .arg(&in_path)
        .args(["-outputfile"])
        .arg(&out_mph)
        .args(["-batchlog"])
        .arg(&log_file);
    if let Some(np) = req.threads {
        cmd.args(["-np", &np.clamp(1, 32).to_string()]);
    }
    if let Some(st) = &req.study_tag {
        if !st.trim().is_empty() {
            cmd.args(["-study", st.trim()]);
        }
    }

    let output = cmd
        .output()
        .map_err(|e| format!("Failed launching comsolbatch.exe: {e}"))?;
    let elapsed_ms = t0.elapsed().as_secs_f64() * 1e3;

    let log_txt = fs::read_to_string(&log_file)
        .unwrap_or_else(|_| String::from_utf8_lossy(&output.stdout).into_owned());
    let lines: Vec<&str> = log_txt.lines().collect();
    let tail_start = lines.len().saturating_sub(25);
    let log_tail = lines[tail_start..].join("\n");

    Ok(ComsolBatchReport {
        comsol_exe: exe.display().to_string(),
        input_mph: in_path.display().to_string(),
        output_mph: out_mph.display().to_string(),
        elapsed_ms,
        success: output.status.success(),
        log_tail,
    })
}

// ============================================================================
// 3. COMSOL 3D Field + Hecht Carrier Trapping Semiconductor MCA
// ============================================================================

#[derive(Debug, Clone, Deserialize)]
pub struct SemiMcaRequest {
    pub field_path: String,
    /// "si" | "cdte" | "czt" | "hpge"
    #[serde(default = "default_mat")]
    pub material: String,
    #[serde(default = "default_energy")]
    pub energy_kev: f64,
    #[serde(default = "default_events")]
    pub events: usize,
    /// Electron trapping lifetime \[us\] (override material default if > 0)
    #[serde(default)]
    pub tau_e_us: Option<f64>,
    /// Hole trapping lifetime \[us\] (override material default if > 0)
    #[serde(default)]
    pub tau_h_us: Option<f64>,
    /// Electronic noise ENC [electrons RMS]
    #[serde(default = "default_enc")]
    pub enc_electrons: f64,
    #[serde(default = "default_bins")]
    pub bins: usize,
    /// Optional project/expected active thickness \[um\] for consistency validation
    #[serde(default)]
    pub expected_thickness_um: Option<f64>,
    /// Allow running despite fields.material / fields.thickness_um mismatch (default: false)
    #[serde(default)]
    pub allow_mismatch: bool,
}

fn default_mat() -> String {
    "si".to_string()
}
fn default_energy() -> f64 {
    59.5
}
fn default_events() -> usize {
    6000
}
fn default_enc() -> f64 {
    120.0
}
fn default_bins() -> usize {
    64
}

#[derive(Debug, Clone, Serialize)]
pub struct FieldMetadata {
    pub model_name: Option<String>,
    pub description: Option<String>,
    pub dimension: usize,
    pub declared_material: Option<String>,
    pub declared_thickness_um: Option<f64>,
    pub z_unit: String,
    pub grid_x_span_um: f64,
    pub grid_z_span_um: f64,
    pub mean_ez_v_cm: f64,
    pub metadata_verified: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct FieldValidationIssue {
    pub field_path: String,
    pub severity: String, // "error" | "warning"
    pub message: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct SemiMcaReport {
    pub material_name: String,
    pub field_source: String,
    pub thickness_um: f64,
    pub energy_kev: f64,
    pub events: usize,
    pub tau_e_us: f64,
    pub tau_h_us: f64,
    pub mean_ez_v_cm: f64,
    pub lambda_e_um: f64,
    pub lambda_h_um: f64,
    pub lambda_e_over_l: f64,
    pub lambda_h_over_l: f64,
    pub mean_cce_pct: f64,
    pub peak_energy_kev: f64,
    pub fwhm_kev: f64,
    pub resolution_pct: f64,
    pub tail_fraction_pct: f64,
    pub cce_z_um: Vec<f64>,
    pub cce_total: Vec<f64>,
    pub cce_hecht_analytic: Vec<f64>,
    pub cce_electron: Vec<f64>,
    pub cce_hole: Vec<f64>,
    pub ramo_phi_w: Vec<f64>,
    pub mca_energy_kev: Vec<f64>,
    pub mca_counts: Vec<u64>,
    pub field_metadata: FieldMetadata,
    pub validation_issues: Vec<FieldValidationIssue>,
    pub summary: String,
}

/// Linear photon attenuation coefficients `[1/cm]` interpolated from NIST XCOM (SRD 8)
/// via `df_core::TabulatedCurve::eval_loglog_clamped` (K-edge preserving).
#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub struct SemiconductorAttenuation {
    pub material_id: &'static str,
    pub density_g_cm3: f64,
    pub mu_total_per_cm: f64,
    pub mu_pe_per_cm: f64,
    pub mu_compton_per_cm: f64,
    pub mu_rayleigh_per_cm: f64,
}

struct XcomSemiconductorCurves {
    material_id: &'static str,
    density_g_cm3: f64,
    total: TabulatedCurve,
    pe: TabulatedCurve,
    compton: TabulatedCurve,
    rayleigh: TabulatedCurve,
}

struct XcomSemiconductorCatalog {
    si: XcomSemiconductorCurves,
    hpge: XcomSemiconductorCurves,
    gaas: XcomSemiconductorCurves,
    cdte: XcomSemiconductorCurves,
    czt: XcomSemiconductorCurves,
}

fn load_embedded_xcom(
    material_id: &'static str,
    density_g_cm3: f64,
    tot_csv: &str,
    pe_csv: &str,
    compton_csv: &str,
    rayleigh_csv: &str,
) -> XcomSemiconductorCurves {
    XcomSemiconductorCurves {
        material_id,
        density_g_cm3,
        total: TabulatedCurve::from_csv(tot_csv).expect("valid embedded XCOM mu_total CSV"),
        pe: TabulatedCurve::from_csv(pe_csv).expect("valid embedded XCOM mu_pe CSV"),
        compton: TabulatedCurve::from_csv(compton_csv).expect("valid embedded XCOM mu_compton CSV"),
        rayleigh: TabulatedCurve::from_csv(rayleigh_csv)
            .expect("valid embedded XCOM mu_rayleigh CSV"),
    }
}

fn xcom_semiconductor_catalog() -> &'static XcomSemiconductorCatalog {
    static CAT: OnceLock<XcomSemiconductorCatalog> = OnceLock::new();
    CAT.get_or_init(|| XcomSemiconductorCatalog {
        // PDG 2024 density: Si = 2.329 g/cm^3
        si: load_embedded_xcom(
            "si",
            2.3290,
            include_str!("../../../library/semiconductors/si/tables/mu_total_per_cm.csv"),
            include_str!("../../../library/semiconductors/si/tables/mu_pe_per_cm.csv"),
            include_str!("../../../library/semiconductors/si/tables/mu_compton_per_cm.csv"),
            include_str!("../../../library/semiconductors/si/tables/mu_rayleigh_per_cm.csv"),
        ),
        // PDG 2024 density: Ge = 5.323 g/cm^3
        hpge: load_embedded_xcom(
            "hpge",
            5.3230,
            include_str!("../../../library/semiconductors/hpge/tables/mu_total_per_cm.csv"),
            include_str!("../../../library/semiconductors/hpge/tables/mu_pe_per_cm.csv"),
            include_str!("../../../library/semiconductors/hpge/tables/mu_compton_per_cm.csv"),
            include_str!("../../../library/semiconductors/hpge/tables/mu_rayleigh_per_cm.csv"),
        ),
        // CRC/NIST zinc-blende GaAs density: 5.3176 g/cm^3
        gaas: load_embedded_xcom(
            "gaas",
            5.3176,
            include_str!("../../../library/semiconductors/gaas/tables/mu_total_per_cm.csv"),
            include_str!("../../../library/semiconductors/gaas/tables/mu_pe_per_cm.csv"),
            include_str!("../../../library/semiconductors/gaas/tables/mu_compton_per_cm.csv"),
            include_str!("../../../library/semiconductors/gaas/tables/mu_rayleigh_per_cm.csv"),
        ),
        // NISTIR 5632 / PDG 2024 CdTe density: 5.850 g/cm^3
        cdte: load_embedded_xcom(
            "cdte",
            5.850,
            include_str!("../../../library/semiconductors/cdte/tables/mu_total_per_cm.csv"),
            include_str!("../../../library/semiconductors/cdte/tables/mu_pe_per_cm.csv"),
            include_str!("../../../library/semiconductors/cdte/tables/mu_compton_per_cm.csv"),
            include_str!("../../../library/semiconductors/cdte/tables/mu_rayleigh_per_cm.csv"),
        ),
        // PDG 2024 Cd0.9Zn0.1Te (Zn 0.033879, Cd 0.421528, Te 0.544593): 5.760 g/cm^3
        czt: load_embedded_xcom(
            "czt",
            5.760,
            include_str!("../../../library/semiconductors/czt/tables/mu_total_per_cm.csv"),
            include_str!("../../../library/semiconductors/czt/tables/mu_pe_per_cm.csv"),
            include_str!("../../../library/semiconductors/czt/tables/mu_compton_per_cm.csv"),
            include_str!("../../../library/semiconductors/czt/tables/mu_rayleigh_per_cm.csv"),
        ),
    })
}

/// Evaluates NIST XCOM photon linear attenuation coefficients `[1/cm]` at `energy_kev`
/// for `si`, `hpge`/`ge`, `gaas`, `cdte`, or `czt`/`cdznte` using edge-preserving log-log
/// interpolation (`df_core::TabulatedCurve::eval_loglog_clamped`).
pub fn semiconductor_attenuation_per_cm(
    material: &str,
    energy_kev: f64,
) -> SemiconductorAttenuation {
    let cat = xcom_semiconductor_catalog();
    let curves = match material.trim().to_ascii_lowercase().as_str() {
        "si" | "silicon" => &cat.si,
        "hpge" | "ge" | "germanium" => &cat.hpge,
        "gaas" => &cat.gaas,
        "cdte" => &cat.cdte,
        _ => &cat.czt,
    };
    let e = energy_kev.clamp(1.0, 20_000.0);
    SemiconductorAttenuation {
        material_id: curves.material_id,
        density_g_cm3: curves.density_g_cm3,
        mu_total_per_cm: curves.total.eval_pchip_loglog_clamped(e),
        mu_pe_per_cm: curves.pe.eval_pchip_loglog_clamped(e),
        mu_compton_per_cm: curves.compton.eval_pchip_loglog_clamped(e),
        mu_rayleigh_per_cm: curves.rayleigh.eval_pchip_loglog_clamped(e),
    }
}

struct SemiMat {
    id: &'static str,
    name: &'static str,
    w_ev: f64,
    fano: f64,
    mu_e: f64,   // cm^2 / (V s)
    mu_h: f64,   // cm^2 / (V s)
    vsat_e: f64, // cm / s
    vsat_h: f64, // cm / s
    tau_e_us: f64,
    tau_h_us: f64,
}

fn semi_material(key: &str) -> SemiMat {
    match key.trim().to_ascii_lowercase().as_str() {
        "si" | "silicon" => SemiMat {
            id: "si",
            name: "Silicon PIN (300 K)",
            w_ev: 3.62,
            fano: 0.115,
            mu_e: 1400.0,
            mu_h: 480.0,
            vsat_e: 1.07e7,
            vsat_h: 8.34e6,
            tau_e_us: 1000.0,
            tau_h_us: 1000.0,
        },
        "gaas" => SemiMat {
            id: "gaas",
            name: "GaAs (300 K)",
            w_ev: 4.20,
            fano: 0.14,
            mu_e: 8500.0,
            mu_h: 400.0,
            vsat_e: 1.0e7,
            vsat_h: 8.0e6,
            tau_e_us: 0.05,
            tau_h_us: 0.02,
        },
        "cdte" => SemiMat {
            id: "cdte",
            name: "CdTe (300 K · low μτ_h)",
            w_ev: 4.43,
            fano: 0.14,
            mu_e: 1100.0,
            mu_h: 100.0,
            vsat_e: 1.0e7,
            vsat_h: 5.0e6,
            tau_e_us: 3.0,
            tau_h_us: 1.2,
        },
        "hpge" | "ge" | "germanium" => SemiMat {
            id: "hpge",
            name: "HPGe (77 K)",
            w_ev: 2.96,
            fano: 0.10,
            mu_e: 36000.0,
            mu_h: 42000.0,
            vsat_e: 1.0e7,
            vsat_h: 1.0e7,
            tau_e_us: 500.0,
            tau_h_us: 500.0,
        },
        _ => SemiMat {
            id: "czt",
            name: "CZT (300 K · low μτ_h)",
            w_ev: 4.64,
            fano: 0.14,
            mu_e: 1000.0,
            mu_h: 50.0,
            vsat_e: 1.0e7,
            vsat_h: 4.0e6,
            tau_e_us: 4.0,
            tau_h_us: 0.45,
        },
    }
}

pub struct ParsedComsolProfile {
    pub z_um: Vec<f64>,
    pub ez_v_cm: Vec<f64>,
    pub phi_w: Vec<f64>,
    pub metadata: FieldMetadata,
}

fn detect_material_token(text: &str) -> Option<String> {
    let low = text.to_ascii_lowercase();
    if low.contains("cdznte") || low.contains("czt") {
        Some("czt".to_string())
    } else if low.contains("cdte") {
        Some("cdte".to_string())
    } else if low.contains("gaas") || low.contains("gallium") {
        Some("gaas".to_string())
    } else if low.contains("hpge") || low.contains("germanium") {
        Some("hpge".to_string())
    } else if low.contains("si_pin")
        || low.contains("si pin")
        || low.contains("silicon")
        || low.contains(" si ")
        || low.starts_with("si ")
    {
        Some("si".to_string())
    } else {
        None
    }
}

fn detect_thickness_um(text: &str) -> Option<f64> {
    let cleaned = text.replace(['(', ')', ',', ';', '_'], " ");
    let tokens: Vec<&str> = cleaned.split_whitespace().collect();
    for (i, &raw_tok) in tokens.iter().enumerate() {
        let tok = raw_tok.to_ascii_lowercase();
        for (suf, scale) in [("um", 1.0), ("µm", 1.0), ("mm", 1e3), ("cm", 1e4)] {
            if let Some(v) = tok
                .strip_suffix(suf)
                .and_then(|s| s.parse::<f64>().ok())
                .filter(|&v| v > 0.0 && v.is_finite())
            {
                return Some(v * scale);
            }
        }
        if let Some((v, next)) = tok
            .parse::<f64>()
            .ok()
            .filter(|&v| v > 0.0 && v.is_finite())
            .zip(tokens.get(i + 1))
        {
            match next.to_ascii_lowercase().as_str() {
                "um" | "µm" | "micron" | "microns" => return Some(v),
                "mm" => return Some(v * 1e3),
                "cm" => return Some(v * 1e4),
                _ => {}
            }
        }
    }
    None
}

fn parse_column_headers(line: &str) -> Vec<(String, String)> {
    let stripped = line.trim_start_matches(['%', '#']).trim();
    let raw_toks: Vec<&str> = stripped.split_whitespace().collect();
    let mut cols = Vec::new();
    let mut i = 0;
    while i < raw_toks.len() {
        let name = raw_toks[i].to_string();
        if i + 1 < raw_toks.len()
            && raw_toks[i + 1].starts_with('(')
            && raw_toks[i + 1].ends_with(')')
        {
            let unit = raw_toks[i + 1]
                .trim_start_matches('(')
                .trim_end_matches(')')
                .to_string();
            cols.push((name, unit));
            i += 2;
        } else {
            cols.push((name, String::new()));
            i += 1;
        }
    }
    cols
}

fn unit_to_um_scale(unit: &str) -> Option<f64> {
    match unit.trim().to_ascii_lowercase().as_str() {
        "um" | "µm" | "micron" => Some(1.0),
        "mm" => Some(1e3),
        "cm" => Some(1e4),
        "m" => Some(1e6),
        _ => None,
    }
}

/// Extract header-aware 1D z-profile (z_um, |Ez| [V/cm], Phi_w [0..1]) and COMSOL metadata.
pub fn parse_comsol_profile(txt: &str) -> Result<ParsedComsolProfile, String> {
    let mut model_name: Option<String> = None;
    let mut description: Option<String> = None;
    let mut header_dim: Option<usize> = None;
    let mut declared_material: Option<String> = None;
    let mut declared_thickness_um: Option<f64> = None;
    let mut col_headers: Vec<(String, String)> = Vec::new();

    for raw in txt.lines() {
        let line = raw.trim();
        if line.is_empty() {
            continue;
        }
        if line.starts_with('%') || line.starts_with('#') {
            let body = line.trim_start_matches(['%', '#']).trim();
            if let Some(rest) = body.strip_prefix("Model:") {
                let m = rest.trim().to_string();
                if declared_material.is_none() {
                    declared_material = detect_material_token(&m);
                }
                if declared_thickness_um.is_none() {
                    declared_thickness_um = detect_thickness_um(&m);
                }
                model_name = Some(m);
            } else if let Some(rest) = body.strip_prefix("Description:") {
                let d = rest.trim().to_string();
                if declared_material.is_none() {
                    declared_material = detect_material_token(&d);
                }
                if declared_thickness_um.is_none() {
                    declared_thickness_um = detect_thickness_um(&d);
                }
                description = Some(d);
            } else if let Some(rest) = body.strip_prefix("Material:") {
                declared_material = detect_material_token(rest.trim());
            } else if let Some(rest) = body.strip_prefix("Thickness:") {
                declared_thickness_um = detect_thickness_um(rest.trim());
            } else if let Some(rest) = body.strip_prefix("Dimension:") {
                header_dim = rest.trim().parse::<usize>().ok();
            } else {
                let parsed = parse_column_headers(line);
                let has_z = parsed.iter().any(|(n, _)| n.eq_ignore_ascii_case("z"));
                if has_z && parsed.len() >= 3 {
                    col_headers = parsed;
                }
            }
            continue;
        }
        break;
    }

    let mut idx_x = Some(0usize);
    let mut idx_z: Option<usize> = None;
    let mut idx_ez: Option<usize> = None;
    let mut idx_vw: Option<usize> = None;
    let mut z_unit_str = String::new();
    let mut ez_unit_str = String::new();

    for (i, (name, unit)) in col_headers.iter().enumerate() {
        let low = name.to_ascii_lowercase();
        if low == "x" {
            idx_x = Some(i);
        } else if low == "z" {
            idx_z = Some(i);
            z_unit_str = unit.clone();
        } else if (low == "ez" || low.ends_with(".ez")) && !low.contains("ew") {
            idx_ez = Some(i);
            ez_unit_str = unit.clone();
        } else if low == "vw" || low == "phiw" || low == "phi_w" {
            idx_vw = Some(i);
        }
    }

    let dim = header_dim.unwrap_or_else(|| {
        if col_headers.iter().any(|(n, _)| n.eq_ignore_ascii_case("y")) {
            3
        } else if idx_z == Some(1) {
            2
        } else {
            3
        }
    });

    let z_col = idx_z.unwrap_or(if dim == 2 { 1 } else { 2 });
    let ez_col = idx_ez.unwrap_or(if dim == 2 { 4 } else { 6 });
    let vw_col = idx_vw.unwrap_or(if dim == 2 { 5 } else { 7 });

    let mut raw_rows: Vec<(Option<i64>, f64, f64, f64)> = Vec::new();
    let mut x_min = f64::INFINITY;
    let mut x_max = f64::NEG_INFINITY;
    let mut has_vw = false;

    for raw in txt.lines() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('%') || line.starts_with('#') {
            continue;
        }
        let cleaned = line.replace([',', ';', '\t'], " ");
        let vals: Vec<f64> = cleaned
            .split_whitespace()
            .filter_map(|t| t.parse::<f64>().ok())
            .filter(|v| v.is_finite())
            .collect();
        if vals.len() <= z_col {
            continue;
        }
        let x_key = if let Some(&xv) = idx_x.and_then(|xi| vals.get(xi)) {
            x_min = x_min.min(xv);
            x_max = x_max.max(xv);
            Some((xv * 1e6).round() as i64)
        } else {
            None
        };
        let z_raw = vals[z_col];
        let ez_raw = vals.get(ez_col).map(|v| v.abs()).unwrap_or(0.0);
        let vw_raw = vals.get(vw_col).copied().unwrap_or(f64::NAN);
        if vw_raw.is_finite() {
            has_vw = true;
        }
        raw_rows.push((x_key, z_raw, ez_raw, vw_raw));
    }

    // For pixelated 2D/3D fields, Phi_w only reaches 1.0 along the active readout pixel column(s).
    // Filtering to columns that achieve peak Phi_w keeps ALL columns on planar detectors (where
    // every column reaches 1.0) while avoiding lateral guard-ring dilution on pixelated detectors.
    let mut col_max_vw: BTreeMap<i64, f64> = BTreeMap::new();
    let mut global_vw_max = f64::NEG_INFINITY;
    let mut global_vw_min = f64::INFINITY;
    if has_vw {
        for &(xk, _, _, vw) in &raw_rows {
            if vw.is_finite() {
                global_vw_max = global_vw_max.max(vw);
                global_vw_min = global_vw_min.min(vw);
                if let Some(k) = xk {
                    col_max_vw
                        .entry(k)
                        .and_modify(|m| *m = m.max(vw))
                        .or_insert(vw);
                }
            }
        }
    }
    let filter_by_pixel_col =
        has_vw && col_max_vw.len() > 1 && (global_vw_max - global_vw_min) > 1e-4;
    let vw_col_thresh = global_vw_max - 0.02 * (global_vw_max - global_vw_min);

    let mut z_groups: BTreeMap<i64, (f64, f64, f64, usize)> = BTreeMap::new();
    for &(xk, z_raw, ez_raw, vw_raw) in &raw_rows {
        if filter_by_pixel_col {
            if let Some(k) = xk {
                if col_max_vw.get(&k).copied().unwrap_or(f64::NEG_INFINITY) < vw_col_thresh {
                    continue;
                }
            }
        }
        let key = (z_raw * 1e6).round() as i64;
        let entry = z_groups.entry(key).or_insert((0.0, 0.0, 0.0, 0));
        entry.0 += z_raw;
        entry.1 += ez_raw;
        if vw_raw.is_finite() {
            entry.2 += vw_raw;
        }
        entry.3 += 1;
    }

    if z_groups.len() < 2 {
        return Err(
            "fields.grid_extent: COMSOL file needs at least 2 distinct Z planes".to_string(),
        );
    }

    let mut zs_raw = Vec::with_capacity(z_groups.len());
    let mut ezs_raw = Vec::with_capacity(z_groups.len());
    let mut vws_raw = Vec::with_capacity(z_groups.len());
    for (zs, ezs, vws, cnt) in z_groups.into_values() {
        let n = cnt as f64;
        zs_raw.push(zs / n);
        ezs_raw.push(ezs / n);
        vws_raw.push(vws / n);
    }

    let z_min = zs_raw[0];
    let z_max = zs_raw[zs_raw.len() - 1];
    let span = (z_max - z_min).abs();
    if span < 1e-12 {
        return Err("fields.grid_extent: COMSOL Z-span is zero".to_string());
    }

    let (to_um, resolved_z_unit) = if let Some(sc) = unit_to_um_scale(&z_unit_str) {
        (sc, z_unit_str.clone())
    } else if span < 0.05 {
        (1e6, "m (inferred)".to_string())
    } else if span < 50.0 {
        (1e3, "mm (inferred)".to_string())
    } else {
        (1.0, "um (inferred)".to_string())
    };

    let z_um: Vec<f64> = zs_raw.iter().map(|&z| (z - z_min) * to_um).collect();
    let grid_z_span_um = z_um[z_um.len() - 1];
    let grid_x_span_um = if x_min.is_finite() && x_max.is_finite() {
        (x_max - x_min).abs() * to_um
    } else {
        0.0
    };
    let thickness_cm = (grid_z_span_um * 1e-4).max(1e-4);

    let ez_unit_low = ez_unit_str.trim().to_ascii_lowercase();
    let max_ez = ezs_raw.iter().copied().fold(0.0_f64, f64::max);
    let ez_v_cm: Vec<f64> = if ez_unit_low == "v/m" {
        ezs_raw.iter().map(|&e| (e / 100.0).max(10.0)).collect()
    } else if ez_unit_low == "v/cm" {
        ezs_raw.iter().map(|&e| e.max(10.0)).collect()
    } else if ez_unit_low == "kv/cm" {
        ezs_raw.iter().map(|&e| (e * 1e3).max(10.0)).collect()
    } else if max_ez > 5e3 {
        ezs_raw.iter().map(|&e| (e / 100.0).max(10.0)).collect()
    } else if max_ez > 1.0 {
        ezs_raw.iter().map(|&e| e.max(10.0)).collect()
    } else {
        vec![(100.0 / thickness_cm).max(500.0); z_um.len()]
    };
    let mean_ez_v_cm = ez_v_cm.iter().sum::<f64>() / (ez_v_cm.len().max(1) as f64);

    let vw_lo = vws_raw.iter().copied().fold(f64::INFINITY, f64::min);
    let vw_hi = vws_raw.iter().copied().fold(f64::NEG_INFINITY, f64::max);
    let phi_w: Vec<f64> = if has_vw && vw_lo >= -1e-3 && vw_hi <= 1.001 && (vw_hi - vw_lo) > 0.5 {
        vws_raw.iter().map(|&v| v.clamp(0.0, 1.0)).collect()
    } else if has_vw && (vw_hi - vw_lo).abs() > 1e-4 {
        vws_raw
            .iter()
            .map(|&v| ((v - vw_lo) / (vw_hi - vw_lo)).clamp(0.0, 1.0))
            .collect()
    } else {
        let th = grid_z_span_um.max(1.0);
        z_um.iter().map(|&z| (z / th).clamp(0.0, 1.0)).collect()
    };

    let metadata_verified =
        declared_material.is_some() && (declared_thickness_um.is_some() || !z_unit_str.is_empty());

    Ok(ParsedComsolProfile {
        z_um,
        ez_v_cm,
        phi_w,
        metadata: FieldMetadata {
            model_name,
            description,
            dimension: dim,
            declared_material,
            declared_thickness_um,
            z_unit: resolved_z_unit,
            grid_x_span_um,
            grid_z_span_um,
            mean_ez_v_cm,
            metadata_verified,
        },
    })
}

pub fn validate_field_consistency(
    meta: &FieldMetadata,
    selected_material: &str,
    expected_thickness_um: Option<f64>,
) -> Vec<FieldValidationIssue> {
    let mut issues = Vec::new();
    let sel_mat = selected_material.trim().to_ascii_lowercase();

    if !meta.metadata_verified {
        issues.push(FieldValidationIssue {
            field_path: "fields.metadata".to_string(),
            severity: "warning".to_string(),
            message: "Field file lacks material/thickness metadata header — consistency unverified (doğrulanamadı).".to_string(),
        });
    }

    if let Some(decl_mat) = meta.declared_material.as_deref().filter(|&m| m != sel_mat) {
        issues.push(FieldValidationIssue {
            field_path: "fields.material".to_string(),
            severity: "error".to_string(),
            message: format!(
                "Field metadata declares material '{}' (model {:?}), but selected material is '{}'.",
                decl_mat.to_uppercase(),
                meta.model_name.as_deref().unwrap_or("unknown"),
                sel_mat.to_uppercase()
            ),
        });
    }

    if let Some(decl_th) = meta.declared_thickness_um {
        let rel = (meta.grid_z_span_um - decl_th).abs() / decl_th.max(1.0);
        if rel > 0.05 {
            issues.push(FieldValidationIssue {
                field_path: "fields.thickness_um".to_string(),
                severity: "error".to_string(),
                message: format!(
                    "Field header declares thickness {:.1} um, but Z-grid span is {:.1} um ({:.1}% diff).",
                    decl_th,
                    meta.grid_z_span_um,
                    rel * 100.0
                ),
            });
        }
    }

    if let Some(exp_th) = expected_thickness_um.filter(|&v| v > 0.0) {
        let rel = (meta.grid_z_span_um - exp_th).abs() / exp_th;
        if rel > 0.05 {
            issues.push(FieldValidationIssue {
                field_path: "fields.thickness_um".to_string(),
                severity: "error".to_string(),
                message: format!(
                    "Project/expected thickness is {:.1} um, but COMSOL field Z-grid span is {:.1} um ({:.1}% diff).",
                    exp_th,
                    meta.grid_z_span_um,
                    rel * 100.0
                ),
            });
        }
    }

    if meta.grid_z_span_um <= 0.0 {
        issues.push(FieldValidationIssue {
            field_path: "fields.grid_extent".to_string(),
            severity: "error".to_string(),
            message: "COMSOL grid Z-extent must be positive.".to_string(),
        });
    }

    issues
}

fn interp_1d(xs: &[f64], ys: &[f64], x: f64) -> f64 {
    if x <= xs[0] {
        return ys[0];
    }
    let last = xs.len() - 1;
    if x >= xs[last] {
        return ys[last];
    }
    let i1 = xs.partition_point(|&v| v < x).min(last);
    let i0 = i1.saturating_sub(1);
    let frac = (x - xs[i0]) / (xs[i1] - xs[i0]).max(1e-12);
    ys[i0] + frac * (ys[i1] - ys[i0])
}

/// Analytical planar Hecht equation:
/// CCE(z) = (lambda_e / L) * (1 - exp(-d_e / lambda_e)) + (lambda_h / L) * (1 - exp(-d_h / lambda_h))
/// where d_e, d_h are drift distances to the collecting anode (Phi_w = 1) and cathode (Phi_w = 0).
pub fn analytical_planar_hecht_cce(
    z_um: f64,
    thick_um: f64,
    lambda_e_um: f64,
    lambda_h_um: f64,
    anode_at_top: bool,
) -> f64 {
    if !thick_um.is_finite() || thick_um <= 0.0 || !z_um.is_finite() {
        return 0.0;
    }
    let l = thick_um.max(1e-6);
    let z = z_um.clamp(0.0, l);
    let (d_e, d_h) = if anode_at_top { (l - z, z) } else { (z, l - z) };
    let hecht_term = |d: f64, lam: f64| -> f64 {
        if lam.is_infinite() && lam.is_sign_positive() {
            // Exact analytic limit as lambda -> +inf: (lambda / L) * (1 - exp(-d / lambda)) -> d / L
            return d / l;
        }
        if !lam.is_finite() || lam <= 0.0 {
            return 0.0;
        }
        let ratio = d / lam;
        if ratio < 1e-6 {
            (d / l) * (1.0 - 0.5 * ratio)
        } else {
            (lam / l) * (1.0 - (-ratio).exp())
        }
    };
    let term_e = hecht_term(d_e, lambda_e_um);
    let term_h = hecht_term(d_h, lambda_h_um);
    (term_e + term_h).clamp(0.0, 1.0)
}

#[allow(clippy::too_many_arguments)]
/// Shockley-Ramo + Hecht trapping integral at interaction depth z0_um.
/// Returns (cce_total, cce_electron, cce_hole).
pub fn compute_hecht_cce_at_depth(
    z_um: &[f64],
    ez_v_cm: &[f64],
    phi_w: &[f64],
    z0_um: f64,
    mu_e: f64,
    mu_h: f64,
    vsat_e: f64,
    vsat_h: f64,
    tau_e_us: f64,
    tau_h_us: f64,
) -> (f64, f64, f64) {
    let thick = z_um[z_um.len() - 1].max(1.0);
    let z0 = z0_um.clamp(0.0, thick);
    let steps = 64usize;

    // Determine which side is collecting electrode (Phi_w = 1)
    let anode_at_top = phi_w[phi_w.len() - 1] >= phi_w[0];
    let (e_target, h_target) = if anode_at_top {
        (thick, 0.0)
    } else {
        (0.0, thick)
    };

    let drift_contrib = |target: f64, mu: f64, vsat: f64, tau_us: f64, sign: f64| -> f64 {
        let dist = (target - z0).abs();
        if dist < 1e-6 {
            return 0.0;
        }
        let dz_um = (target - z0) / (steps as f64);
        let dz_cm = dz_um.abs() * 1e-4;
        let tau_s = tau_us.max(1e-3) * 1e-6;
        let mut t_s = 0.0;
        let mut cce = 0.0;
        for i in 0..steps {
            let za = z0 + (i as f64) * dz_um;
            let zb = za + dz_um;
            let zm = 0.5 * (za + zb);
            let e_loc = interp_1d(z_um, ez_v_cm, zm).max(10.0);
            let v_cm_s = (mu * e_loc) / (1.0 + (mu * e_loc) / vsat);
            let dt_s = dz_cm / v_cm_s.max(1.0);
            let dphi = interp_1d(z_um, phi_w, zb) - interp_1d(z_um, phi_w, za);
            let survival = (-(t_s + 0.5 * dt_s) / tau_s).exp();
            cce += sign * survival * dphi;
            t_s += dt_s;
        }
        cce.max(0.0)
    };

    // Electron drifts toward Phi_w=1 (+dPhi_w), hole drifts toward Phi_w=0 (-dPhi_w, opposite charge -> positive current!)
    let q_e = drift_contrib(e_target, mu_e, vsat_e, tau_e_us, 1.0);
    let q_h = drift_contrib(h_target, mu_h, vsat_h, tau_h_us, -1.0);
    ((q_e + q_h).clamp(0.0, 1.05), q_e, q_h)
}

struct XorShift64(u64);
impl XorShift64 {
    fn next_u64(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.0 = x;
        x
    }
    fn uniform(&mut self) -> f64 {
        ((self.next_u64() >> 11) as f64) * (1.0 / ((1u64 << 53) as f64))
    }
    fn normal(&mut self) -> f64 {
        let u1 = self.uniform().max(1e-12);
        let u2 = self.uniform();
        (-2.0 * u1.ln()).sqrt() * (2.0 * std::f64::consts::PI * u2).cos()
    }
}

pub fn run_semiconductor_3d_mca(
    root: &Path,
    req: &SemiMcaRequest,
) -> Result<SemiMcaReport, String> {
    let field_full = {
        let p = PathBuf::from(&req.field_path);
        if p.is_absolute() {
            p
        } else {
            root.join(p)
        }
    };
    let txt = fs::read_to_string(&field_full)
        .map_err(|e| format!("Cannot read COMSOL field '{}': {e}", field_full.display()))?;
    run_semiconductor_3d_mca_from_text(&txt, req)
}

pub fn run_semiconductor_3d_mca_from_text(
    txt: &str,
    req: &SemiMcaRequest,
) -> Result<SemiMcaReport, String> {
    let parsed = parse_comsol_profile(txt)?;
    let validation_issues =
        validate_field_consistency(&parsed.metadata, &req.material, req.expected_thickness_um);
    let errors: Vec<String> = validation_issues
        .iter()
        .filter(|i| i.severity == "error")
        .map(|i| format!("{}: {}", i.field_path, i.message))
        .collect();
    if !errors.is_empty() && !req.allow_mismatch {
        return Err(format!("Field validation failed — {}", errors.join(" | ")));
    }
    let (z_um, ez_v_cm, phi_w) = (parsed.z_um, parsed.ez_v_cm, parsed.phi_w);
    let thick_um = z_um[z_um.len() - 1].max(1.0);
    let mat = semi_material(&req.material);
    let tau_e = req.tau_e_us.filter(|&v| v > 0.0).unwrap_or(mat.tau_e_us);
    let tau_h = req.tau_h_us.filter(|&v| v > 0.0).unwrap_or(mat.tau_h_us);

    let mean_ez_v_cm = parsed.metadata.mean_ez_v_cm.max(10.0);
    let ve_cm_s = (mat.mu_e * mean_ez_v_cm) / (1.0 + (mat.mu_e * mean_ez_v_cm) / mat.vsat_e);
    let vh_cm_s = (mat.mu_h * mean_ez_v_cm) / (1.0 + (mat.mu_h * mean_ez_v_cm) / mat.vsat_h);
    let lambda_e_um = ve_cm_s * (tau_e * 1e-6) * 1e4;
    let lambda_h_um = vh_cm_s * (tau_h * 1e-6) * 1e4;
    let lambda_e_over_l = lambda_e_um / thick_um.max(1.0);
    let lambda_h_over_l = lambda_h_um / thick_um.max(1.0);

    // Precompute numerical COMSOL/Ramo CCE(z), analytical planar Hecht CCE(z), and Ramo Phi_w(z)
    let anode_at_top = phi_w[phi_w.len() - 1] >= phi_w[0];
    let n_prof = 41usize;
    let mut cce_z_um = Vec::with_capacity(n_prof);
    let mut cce_total = Vec::with_capacity(n_prof);
    let mut cce_hecht_analytic = Vec::with_capacity(n_prof);
    let mut cce_electron = Vec::with_capacity(n_prof);
    let mut cce_hole = Vec::with_capacity(n_prof);
    let mut ramo_phi_w = Vec::with_capacity(n_prof);
    for i in 0..n_prof {
        let z = thick_um * (i as f64) / ((n_prof - 1) as f64);
        let (ct, ce, ch) = compute_hecht_cce_at_depth(
            &z_um, &ez_v_cm, &phi_w, z, mat.mu_e, mat.mu_h, mat.vsat_e, mat.vsat_h, tau_e, tau_h,
        );
        let ca = analytical_planar_hecht_cce(z, thick_um, lambda_e_um, lambda_h_um, anode_at_top);
        cce_z_um.push(z);
        cce_total.push(ct);
        cce_hecht_analytic.push(ca);
        cce_electron.push(ce);
        cce_hole.push(ch);
        ramo_phi_w.push(interp_1d(&z_um, &phi_w, z));
    }

    // Monte Carlo depth-attenuated photon interactions with Fano + ENC noise
    let events = req.events.clamp(500, 100_000);
    let energy_kev = req.energy_kev.max(1.0);
    let n_eh_full = (energy_kev * 1e3) / mat.w_ev;
    let sigma_fano_e = (mat.fano * n_eh_full).sqrt();
    let sigma_tot_kev =
        ((sigma_fano_e.powi(2) + req.enc_electrons.max(0.0).powi(2)).sqrt() * mat.w_ev) * 1e-3;
    let atten = semiconductor_attenuation_per_cm(mat.id, energy_kev);
    let mu_per_um = atten.mu_total_per_cm * 1e-4;
    let exp_max = 1.0 - (-mu_per_um * thick_um).exp();

    let mut rng = XorShift64(2026_1206_9876);
    let mut energies = Vec::with_capacity(events);
    let mut cce_sum = 0.0;
    for _ in 0..events {
        let u = rng.uniform();
        let z = if exp_max > 1e-4 {
            (-(1.0 - u * exp_max).max(1e-12).ln() / mu_per_um).clamp(0.0, thick_um)
        } else {
            u * thick_um
        };
        let cce = interp_1d(&cce_z_um, &cce_total, z);
        cce_sum += cce;
        let e_meas = (energy_kev * cce + rng.normal() * sigma_tot_kev).max(0.0);
        energies.push(e_meas);
    }
    let mean_cce_pct = (cce_sum / (events as f64)) * 100.0;

    let bins = req.bins.clamp(16, 256);
    let e_min = (energy_kev * 0.25).max(0.0);
    let e_max = energy_kev * 1.12;
    let bin_w = (e_max - e_min) / (bins as f64);
    let mut mca_counts = vec![0u64; bins];
    for &e in &energies {
        if e >= e_min && e < e_max {
            let b = (((e - e_min) / bin_w).floor() as usize).min(bins - 1);
            mca_counts[b] += 1;
        }
    }
    let mca_energy_kev: Vec<f64> = (0..bins)
        .map(|i| e_min + ((i as f64) + 0.5) * bin_w)
        .collect();

    let (peak_idx, &peak_cnt) = mca_counts
        .iter()
        .enumerate()
        .max_by_key(|&(_, c)| c)
        .unwrap_or((bins / 2, &1));
    let peak_energy_kev = mca_energy_kev[peak_idx];
    let half = (peak_cnt as f64) * 0.5;
    let mut lo_idx = peak_idx;
    while lo_idx > 0 && (mca_counts[lo_idx] as f64) > half {
        lo_idx -= 1;
    }
    let mut hi_idx = peak_idx;
    while hi_idx + 1 < bins && (mca_counts[hi_idx] as f64) > half {
        hi_idx += 1;
    }
    let fwhm_kev = (((hi_idx - lo_idx).max(1) as f64) * bin_w).max(2.355 * sigma_tot_kev);
    let resolution_pct = (fwhm_kev / peak_energy_kev.max(1e-6)) * 100.0;
    let tail_cnt = energies
        .iter()
        .filter(|&&e| e < peak_energy_kev - 1.5 * fwhm_kev)
        .count();
    let tail_fraction_pct = (tail_cnt as f64 / (events as f64)) * 100.0;

    let summary = format!(
        "{} ({:.0} µm, E={:.0} V/cm, {:.1} keV): λ_e/L={:.2}, λ_h/L={:.2}, Mean CCE={:.2}%, Peak={:.2} keV, FWHM={:.2} keV (R={:.2}%), Tail={:.1}%.",
        mat.name,
        thick_um,
        mean_ez_v_cm,
        energy_kev,
        lambda_e_over_l,
        lambda_h_over_l,
        mean_cce_pct,
        peak_energy_kev,
        fwhm_kev,
        resolution_pct,
        tail_fraction_pct
    );

    Ok(SemiMcaReport {
        material_name: mat.name.to_string(),
        field_source: req.field_path.clone(),
        thickness_um: thick_um,
        energy_kev,
        events,
        tau_e_us: tau_e,
        tau_h_us: tau_h,
        mean_ez_v_cm,
        lambda_e_um,
        lambda_h_um,
        lambda_e_over_l,
        lambda_h_over_l,
        mean_cce_pct,
        peak_energy_kev,
        fwhm_kev,
        resolution_pct,
        tail_fraction_pct,
        cce_z_um,
        cce_total,
        cce_hecht_analytic,
        cce_electron,
        cce_hole,
        ramo_phi_w,
        mca_energy_kev,
        mca_counts,
        field_metadata: parsed.metadata,
        validation_issues,
        summary,
    })
}

// ============================================================================
// 4. Native CERN ROOT Inspector & Canvas Generator (WSL2 /snap/bin/root)
// ============================================================================

#[derive(Debug, Clone, Deserialize)]
pub struct RootInspectRequest {
    #[serde(default)]
    pub root_path: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct RootInspectReport {
    pub root_file: String,
    pub tree_name: String,
    pub branches: Vec<String>,
    pub entries: u64,
    pub nonzero_entries: u64,
    pub mean_kev: f64,
    pub rms_kev: f64,
    pub fit_mean_kev: f64,
    pub fit_sigma_kev: f64,
    pub monoenergetic_unbroadened: bool,
    pub png_rel_path: String,
    pub summary: String,
}

/// Compute integer-centered 1.0 keV/bin histogram grid `(nbins, lo, hi)` so integer lines
/// (511, 662, 1173, 1332 keV) sit at exact bin centers without half-bin shift bias.
pub fn compute_root_hist_binning(emax_kev: f64) -> (usize, f64, f64) {
    let eff = if emax_kev > 0.0 && emax_kev.is_finite() {
        emax_kev
    } else {
        600.0
    };
    let nbins = ((((eff * 1.15) / 50.0).ceil() as usize) * 50).max(100);
    (nbins, -0.5, (nbins as f64) - 0.5)
}

/// Analyze unbinned samples around `approx_pk` to distinguish unbroadened monoenergetic
/// Geant4 depositions (RMS < 0.05 keV) from detector-broadened photopeaks.
pub fn analyze_peak_window_samples(samples: &[f64], approx_pk: f64) -> (f64, f64, bool) {
    let mut t_n = 0usize;
    let mut t_sum = 0.0;
    let mut t_sq = 0.0;
    let mut w_n = 0usize;
    let mut w_sum = 0.0;
    let mut w_sq = 0.0;
    for &v in samples {
        if v <= 0.0 || !v.is_finite() {
            continue;
        }
        let d = (v - approx_pk).abs();
        if d <= 2.0 {
            t_n += 1;
            t_sum += v;
            t_sq += v * v;
        }
        if d <= 20.0 {
            w_n += 1;
            w_sum += v;
            w_sq += v * v;
        }
    }
    if t_n > 0 {
        let tm = t_sum / (t_n as f64);
        let tv = (t_sq / (t_n as f64)) - tm * tm;
        let tr = if tv > 0.0 { tv.sqrt() } else { 0.0 };
        if tr < 0.05 {
            return (tm, tr, true);
        }
    }
    if w_n > 0 {
        let wm = w_sum / (w_n as f64);
        let wv = (w_sq / (w_n as f64)) - wm * wm;
        let wr = if wv > 0.0 { wv.sqrt() } else { 0.0 };
        return (wm, wr, false);
    }
    (approx_pk, 0.0, false)
}

pub fn find_latest_geant4_root(root: &Path) -> Option<PathBuf> {
    let dir = root.join("cache").join("2_transport");
    let mut candidates = Vec::new();
    if let Ok(entries) = fs::read_dir(&dir) {
        for e in entries.flatten() {
            let p = e.path().join("step2_hits.root");
            if p.is_file() {
                let mtime = fs::metadata(&p).and_then(|m| m.modified()).ok();
                candidates.push((mtime, p));
            }
        }
    }
    candidates.sort_by_key(|a| std::cmp::Reverse(a.0));
    candidates.into_iter().next().map(|(_, p)| p)
}

pub fn run_root_inspect(
    root: &Path,
    req: &RootInspectRequest,
) -> Result<RootInspectReport, String> {
    let root_file = match &req.root_path {
        Some(p) if !p.trim().is_empty() => {
            let pb = PathBuf::from(p.trim());
            if pb.is_absolute() {
                pb
            } else {
                root.join(pb)
            }
        }
        _ => find_latest_geant4_root(root).ok_or(
            "No Geant4 step2_hits.root found in cache/2_transport/. Run LOD-1 or LOD-2 first.",
        )?,
    };
    if !root_file.is_file() {
        return Err(format!("ROOT file not found: {}", root_file.display()));
    }

    let out_dir = root.join("cache").join("_root");
    fs::create_dir_all(&out_dir).map_err(|e| e.to_string())?;
    let wsl_src = windows_path_to_wsl(&root_file);
    let wsl_out = windows_path_to_wsl(&out_dir);

    // Copy into WSL $HOME/.detforge_root_tmp so Snap-confined /snap/bin/root has full read/write permission
    let macro_cpp = r##"
#include <TFile.h>
#include <TTree.h>
#include <TKey.h>
#include <TLeaf.h>
#include <TH1D.h>
#include <TF1.h>
#include <TCanvas.h>
#include <TStyle.h>
#include <cmath>
#include <fstream>
#include <iostream>
#include <string>
#include <vector>

void inspect_detforge(const char* fname, const char* out_json, const char* out_png) {
  gStyle->SetOptStat(1110);
  gStyle->SetOptFit(1111);
  TFile* f = TFile::Open(fname, "READ");
  if (!f || f->IsZombie()) { std::cerr << "Cannot open ROOT file\n"; return; }
  TTree* tr = nullptr;
  std::string tname = "none";
  TIter next(f->GetListOfKeys());
  while (TKey* key = (TKey*)next()) {
    TObject* obj = key->ReadObj();
    if (obj && obj->InheritsFrom("TTree")) {
      tr = (TTree*)obj;
      tname = tr->GetName();
      break;
    }
  }
  if (!tr) { std::cerr << "No TTree found\n"; return; }

  std::vector<std::string> branches;
  std::string edep_branch;
  TObjArray* bl = tr->GetListOfBranches();
  for (int i = 0; i < bl->GetEntries(); ++i) {
    std::string bn = bl->At(i)->GetName();
    branches.push_back(bn);
    if (edep_branch.empty() && (bn.find("edep") != std::string::npos || bn.find("Edep") != std::string::npos || bn.find("Energy") != std::string::npos)) {
      edep_branch = bn;
    }
  }
  if (edep_branch.empty() && !branches.empty()) edep_branch = branches[0];

  Long64_t n = tr->GetEntries();
  Long64_t nz = tr->GetEntries((edep_branch + ">0").c_str());
  double emax = tr->GetMaximum(edep_branch.c_str());
  if (emax <= 0) emax = 600.0;

  // Integer-centered 1.0 keV/bin grid [-0.5, nbins - 0.5] so integer lines (511, 662 keV) sit at exact bin center
  int nbins = (int)std::ceil((emax * 1.15) / 50.0) * 50;
  if (nbins < 100) nbins = 100;
  TH1D* h = new TH1D("h_edep", "DetForge Studio - CERN ROOT Spectrum (1 keV/bin);E_{dep} (keV);Counts / keV", nbins, -0.5, (double)nbins - 0.5);
  tr->Draw((edep_branch + ">>h_edep").c_str(), (edep_branch + ">0").c_str(), "goff");

  double mean = h->GetMean();
  double rms = h->GetRMS();
  int max_bin = h->GetMaximumBin();
  double pk = h->GetBinCenter(max_bin);

  // Two-scale unbinned peak check: tight [pk-2, pk+2] detects monoenergetic Geant4 E_dep lines
  TLeaf* leaf = tr->GetLeaf(edep_branch.c_str());
  Long64_t t_n = 0, w_n = 0;
  double t_sum = 0.0, t_sq = 0.0, w_sum = 0.0, w_sq = 0.0;
  if (leaf) {
    for (Long64_t i = 0; i < n; ++i) {
      tr->GetEntry(i);
      double v = leaf->GetValue();
      if (v <= 0.0) continue;
      double d = std::fabs(v - pk);
      if (d <= 2.0) { t_n++; t_sum += v; t_sq += v * v; }
      if (d <= 20.0) { w_n++; w_sum += v; w_sq += v * v; }
    }
  }

  double fit_mean = pk;
  double fit_sigma = 0.0;
  bool monoenergetic_unbroadened = false;
  if (t_n > 0) {
    double tm = t_sum / (double)t_n;
    double tv = (t_sq / (double)t_n) - tm * tm;
    double trms = tv > 0.0 ? std::sqrt(tv) : 0.0;
    if (trms < 0.05) {
      monoenergetic_unbroadened = true;
      fit_mean = tm;
      fit_sigma = trms;
    }
  }
  if (!monoenergetic_unbroadened && w_n > 0) {
    double wm = w_sum / (double)w_n;
    double wv = (w_sq / (double)w_n) - wm * wm;
    double wrms = wv > 0.0 ? std::sqrt(wv) : 0.0;
    if (w_n > 20 && wrms >= 0.05) {
      TF1* g = new TF1("gpeak", "gaus", pk - 2.5 * wrms, pk + 2.5 * wrms);
      h->Fit(g, "QRN");
      if (g->GetParameter(1) > 0 && g->GetParameter(2) > 0) {
        fit_mean = g->GetParameter(1);
        fit_sigma = g->GetParameter(2);
      } else {
        fit_mean = wm;
        fit_sigma = wrms;
      }
    } else {
      fit_mean = wm;
      fit_sigma = wrms;
    }
  }

  TCanvas* c = new TCanvas("c_df", "DetForge ROOT", 920, 520);
  c->SetGrid();
  h->SetFillColorAlpha(kAzure + 7, 0.45);
  h->SetLineColor(kAzure + 2);
  h->SetLineWidth(2);
  h->Draw("HIST");
  if (!monoenergetic_unbroadened && h->GetFunction("gpeak")) h->GetFunction("gpeak")->Draw("SAME");
  c->SaveAs(out_png);

  std::ofstream js(out_json);
  js << "{\n";
  js << "  \"tree_name\": \"" << tname << "\",\n";
  js << "  \"branches\": [";
  for (size_t i = 0; i < branches.size(); ++i) {
    if (i > 0) js << ", ";
    js << "\"" << branches[i] << "\"";
  }
  js << "],\n";
  js << "  \"entries\": " << n << ",\n";
  js << "  \"nonzero_entries\": " << nz << ",\n";
  js << "  \"mean_kev\": " << mean << ",\n";
  js << "  \"rms_kev\": " << rms << ",\n";
  js << "  \"fit_mean_kev\": " << fit_mean << ",\n";
  js << "  \"fit_sigma_kev\": " << fit_sigma << ",\n";
  js << "  \"monoenergetic_unbroadened\": " << (monoenergetic_unbroadened ? "true" : "false") << "\n";
  js << "}\n";
  js.close();
  f->Close();
}
"##;

    let macro_win = out_dir.join("inspect_detforge.C");
    fs::write(&macro_win, macro_cpp).map_err(|e| e.to_string())?;
    let wsl_macro = windows_path_to_wsl(&macro_win);

    let bash_cmd = format!(
        "set -e; TMP=\"$HOME/.detforge_root_tmp\"; mkdir -p \"$TMP\"; \
         cp \"{wsl_src}\" \"$TMP/input.root\"; \
         cp \"{wsl_macro}\" \"$TMP/inspect_detforge.C\"; \
         ROOTBIN=$(which root 2>/dev/null || echo /snap/bin/root); \
         \"$ROOTBIN\" -l -b -q \"$TMP/inspect_detforge.C(\\\"$TMP/input.root\\\",\\\"$TMP/summary.json\\\",\\\"$TMP/root_spectrum.png\\\")\" >/dev/null 2>&1; \
         cp \"$TMP/summary.json\" \"{wsl_out}/summary.json\"; \
         cp \"$TMP/root_spectrum.png\" \"{wsl_out}/root_spectrum.png\""
    );

    let out = Command::new("wsl")
        .args(["-e", "bash", "-lc", &bash_cmd])
        .output()
        .map_err(|e| format!("Failed invoking WSL2 CERN ROOT: {e}"))?;
    if !out.status.success() {
        return Err(format!(
            "CERN ROOT analysis failed: {}",
            String::from_utf8_lossy(&out.stderr)
        ));
    }

    let summary_txt = fs::read_to_string(out_dir.join("summary.json"))
        .map_err(|e| format!("ROOT summary.json missing: {e}"))?;
    let val: serde_json::Value = serde_json::from_str(&summary_txt)
        .map_err(|e| format!("Invalid ROOT summary JSON: {e}"))?;

    let tree_name = val["tree_name"].as_str().unwrap_or("hits").to_string();
    let branches: Vec<String> = val["branches"]
        .as_array()
        .map(|a| {
            a.iter()
                .filter_map(|v| v.as_str().map(String::from))
                .collect()
        })
        .unwrap_or_default();
    let entries = val["entries"].as_u64().unwrap_or(0);
    let nonzero_entries = val["nonzero_entries"].as_u64().unwrap_or(0);
    let mean_kev = val["mean_kev"].as_f64().unwrap_or(0.0);
    let rms_kev = val["rms_kev"].as_f64().unwrap_or(0.0);
    let fit_mean_kev = val["fit_mean_kev"].as_f64().unwrap_or(mean_kev);
    let fit_sigma_kev = val["fit_sigma_kev"].as_f64().unwrap_or(rms_kev);
    let mono = val["monoenergetic_unbroadened"].as_bool().unwrap_or(false);

    let mode_note = if mono {
        "unbroadened Geant4 E_dep delta peak"
    } else {
        "Gaussian photopeak fit"
    };
    let summary = format!(
        "CERN ROOT TTree '{}' ({} entries, {} nonzero, branches: {}): Mean = {:.2} keV, Peak = {:.2} +/- {:.2} keV ({}).",
        tree_name,
        entries,
        nonzero_entries,
        branches.join(", "),
        mean_kev,
        fit_mean_kev,
        fit_sigma_kev,
        mode_note
    );

    Ok(RootInspectReport {
        root_file: root_file.display().to_string(),
        tree_name,
        branches,
        entries,
        nonzero_entries,
        mean_kev,
        rms_kev,
        fit_mean_kev,
        fit_sigma_kev,
        monoenergetic_unbroadened: mono,
        png_rel_path: "cache/_root/root_spectrum.png".to_string(),
        summary,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn infinite_lifetime_hecht_matches_unity_shockley_ramo() {
        let z_um = vec![0.0, 150.0, 300.0];
        let ez = vec![3333.0, 3333.0, 3333.0];
        let phi_w = vec![0.0, 0.5, 1.0];
        let (tot, qe, qh) = compute_hecht_cce_at_depth(
            &z_um, &ez, &phi_w, 100.0, 1400.0, 480.0, 1.07e7, 8.34e6, 1e6, 1e6,
        );
        assert!((tot - 1.0).abs() < 1e-3, "Expected CCE=1.0, got {tot}");
        assert!((qe - 2.0 / 3.0).abs() < 1e-2);
        assert!((qh - 1.0 / 3.0).abs() < 1e-2);
    }

    #[test]
    fn parses_2d_si_pin_300um_and_validates_matching_vs_mismatched_pairs() {
        let path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../examples/fields/si_pin_300um_comsol.txt");
        let txt = fs::read_to_string(&path).expect("example COMSOL field should exist");
        let prof = parse_comsol_profile(&txt).unwrap();
        assert_eq!(prof.metadata.dimension, 2);
        assert!((prof.metadata.grid_z_span_um - 300.0).abs() < 1e-6);
        assert_eq!(prof.metadata.declared_material.as_deref(), Some("si"));
        assert!(prof.metadata.metadata_verified);
        assert!(prof.metadata.mean_ez_v_cm > 2000.0 && prof.metadata.mean_ez_v_cm < 5000.0);

        let ok_issues = validate_field_consistency(&prof.metadata, "si", Some(300.0));
        assert!(
            ok_issues.is_empty(),
            "Expected clean match, got {ok_issues:?}"
        );

        let mat_issues = validate_field_consistency(&prof.metadata, "czt", Some(300.0));
        assert!(mat_issues
            .iter()
            .any(|i| i.field_path == "fields.material" && i.severity == "error"));

        let th_issues = validate_field_consistency(&prof.metadata, "si", Some(100.0));
        assert!(th_issues
            .iter()
            .any(|i| i.field_path == "fields.thickness_um" && i.severity == "error"));

        let raw_no_meta = "0 0 0 0 0 0 -200000 0\n0 0 300 100 0 0 -200000 1\n";
        let prof_nm = parse_comsol_profile(raw_no_meta).unwrap();
        assert!(!prof_nm.metadata.metadata_verified);
        assert!((prof_nm.metadata.grid_z_span_um - 300.0).abs() < 1e-6);
        let nm_issues = validate_field_consistency(&prof_nm.metadata, "si", None);
        assert!(nm_issues
            .iter()
            .any(|i| i.field_path == "fields.metadata" && i.severity == "warning"));
    }

    fn attenuated_hecht_mean_cce(l_um: f64, lam_e: f64, lam_h: f64, mu_per_um: f64) -> f64 {
        let steps = 400usize;
        let dz = l_um / (steps as f64);
        let re = lam_e / l_um;
        let rh = lam_h / l_um;
        let mut num = 0.0;
        let mut den = 0.0;
        for i in 0..steps {
            let z = ((i as f64) + 0.5) * dz;
            let w = (-mu_per_um * z).exp();
            let cce = re * (1.0 - (-(l_um - z) / lam_e).exp()) + rh * (1.0 - (-z / lam_h).exp());
            num += w * cce * dz;
            den += w * dz;
        }
        num / den.max(1e-12)
    }

    #[test]
    fn thin_czt_has_near_zero_tailing_while_thick_5mm_czt_shows_strong_hecht_tailing() {
        let make_field = |thick_um: f64, ez_v_cm: f64| -> String {
            let ez_vm = -ez_v_cm * 100.0;
            let mut s = format!(
                "% Model: CZT_{:.0}um_Planar.mph\n% Dimension: 2\n% X (um) Z (um) V (V) es.Ex (V/m) es.Ez (V/m) Vw (1)\n",
                thick_um
            );
            for i in 0..=20 {
                let z = thick_um * (i as f64) / 20.0;
                let vw = (i as f64) / 20.0;
                let v = ez_v_cm * (z * 1e-4);
                s.push_str(&format!("0.0 {z:.3} {v:.4} 0.0 {ez_vm:.3e} {vw:.6}\n"));
            }
            s
        };

        // Identical mu*tau and E = 10 kV/cm; only thickness L changes (100 um vs 5000 um)
        let thin_txt = make_field(100.0, 10_000.0);
        let thick_txt = make_field(5000.0, 10_000.0);

        let base_req = SemiMcaRequest {
            field_path: "synthetic".to_string(),
            material: "czt".to_string(),
            energy_kev: 662.0,
            events: 8000,
            tau_e_us: None,
            tau_h_us: None,
            enc_electrons: 120.0,
            bins: 64,
            expected_thickness_um: None,
            allow_mismatch: false,
        };

        let thin = run_semiconductor_3d_mca_from_text(&thin_txt, &base_req).unwrap();
        let thick = run_semiconductor_3d_mca_from_text(&thick_txt, &base_req).unwrap();

        // Thin 100 um CZT: lambda_h/L = 20 >> 1 -> negligible trapping, tailing ~ 0%
        assert!(
            thin.lambda_h_over_l > 10.0,
            "Expected thin lambda_h/L > 10, got {}",
            thin.lambda_h_over_l
        );
        assert!(
            thin.tail_fraction_pct < 2.0,
            "Thin 100 um CZT should have ~0% tailing, got {}%",
            thin.tail_fraction_pct
        );

        // Thick 5 mm CZT: lambda_h/L = 0.40 < 1 -> pronounced hole trapping & tail > 30%
        assert!(
            thick.lambda_h_over_l < 0.5,
            "Expected thick lambda_h/L < 0.5, got {}",
            thick.lambda_h_over_l
        );
        assert!(
            thick.tail_fraction_pct > 30.0,
            "Thick 5 mm CZT must show strong tailing, got {}%",
            thick.tail_fraction_pct
        );

        // Analytical attenuation-weighted Hecht expectation check using NIST XCOM mu_total(662 keV)
        let atten = semiconductor_attenuation_per_cm("czt", 662.0);
        let mu_per_um = atten.mu_total_per_cm * 1e-4;
        let exp_thin =
            attenuated_hecht_mean_cce(100.0, thin.lambda_e_um, thin.lambda_h_um, mu_per_um) * 100.0;
        let exp_thick =
            attenuated_hecht_mean_cce(5000.0, thick.lambda_e_um, thick.lambda_h_um, mu_per_um)
                * 100.0;
        assert!(
            (thin.mean_cce_pct - exp_thin).abs() < 1.5,
            "Thin CCE {:.2}% vs analytical Hecht {:.2}%",
            thin.mean_cce_pct,
            exp_thin
        );
        assert!(
            (thick.mean_cce_pct - exp_thick).abs() < 2.0,
            "Thick CCE {:.2}% vs analytical Hecht {:.2}%",
            thick.mean_cce_pct,
            exp_thick
        );
    }

    #[test]
    fn uniform_field_numerical_cce_matches_analytical_hecht_within_one_percent() {
        let thick_um = 2000.0;
        let ez_v_cm = 1500.0;
        let z_um = vec![0.0, 500.0, 1000.0, 1500.0, 2000.0];
        let ez = vec![ez_v_cm; 5];
        let phi_w = vec![0.0, 0.25, 0.5, 0.75, 1.0];

        let mat = semi_material("czt");
        let ve = (mat.mu_e * ez_v_cm) / (1.0 + (mat.mu_e * ez_v_cm) / mat.vsat_e);
        let vh = (mat.mu_h * ez_v_cm) / (1.0 + (mat.mu_h * ez_v_cm) / mat.vsat_h);
        let lam_e = ve * (mat.tau_e_us * 1e-6) * 1e4;
        let lam_h = vh * (mat.tau_h_us * 1e-6) * 1e4;

        for k in 0..=20 {
            let z = thick_um * (k as f64) / 20.0;
            let (num_cce, _, _) = compute_hecht_cce_at_depth(
                &z_um,
                &ez,
                &phi_w,
                z,
                mat.mu_e,
                mat.mu_h,
                mat.vsat_e,
                mat.vsat_h,
                mat.tau_e_us,
                mat.tau_h_us,
            );
            let ana_cce = analytical_planar_hecht_cce(z, thick_um, lam_e, lam_h, true);
            let diff = (num_cce - ana_cce).abs();
            assert!(
                diff < 0.01,
                "At z={z} um: numerical CCE={num_cce:.5} vs analytical Hecht={ana_cce:.5} (diff={diff:.5} >= 1%)"
            );
        }
    }

    #[test]
    fn root_511_kev_regression_has_zero_half_bin_bias_for_monoenergetic_and_broadened_peaks() {
        let (nbins, lo, hi) = compute_root_hist_binning(511.0);
        assert_eq!(nbins, 600);
        let bin_w = (hi - lo) / (nbins as f64);
        assert!((bin_w - 1.0).abs() < 1e-12);
        let idx = ((511.0 - lo) / bin_w).floor() as usize;
        let center = lo + ((idx as f64) + 0.5) * bin_w;
        assert!(
            (center - 511.0).abs() < 1e-12,
            "Expected exact 511.0 keV center, got {center}"
        );

        // Unbroadened Geant4 monoenergetic 511 keV + Compton continuum
        let mut mono_samples = vec![511.0; 1916];
        for i in 0..1000 {
            mono_samples.push(50.0 + (i as f64) * 0.29);
        }
        let (m, s, is_mono) = analyze_peak_window_samples(&mono_samples, center);
        assert!(is_mono);
        assert!((m - 511.0).abs() < 1e-9, "Monoenergetic peak bias: {m}");
        assert!(s < 1e-9);

        // Detector-broadened 511 keV peak (sigma = 5 keV): centroid within 3*sigma/sqrt(N)
        let mut rng = XorShift64(511_2026_1206);
        let n_broad = 4000usize;
        let sigma_true = 5.0;
        let broad: Vec<f64> = (0..n_broad)
            .map(|_| 511.0 + rng.normal() * sigma_true)
            .collect();
        let (bm, bs, is_bmono) = analyze_peak_window_samples(&broad, 511.0);
        assert!(!is_bmono);
        let se = sigma_true / (n_broad as f64).sqrt();
        assert!(
            (bm - 511.0).abs() < 3.5 * se,
            "Broadened centroid {bm:.4} outside 3.5*SE ({:.4})",
            3.5 * se
        );
        assert!(
            (bs - sigma_true).abs() < 0.4,
            "Broadened sigma {bs:.3} vs {sigma_true}"
        );
    }

    #[test]
    fn studio_version_comes_from_workspace_cargo_toml() {
        let rep = discover_engine_suite(Path::new("."));
        assert_eq!(rep.studio_version, env!("CARGO_PKG_VERSION"));
        assert!(
            !rep.studio_version.is_empty(),
            "studio version must be set from Cargo.toml"
        );
    }

    #[test]
    fn commercial_tools_are_strictly_optional_and_open_paths_work_without_them() {
        let suite = discover_engine_suite_with_opts(Path::new("."), false);
        let comsol = suite.engines.iter().find(|e| e.id == "comsol").unwrap();
        let ltspice = suite.engines.iter().find(|e| e.id == "ltspice").unwrap();
        assert!(!comsol.available && comsol.optional && comsol.license_kind == "commercial");
        assert!(!ltspice.available && ltspice.optional && ltspice.license_kind == "commercial");
        assert!(comsol.status_text.to_ascii_lowercase().contains("optional"));
        assert!(ltspice
            .status_text
            .to_ascii_lowercase()
            .contains("optional"));

        // Imported/open planar field + Hecht MCA runs with zero COMSOL dependency
        let path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../examples/fields/si_pin_300um_comsol.txt");
        let txt = fs::read_to_string(&path).unwrap();
        let rep = run_semiconductor_3d_mca_from_text(
            &txt,
            &SemiMcaRequest {
                field_path: "examples/fields/si_pin_300um_comsol.txt".to_string(),
                material: "si".to_string(),
                energy_kev: 59.5,
                events: 2000,
                tau_e_us: None,
                tau_h_us: None,
                enc_electrons: 120.0,
                bins: 64,
                expected_thickness_um: Some(300.0),
                allow_mismatch: false,
            },
        )
        .unwrap();
        assert!((rep.thickness_um - 300.0).abs() < 1e-6);
        assert!(rep.mean_cce_pct > 99.0);
    }

    #[test]
    fn czt_hole_trapping_reduces_cce_near_anode() {
        let z_um = vec![0.0, 500.0, 1000.0, 2000.0];
        let ez = vec![1500.0; 4];
        let phi_w = vec![0.0, 0.25, 0.5, 1.0];
        // Near cathode (z=200 um): electrons drift long (high mu*tau), holes drift short -> high CCE
        let (cce_cath, _, _) = compute_hecht_cce_at_depth(
            &z_um, &ez, &phi_w, 200.0, 1000.0, 50.0, 1.0e7, 4.0e6, 4.0, 0.45,
        );
        // Near anode (z=1800 um): holes drift long (low mu_h*tau_h) -> strong trapping -> lower CCE
        let (cce_anod, _, _) = compute_hecht_cce_at_depth(
            &z_um, &ez, &phi_w, 1800.0, 1000.0, 50.0, 1.0e7, 4.0e6, 4.0, 0.45,
        );
        assert!(
            cce_cath > cce_anod + 0.15,
            "CZT must show hole-trapping CCE drop near anode: cath={cce_cath}, anod={cce_anod}"
        );
    }

    #[test]
    fn parses_and_simulates_czt_cdte_hpge_analytic_fields_without_mismatch() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        for (rel, mat, expected_um) in [
            ("examples/fields/czt_planar_5mm_analytic.txt", "czt", 5000.0),
            (
                "examples/fields/cdte_planar_1mm_analytic.txt",
                "cdte",
                1000.0,
            ),
            (
                "examples/fields/hpge_planar_10mm_analytic.txt",
                "hpge",
                10000.0,
            ),
        ] {
            let txt = fs::read_to_string(root.join(rel)).expect(rel);
            let rep = run_semiconductor_3d_mca_from_text(
                &txt,
                &SemiMcaRequest {
                    field_path: rel.to_string(),
                    material: mat.to_string(),
                    energy_kev: 59.5,
                    events: 2000,
                    tau_e_us: None,
                    tau_h_us: None,
                    enc_electrons: 120.0,
                    bins: 64,
                    expected_thickness_um: Some(expected_um),
                    allow_mismatch: false,
                },
            )
            .unwrap_or_else(|e| panic!("{mat} failed: {e}"));
            assert!(
                rep.validation_issues.is_empty(),
                "{mat} had unexpected validation issues: {:?}",
                rep.validation_issues
            );
            assert!((rep.thickness_um - expected_um).abs() < 1e-6);
            if mat == "czt" {
                assert!(
                    rep.tail_fraction_pct > 4.0,
                    "CZT 5 mm must display measurable hole-tailing, got {:.2}%",
                    rep.tail_fraction_pct
                );
            }
        }
    }

    #[test]
    fn pixelated_czt_small_pixel_effect_suppresses_hole_tailing_vs_planar() {
        // Construct a 2D X-Z slice for a 10x5 mm CZT crystal:
        // Planar: Vw(x, z) = 1 - z/L across all x.
        // Pixelated (2 mm pixel centered at x=5000 um): Vw peaks at 1.0 only on the pixel column
        // and decays steeply with z (approx solid-angle Small-Pixel profile).
        let build_slice = |pixelated: bool| -> String {
            let mut s = String::from(
                "% Model: CZT 5mm test\n% Dimension: 2\n% Material: czt\n% Thickness: 5000 um\n\
                 % X (um) Z (um) V (V) es.Ex (V/m) es.Ez (V/m) Vw (1) Ewx (1/m) Ewz (1/m)\n",
            );
            for ix in 0..=10 {
                let x_um = ix as f64 * 1000.0;
                let on_pixel = (x_um - 5000.0).abs() <= 500.0;
                for iz in 0..=20 {
                    let z_um = iz as f64 * 250.0;
                    let frac = z_um / 5000.0;
                    let vw = if !pixelated {
                        1.0 - frac
                    } else if on_pixel {
                        (1.0 - frac).powf(4.0)
                    } else {
                        0.05 * (1.0 - frac).powf(2.0)
                    };
                    s.push_str(&format!(
                        "{x_um:.1} {z_um:.1} {:.3} 0.0 1.0e5 {vw:.6} 0.0 0.0\n",
                        -500.0 * frac
                    ));
                }
            }
            s
        };
        let req = SemiMcaRequest {
            field_path: "test_czt".into(),
            material: "czt".into(),
            energy_kev: 661.657,
            events: 5000,
            tau_e_us: None,
            tau_h_us: None,
            enc_electrons: 120.0,
            bins: 96,
            expected_thickness_um: Some(5000.0),
            allow_mismatch: false,
        };
        let rep_planar = run_semiconductor_3d_mca_from_text(&build_slice(false), &req).unwrap();
        let rep_pixel = run_semiconductor_3d_mca_from_text(&build_slice(true), &req).unwrap();
        assert!(
            rep_pixel.mean_cce_pct > rep_planar.mean_cce_pct + 15.0,
            "pixelated CZT CCE ({:.1}%) should strongly exceed planar ({:.1}%)",
            rep_pixel.mean_cce_pct,
            rep_planar.mean_cce_pct
        );
        assert!(
            rep_pixel.tail_fraction_pct < rep_planar.tail_fraction_pct,
            "pixelated CZT tail ({:.1}%) should be lower than planar ({:.1}%)",
            rep_pixel.tail_fraction_pct,
            rep_planar.tail_fraction_pct
        );
    }

    #[test]
    fn nist_xcom_semiconductor_attenuation_matches_independent_6pt_within_2pct() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let materials = ["si", "hpge", "gaas", "cdte", "czt"];
        let expected_energies = [59.5_f64, 122.0, 356.0, 511.0, 661.7, 1332.0];

        for mat in materials {
            let ref_path = root
                .join("library/semiconductors")
                .join(mat)
                .join("tables/xcom_reference_6pt.csv");
            let txt = fs::read_to_string(&ref_path)
                .unwrap_or_else(|e| panic!("missing {}: {e}", ref_path.display()));
            let mut checked = 0usize;
            for line in txt.lines() {
                let l = line.trim();
                if l.is_empty() || l.starts_with('#') || l.starts_with("energy_kev") {
                    continue;
                }
                let cols: Vec<f64> = l.split(',').map(|s| s.parse::<f64>().unwrap()).collect();
                let (e_kev, _coh_g, compt_g, pe_g, tot_g) =
                    (cols[0], cols[1], cols[2], cols[3], cols[4]);
                assert!(
                    expected_energies.iter().any(|&ex| (ex - e_kev).abs() < 0.2),
                    "unexpected test energy {e_kev} in {}",
                    ref_path.display()
                );

                let got = semiconductor_attenuation_per_cm(mat, e_kev);
                let rho = got.density_g_cm3;
                let ref_tot = tot_g * rho;
                let ref_pe = pe_g * rho;
                let ref_compt = compt_g * rho;

                let rel_tot = (got.mu_total_per_cm - ref_tot).abs() / ref_tot;
                let rel_pe = (got.mu_pe_per_cm - ref_pe).abs() / ref_pe;
                let rel_compt = (got.mu_compton_per_cm - ref_compt).abs() / ref_compt;

                assert!(
                    rel_tot < 0.02,
                    "{mat} @ {e_kev} keV mu_total mismatch: got {:.5} vs XCOM {:.5} ({:.2}%)",
                    got.mu_total_per_cm,
                    ref_tot,
                    rel_tot * 100.0
                );
                assert!(
                    rel_pe < 0.02,
                    "{mat} @ {e_kev} keV mu_pe mismatch: got {:.5} vs XCOM {:.5} ({:.2}%)",
                    got.mu_pe_per_cm,
                    ref_pe,
                    rel_pe * 100.0
                );
                assert!(
                    rel_compt < 0.02,
                    "{mat} @ {e_kev} keV mu_compton mismatch: got {:.5} vs XCOM {:.5} ({:.2}%)",
                    got.mu_compton_per_cm,
                    ref_compt,
                    rel_compt * 100.0
                );
                checked += 1;
            }
            assert_eq!(checked, 6, "{mat}: expected all 6 reference energies");
        }

        // Verify CZT @ 661.7 keV is ~0.431 /cm (NOT the old ~1.70 /cm power-law error!)
        let czt662 = semiconductor_attenuation_per_cm("czt", 661.657);
        assert!(
            (czt662.mu_total_per_cm - 0.4312).abs() < 0.008,
            "CZT 662 keV mu_total expected ~0.431 /cm, got {:.4} /cm",
            czt662.mu_total_per_cm
        );
    }

    #[test]
    fn nist_xcom_k_edges_do_not_interpolate_across_jump() {
        // CZT Cd K-edge (26.71 keV) and Te K-edge (31.81 keV)
        let below_cd = semiconductor_attenuation_per_cm("czt", 26.69);
        let above_cd = semiconductor_attenuation_per_cm("czt", 26.73);
        assert!(
            above_cd.mu_pe_per_cm > 2.5 * below_cd.mu_pe_per_cm,
            "Cd K-edge jump in CZT must remain sharp: below={:.2}, above={:.2}",
            below_cd.mu_pe_per_cm,
            above_cd.mu_pe_per_cm
        );
        let below_te = semiconductor_attenuation_per_cm("czt", 31.79);
        let above_te = semiconductor_attenuation_per_cm("czt", 31.83);
        assert!(
            above_te.mu_pe_per_cm > 1.8 * below_te.mu_pe_per_cm,
            "Te K-edge jump in CZT must remain sharp: below={:.2}, above={:.2}",
            below_te.mu_pe_per_cm,
            above_te.mu_pe_per_cm
        );
        // HPGe Ge K-edge (11.103 keV)
        let below_ge = semiconductor_attenuation_per_cm("hpge", 11.08);
        let above_ge = semiconductor_attenuation_per_cm("hpge", 11.12);
        assert!(
            above_ge.mu_pe_per_cm > 5.0 * below_ge.mu_pe_per_cm,
            "Ge K-edge jump in HPGe must remain sharp: below={:.2}, above={:.2}",
            below_ge.mu_pe_per_cm,
            above_ge.mu_pe_per_cm
        );
    }
}
