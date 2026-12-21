use df_academic::{
    analyze_hardware_csv, analyze_spectroscopy, build_reproducible_bundle,
    compare_experimental_spectrum, compute_resolution_budget, generate_coinc_vcd,
    generate_latex_report, ingest_live_daq_stream, BundleExportRequest, CoincVcdRequest,
    ExpCompareReport, ExpCompareRequest, HardwareBridgeReport, HardwareBridgeRequest,
    LatexExportResponse, LatexReportRequest, LiveDaqIngestRequest, LiveDaqReport, ResolutionBudget,
    ResolutionBudgetRequest, SpectroscopyAnalyzeReport, SpectroscopyAnalyzeRequest,
    VcdExportResponse,
};
use df_cad::{FeatureOp, FeatureTree, MeshValidation};
use df_cad_bridge::{load_stl, CadMeshSummary, Triangle};
use df_calib::curvefit::{
    catalog_datasets, evaluate_holdout_logged, fit_calibration_model, CalibFitReport,
    CalibFitRequest, DatasetSpec, HoldoutCheckReport, HoldoutCheckRequest,
};
use df_calib::import::{npes_preview as parse_npes_json, NpesImportedSpectrum};
use df_calib::labscan::{analyze_lab_scan, LabScanReport, LabScanRequest};
use df_catalog::{parse_spice_subcircuits, Catalog, SpiceSubcircuitInfo};
use df_coinc_engine::{
    run_coincidence_sim, CoincConfig, CoincMode, CoincReport, DiscriminatorKind, TomographyMaterial,
};
use df_core::sha256_bytes;
use df_field_bridge::{
    ramo_to_pwl_pulse, simulate_ramo_pulse, ComsolFieldGrid, RamoPulseResult, RamoSimConfig,
    SemiconductorMaterial,
};
use df_g4_bridge::detect_g4_runner;
use df_multiphysics::{
    discover_engine_suite, run_comsol_batch, run_root_inspect, run_semiconductor_3d_mca,
    ComsolBatchReport, ComsolBatchRequest, EngineSuiteReport, RootInspectReport,
    RootInspectRequest, SemiMcaReport, SemiMcaRequest,
};
use df_orchestrator::{
    HardwareSummary, Orchestrator, RunOptions, StudyReport, Sweep2dReport, Sweep2dRequest,
    SweepRequest,
};
use df_schema::{ComponentCategory, ComponentManifest, FidelityLevel, ParameterDef, ProjectFile};
use df_spice_bridge::{detect_spice_engine, run_single_spice_pulse, SpiceSimParams};
use df_spice_chain::{run_spice_chain, ChainConfig, ChainReport};
use std::sync::atomic::{AtomicBool, Ordering};

pub mod bridge_api;
pub mod daq_api;
pub mod diagnostics;
pub mod filetypes;
pub mod gallery;
pub mod imaging_api;
pub mod neutron_api;
pub mod opt_api;
pub mod optics_api;
pub mod pcb_api;
pub mod radiation_api;
pub mod session;
pub mod spectro_api;

static SERVER_STOP: AtomicBool = AtomicBool::new(false);

/// /api/state mtime/TTL önbelleği: TTL içinde dosya sistemine hiç dokunmadan
/// döner; TTL dolunca yalnız parmak izi (metadata stat'ları) değiştiyse yeniden kurar.
struct StateCache {
    root: PathBuf,
    state: Arc<StateDto>,
    fingerprint: u64,
    built_at: std::time::Instant,
}

static STATE_CACHE: std::sync::Mutex<Option<StateCache>> = std::sync::Mutex::new(None);

/// TTL içindeki istekler dosya sistemine hiç dokunmaz (UI periyodik polling'i).
const STATE_CACHE_TTL: std::time::Duration = std::time::Duration::from_millis(250);

/// SPICE motor listesi için önbellek - WSL kontrolü çok yavaş olduğu için
/// (her WSL subprocess ~100-500ms) bir kez hesaplanır
static SPICE_ENGINES_CACHE: std::sync::Mutex<Option<Vec<String>>> = std::sync::Mutex::new(None);

/// WSL'de ngspice'in varlığını kontrol eder - sonuç önbelleğe alınır
fn detect_ngspice_wsl_cached() -> bool {
    if !cfg!(windows) {
        return false;
    }
    // WSL subprocess çok yavaş (~100-500ms), bu yüzden tek bir kez çalıştırılır
    // ve sonuç önbelleğe alınır
    static WSL_NGSPICE_SEEN: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *WSL_NGSPICE_SEEN.get_or_init(|| {
        Command::new("wsl")
            .args(["-e", "bash", "-lc", "command -v ngspice >/dev/null 2>&1"])
            .status()
            .map(|s| s.success())
            .unwrap_or(false)
    })
}

/// PATH değişkeninde bir executabe bulunur mu
fn find_in_path(names: &[&str]) -> Option<PathBuf> {
    let path_var = std_env::var_os("PATH")?;
    for dir in std_env::split_paths(&path_var) {
        for name in names {
            let cand = dir.join(name);
            if cand.is_file() {
                return Some(cand);
            }
        }
    }
    None
}

/// LTspice'in Windows'ta kurulu olup olmadığını kontrol eder
fn detect_ltspice_windows() -> Option<PathBuf> {
    if let Some(p) = find_in_path(&["LTspice.exe", "XVIIx64.exe", "LTspice"]) {
        return Some(p);
    }
    let mut candidates = vec![
        PathBuf::from(r"C:\Program Files\ADI\LTspice\LTspice.exe"),
        PathBuf::from(r"C:\Program Files\LTC\LTspiceXVII\XVIIx64.exe"),
    ];
    if let Ok(local_app) = std_env::var("LOCALAPPDATA") {
        candidates.push(PathBuf::from(local_app).join(r"Programs\ADI\LTspice\LTspice.exe"));
    }
    candidates.into_iter().find(|p| p.is_file())
}

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::env as std_env;
use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use std::thread;

// std::env aliası - use std::env as std_env ile zaten tanımlı

#[derive(Debug, Clone, Serialize)]
struct CatalogItemDto {
    id: String,
    vendor: String,
    part_number: String,
    category: ComponentCategory,
    description: String,
    datasheet_ref: String,
    parameters: BTreeMap<String, f64>,
    curve_names: Vec<String>,
    spice_subcircuits: Vec<SpiceSubcircuitInfo>,
}

#[derive(Debug, Clone, Serialize)]
struct UserFileDto {
    name: String,
    rel_path: String,
    category: String,
    size_bytes: u64,
    sha256: String,
}

#[derive(Debug, Deserialize)]
struct UploadFileDto {
    filename: String,
    content_base64: String,
    #[serde(default = "default_mm")]
    unit: String,
}

#[derive(Debug, Serialize)]
struct UploadFileResponseDto {
    kind: String,
    rel_path: String,
    filename: String,
    size_bytes: u64,
    sha256: String,
    message: String,
    preview: Option<String>,
    project: Option<ProjectFile>,
    cad: Option<CadMeshResponseDto>,
    catalog: Option<Vec<CatalogItemDto>>,
    sample_projects: Vec<String>,
    sample_cad_files: Vec<String>,
    sample_field_files: Vec<String>,
    user_files: Vec<UserFileDto>,
}

#[derive(Debug, Deserialize)]
struct ReadUserFileDto {
    rel_path: String,
}

#[derive(Debug, Serialize)]
struct ReadUserFileResponseDto {
    name: String,
    rel_path: String,
    size_bytes: u64,
    sha256: String,
    is_text: bool,
    preview: String,
}

#[derive(Debug, Clone, Serialize)]
struct StateDto {
    hardware: HardwareSummary,
    has_g4_runner: bool,
    spice_engines: Vec<String>,
    catalog: Vec<CatalogItemDto>,
    default_project: ProjectFile,
    sample_projects: Vec<String>,
    sample_cad_files: Vec<String>,
    sample_field_files: Vec<String>,
    user_files: Vec<UserFileDto>,
    studio_version: String,
    made_by: String,
}

#[derive(Debug, Deserialize)]
struct CoincApiRequestDto {
    mode: String,
    #[serde(default)]
    events: Option<usize>,
    #[serde(default)]
    det_x_mm: Option<f64>,
    #[serde(default)]
    det_y_mm: Option<f64>,
    #[serde(default)]
    det_thick_mm: Option<f64>,
    #[serde(default)]
    n_planes: Option<usize>,
    #[serde(default)]
    source_activity_bq: Option<f64>,
    #[serde(default)]
    sensor_id: Option<String>,
    #[serde(default)]
    separation_mm: Option<f64>,
    #[serde(default)]
    source_offset_mm: Option<f64>,
    #[serde(default)]
    coincidence_window_ns: Option<f64>,
    #[serde(default)]
    discriminator: Option<String>,
    #[serde(default)]
    threshold_mv: Option<f64>,
    #[serde(default)]
    background_rate_hz: Option<f64>,
    #[serde(default)]
    rail_mv: Option<f64>,
    #[serde(default)]
    target_material: Option<String>,
    #[serde(default)]
    target_thick_mm: Option<f64>,
    #[serde(default)]
    muon_momentum_mev_c: Option<f64>,
    #[serde(default)]
    tracker_spacing_mm: Option<f64>,
    #[serde(default)]
    pulse_stretch_ns: Option<f64>,
    #[serde(default)]
    comparator_prop_delay_ns: Option<f64>,
    #[serde(default)]
    min_and_overlap_ns: Option<f64>,
    #[serde(default)]
    mcu_capture_latency_us: Option<f64>,
    #[serde(default)]
    embedded_material: Option<String>,
    #[serde(default)]
    embedded_center_mm: Option<[f64; 3]>,
    #[serde(default)]
    embedded_size_mm: Option<[f64; 3]>,
    #[serde(default)]
    voxel_dims: Option<[usize; 3]>,
}

#[derive(Debug, Deserialize)]
struct SweepApiRequestDto {
    project: ProjectFile,
    parameter: String,
    values: Vec<f64>,
    #[serde(default)]
    lod: Option<String>,
    #[serde(default)]
    spice: Option<String>,
}

#[derive(Debug, Deserialize)]
struct Sweep2dApiRequestDto {
    project: ProjectFile,
    param_x: String,
    values_x: Vec<f64>,
    param_y: String,
    values_y: Vec<f64>,
    #[serde(default)]
    lod: Option<String>,
    #[serde(default)]
    spice: Option<String>,
}

#[derive(Debug, Deserialize)]
struct RunRequestDto {
    project: ProjectFile,
    #[serde(default)]
    lod: Option<String>,
    #[serde(default)]
    spice: Option<String>,
}

#[derive(Debug, Serialize)]
struct RunResponseDto {
    report: StudyReport,
    tracks: serde_json::Value,
    spice_deck: Option<String>,
}

#[derive(Debug, Deserialize)]
struct ImportSpiceDto {
    id: String,
    #[serde(default)]
    vendor: String,
    filename: String,
    content: String,
}

#[derive(Debug, Deserialize)]
struct LoadProjectDto {
    path: String,
}

#[derive(Debug, Deserialize)]
struct SaveProjectDto {
    filename: String,
    project: ProjectFile,
}

#[derive(Debug, Serialize)]
struct SaveProjectResponseDto {
    rel_path: String,
    filename: String,
    sha256: String,
    sample_projects: Vec<String>,
}

#[derive(Debug, Deserialize)]
struct AddCatalogComponentDto {
    category: ComponentCategory,
    #[serde(default)]
    id: Option<String>,
    vendor: String,
    part_number: String,
    #[serde(default)]
    description: String,
    #[serde(default)]
    datasheet_ref: String,
    parameters: BTreeMap<String, f64>,
    #[serde(default)]
    peak_wavelength_nm: Option<f64>,
}

#[derive(Debug, Serialize)]
struct AddCatalogComponentResponseDto {
    component_id: String,
    rel_path: String,
    catalog: Vec<CatalogItemDto>,
}

#[derive(Debug, Deserialize)]
struct CadMeshRequestDto {
    path: String,
    #[serde(default = "default_mm")]
    unit: String,
}

fn default_mm() -> String {
    "mm".to_string()
}

#[derive(Debug, Serialize)]
struct CadMeshResponseDto {
    rel_path: String,
    summary: CadMeshSummary,
    triangles: Vec<Triangle>,
    sample_cad_files: Vec<String>,
}

#[derive(Debug, Deserialize)]
struct CadUploadDto {
    filename: String,
    content_base64: String,
    #[serde(default = "default_mm")]
    unit: String,
}

#[derive(Debug, Deserialize)]
struct CadFeatureTreeRequestDto {
    #[serde(default)]
    path: Option<String>,
    #[serde(default)]
    tree: Option<FeatureTree>,
    #[serde(default)]
    overrides: BTreeMap<String, f64>,
    #[serde(default)]
    suppressed: Option<Vec<String>>,
    #[serde(default)]
    preview_feature: Option<String>,
}

#[derive(Debug, Serialize)]
struct CadFeatureStepDto {
    id: String,
    kind: String,
    suppressed: bool,
    targets: Vec<String>,
    is_empty: bool,
    vertex_count: usize,
    triangle_count: usize,
    volume_mm3: f64,
    surface_area_mm2: f64,
    euler_characteristic: i64,
    connected_components: usize,
}

#[derive(Debug, Serialize)]
struct CadFeatureTreeResponseDto {
    rel_path: Option<String>,
    name: String,
    description: String,
    output_id: String,
    active_feature: String,
    parameters: BTreeMap<String, ParameterDef>,
    resolved_parameters: BTreeMap<String, f64>,
    validation: MeshValidation,
    steps: Vec<CadFeatureStepDto>,
    vertices: Vec<[f64; 3]>,
    triangles: Vec<[usize; 3]>,
    sample_feature_trees: Vec<String>,
}

#[derive(Debug, Deserialize)]
struct FieldSimRequestDto {
    #[serde(default)]
    path: Option<String>,
    #[serde(default)]
    filename: Option<String>,
    #[serde(default)]
    content: Option<String>,
    edep_kev: f64,
    depth_um: f64,
    material: String,
    rf_ohm: f64,
    #[serde(default)]
    bandwidth_mhz: Option<f64>,
    #[serde(default)]
    spice: Option<String>,
}

#[derive(Debug, Serialize)]
struct FieldSpiceDto {
    engine_used: String,
    peak_voltage_mv: f64,
    pwl_charge_err_pct: f64,
    t_ns: Vec<f64>,
    voltage_mv: Vec<f64>,
    deck: String,
}

#[derive(Debug, Serialize)]
struct FieldSimResponseDto {
    field_source: String,
    grid_dims: [usize; 3],
    grid_sha256: String,
    material_name: String,
    z_max_um: f64,
    profile_z_um: Vec<f64>,
    profile_ez_kv_cm: Vec<f64>,
    profile_phi_w: Vec<f64>,
    ramo: RamoPulseResult,
    spice: Option<FieldSpiceDto>,
    sample_field_files: Vec<String>,
}

/// Largest accepted request body (both servers).
pub const MAX_BODY_BYTES: usize = 24 * 1024 * 1024;

/// Why [`read_body_limited`] refused a body.
#[derive(Debug, PartialEq, Eq)]
pub enum BodyError {
    TooLarge,
    NotUtf8,
    Io,
}

/// Reads a UTF-8 request body, never buffering more than `max + 1` bytes.
pub fn read_body_limited(r: &mut dyn std::io::Read, max: usize) -> Result<String, BodyError> {
    let mut buf = Vec::new();
    r.take(max as u64 + 1)
        .read_to_end(&mut buf)
        .map_err(|_| BodyError::Io)?;
    if buf.len() > max {
        return Err(BodyError::TooLarge);
    }
    String::from_utf8(buf).map_err(|_| BodyError::NotUtf8)
}

/// Validates a DNS hostname (without port): non-empty ASCII labels of `[A-Za-z0-9-]`,
/// no empty labels, no leading/trailing `-` per label, no `@`, `/`, or whitespace.
fn is_valid_dns_host(host: &str) -> bool {
    if host.is_empty() || host.len() > 253 {
        return false;
    }
    for label in host.split('.') {
        if label.is_empty() || label.len() > 63 {
            return false;
        }
        let bytes = label.as_bytes();
        if bytes[0] == b'-' || bytes[bytes.len() - 1] == b'-' {
            return false;
        }
        if !bytes
            .iter()
            .all(|b| b.is_ascii_alphanumeric() || *b == b'-')
        {
            return false;
        }
    }
    true
}

/// Splits an HTTP `Host` authority into `(hostname, optional_port)` while rejecting
/// malformed ports, credentials (`@`), paths (`/`), or invalid characters.
fn split_host_port(authority: &str) -> Option<(&str, Option<u16>)> {
    if authority.is_empty()
        || authority.contains('@')
        || authority.contains('/')
        || authority.contains('\\')
        || authority.bytes().any(|b| b.is_ascii_whitespace())
    {
        return None;
    }
    if let Some((h, p)) = authority.rsplit_once(':') {
        if h.contains(':') {
            return None;
        }
        let port = p.parse::<u16>().ok()?;
        if !is_valid_dns_host(h) {
            return None;
        }
        Some((h, Some(port)))
    } else if is_valid_dns_host(authority) {
        Some((authority, None))
    } else {
        None
    }
}

/// Matches a validated `Host` authority against one `DF_ALLOWED_HOSTS` pattern.
///
/// Supported patterns:
/// - Leading wildcard subdomain: `*.app.github.dev` (requires a non-empty valid subdomain
///   prefix and at least one dot in the suffix, so bare `*` or `*.` are rejected).
/// - Exact hostname (with optional `:port`): `preview.example.org` or `preview.example.org:7878`.
fn host_matches_extra_pattern(authority: &str, raw_pattern: &str) -> bool {
    let pat = raw_pattern.trim();
    if pat.is_empty() {
        return false;
    }
    let Some((req_host, req_port)) = split_host_port(authority) else {
        return false;
    };
    if let Some(suffix_with_opt_port) = pat.strip_prefix("*.") {
        // Reject nested wildcards or single-label TLDs like "*.dev" or bare "*."
        if suffix_with_opt_port.contains('*') {
            return false;
        }
        let Some((pat_suffix, pat_port)) = split_host_port(suffix_with_opt_port) else {
            return false;
        };
        if !pat_suffix.contains('.') {
            return false;
        }
        if let Some(pp) = pat_port {
            if req_port != Some(pp) {
                return false;
            }
        }
        let dot_suffix = format!(".{pat_suffix}");
        let req_low = req_host.to_ascii_lowercase();
        let suf_low = dot_suffix.to_ascii_lowercase();
        let Some(prefix) = req_low.strip_suffix(&suf_low) else {
            return false;
        };
        return is_valid_dns_host(prefix);
    }
    if pat.contains('*') {
        return false;
    }
    let Some((pat_host, pat_port)) = split_host_port(pat) else {
        return false;
    };
    if !req_host.eq_ignore_ascii_case(pat_host) {
        return false;
    }
    match pat_port {
        Some(pp) => req_port == Some(pp),
        None => true,
    }
}

/// Core Host + Origin/CSRF guard with an explicit optional `DF_ALLOWED_HOSTS` value.
///
/// When `extra_hosts` is `None` or empty, only `127.0.0.1:{port}` and `localhost:{port}`
/// (with `http://` same-origin for mutating methods) are accepted.
/// When `extra_hosts` matches a request `Host` (for example `*.app.github.dev` behind
/// GitHub Codespaces port forwarding), state-changing requests with an `Origin` header must
/// match `http://{host}` or `https://{host}` for that exact validated `Host`.
pub fn local_guard_with_extra(
    method: &str,
    host: Option<&str>,
    origin: Option<&str>,
    port: u16,
    extra_hosts: Option<&str>,
) -> Result<(), String> {
    let loopback = [format!("127.0.0.1:{port}"), format!("localhost:{port}")];
    let Some(h) = host else {
        return Err(format!(
            "Host header must be 127.0.0.1:{port} or localhost:{port}"
        ));
    };

    let is_loopback = loopback.iter().any(|a| a.eq_ignore_ascii_case(h));
    let is_extra = !is_loopback
        && extra_hosts
            .is_some_and(|raw| raw.split(',').any(|pat| host_matches_extra_pattern(h, pat)));

    if !is_loopback && !is_extra {
        return Err(format!(
            "Host header must be 127.0.0.1:{port} or localhost:{port}"
        ));
    }

    if !method.eq_ignore_ascii_case("GET") && !method.eq_ignore_ascii_case("HEAD") {
        if let Some(o) = origin {
            let origin_matches_extra = extra_hosts.is_some_and(|raw| {
                o.strip_prefix("https://")
                    .or_else(|| o.strip_prefix("http://"))
                    .is_some_and(|orig_auth| {
                        raw.split(',')
                            .any(|pat| host_matches_extra_pattern(orig_auth, pat))
                    })
            });
            let origin_ok = if is_loopback {
                loopback
                    .iter()
                    .any(|a| o.eq_ignore_ascii_case(&format!("http://{a}")))
                    || origin_matches_extra
            } else {
                o.eq_ignore_ascii_case(&format!("https://{h}"))
                    || o.eq_ignore_ascii_case(&format!("http://{h}"))
            };
            if !origin_ok {
                return Err("cross-origin request refused".to_string());
            }
        }
    }
    Ok(())
}

/// Rejects requests that did not come from this server's own pages: the Host header must
/// name the loopback address (or a host allowed via `DF_ALLOWED_HOSTS`, e.g. `*.app.github.dev`
/// behind GitHub Codespaces port forwarding) and state-changing requests must not carry a
/// foreign Origin (CSRF guard). Both servers bind to 127.0.0.1 only.
pub fn local_guard(
    method: &str,
    host: Option<&str>,
    origin: Option<&str>,
    port: u16,
) -> Result<(), String> {
    let extra = std::env::var("DF_ALLOWED_HOSTS").ok();
    local_guard_with_extra(method, host, origin, port, extra.as_deref())
}

#[derive(Debug)]
struct HttpRequest {
    method: String,
    path: String,
    host: Option<String>,
    origin: Option<String>,
    body: Vec<u8>,
}

fn read_http_request(stream: &mut TcpStream) -> Result<HttpRequest, String> {
    let mut reader = BufReader::new(stream);
    let mut request_line = String::new();
    let n = reader
        .read_line(&mut request_line)
        .map_err(|e| format!("Failed reading request line: {e}"))?;
    if n == 0 {
        return Err("Empty HTTP connection".to_string());
    }
    let parts: Vec<&str> = request_line.split_whitespace().collect();
    if parts.len() < 2 {
        return Err(format!("Malformed HTTP request line: '{request_line}'"));
    }
    let method = parts[0].to_string();
    let raw_path = parts[1].split('?').next().unwrap_or("/").to_string();

    let mut content_length = 0usize;
    let (mut host, mut origin) = (None, None);
    loop {
        let mut line = String::new();
        reader
            .read_line(&mut line)
            .map_err(|e| format!("Failed reading header: {e}"))?;
        let trimmed = line.trim();
        if trimmed.is_empty() {
            break;
        }
        if let Some((k, v)) = trimmed.split_once(':') {
            let k = k.trim();
            if k.eq_ignore_ascii_case("content-length") {
                content_length = v.trim().parse::<usize>().unwrap_or(0);
            } else if k.eq_ignore_ascii_case("host") {
                host = Some(v.trim().to_string());
            } else if k.eq_ignore_ascii_case("origin") {
                origin = Some(v.trim().to_string());
            }
        }
    }

    if content_length > MAX_BODY_BYTES {
        return Err("Request body exceeds 24 MB limit".to_string());
    }
    let mut body = vec![0u8; content_length];
    if content_length > 0 {
        reader
            .read_exact(&mut body)
            .map_err(|e| format!("Failed reading request body: {e}"))?;
    }

    Ok(HttpRequest {
        method,
        path: raw_path,
        host,
        origin,
        body,
    })
}

fn write_http_response(
    stream: &mut TcpStream,
    status: &str,
    content_type: &str,
    body: &[u8],
) -> Result<(), String> {
    let header = format!(
        "HTTP/1.1 {status}\r\n\
         Content-Type: {content_type}\r\n\
         Content-Length: {}\r\n\
         Cache-Control: no-store\r\n\
         X-Author: Burhan Karaduman\r\n\
         Connection: close\r\n\r\n",
        body.len()
    );
    stream
        .write_all(header.as_bytes())
        .and_then(|_| stream.write_all(body))
        .and_then(|_| stream.flush())
        .map_err(|e| format!("HTTP write error: {e}"))
}

fn build_catalog_dto(catalog: &Catalog) -> Vec<CatalogItemDto> {
    catalog
        .list()
        .into_iter()
        .map(|c| CatalogItemDto {
            id: c.manifest.id.clone(),
            vendor: c.manifest.vendor.clone(),
            part_number: c.manifest.part_number.clone(),
            category: c.manifest.category.clone(),
            description: c.manifest.description.clone(),
            datasheet_ref: c.manifest.datasheet_ref.clone(),
            parameters: c.manifest.parameters.clone(),
            curve_names: c.curves.keys().cloned().collect(),
            spice_subcircuits: c.spice_subcircuits.clone(),
        })
        .collect()
}

pub fn content_type_for_path(path: &str) -> &'static str {
    if path.ends_with(".html") {
        "text/html; charset=utf-8"
    } else if path.ends_with(".css") {
        "text/css; charset=utf-8"
    } else if path.ends_with(".js") {
        "application/javascript; charset=utf-8"
    } else if path.ends_with(".svg") {
        "image/svg+xml"
    } else if path.ends_with(".json") {
        "application/json; charset=utf-8"
    } else if path.ends_with(".csv") {
        "text/csv; charset=utf-8"
    } else if path.ends_with(".txt") || path.ends_with(".md") || path.ends_with(".cir") {
        "text/plain; charset=utf-8"
    } else if path.ends_with(".png") {
        "image/png"
    } else if path.ends_with(".zip") {
        "application/zip"
    } else {
        "application/octet-stream"
    }
}

fn sanitize_ui_subpath(req_path: &str) -> Option<String> {
    let rel = if req_path == "/" {
        "index.html"
    } else {
        req_path.trim_start_matches('/')
    };
    if rel.is_empty() || rel.contains("..") || rel.contains('\\') || rel.starts_with('/') {
        return None;
    }
    Some(rel.to_string())
}

fn resolve_safe_workspace_path(root: &Path, rel: &str) -> Result<PathBuf, String> {
    let trimmed = rel.trim().replace('\\', "/");
    if trimmed.is_empty()
        || trimmed.contains("..")
        || trimmed.starts_with('/')
        || trimmed.contains(':')
    {
        return Err(format!("Unsafe relative workspace path: '{rel}'"));
    }
    Ok(root.join(trimmed))
}

fn collect_rel_files(root: &Path, subdirs: &[&str], exts: &[&str]) -> Vec<String> {
    let mut out = Vec::new();
    for sub in subdirs {
        let dir = root.join(sub);
        let Ok(entries) = fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let p = entry.path();
            if !p.is_file() {
                continue;
            }
            let Some(name) = p.file_name().and_then(|n| n.to_str()) else {
                continue;
            };
            let low = name.to_ascii_lowercase();
            if exts.iter().any(|ext| low.ends_with(ext)) {
                out.push(format!("{sub}/{name}"));
            }
        }
    }
    out.sort();
    out
}

pub fn decode_base64(input: &str) -> Result<Vec<u8>, String> {
    let mut vals: Vec<u8> = Vec::with_capacity(input.len());
    for b in input.bytes() {
        let v = match b {
            b'A'..=b'Z' => b - b'A',
            b'a'..=b'z' => b - b'a' + 26,
            b'0'..=b'9' => b - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            b'=' => 64,
            b' ' | b'\n' | b'\r' | b'\t' => continue,
            _ => return Err("Invalid base64 character".to_string()),
        };
        vals.push(v);
    }
    if !vals.len().is_multiple_of(4) {
        return Err("Invalid base64 length".to_string());
    }
    let mut out = Vec::with_capacity((vals.len() / 4) * 3);
    let mut i = 0;
    while i < vals.len() {
        let a = vals[i];
        let b = vals[i + 1];
        let c = vals[i + 2];
        let d = vals[i + 3];
        if a == 64 || b == 64 {
            return Err("Malformed base64 padding".to_string());
        }
        out.push((a << 2) | (b >> 4));
        if c != 64 {
            out.push((b << 4) | (c >> 2));
        }
        if d != 64 {
            out.push((c << 6) | d);
        }
        i += 4;
    }
    Ok(out)
}

fn collect_user_files(root: &Path) -> Vec<UserFileDto> {
    let dirs = [
        ("library/user_projects", "project"),
        ("library/user_cad", "cad"),
        ("library/user_fields", "field"),
        ("library/user_files", "file"),
    ];
    let mut out = Vec::new();
    for (sub, cat) in dirs {
        let dir = root.join(sub);
        let Ok(entries) = fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let p = entry.path();
            if !p.is_file() {
                continue;
            }
            let Some(name) = p.file_name().and_then(|n| n.to_str()) else {
                continue;
            };
            let bytes = fs::read(&p).unwrap_or_default();
            let sha = sha256_bytes(&bytes);
            out.push(UserFileDto {
                name: name.to_string(),
                rel_path: format!("{sub}/{name}"),
                category: cat.to_string(),
                size_bytes: bytes.len() as u64,
                sha256: sha[..12].to_string(),
            });
        }
    }
    out.sort_by(|a, b| a.rel_path.cmp(&b.rel_path));
    out
}

fn sanitize_upload_filename(raw: &str) -> Result<String, String> {
    let base = Path::new(raw.trim())
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or("Invalid filename")?;
    let clean: String = base
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_' | ' ') {
                c
            } else {
                '_'
            }
        })
        .collect();
    let trimmed = clean.trim().to_string();
    if trimmed.is_empty() || trimmed == "." || trimmed == ".." || trimmed.contains("..") {
        return Err("Unsafe filename".to_string());
    }
    Ok(trimmed)
}

fn text_preview(bytes: &[u8]) -> Option<String> {
    if bytes.is_empty() {
        return Some(String::new());
    }
    let slice = &bytes[..bytes.len().min(6000)];
    if slice.contains(&0) {
        return None;
    }
    // A cut inside a multibyte char must not discard the whole preview.
    let valid = match std::str::from_utf8(slice) {
        Ok(s) => Ok(s),
        Err(e) if bytes.len() > 6000 && e.error_len().is_none() => {
            std::str::from_utf8(&slice[..e.valid_up_to()])
        }
        Err(e) => Err(e),
    };
    valid.ok().map(|s| {
        if bytes.len() > 6000 {
            format!("{s}\n... [truncated, {} bytes total]", bytes.len())
        } else {
            s.to_string()
        }
    })
}

fn handle_upload_file(root: &Path, body: &[u8]) -> Result<UploadFileResponseDto, String> {
    let req: UploadFileDto =
        serde_json::from_slice(body).map_err(|e| format!("Invalid /api/upload-file JSON: {e}"))?;
    let fname = sanitize_upload_filename(&req.filename)?;
    let bytes = decode_base64(&req.content_base64)?;
    let size_bytes = bytes.len() as u64;
    let sha_full = sha256_bytes(&bytes);
    let sha_short = sha_full[..12].to_string();
    let low = fname.to_ascii_lowercase();
    if let Some(what) = filetypes::unsupported_match(&fname) {
        return Err(filetypes::unsupported_error(&fname, &what));
    }

    let mut kind = "generic".to_string();
    let mut rel_path = format!("library/user_files/{fname}");
    let mut message = format!("Saved '{fname}' ({size_bytes} bytes) into workspace files.");
    let mut project_out: Option<ProjectFile> = None;
    let mut cad_out: Option<CadMeshResponseDto> = None;
    let mut catalog_out: Option<Vec<CatalogItemDto>> = None;

    if low.ends_with(".dfproj.json") || low.ends_with(".json") {
        if let Ok(txt) = std::str::from_utf8(&bytes) {
            if let Ok(proj) = serde_json::from_str::<ProjectFile>(txt) {
                let dest_dir = root.join("library").join("user_projects");
                fs::create_dir_all(&dest_dir).map_err(|e| e.to_string())?;
                let save_name = if low.ends_with(".dfproj.json") {
                    fname.clone()
                } else {
                    format!("{fname}.dfproj.json")
                };
                fs::write(dest_dir.join(&save_name), &bytes).map_err(|e| e.to_string())?;
                kind = "project".to_string();
                rel_path = format!("library/user_projects/{save_name}");
                message = format!("Loaded DetForge project '{}' from '{fname}'.", proj.name);
                project_out = Some(proj);
            }
        }
    }

    if kind == "generic" && low.ends_with(".stl") {
        let dest_dir = root.join("library").join("user_cad");
        fs::create_dir_all(&dest_dir).map_err(|e| e.to_string())?;
        let dest_path = dest_dir.join(&fname);
        fs::write(&dest_path, &bytes).map_err(|e| e.to_string())?;
        let loaded = load_stl(&dest_path, &req.unit)?;
        let stride = (loaded.triangles.len() / 1500).max(1);
        let triangles: Vec<Triangle> = loaded.triangles.into_iter().step_by(stride).collect();
        let sample_cad_files =
            collect_rel_files(root, &["examples/cad", "library/user_cad"], &[".stl"]);
        rel_path = format!("library/user_cad/{fname}");
        kind = "cad".to_string();
        message = format!(
            "Loaded CAD STL '{}' ({} tris, {:.2} mm^3).",
            fname, loaded.summary.triangle_count, loaded.summary.volume_mm3
        );
        cad_out = Some(CadMeshResponseDto {
            rel_path: rel_path.clone(),
            summary: loaded.summary,
            triangles,
            sample_cad_files,
        });
    }

    if kind == "generic"
        && (low.ends_with(".lib")
            || low.ends_with(".cir")
            || low.ends_with(".sub")
            || low.ends_with(".mod")
            || low.ends_with(".sp"))
    {
        if let Ok(txt) = std::str::from_utf8(&bytes) {
            let subckts = parse_spice_subcircuits(txt, &fname, &sha_full);
            if !subckts.is_empty() {
                let stem = Path::new(&fname)
                    .file_stem()
                    .and_then(|s| s.to_str())
                    .unwrap_or("imported")
                    .to_ascii_lowercase()
                    .chars()
                    .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
                    .collect::<String>();
                let comp_id = format!("user.{stem}");
                let dest_dir = root
                    .join("library")
                    .join("user")
                    .join(comp_id.replace('.', "_"));
                let spice_dir = dest_dir.join("spice");
                fs::create_dir_all(&spice_dir).map_err(|e| e.to_string())?;
                fs::write(spice_dir.join(&fname), &bytes).map_err(|e| e.to_string())?;
                let manifest = ComponentManifest {
                    schema_version: "detforge.studio.component/v1".to_string(),
                    id: comp_id.clone(),
                    vendor: "External Imported SPICE".to_string(),
                    part_number: subckts[0].name.clone(),
                    category: ComponentCategory::Circuit,
                    description: format!(
                        "Imported SPICE ({} subckt(s), primary: {} [{}])",
                        subckts.len(),
                        subckts[0].name,
                        subckts[0].pins.join(", ")
                    ),
                    datasheet_ref: format!("Imported via Workbench from {fname}"),
                    parameters: BTreeMap::new(),
                    tables: BTreeMap::new(),
                    spice_file: Some(format!("spice/{fname}")),
                    geometry_file: None,
                };
                let json = serde_json::to_string_pretty(&manifest).map_err(|e| e.to_string())?;
                fs::write(dest_dir.join("component.json"), format!("{json}\n"))
                    .map_err(|e| e.to_string())?;
                let catalog = Catalog::load_from_dir(&root.join("library"))?;
                catalog_out = Some(build_catalog_dto(&catalog));
                kind = "spice".to_string();
                rel_path = format!("library/user/{}/spice/{fname}", comp_id.replace('.', "_"));
                message = format!(
                    "Imported SPICE component '{comp_id}' ({} subckt(s), primary '{}').",
                    subckts.len(),
                    subckts[0].name
                );
            }
        }
    }

    if kind == "generic" && (low.ends_with(".txt") || low.ends_with(".csv")) {
        if let Ok(txt) = std::str::from_utf8(&bytes) {
            if ComsolFieldGrid::from_text(txt).is_ok() {
                let dest_dir = root.join("library").join("user_fields");
                fs::create_dir_all(&dest_dir).map_err(|e| e.to_string())?;
                fs::write(dest_dir.join(&fname), &bytes).map_err(|e| e.to_string())?;
                kind = "field".to_string();
                rel_path = format!("library/user_fields/{fname}");
                message = format!("Imported COMSOL field grid '{fname}' into Shockley-Ramo tab.");
            }
        }
    }

    if kind == "generic" && low.ends_with(".json") {
        let txt = std::str::from_utf8(&bytes).unwrap_or("");
        if parse_npes_json(txt).is_ok() {
            message = format!(
                "'{fname}' NPES spektrumu olarak okunabiliyor; ölçüm karşılaştırması için Ölçüm sekmesinden yükleyin."
            );
        } else {
            return Err(format!(
                "'{fname}' ne DetForge projesi ne de NPESv2 spektrumu. Proje dosyası '.dfproj.json' şemasına uymalı. Desteklenenler: {}.",
                filetypes::supported_summary()
            ));
        }
    }

    if kind == "generic" {
        let dest_dir = root.join("library").join("user_files");
        fs::create_dir_all(&dest_dir).map_err(|e| e.to_string())?;
        fs::write(dest_dir.join(&fname), &bytes).map_err(|e| e.to_string())?;
    }

    let sample_projects = collect_rel_files(
        root,
        &["examples", "library/user_projects"],
        &[".dfproj.json"],
    );
    let sample_cad_files =
        collect_rel_files(root, &["examples/cad", "library/user_cad"], &[".stl"]);
    let sample_field_files = collect_rel_files(
        root,
        &["examples/fields", "library/user_fields"],
        &[".txt", ".csv"],
    );
    let user_files = collect_user_files(root);

    Ok(UploadFileResponseDto {
        kind,
        rel_path,
        filename: fname,
        size_bytes,
        sha256: sha_short,
        message,
        preview: text_preview(&bytes),
        project: project_out,
        cad: cad_out,
        catalog: catalog_out,
        sample_projects,
        sample_cad_files,
        sample_field_files,
        user_files,
    })
}

fn handle_read_user_file(root: &Path, body: &[u8]) -> Result<ReadUserFileResponseDto, String> {
    let req: ReadUserFileDto = serde_json::from_slice(body)
        .map_err(|e| format!("Invalid /api/read-user-file JSON: {e}"))?;
    let full = resolve_safe_workspace_path(root, &req.rel_path)?;
    let bytes = fs::read(&full).map_err(|e| format!("Cannot read '{}': {e}", req.rel_path))?;
    let sha = sha256_bytes(&bytes);
    let name = full
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("file")
        .to_string();
    let (is_text, preview) = match text_preview(&bytes) {
        Some(t) => (true, t),
        None => (
            false,
            format!(
                "[Binary file: {} bytes · SHA-256: {}]",
                bytes.len(),
                &sha[..16]
            ),
        ),
    };
    Ok(ReadUserFileResponseDto {
        name,
        rel_path: req.rel_path,
        size_bytes: bytes.len() as u64,
        sha256: sha[..12].to_string(),
        is_text,
        preview,
    })
}

/// SPICE motor listesini döner - WSL kontrolü önbelleğe alınır
fn get_spice_engines_cached() -> Vec<String> {
    if let Some(cached) = SPICE_ENGINES_CACHE.lock().unwrap().clone() {
        return cached;
    }

    let mut out = Vec::new();

    // Native ngspice kontrolü (yol üzerinde mi?)
    if let Some(bin) = find_in_path(&["ngspice.exe", "ngspice_con.exe", "ngspice"]) {
        let name = bin
            .file_name()
            .map(|n| n.to_string_lossy())
            .unwrap_or_default();
        out.push(format!("ngspice ({})", name));
    }

    // WSL ngspice kontrolü - WSL subprocess çok yavaş (~100-500ms) olduğu için
    // detect_ngspice_wsl_cached() kullanılır ve sonuç önbelleğe alınır
    if detect_ngspice_wsl_cached() {
        out.push("ngspice (WSL)".to_string());
    }

    // LTspice kontrolü (Windows'ta)
    if let Some(bin) = detect_ltspice_windows() {
        let name = bin
            .file_name()
            .map(|n| n.to_string_lossy())
            .unwrap_or_default();
        out.push(format!("LTspice ({})", name));
    }

    // Önbelleğe al
    *SPICE_ENGINES_CACHE.lock().unwrap() = Some(out.clone());
    out
}

fn fnv1a64(data: &[u8]) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in data {
        h ^= u64::from(*b);
        h = h.wrapping_mul(0x100_0000_01b3);
    }
    h
}

/// Bir dosyanın (ad, mtime, boyut) parmak izini karıştırır; yoksa "eksik" işareti.
/// İçerik okunmaz ve hash'lenmez: yalnız metadata stat'ı, bu yüzden ucuzdur.
fn fingerprint_file(h: &mut u64, path: &Path) {
    match fs::metadata(path) {
        Ok(m) => {
            *h ^= fnv1a64(path.to_string_lossy().as_bytes());
            let mtime_ns = m
                .modified()
                .ok()
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                .map(|d| d.as_nanos() as u64)
                .unwrap_or(0);
            *h = h.wrapping_add(mtime_ns).wrapping_add(m.len());
        }
        Err(_) => *h ^= 0x9E37_79B9_7F4A_7C15,
    }
}

/// Bir klasör ağacının (sıralı, deterministik) metadata parmak izi.
fn fingerprint_tree(h: &mut u64, dir: &Path) {
    let Ok(entries) = fs::read_dir(dir) else {
        *h ^= 0xD6E8_FEB8_6659_FD93; // eksik klasör işareti
        return;
    };
    let mut paths: Vec<PathBuf> = entries.flatten().map(|e| e.path()).collect();
    paths.sort();
    for p in paths {
        let Ok(m) = fs::metadata(&p) else { continue };
        if m.is_dir() {
            fingerprint_tree(h, &p);
        } else {
            fingerprint_file(h, &p);
        }
    }
}

/// `handle_state`'in okuduğu tüm dosya sistemine girdilerinin parmak izi:
/// env_profile.json + library/ + examples/ ağaçları (yalnız stat, içerik yok).
fn state_fingerprint(root: &Path) -> u64 {
    let mut h = fnv1a64(root.to_string_lossy().as_bytes());
    fingerprint_file(&mut h, &root.join("env_profile.json"));
    fingerprint_tree(&mut h, &root.join("library"));
    fingerprint_tree(&mut h, &root.join("examples"));
    h
}

/// Önbellek taze ve aynı root içinse durumu döner.
/// TTL dolmışsa parmak izini yeniden hesaplar (ucuz stat taraması); değiştiyse
/// `None` döner ki çağıran yeniden kursun.
fn state_cache_lookup(root: &Path) -> Option<StateDto> {
    let mut cache = STATE_CACHE.lock().unwrap();
    let entry = cache.as_ref()?;
    if entry.root != root {
        return None;
    }
    if entry.built_at.elapsed() < STATE_CACHE_TTL {
        return Some((*entry.state).clone());
    }
    let fingerprint = state_fingerprint(root);
    if fingerprint == entry.fingerprint {
        let state = Arc::clone(&entry.state);
        *cache = Some(StateCache {
            root: root.to_path_buf(),
            state: Arc::clone(&state),
            fingerprint,
            built_at: std::time::Instant::now(),
        });
        return Some((*state).clone());
    }
    None
}

fn handle_state(root: &Path) -> Result<StateDto, String> {
    // mtime/TTL önbelleği: TTL içinde dosya sistemine hiç dokunulmaz.
    if let Some(cached) = state_cache_lookup(root) {
        return Ok(cached);
    }

    let start = std::time::Instant::now();

    // Katalog yüklemesi - library/ klasöründeki tüm component.json dosyalarını tarar
    let catalog = Catalog::load_from_dir(&root.join("library"))?;

    // Hardware önbellek - env_profile.json'dan yüklenir (çok hızlı)
    let hardware = HardwareSummary::load_or_default(&root.join("env_profile.json"));

    // G4 runner kontrolü - sadece dosya var mı diye bakar (çok hızlı)
    let has_g4_runner = detect_g4_runner(root).is_some();

    // SPICE motorları - WSL kontrolü çok yavaş (~100-500ms) olduğu için önbelleğe alınıyor
    // detect_ngspice_wsl() her çağrıldığında bir WSL subprocess başlatıyor
    let spice_engines = get_spice_engines_cached();

    // Default proje okuma
    let proj_path = root.join("examples").join("lyso_sipm_tia.dfproj.json");
    let raw = fs::read_to_string(&proj_path)
        .map_err(|e| format!("Cannot read default project '{}': {e}", proj_path.display()))?;
    let default_project: ProjectFile =
        serde_json::from_str(&raw).map_err(|e| format!("Invalid default project JSON: {e}"))?;

    // Örnek dosyaların listesi
    let sample_projects = collect_rel_files(
        root,
        &["examples", "library/user_projects"],
        &[".dfproj.json"],
    );
    let sample_cad_files =
        collect_rel_files(root, &["examples/cad", "library/user_cad"], &[".stl"]);
    let sample_field_files = collect_rel_files(
        root,
        &["examples/fields", "library/user_fields"],
        &[".txt", ".csv"],
    );

    // User dosyaları - library/user_* klasörlerindeki tüm dosyaları tarar
    let user_files = collect_user_files(root);

    let duration = start.elapsed();
    if duration >= std::time::Duration::from_millis(500) {
        eprintln!("[df-server] handle_state (cold) took {:.0?}", duration);
    }

    let state = StateDto {
        hardware,
        has_g4_runner,
        spice_engines,
        catalog: build_catalog_dto(&catalog),
        default_project,
        sample_projects,
        sample_cad_files,
        sample_field_files,
        user_files,
        studio_version: env!("CARGO_PKG_VERSION").to_string(),
        made_by: "Burhan Karaduman".to_string(),
    };

    // State'i önbelleğe al (parmak izi kurulumdan SONRA hesaplanır: kurulum
    // sırasında değişen dosyalar bir sonraki TTL kontrolünde yakalanır).
    let fingerprint = state_fingerprint(root);
    let arc = Arc::new(state.clone());
    *STATE_CACHE.lock().unwrap() = Some(StateCache {
        root: root.to_path_buf(),
        state: arc,
        fingerprint,
        built_at: std::time::Instant::now(),
    });

    Ok(state)
}

fn handle_load_project(root: &Path, body: &[u8]) -> Result<(ProjectFile, String), String> {
    let req: LoadProjectDto =
        serde_json::from_slice(body).map_err(|e| format!("Invalid load-project JSON: {e}"))?;
    if !req.path.ends_with(".dfproj.json") {
        return Err("Project file must end with .dfproj.json".to_string());
    }
    let full = resolve_safe_workspace_path(root, &req.path)?;
    let raw = fs::read_to_string(&full)
        .map_err(|e| format!("Cannot read project '{}': {e}", full.display()))?;
    let p = serde_json::from_str(&raw).map_err(|e| format!("Invalid project JSON: {e}"))?;
    Ok((p, req.path))
}

fn sanitize_project_filename(raw: &str) -> Result<String, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty()
        || trimmed.contains("..")
        || trimmed.contains('/')
        || trimmed.contains('\\')
        || trimmed.contains(':')
    {
        return Err("Invalid project filename".to_string());
    }
    let base = if let Some(s) = trimmed.strip_suffix(".dfproj.json") {
        s
    } else if let Some(s) = trimmed.strip_suffix(".json") {
        s
    } else {
        trimmed
    };
    let clean_stem: String = base
        .trim()
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '_' || c == '-' {
                c
            } else {
                '_'
            }
        })
        .collect::<String>()
        .trim_matches('_')
        .to_string();
    if clean_stem.is_empty() {
        return Err("Project filename stem cannot be empty".to_string());
    }
    Ok(format!("{clean_stem}.dfproj.json"))
}

fn handle_save_project(root: &Path, body: &[u8]) -> Result<SaveProjectResponseDto, String> {
    let req: SaveProjectDto =
        serde_json::from_slice(body).map_err(|e| format!("Invalid save-project JSON: {e}"))?;
    req.project.validate()?;
    let filename = sanitize_project_filename(&req.filename)?;
    let dest_dir = root.join("library").join("user_projects");
    fs::create_dir_all(&dest_dir)
        .map_err(|e| format!("Cannot create user_projects directory: {e}"))?;
    let json = serde_json::to_string_pretty(&req.project)
        .map_err(|e| format!("Cannot serialize project JSON: {e}"))?;
    let payload = format!("{json}\n");
    let sha = sha256_bytes(payload.as_bytes());
    let dest_path = dest_dir.join(&filename);
    fs::write(&dest_path, payload.as_bytes())
        .map_err(|e| format!("Cannot save project '{}': {e}", dest_path.display()))?;
    let sample_projects = collect_rel_files(
        root,
        &["examples", "library/user_projects"],
        &[".dfproj.json"],
    );
    let _ = session::recent_touch(
        root,
        &format!("library/user_projects/{filename}"),
        &req.project.name,
    );
    Ok(SaveProjectResponseDto {
        rel_path: format!("library/user_projects/{filename}"),
        filename,
        sha256: sha[..12].to_string(),
        sample_projects,
    })
}

fn build_gaussian_spectral_csv(
    header_comment: &str,
    col_y: &str,
    range_nm: (f64, f64),
    step_nm: f64,
    peak_nm: f64,
    sigma_nm: f64,
    peak_val: f64,
) -> String {
    let (lam_min, lam_max) = range_nm;
    let mut out = format!("# {header_comment}\nwavelength_nm,{col_y}\n");
    let mut lam = lam_min;
    while lam <= lam_max + 1e-6 {
        let z = (lam - peak_nm) / sigma_nm.max(5.0);
        let y = (peak_val * (-0.5 * z * z).exp()).clamp(0.0001, 1.0);
        out.push_str(&format!("{lam:.0},{y:.5}\n"));
        lam += step_nm;
    }
    out
}

fn handle_add_catalog_component(
    root: &Path,
    body: &[u8],
) -> Result<AddCatalogComponentResponseDto, String> {
    let req: AddCatalogComponentDto =
        serde_json::from_slice(body).map_err(|e| format!("Invalid /api/catalog/add JSON: {e}"))?;
    let vendor = req.vendor.trim().to_string();
    let part = req.part_number.trim().to_string();
    if vendor.is_empty() || part.is_empty() {
        return Err("Vendor and part_number are required".to_string());
    }
    for (k, v) in &req.parameters {
        if k.trim().is_empty() || !v.is_finite() {
            return Err(format!("Invalid numeric parameter '{k}'"));
        }
    }

    let slugify = |s: &str| -> String {
        s.to_ascii_lowercase()
            .chars()
            .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
            .collect::<String>()
            .split('_')
            .filter(|t| !t.is_empty())
            .collect::<Vec<_>>()
            .join("_")
    };

    let comp_id = if let Some(raw_id) = req.id.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        if raw_id.contains("..")
            || raw_id.contains('/')
            || raw_id.contains('\\')
            || raw_id.contains(':')
            || !raw_id
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '_' || c == '-')
        {
            return Err("Invalid component id".to_string());
        }
        raw_id.to_string()
    } else {
        let prefix = match req.category {
            ComponentCategory::Scintillator => "scint",
            ComponentCategory::Sipm => "sipm",
            ComponentCategory::Pmt => "pmt",
            ComponentCategory::Semiconductor => "semi",
            ComponentCategory::Circuit => "circuit",
        };
        let v_slug = slugify(&vendor);
        let p_slug = slugify(&part);
        if v_slug.is_empty() || p_slug.is_empty() {
            return Err("Vendor and part_number must contain alphanumeric characters".to_string());
        }
        format!("{prefix}.{v_slug}_{p_slug}")
    };

    let safe_folder = comp_id.replace(['.', '-'], "_");
    let dest_dir = root.join("library").join("user").join(&safe_folder);
    let tables_dir = dest_dir.join("tables");
    fs::create_dir_all(&tables_dir)
        .map_err(|e| format!("Cannot create component directory: {e}"))?;

    let mut tables = BTreeMap::new();
    let default_peak_nm = match req.category {
        ComponentCategory::Scintillator => Some(420.0),
        ComponentCategory::Sipm => Some(450.0),
        ComponentCategory::Pmt => Some(400.0),
        ComponentCategory::Semiconductor | ComponentCategory::Circuit => None,
    };
    if let Some(lam0) = req
        .peak_wavelength_nm
        .or(default_peak_nm)
        .map(|w| w.clamp(200.0, 950.0))
    {
        match req.category {
            ComponentCategory::Scintillator => {
                let csv = build_gaussian_spectral_csv(
                    &format!("{vendor} {part} optical emission (peak {lam0:.0} nm)"),
                    "rel_intensity",
                    ((lam0 - 80.0).max(220.0), (lam0 + 120.0).min(950.0)),
                    20.0,
                    lam0,
                    32.0,
                    1.0,
                );
                fs::write(tables_dir.join("emission_spectrum.csv"), csv)
                    .map_err(|e| format!("Cannot write emission_spectrum.csv: {e}"))?;
                tables.insert(
                    "emission_spectrum".to_string(),
                    "tables/emission_spectrum.csv".to_string(),
                );
            }
            ComponentCategory::Sipm => {
                let pk = req
                    .parameters
                    .get("peak_pde_or_qe")
                    .copied()
                    .unwrap_or(0.45)
                    .clamp(0.02, 0.95);
                let csv = build_gaussian_spectral_csv(
                    &format!("{vendor} {part} PDE curve (peak {lam0:.0} nm)"),
                    "pde",
                    (300.0, 800.0),
                    25.0,
                    lam0,
                    95.0,
                    pk,
                );
                fs::write(tables_dir.join("pde_vs_wavelength.csv"), csv)
                    .map_err(|e| format!("Cannot write pde_vs_wavelength.csv: {e}"))?;
                tables.insert(
                    "pde_vs_wavelength".to_string(),
                    "tables/pde_vs_wavelength.csv".to_string(),
                );
            }
            ComponentCategory::Pmt => {
                let pk = req
                    .parameters
                    .get("peak_pde_or_qe")
                    .copied()
                    .unwrap_or(0.28)
                    .clamp(0.02, 0.95);
                let csv = build_gaussian_spectral_csv(
                    &format!("{vendor} {part} QE curve (peak {lam0:.0} nm)"),
                    "qe",
                    (300.0, 700.0),
                    20.0,
                    lam0,
                    85.0,
                    pk,
                );
                fs::write(tables_dir.join("qe_vs_wavelength.csv"), csv)
                    .map_err(|e| format!("Cannot write qe_vs_wavelength.csv: {e}"))?;
                tables.insert(
                    "qe_vs_wavelength".to_string(),
                    "tables/qe_vs_wavelength.csv".to_string(),
                );
            }
            ComponentCategory::Semiconductor | ComponentCategory::Circuit => {}
        }
    }

    let description = if req.description.trim().is_empty() {
        format!("Custom user {:?} ({vendor} {part})", req.category)
    } else {
        req.description.trim().to_string()
    };
    let datasheet_ref = if req.datasheet_ref.trim().is_empty() {
        "User datasheet entry via DetForge Studio Model Builder".to_string()
    } else {
        req.datasheet_ref.trim().to_string()
    };

    let manifest = ComponentManifest {
        schema_version: "detforge.studio.component/v1".to_string(),
        id: comp_id.clone(),
        vendor,
        part_number: part,
        category: req.category,
        description,
        datasheet_ref,
        parameters: req.parameters,
        tables,
        spice_file: None,
        geometry_file: None,
    };
    let json = serde_json::to_string_pretty(&manifest).map_err(|e| e.to_string())?;
    let rel_path = format!("library/user/{safe_folder}/component.json");
    fs::write(dest_dir.join("component.json"), format!("{json}\n"))
        .map_err(|e| format!("Cannot write component.json: {e}"))?;

    let catalog = Catalog::load_from_dir(&root.join("library"))?;
    Ok(AddCatalogComponentResponseDto {
        component_id: comp_id,
        rel_path,
        catalog: build_catalog_dto(&catalog),
    })
}

fn handle_cad_mesh(root: &Path, body: &[u8]) -> Result<CadMeshResponseDto, String> {
    let req: CadMeshRequestDto =
        serde_json::from_slice(body).map_err(|e| format!("Invalid cad-mesh JSON: {e}"))?;
    let full = resolve_safe_workspace_path(root, &req.path)?;
    let loaded = load_stl(&full, &req.unit)?;
    let stride = (loaded.triangles.len() / 1500).max(1);
    let triangles: Vec<Triangle> = loaded.triangles.into_iter().step_by(stride).collect();
    let sample_cad_files =
        collect_rel_files(root, &["examples/cad", "library/user_cad"], &[".stl"]);

    Ok(CadMeshResponseDto {
        rel_path: req.path.replace('\\', "/"),
        summary: loaded.summary,
        triangles,
        sample_cad_files,
    })
}

fn handle_cad_upload(root: &Path, body: &[u8]) -> Result<CadMeshResponseDto, String> {
    let req: CadUploadDto =
        serde_json::from_slice(body).map_err(|e| format!("Invalid cad-upload JSON: {e}"))?;
    let fname = Path::new(req.filename.trim())
        .file_name()
        .and_then(|n| n.to_str())
        .filter(|n| n.to_ascii_lowercase().ends_with(".stl"))
        .ok_or("Uploaded CAD file must be a .stl mesh")?;
    let bytes = decode_base64(&req.content_base64)?;
    let dest_dir = root.join("library").join("user_cad");
    fs::create_dir_all(&dest_dir).map_err(|e| format!("Cannot create user_cad dir: {e}"))?;
    let dest_path = dest_dir.join(fname);
    fs::write(&dest_path, &bytes).map_err(|e| format!("Cannot save STL file: {e}"))?;

    let loaded = load_stl(&dest_path, &req.unit)?;
    let stride = (loaded.triangles.len() / 1500).max(1);
    let triangles: Vec<Triangle> = loaded.triangles.into_iter().step_by(stride).collect();
    let sample_cad_files =
        collect_rel_files(root, &["examples/cad", "library/user_cad"], &[".stl"]);

    Ok(CadMeshResponseDto {
        rel_path: format!("library/user_cad/{fname}"),
        summary: loaded.summary,
        triangles,
        sample_cad_files,
    })
}

fn feature_op_targets(op: &FeatureOp) -> Vec<String> {
    match op {
        FeatureOp::Primitive(_) | FeatureOp::Extrude(_) | FeatureOp::Revolve(_) => Vec::new(),
        FeatureOp::Transform(inner) => vec![inner.target.clone()],
        FeatureOp::Boolean(inner) => vec![inner.left.clone(), inner.right.clone()],
        FeatureOp::Chamfer(inner) => vec![inner.target.clone()],
        FeatureOp::LinearPattern(inner) => vec![inner.target.clone()],
        FeatureOp::GridPattern(inner) => vec![inner.target.clone()],
        FeatureOp::CircularPattern(inner) => vec![inner.target.clone()],
    }
}

fn handle_cad_feature_trees(root: &Path) -> serde_json::Value {
    let trees = collect_rel_files(
        root,
        &["examples/cad", "library/user_cad"],
        &[".dfcad_tree.json"],
    );
    serde_json::json!({ "trees": trees })
}

fn handle_cad_feature_tree(root: &Path, body: &[u8]) -> Result<CadFeatureTreeResponseDto, String> {
    let req: CadFeatureTreeRequestDto = serde_json::from_slice(body)
        .map_err(|e| format!("Invalid /api/cad-feature-tree JSON: {e}"))?;

    let (mut tree, rel_path) = if let Some(inline) = req.tree {
        (inline, req.path.map(|p| p.replace('\\', "/")))
    } else if let Some(raw_path) = req.path.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        if !raw_path.to_ascii_lowercase().ends_with(".dfcad_tree.json") {
            return Err("CAD feature tree file must end with .dfcad_tree.json".to_string());
        }
        let full = resolve_safe_workspace_path(root, raw_path)?;
        let raw = fs::read_to_string(&full)
            .map_err(|e| format!("Cannot read feature tree '{}': {e}", full.display()))?;
        let parsed: FeatureTree =
            serde_json::from_str(&raw).map_err(|e| format!("Invalid feature tree JSON: {e}"))?;
        (parsed, Some(raw_path.replace('\\', "/")))
    } else {
        return Err("Provide either 'path' or 'tree' for /api/cad-feature-tree".to_string());
    };

    if let Some(suppressed_ids) = &req.suppressed {
        for step in &mut tree.features {
            step.suppressed = false;
        }
        for id in suppressed_ids {
            tree.set_suppressed(id, true)?;
        }
    }

    let build = tree.rebuild_with_overrides(&req.overrides)?;
    let active_feature = match req
        .preview_feature
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        Some(id) => id.to_string(),
        None => build.output_id.clone(),
    };
    let active_mesh = build
        .intermediates
        .get(&active_feature)
        .ok_or_else(|| format!("unknown preview_feature '{active_feature}'"))?;
    let validation = active_mesh.validate();

    let mut steps = Vec::with_capacity(tree.features.len());
    for (step, rep) in tree.features.iter().zip(build.step_reports.iter()) {
        steps.push(CadFeatureStepDto {
            id: rep.id.clone(),
            kind: rep.kind.clone(),
            suppressed: rep.suppressed,
            targets: feature_op_targets(&step.op),
            is_empty: rep.is_empty,
            vertex_count: rep.vertex_count,
            triangle_count: rep.triangle_count,
            volume_mm3: rep.volume_mm3,
            surface_area_mm2: rep.surface_area_mm2,
            euler_characteristic: rep.euler_characteristic,
            connected_components: rep.connected_components,
        });
    }

    let sample_feature_trees = collect_rel_files(
        root,
        &["examples/cad", "library/user_cad"],
        &[".dfcad_tree.json"],
    );

    Ok(CadFeatureTreeResponseDto {
        rel_path,
        name: tree.name,
        description: tree.description,
        output_id: build.output_id,
        active_feature,
        parameters: tree.parameters,
        resolved_parameters: build.resolved_parameters,
        validation,
        steps,
        vertices: active_mesh.vertices.clone(),
        triangles: active_mesh.triangles.clone(),
        sample_feature_trees,
    })
}

fn handle_field_sim(root: &Path, body: &[u8]) -> Result<FieldSimResponseDto, String> {
    let req: FieldSimRequestDto =
        serde_json::from_slice(body).map_err(|e| format!("Invalid field-sim JSON: {e}"))?;

    let (field_source, grid) = if let Some(txt) = &req.content {
        let mut label = "uploaded_comsol_field.txt".to_string();
        if let Some(raw_fn) = &req.filename {
            if let Some(clean_fn) = Path::new(raw_fn.trim())
                .file_name()
                .and_then(|n| n.to_str())
                .filter(|n| !n.is_empty())
            {
                let dest_dir = root.join("library").join("user_fields");
                fs::create_dir_all(&dest_dir)
                    .map_err(|e| format!("Cannot create user_fields dir: {e}"))?;
                fs::write(dest_dir.join(clean_fn), txt)
                    .map_err(|e| format!("Cannot save uploaded COMSOL field: {e}"))?;
                label = format!("library/user_fields/{clean_fn}");
            }
        }
        (label, ComsolFieldGrid::from_text(txt)?)
    } else if let Some(rel) = &req.path {
        let full = resolve_safe_workspace_path(root, rel)?;
        (rel.replace('\\', "/"), ComsolFieldGrid::from_file(&full)?)
    } else {
        return Err("Provide either 'path' or 'content' for /api/field-sim".to_string());
    };

    let (lo, hi) = grid.bounds_m();
    let mid_x = 0.5 * (lo[0] + hi[0]);
    let mid_y = 0.5 * (lo[1] + hi[1]);
    let mid_z = 0.5 * (lo[2] + hi[2]);
    let span_z_m = (hi[2] - lo[2]).abs().max(1e-6);
    let z_max_um = hi[2] * 1e6;

    let material = SemiconductorMaterial::parse(&req.material)?;
    let e_mid = grid.sample([mid_x, mid_y, mid_z]).e_vm;
    let ve = material.drift_velocity(e_mid, true);
    let vh = material.drift_velocity(e_mid, false);
    let speed = |v: [f64; 3]| (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
    let v_slow = speed(ve).min(speed(vh)).max(100.0);
    let max_time_s = (2.0 * span_z_m / v_slow).clamp(120e-9, 25.0e-6);
    let dt_s = (max_time_s / 3000.0).max(0.05e-9);
    let cfg = RamoSimConfig {
        deposit_pos_m: [mid_x, mid_y, req.depth_um * 1e-6],
        edep_kev: req.edep_kev,
        material,
        dt_s,
        max_time_s,
    };
    let ramo = simulate_ramo_pulse(&grid, &cfg)?;

    let mut profile_z_um = Vec::with_capacity(grid.zs_m.len());
    let mut profile_ez_kv_cm = Vec::with_capacity(grid.zs_m.len());
    let mut profile_phi_w = Vec::with_capacity(grid.zs_m.len());
    for &z_m in &grid.zs_m {
        let s = grid.sample([mid_x, mid_y, z_m]);
        profile_z_um.push(z_m * 1e6);
        profile_ez_kv_cm.push(s.e_vm[2] * 1e-5);
        profile_phi_w.push(s.phi_w);
    }

    let skip_spice = req
        .spice
        .as_deref()
        .is_some_and(|s| s.eq_ignore_ascii_case("none"));
    let spice = if !skip_spice {
        if let Some(eng) = detect_spice_engine(req.spice.as_deref()) {
            let catalog = Catalog::load_from_dir(&root.join("library"))?;
            let circuit = catalog.get("circuit.tia_fast_ideal")?;
            let pwl = ramo_to_pwl_pulse(&ramo);
            let sim_params = SpiceSimParams {
                feedback_r_ohm: req.rf_ohm.max(1.0),
                bandwidth_mhz: req.bandwidth_mhz.unwrap_or(80.0).max(1.0),
                temperature_k: 300.0,
                rail_v: 3.3,
                anchor_count: 5,
                seed: 2026,
            };
            let out_dir = root.join("cache").join("_field_sim_ui");
            let (wf, deck_path) =
                run_single_spice_pulse(&eng, &out_dir, "ui_ramo_tia", circuit, &pwl, &sim_params)?;
            let deck = fs::read_to_string(&deck_path).unwrap_or_default();
            Some(FieldSpiceDto {
                engine_used: eng.label().to_string(),
                peak_voltage_mv: wf.peak_voltage_mv,
                pwl_charge_err_pct: pwl.relative_charge_error * 100.0,
                t_ns: wf.t_ns,
                voltage_mv: wf.voltage_mv,
                deck,
            })
        } else {
            None
        }
    } else {
        None
    };

    let (nx, ny, nz) = grid.dims();
    let sample_field_files = collect_rel_files(
        root,
        &["examples/fields", "library/user_fields"],
        &[".txt", ".csv"],
    );

    Ok(FieldSimResponseDto {
        field_source,
        grid_dims: [nx, ny, nz],
        grid_sha256: grid.sha256[..12].to_string(),
        material_name: material.name.to_string(),
        z_max_um,
        profile_z_um,
        profile_ez_kv_cm,
        profile_phi_w,
        ramo,
        spice,
        sample_field_files,
    })
}

fn handle_exp_compare(_root: &Path, body: &[u8]) -> Result<ExpCompareReport, String> {
    let req: ExpCompareRequest =
        serde_json::from_slice(body).map_err(|e| format!("Invalid /api/exp-compare JSON: {e}"))?;
    compare_experimental_spectrum(&req)
}

fn handle_hardware_bridge(_root: &Path, body: &[u8]) -> Result<HardwareBridgeReport, String> {
    let req: HardwareBridgeRequest = serde_json::from_slice(body)
        .map_err(|e| format!("Invalid /api/hardware-bridge JSON: {e}"))?;
    analyze_hardware_csv(&req)
}

fn handle_hardware_live(_root: &Path, body: &[u8]) -> Result<LiveDaqReport, String> {
    let req: LiveDaqIngestRequest = serde_json::from_slice(body)
        .map_err(|e| format!("Invalid /api/hardware-live JSON: {e}"))?;
    ingest_live_daq_stream(&req)
}

fn handle_resolution_budget(_root: &Path, body: &[u8]) -> Result<ResolutionBudget, String> {
    let req: ResolutionBudgetRequest = serde_json::from_slice(body)
        .map_err(|e| format!("Invalid /api/resolution-budget JSON: {e}"))?;
    Ok(compute_resolution_budget(&req))
}

fn handle_export_latex(_root: &Path, body: &[u8]) -> Result<LatexExportResponse, String> {
    let req: LatexReportRequest =
        serde_json::from_slice(body).map_err(|e| format!("Invalid /api/export-latex JSON: {e}"))?;
    Ok(generate_latex_report(&req))
}

fn handle_export_bundle(root: &Path, body: &[u8]) -> ApiResponse {
    let req: BundleExportRequest = match serde_json::from_slice(body) {
        Ok(r) => r,
        Err(e) => return error_response(400, &format!("Invalid /api/export-bundle JSON: {e}")),
    };
    let calib_json = fs::read_to_string(root.join("calibration/calibration_report.json"))
        .unwrap_or_else(|_| "{\n  \"policy\": \"EC only\",\n  \"results\": []\n}\n".to_string());
    let citation_cff = fs::read_to_string(root.join("CITATION.cff"))
        .unwrap_or_else(|_| "cff-version: 1.2.0\ntitle: DetForge Studio\n".to_string());
    match build_reproducible_bundle(&req, &calib_json, &citation_cff) {
        Ok((_filename, zip_bytes)) => ApiResponse {
            code: 200,
            content_type: "application/zip",
            body: zip_bytes,
        },
        Err(e) => error_response(500, &e),
    }
}

fn handle_coinc_vcd(_root: &Path, body: &[u8]) -> Result<VcdExportResponse, String> {
    let req: CoincVcdRequest =
        serde_json::from_slice(body).map_err(|e| format!("Invalid /api/coinc-vcd JSON: {e}"))?;
    Ok(generate_coinc_vcd(&req))
}

fn handle_engines(root: &Path) -> Result<EngineSuiteReport, String> {
    Ok(discover_engine_suite(root))
}

fn handle_ev_benchmarks(root: &Path) -> Result<serde_json::Value, String> {
    let p = root.join("calibration/external_mc_benchmarks.json");
    let raw = fs::read_to_string(&p).map_err(|e| format!("Cannot read {}: {e}", p.display()))?;
    serde_json::from_str(&raw).map_err(|e| format!("Invalid EV benchmarks JSON: {e}"))
}

fn handle_calib_datasets(root: &Path) -> Result<Vec<DatasetSpec>, String> {
    catalog_datasets(&root.join("calibration").join("datasets"))
}

fn handle_calib_fit(_root: &Path, body: &[u8]) -> Result<CalibFitReport, String> {
    let req: CalibFitRequest =
        serde_json::from_slice(body).map_err(|e| format!("Invalid /api/calib-fit JSON: {e}"))?;
    fit_calibration_model(&req)
}

fn handle_calib_holdout(root: &Path, body: &[u8]) -> Result<HoldoutCheckReport, String> {
    let req: HoldoutCheckRequest = serde_json::from_slice(body)
        .map_err(|e| format!("Invalid /api/calib-holdout JSON: {e}"))?;
    evaluate_holdout_logged(root, &req)
}

fn handle_spectroscopy_analyze(body: &[u8]) -> Result<SpectroscopyAnalyzeReport, String> {
    let req: SpectroscopyAnalyzeRequest = serde_json::from_slice(body)
        .map_err(|e| format!("Invalid /api/spectroscopy-analyze JSON: {e}"))?;
    analyze_spectroscopy(&req)
}

fn handle_import_npes(_root: &Path, body: &[u8]) -> Result<NpesImportedSpectrum, String> {
    let raw = std::str::from_utf8(body).map_err(|e| format!("Invalid UTF-8 NPES body: {e}"))?;
    if let Ok(v) = serde_json::from_str::<serde_json::Value>(raw) {
        if let Some(inner) = v.get("json_text").and_then(|s| s.as_str()) {
            return parse_npes_json(inner);
        }
    }
    parse_npes_json(raw)
}

#[derive(Deserialize)]
struct UserCompareRequest {
    file_name: String,
    /// File content as text (CSV / NPES JSON / MCA).
    content: String,
    #[serde(default)]
    setup: df_calib::userdata::UserSetup,
    /// Simulation run (`runs/<id>/events.csv`); empty = gate check only.
    #[serde(default)]
    run_id: String,
}

/// `POST /api/user-compare`: user measurement + setup form → gate → report. A closed gate
/// answers 200 with `gate.open=false` and the reasons; no files are written.
fn handle_user_compare(root: &Path, body: &[u8]) -> Result<df_calib::userdata::UserReport, String> {
    use df_calib::userdata as ud;
    let req: UserCompareRequest =
        serde_json::from_slice(body).map_err(|e| format!("Invalid /api/user-compare JSON: {e}"))?;
    let us = ud::import_user_spectrum(&req.content, &req.file_name)?;
    if req.run_id.is_empty() {
        let gate = ud::gate(&us, &req.setup);
        return Ok(ud::UserReport {
            gate,
            synthetic: us.synthetic,
            label: us.synthetic.then_some(ud::NOT_A_MEASUREMENT),
            comparison: None,
            report_dir: None,
        });
    }
    if !req
        .run_id
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
    {
        return Err("run_id may contain only letters, digits, '_' and '-'".into());
    }
    let events = root.join("runs").join(&req.run_id).join("events.csv");
    let text = fs::read_to_string(&events).map_err(|e| format!("{}: {e}", events.display()))?;
    let t = df_calib::import::csv_table(&text, "events")?;
    let sim = t
        .column("peak_mv")
        .ok_or("events.csv has no peak_mv column")?;
    let out = root
        .join("calibration")
        .join("reports")
        .join("user")
        .join(&req.run_id);
    ud::compare_user(
        &us,
        &req.setup,
        &sim,
        &req.run_id,
        &out,
        &df_calib::compare::CompareOptions::default(),
    )
}

fn handle_semi_mca(root: &Path, body: &[u8]) -> Result<SemiMcaReport, String> {
    let req: SemiMcaRequest =
        serde_json::from_slice(body).map_err(|e| format!("Invalid /api/semi-mca JSON: {e}"))?;
    run_semiconductor_3d_mca(root, &req)
}

fn handle_comsol_batch(root: &Path, body: &[u8]) -> Result<ComsolBatchReport, String> {
    let req: ComsolBatchRequest =
        serde_json::from_slice(body).map_err(|e| format!("Invalid /api/comsol-batch JSON: {e}"))?;
    run_comsol_batch(root, &req)
}

fn handle_root_inspect(root: &Path, body: &[u8]) -> Result<RootInspectReport, String> {
    let req: RootInspectRequest = if body.is_empty() {
        RootInspectRequest { root_path: None }
    } else {
        serde_json::from_slice(body).map_err(|e| format!("Invalid /api/root-inspect JSON: {e}"))?
    };
    run_root_inspect(root, &req)
}

fn handle_shutdown(_root: &Path, _body: &[u8]) -> Result<serde_json::Value, String> {
    SERVER_STOP.store(true, Ordering::SeqCst);
    Ok(serde_json::json!({ "status": "stopping" }))
}

fn handle_spice_chain(root: &Path, body: &[u8]) -> Result<ChainReport, String> {
    let cfg: ChainConfig =
        serde_json::from_slice(body).map_err(|e| format!("Invalid /api/spice-chain JSON: {e}"))?;
    run_spice_chain(root, &cfg)
}

fn handle_coinc(root: &Path, body: &[u8]) -> Result<CoincReport, String> {
    let req: CoincApiRequestDto =
        serde_json::from_slice(body).map_err(|e| format!("Invalid /api/coinc JSON: {e}"))?;
    let mode = CoincMode::parse(&req.mode)?;
    let mut cfg = match mode {
        CoincMode::MuonHodoscope => CoincConfig::default_muon_hodoscope(),
        CoincMode::Pet511 => CoincConfig::default_pet_511(),
        CoincMode::MuonTomography => CoincConfig::default_muon_tomography(),
    };
    if let Some(ev) = req.events {
        cfg.events = ev.clamp(100, 50_000);
    }
    if let Some(dx) = req.det_x_mm {
        cfg.det_x_mm = dx.clamp(1.0, 2000.0);
    }
    if let Some(dy) = req.det_y_mm {
        cfg.det_y_mm = dy.clamp(1.0, 2000.0);
    }
    if let Some(dt) = req.det_thick_mm {
        cfg.det_thick_mm = dt.clamp(0.5, 500.0);
    }
    if let Some(np) = req.n_planes {
        cfg.n_planes = np.clamp(2, 3);
    }
    if let Some(act) = req.source_activity_bq {
        cfg.source_activity_bq = act.max(0.0);
    }
    if let Some(sid) = &req.sensor_id {
        if !sid.trim().is_empty() {
            cfg.sensor_id = sid.trim().to_string();
        }
    }
    if let Some(sep) = req.separation_mm {
        cfg.separation_mm = sep;
    }
    if let Some(off) = req.source_offset_mm {
        cfg.source_offset_mm = off;
    }
    if let Some(win) = req.coincidence_window_ns {
        cfg.coincidence_window_ns = win;
    }
    if let Some(d) = &req.discriminator {
        cfg.discriminator = DiscriminatorKind::parse(d)?;
    }
    if let Some(th) = req.threshold_mv {
        cfg.threshold_mv = th;
    }
    if let Some(bg) = req.background_rate_hz {
        cfg.background_rate_hz = bg.max(0.0);
    }
    if let Some(rail) = req.rail_mv {
        cfg.rail_mv = rail.clamp(100.0, 20_000.0);
    }
    if let Some(mat) = &req.target_material {
        cfg.target_material = TomographyMaterial::parse(mat)?;
    }
    if let Some(tt) = req.target_thick_mm {
        cfg.target_thick_mm = tt.clamp(1.0, 400.0);
    }
    if let Some(mom) = req.muon_momentum_mev_c {
        cfg.muon_momentum_mev_c = mom.clamp(200.0, 50_000.0);
    }
    if let Some(ts) = req.tracker_spacing_mm {
        cfg.tracker_spacing_mm = ts.clamp(30.0, 500.0);
    }
    if let Some(ps) = req.pulse_stretch_ns {
        cfg.pulse_stretch_ns = ps.clamp(1.0, 10_000.0);
    }
    if let Some(cd) = req.comparator_prop_delay_ns {
        cfg.comparator_prop_delay_ns = cd.clamp(0.0, 500.0);
    }
    if let Some(ov) = req.min_and_overlap_ns {
        cfg.min_and_overlap_ns = ov.clamp(0.1, 500.0);
    }
    if let Some(lat) = req.mcu_capture_latency_us {
        cfg.mcu_capture_latency_us = lat.clamp(0.0, 10_000.0);
    }
    if let Some(em) = &req.embedded_material {
        let s = em.trim();
        if s.is_empty() || s.eq_ignore_ascii_case("none") {
            cfg.embedded_material = None;
        } else {
            cfg.embedded_material = Some(TomographyMaterial::parse(s)?);
        }
    }
    if let Some(ec) = req.embedded_center_mm {
        cfg.embedded_center_mm = ec;
    }
    if let Some(es) = req.embedded_size_mm {
        cfg.embedded_size_mm = es;
    }
    if let Some(vd) = req.voxel_dims {
        cfg.voxel_dims = vd;
    }
    let catalog = Catalog::load_from_dir(&root.join("library"))?;
    run_coincidence_sim(&catalog, &cfg)
}

/// Runs a sweep and archives it under `runs/` (default limits). The reply is the
/// `SweepReport` plus `run_id` (or `archive_error`).
fn handle_sweep(root: &Path, body: &[u8]) -> Result<serde_json::Value, String> {
    let job = parse_sweep_job(body)?;
    execute_sweep_job(root, &job, &mut ())
}

/// A parsed `/api/sweep` request: what the job queue stores until the worker runs it.
pub struct SweepJob {
    pub project: ProjectFile,
    pub request: SweepRequest,
    pub opts: RunOptions,
}

/// Parses and checks an `/api/sweep` body (cheap checks only; the sweep itself is not run).
pub fn parse_sweep_job(body: &[u8]) -> Result<SweepJob, String> {
    let req: SweepApiRequestDto =
        serde_json::from_slice(body).map_err(|e| format!("Invalid /api/sweep JSON: {e}"))?;
    let lod_override = match req.lod.as_deref() {
        Some(s) if !s.trim().is_empty() => Some(FidelityLevel::parse(s)?),
        _ => None,
    };
    if !req.project.parameters.contains_key(&req.parameter) {
        return Err(format!("Unknown sweep parameter '{}'", req.parameter));
    }
    if req.values.is_empty() {
        return Err("Parametric sweep requires at least one value".to_string());
    }
    if req.values.len() > 32 {
        return Err("Parametric sweep is limited to 32 points per request".to_string());
    }
    Ok(SweepJob {
        project: req.project,
        request: SweepRequest {
            parameter: req.parameter,
            values: req.values,
        },
        opts: RunOptions {
            lod_override,
            spice_preference: req.spice,
        },
    })
}

/// Runs a sweep and archives it under `runs/`; reply is the `SweepReport` plus `run_id`
/// (or `archive_error`). `hooks` receive `("sweep", done, total)` progress and may cancel.
pub fn execute_sweep_job(
    root: &Path,
    job: &SweepJob,
    hooks: &mut dyn df_orchestrator::RunHooks,
) -> Result<serde_json::Value, String> {
    let catalog = Catalog::load_from_dir(&root.join("library"))?;
    let hardware = HardwareSummary::load_or_default(&root.join("env_profile.json"));
    let orch = Orchestrator::new(root.join("cache"), hardware);
    let (req, sw_req, opts) = (&job.project, &job.request, &job.opts);
    let sw = orch.run_sweep_with_hooks(req, &catalog, sw_req, opts, hooks)?;
    let archived = df_analysis::archive_sweep(
        &df_analysis::ArchiveConfig::new(root.join("runs")),
        req,
        opts,
        &sw,
    );
    let mut v = serde_json::to_value(&sw).map_err(|e| e.to_string())?;
    match archived {
        Ok(m) => v["run_id"] = serde_json::json!(m.run_id),
        Err(e) => v["archive_error"] = serde_json::json!(e),
    }
    Ok(v)
}

fn handle_sweep_2d(root: &Path, body: &[u8]) -> Result<Sweep2dReport, String> {
    let req: Sweep2dApiRequestDto =
        serde_json::from_slice(body).map_err(|e| format!("Invalid /api/sweep-2d JSON: {e}"))?;
    let catalog = Catalog::load_from_dir(&root.join("library"))?;
    let hardware = HardwareSummary::load_or_default(&root.join("env_profile.json"));
    let orch = Orchestrator::new(root.join("cache"), hardware);
    let lod_override = match req.lod.as_deref() {
        Some(s) if !s.trim().is_empty() => Some(FidelityLevel::parse(s)?),
        _ => None,
    };
    let opts = RunOptions {
        lod_override,
        spice_preference: req.spice,
    };
    let sw_req = Sweep2dRequest {
        param_x: req.param_x,
        values_x: req.values_x,
        param_y: req.param_y,
        values_y: req.values_y,
    };
    orch.run_sweep_2d(&req.project, &catalog, &sw_req, &opts)
}

fn handle_run(root: &Path, body: &[u8]) -> Result<RunResponseDto, String> {
    let req: RunRequestDto =
        serde_json::from_slice(body).map_err(|e| format!("Invalid /api/run JSON: {e}"))?;
    let catalog = Catalog::load_from_dir(&root.join("library"))?;
    let hardware = HardwareSummary::load_or_default(&root.join("env_profile.json"));
    let orch = Orchestrator::new(root.join("cache"), hardware);

    let lod_override = match req.lod.as_deref() {
        Some(s) if !s.trim().is_empty() => Some(FidelityLevel::parse(s)?),
        _ => None,
    };
    let opts = RunOptions {
        lod_override,
        spice_preference: req.spice,
    };
    let report = orch.run(&req.project, &catalog, &opts)?;
    Ok(run_response(report))
}

fn run_response(report: StudyReport) -> RunResponseDto {
    let tracks = report
        .g4_summary
        .as_ref()
        .and_then(|g4| fs::read_to_string(&g4.tracks_json_path).ok())
        .and_then(|txt| serde_json::from_str::<serde_json::Value>(&txt).ok())
        .unwrap_or_else(|| serde_json::json!([]));

    let spice_deck = report
        .spice_summary
        .as_ref()
        .and_then(|sp| fs::read_to_string(&sp.deck_path).ok());

    RunResponseDto {
        report,
        tracks,
        spice_deck,
    }
}

/// The `/api/run` payload the Workbench UI renders: `{report, tracks, spice_deck}`.
/// df-server stores this as a job's result so both servers return the same shape.
pub fn run_payload(report: StudyReport) -> Result<serde_json::Value, String> {
    serde_json::to_value(run_response(report)).map_err(|e| e.to_string())
}

fn handle_import_spice(root: &Path, body: &[u8]) -> Result<Vec<CatalogItemDto>, String> {
    let req: ImportSpiceDto =
        serde_json::from_slice(body).map_err(|e| format!("Invalid import-spice JSON: {e}"))?;
    let id = req.id.trim().to_string();
    if id.is_empty() || id.contains("..") || id.contains('/') || id.contains('\\') {
        return Err("Invalid component id".to_string());
    }
    let fname = Path::new(req.filename.trim())
        .file_name()
        .and_then(|n| n.to_str())
        .filter(|n| !n.is_empty())
        .unwrap_or("imported.lib");
    let raw = req.content.as_bytes();
    let hash = sha256_bytes(raw);
    let subckts = parse_spice_subcircuits(&req.content, fname, &hash);
    if subckts.is_empty() {
        return Err("No .subckt declaration found in uploaded SPICE file".to_string());
    }

    let safe_folder = id.replace('.', "_");
    let dest_dir = root.join("library").join("user").join(&safe_folder);
    let spice_dir = dest_dir.join("spice");
    fs::create_dir_all(&spice_dir).map_err(|e| format!("Cannot create component dir: {e}"))?;
    fs::write(spice_dir.join(fname), raw).map_err(|e| format!("Cannot write SPICE file: {e}"))?;

    let vendor = if req.vendor.trim().is_empty() {
        "User Imported SPICE".to_string()
    } else {
        req.vendor.trim().to_string()
    };

    let manifest = ComponentManifest {
        schema_version: "detforge.studio.component/v1".to_string(),
        id,
        vendor,
        part_number: subckts[0].name.clone(),
        category: ComponentCategory::Circuit,
        description: format!(
            "Imported SPICE subcircuit ({} pins: {})",
            subckts[0].pins.len(),
            subckts[0].pins.join(", ")
        ),
        datasheet_ref: format!("Imported via Studio UI from {fname}"),
        parameters: BTreeMap::new(),
        tables: BTreeMap::new(),
        spice_file: Some(format!("spice/{fname}")),
        geometry_file: None,
    };
    let json = serde_json::to_string_pretty(&manifest).map_err(|e| e.to_string())?;
    fs::write(dest_dir.join("component.json"), format!("{json}\n"))
        .map_err(|e| format!("Cannot write component.json: {e}"))?;

    let catalog = Catalog::load_from_dir(&root.join("library"))?;
    Ok(build_catalog_dto(&catalog))
}

/// Transport-agnostic HTTP response, shared by the legacy server and df-server (8787).
pub struct ApiResponse {
    pub code: u16,
    pub content_type: &'static str,
    pub body: Vec<u8>,
}

fn json_response(code: u16, val: &impl Serialize) -> ApiResponse {
    match serde_json::to_vec(val) {
        Ok(body) => ApiResponse {
            code,
            content_type: "application/json; charset=utf-8",
            body,
        },
        Err(e) => error_response(500, &format!("JSON serialize error: {e}")),
    }
}

fn error_response(code: u16, msg: &str) -> ApiResponse {
    let e = df_core::DfError::new(df_core::ErrorKind::from_http_status(code), msg);
    json_response(code, &df_core::error_body(&[e]))
}

fn reply<T: Serialize>(r: Result<T, String>, err_code: u16) -> ApiResponse {
    match r {
        Ok(v) => json_response(200, &v),
        Err(e) => error_response(err_code, &e),
    }
}

mod embedded {
    include!(concat!(env!("OUT_DIR"), "/embedded_ui.rs"));
}

/// UI file compiled into the binary (`ui/` at build time), by relative path.
pub fn embedded_ui_asset(sub: &str) -> Option<&'static [u8]> {
    embedded::EMBEDDED_UI
        .iter()
        .find(|(p, _)| *p == sub)
        .map(|(_, b)| *b)
}

/// Opens `url` in the default browser (Windows `start`, `xdg-open`/`open` elsewhere).
/// Best effort: returns false on failure; never panics.
pub fn open_browser(url: &str) -> bool {
    use std::process::{Command, Stdio};
    let mut cmd = if cfg!(windows) {
        let mut c = Command::new("cmd");
        c.args(["/C", "start", ""]).arg(url);
        c
    } else if cfg!(target_os = "macos") {
        let mut c = Command::new("open");
        c.arg(url);
        c
    } else {
        let mut c = Command::new("xdg-open");
        c.arg(url);
        c
    };
    cmd.stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .is_ok()
}

fn static_ui_response(root: &Path, req_path: &str) -> ApiResponse {
    let Some(sub) = sanitize_ui_subpath(req_path) else {
        return error_response(400, "Invalid path");
    };
    let full = root.join("ui").join(&sub);
    if !full.is_file() {
        // Disk copy wins (dev); otherwise serve the asset embedded in the binary.
        return match embedded_ui_asset(&sub) {
            Some(body) => ApiResponse {
                code: 200,
                content_type: content_type_for_path(&sub),
                body: body.to_vec(),
            },
            None => error_response(404, "UI asset not found"),
        };
    }
    match fs::read(&full) {
        Ok(body) => ApiResponse {
            code: 200,
            content_type: content_type_for_path(&sub),
            body,
        },
        Err(e) => error_response(500, &e.to_string()),
    }
}

/// Workbench UI routes (state, project/CAD/field/SPICE helpers, sweep, static `ui/` files).
/// `/api/run` is not handled here: each server runs studies its own way. Returns `None`
/// when the method/path is not a Workbench route.
pub fn workbench_route(method: &str, path: &str, body: &[u8], root: &Path) -> Option<ApiResponse> {
    let resp = match (method, path) {
        ("GET", "/api/root-plot") => match fs::read(root.join("cache/_root/root_spectrum.png")) {
            Ok(bytes) => ApiResponse {
                code: 200,
                content_type: "image/png",
                body: bytes,
            },
            Err(_) => ApiResponse {
                code: 404,
                content_type: "text/plain; charset=utf-8",
                body: b"No ROOT plot yet".to_vec(),
            },
        },
        ("GET", "/api/calib-datasets") => reply(handle_calib_datasets(root), 500),
        ("GET", "/api/ev-benchmarks") => reply(handle_ev_benchmarks(root), 500),
        ("GET", "/api/engines") => reply(handle_engines(root), 500),
        ("GET", "/api/version") => {
            let text = fs::read_to_string(root.join("CHANGELOG.md")).ok();
            reply(
                Ok::<_, String>(df_core::version::version_json(text.as_deref(), 3)),
                500,
            )
        }
        ("GET", "/api/file-types") => reply(Ok::<_, String>(filetypes::file_types_json()), 500),
        ("GET", "/api/gallery") => reply(gallery::gallery_json(root), 500),
        ("GET", "/api/state") => reply(handle_state(root), 500),
        ("POST", "/api/load-project") => reply(
            handle_load_project(root, body).map(|(p, rel)| {
                let _ = session::recent_touch(root, &rel, &p.name);
                serde_json::json!({ "project": p })
            }),
            400,
        ),
        ("GET", "/api/recent-projects") => reply(
            Ok::<_, String>(serde_json::json!({ "recent": session::recent_list(root) })),
            500,
        ),
        ("GET", "/api/autosave") => reply(Ok::<_, String>(session::autosave_read(root)), 500),
        ("POST", "/api/autosave") => reply(
            serde_json::from_slice::<session::AutosaveReq>(body)
                .map_err(|e| format!("Invalid autosave JSON: {e}"))
                .and_then(|r| session::autosave_write(root, r))
                .map(|_| serde_json::json!({ "ok": true })),
            400,
        ),
        ("POST", "/api/autosave/clear") => reply(
            session::autosave_clear(root).map(|_| serde_json::json!({ "ok": true })),
            500,
        ),
        ("POST", "/api/save-project") => reply(handle_save_project(root, body), 400),
        ("POST", "/api/catalog/add") => reply(handle_add_catalog_component(root, body), 400),
        ("GET", "/api/cad-feature-trees") => {
            reply(Ok::<_, String>(handle_cad_feature_trees(root)), 500)
        }
        ("POST", "/api/cad-feature-tree") => reply(handle_cad_feature_tree(root, body), 400),
        ("POST", "/api/cad-mesh") => reply(handle_cad_mesh(root, body), 400),
        ("POST", "/api/cad-upload") => reply(handle_cad_upload(root, body), 400),
        ("POST", "/api/field-sim") => reply(handle_field_sim(root, body), 400),
        ("POST", "/api/upload-file") => reply(handle_upload_file(root, body), 400),
        ("POST", "/api/read-user-file") => reply(handle_read_user_file(root, body), 400),
        ("POST", "/api/exp-compare") => reply(handle_exp_compare(root, body), 400),
        ("POST", "/api/hardware-bridge") => reply(handle_hardware_bridge(root, body), 400),
        ("POST", "/api/hardware-live") => reply(handle_hardware_live(root, body), 400),
        ("POST", "/api/resolution-budget") => reply(handle_resolution_budget(root, body), 400),
        ("POST", "/api/export-latex") => reply(handle_export_latex(root, body), 400),
        ("POST", "/api/diagnostics") => reply(diagnostics::handle(root, body), 400),
        ("POST", "/api/export-bundle") => handle_export_bundle(root, body),
        ("POST", "/api/coinc-vcd") => reply(handle_coinc_vcd(root, body), 400),
        ("POST", "/api/calib-fit") => reply(handle_calib_fit(root, body), 400),
        ("POST", "/api/calib-holdout") => reply(handle_calib_holdout(root, body), 400),
        ("POST", "/api/calib-lab-scan") => reply(handle_calib_lab_scan(body), 400),
        ("POST", "/api/spectroscopy-analyze") => reply(handle_spectroscopy_analyze(body), 400),
        ("POST", "/api/import-npes") => reply(handle_import_npes(root, body), 400),
        ("POST", "/api/user-compare") => reply(handle_user_compare(root, body), 400),
        ("POST", "/api/semi-mca") => reply(handle_semi_mca(root, body), 400),
        ("POST", "/api/comsol-batch") => reply(handle_comsol_batch(root, body), 400),
        ("POST", "/api/root-inspect") => reply(handle_root_inspect(root, body), 400),
        ("POST", "/api/shutdown") => reply(handle_shutdown(root, body), 400),
        ("POST", "/api/spice-chain") => reply(handle_spice_chain(root, body), 400),
        ("POST", "/api/coinc") => reply(handle_coinc(root, body), 400),
        ("POST", "/api/sweep") => reply(handle_sweep(root, body), 400),
        ("POST", "/api/sweep-2d") => reply(handle_sweep_2d(root, body), 400),
        ("POST", "/api/import-spice") => reply(
            handle_import_spice(root, body).map(|c| serde_json::json!({ "catalog": c })),
            400,
        ),
        ("POST", "/api/assistant-ask") => reply(
            serde_json::from_slice::<df_catalog::AskRequest>(body)
                .map_err(|e| format!("Invalid assistant ask JSON: {e}"))
                .and_then(|req| df_catalog::answer_question(root, &req)),
            400,
        ),
        ("POST", "/api/assistant-guide") => reply(
            serde_json::from_slice::<df_catalog::GuidedStartRequest>(body)
                .map_err(|e| format!("Invalid assistant guide JSON: {e}"))
                .and_then(|req| df_catalog::guide_start(root, &req)),
            400,
        ),
        ("POST", "/api/daq") => match std::str::from_utf8(body) {
            Ok(text) => match daq_api::handle_daq(text) {
                Ok(v) => reply(Ok::<_, String>(v), 500),
                Err((code, msg)) => error_response(code, &msg),
            },
            Err(e) => error_response(400, &format!("Invalid UTF-8 body for /api/daq: {e}")),
        },
        ("POST", "/api/daq/bridge/ingest") => match std::str::from_utf8(body) {
            Ok(text) => match bridge_api::handle_ingest(text) {
                Ok(v) => reply(Ok::<_, String>(v), 500),
                Err((code, msg)) => error_response(code, &msg),
            },
            Err(e) => error_response(
                400,
                &format!("Invalid UTF-8 body for /api/daq/bridge/ingest: {e}"),
            ),
        },
        ("POST", "/api/daq/bridge/pipeline") => match std::str::from_utf8(body) {
            Ok(text) => match bridge_api::handle_pipeline(text) {
                Ok(v) => reply(Ok::<_, String>(v), 500),
                Err((code, msg)) => error_response(code, &msg),
            },
            Err(e) => error_response(
                400,
                &format!("Invalid UTF-8 body for /api/daq/bridge/pipeline: {e}"),
            ),
        },
        ("GET", "/api/daq/bridge/stream") => match bridge_api::handle_stream_status() {
            Ok(v) => reply(Ok::<_, String>(v), 500),
            Err((code, msg)) => error_response(code, &msg),
        },
        ("POST", "/api/daq/bridge/stream/clear") => match std::str::from_utf8(body) {
            Ok(text) => match bridge_api::handle_stream_clear(text) {
                Ok(v) => reply(Ok::<_, String>(v), 500),
                Err((code, msg)) => error_response(code, &msg),
            },
            Err(e) => error_response(
                400,
                &format!("Invalid UTF-8 body for /api/daq/bridge/stream/clear: {e}"),
            ),
        },
        ("POST", "/api/imaging") => match std::str::from_utf8(body) {
            Ok(text) => match imaging_api::handle(text) {
                Ok(v) => reply(Ok::<_, String>(v), 500),
                Err((code, msg)) => error_response(code, &msg),
            },
            Err(e) => error_response(400, &format!("Invalid UTF-8 body for /api/imaging: {e}")),
        },
        ("POST", "/api/neutron") => match std::str::from_utf8(body) {
            Ok(text) => match neutron_api::handle(text) {
                Ok(v) => reply(Ok::<_, String>(v), 500),
                Err((code, msg)) => error_response(code, &msg),
            },
            Err(e) => error_response(400, &format!("Invalid UTF-8 body for /api/neutron: {e}")),
        },
        ("POST", "/api/pcb") => match std::str::from_utf8(body) {
            Ok(text) => match pcb_api::handle(text) {
                Ok(v) => reply(Ok::<_, String>(v), 500),
                Err((code, msg)) => error_response(code, &msg),
            },
            Err(e) => error_response(400, &format!("Invalid UTF-8 body for /api/pcb: {e}")),
        },
        ("POST", "/api/spectro") => match std::str::from_utf8(body) {
            Ok(text) => match spectro_api::handle(text) {
                Ok(v) => reply(Ok::<_, String>(v), 500),
                Err((code, msg)) => error_response(code, &msg),
            },
            Err(e) => error_response(400, &format!("Invalid UTF-8 body for /api/spectro: {e}")),
        },
        ("GET", p) => static_ui_response(root, p),
        _ => return None,
    };
    Some(resp)
}

fn status_text(code: u16) -> &'static str {
    match code {
        200 => "200 OK",
        400 => "400 Bad Request",
        403 => "403 Forbidden",
        404 => "404 Not Found",
        405 => "405 Method Not Allowed",
        422 => "422 Unprocessable Entity",
        _ => "500 Internal Server Error",
    }
}

fn handle_client(mut stream: TcpStream, root: &Path, port: u16) {
    let Ok(req) = read_http_request(&mut stream) else {
        return;
    };

    let guard = local_guard(
        &req.method,
        req.host.as_deref(),
        req.origin.as_deref(),
        port,
    );
    let resp = if let Err(e) = guard {
        error_response(403, &e)
    } else if req.method == "POST" && req.path == "/api/run" {
        reply(handle_run(root, &req.body), 400)
    } else {
        workbench_route(&req.method, &req.path, &req.body, root)
            .unwrap_or_else(|| error_response(405, "Method not allowed"))
    };
    let result = write_http_response(
        &mut stream,
        status_text(resp.code),
        resp.content_type,
        &resp.body,
    );
    if let Err(err) = result {
        let _es = err.to_string();
        if !_es.contains("10053")
            && !_es.contains("10054")
            && !_es.contains("Broken pipe")
            && !_es.contains("iptal edildi")
        {
            eprintln!("[df-server] response error: {_es}");
        }
    }
}

pub fn serve(workspace_root: &Path, port: u16) -> Result<(), String> {
    serve_opts(workspace_root, port, false)
}

/// Sunucu açılışında /api/state önbelleğini ısıtır: ilk UI isteği soğuk-start
/// maliyetini (katalog taraması + WSL kontrolü) ödemesin.
pub fn warm_state_cache(workspace_root: &Path) {
    let _ = handle_state(workspace_root);
}

/// Like [`serve`]; with `open` the default browser is opened once the port is bound.
pub fn serve_opts(workspace_root: &Path, port: u16, open: bool) -> Result<(), String> {
    let addr = format!("127.0.0.1:{port}");
    let listener =
        TcpListener::bind(&addr).map_err(|e| format!("Failed binding to http://{addr}: {e}"))?;
    let root = Arc::new(workspace_root.to_path_buf());
    thread::spawn({
        let r = Arc::clone(&root);
        move || warm_state_cache(&r)
    });

    println!(
        "=== DetForge Studio Workbench Server (v{}) ===",
        env!("CARGO_PKG_VERSION")
    );
    println!("  URL       : http://{addr}");
    println!("  Workspace : {}", root.display());
    println!("  Press Ctrl+C to stop.");
    if open && !open_browser(&format!("http://{addr}/")) {
        eprintln!("  Tarayici acilamadi; adresi elle acin: http://{addr}/");
    }

    for incoming in listener.incoming() {
        match incoming {
            Ok(stream) => {
                let root_clone = Arc::clone(&root);
                thread::spawn(move || handle_client(stream, &root_clone, port));
            }
            Err(err) => {
                eprintln!("[df-server] accept error: {err}");
            }
        }
    }
    Ok(())
}

fn handle_calib_lab_scan(body: &[u8]) -> Result<LabScanReport, String> {
    let req = serde_json::from_slice::<LabScanRequest>(body)
        .map_err(|e| format!("Invalid lab scan JSON: {e}"))?;
    analyze_lab_scan(&req)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn embedded_ui_matches_disk_and_serves_without_ui_dir() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let disk = fs::read(root.join("ui/index.html")).unwrap();
        assert_eq!(embedded_ui_asset("index.html").unwrap(), &disk[..]);
        assert!(embedded_ui_asset("vendor/codemirror/codemirror.min.js").is_some());
        assert!(embedded_ui_asset("nope.js").is_none());
        // Workspace without a ui/ folder (packaged layout) still serves the UI.
        let empty = std::env::temp_dir().join("df_embedded_ui_empty_root");
        let _ = fs::create_dir_all(&empty);
        let r = static_ui_response(&empty, "/");
        assert_eq!(r.code, 200);
        assert_eq!(r.body, disk);
        assert_eq!(static_ui_response(&empty, "/missing.js").code, 404);
        assert_eq!(static_ui_response(&empty, "/../x").code, 400);
    }

    #[test]
    fn text_preview_survives_multibyte_cut_and_bad_input() {
        // 'ç' is 2 bytes; 5999 ASCII + 'ç' straddles the 6000-byte cut.
        let mut s = "a".repeat(5999);
        s.push('ç');
        s.push_str("tail");
        let p = text_preview(s.as_bytes()).expect("preview");
        assert!(p.starts_with(&"a".repeat(5999)) && p.contains("truncated"));
        assert!(text_preview(&[0xff, 0xfe, b'a']).is_none());
        assert!(text_preview(b"a\0b").is_none());
        assert_eq!(text_preview(b"").as_deref(), Some(""));
    }

    #[test]
    fn user_compare_gate_and_run_id_guard() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let content =
            fs::read_to_string(root.join("examples/user_measurement/synthetic_cs137.csv")).unwrap();
        let mk = |setup: serde_json::Value, run: &str| {
            serde_json::to_vec(&serde_json::json!({
                "file_name": "synthetic_cs137.csv", "content": content,
                "setup": setup, "run_id": run
            }))
            .unwrap()
        };
        // missing metadata → gate closed, reasons listed, synthetic label present
        let r =
            handle_user_compare(&root, &mk(serde_json::json!({"crystal": "LYSO"}), "")).unwrap();
        assert!(!r.gate.open && r.comparison.is_none());
        assert!(r.gate.reasons.iter().any(|x| x.contains("sensor")));
        assert!(r.label.unwrap().contains("NOT A MEASUREMENT"));
        // complete form without a run → gate open, still no report
        let full =
            serde_json::json!({"crystal":"LYSO","sensor":"SiPM","bias_v":29.5,"temperature_c":21});
        assert!(
            handle_user_compare(&root, &mk(full.clone(), ""))
                .unwrap()
                .gate
                .open
        );
        // path traversal in run_id is refused
        let e = handle_user_compare(&root, &mk(full, "../x")).err().unwrap();
        assert!(e.contains("run_id"), "{e}");
    }

    /// Sends one raw request to `handle_client` (legacy `df-studio serve`) and returns the status line.
    fn legacy_status(raw: &str) -> String {
        use std::io::{Read, Write};
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("..").join("..");
        let server = thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            handle_client(stream, &root, port);
        });
        let mut c = TcpStream::connect(("127.0.0.1", port)).unwrap();
        c.write_all(raw.replace("{port}", &port.to_string()).as_bytes())
            .unwrap();
        let mut out = String::new();
        c.read_to_string(&mut out).unwrap();
        server.join().unwrap();
        out.lines().next().unwrap_or("").to_string()
    }

    #[test]
    fn body_limit_and_utf8_enforced() {
        let mut ok: &[u8] = b"hello";
        assert_eq!(read_body_limited(&mut ok, 5).unwrap(), "hello");
        let mut big: &[u8] = b"hello!";
        assert_eq!(read_body_limited(&mut big, 5), Err(BodyError::TooLarge));
        let mut bad: &[u8] = &[0xff, 0xfe];
        assert_eq!(read_body_limited(&mut bad, 5), Err(BodyError::NotUtf8));
        // an endless stream is cut off at the limit instead of exhausting memory
        let mut endless = std::io::repeat(b'a');
        assert_eq!(
            read_body_limited(&mut endless, 1024),
            Err(BodyError::TooLarge)
        );
    }

    #[test]
    fn local_guard_hostile_headers() {
        for host in [
            None,
            Some(""),
            Some("evil.example"),
            Some("127.0.0.1"),
            Some("127.0.0.1:1"),
            Some("127.0.0.1:8790.evil.example"),
            Some("0.0.0.0:8790"),
            Some("[::1]:8790"),
            Some("localhost:8790@evil.example"),
        ] {
            assert!(local_guard("GET", host, None, 8790).is_err(), "{host:?}");
        }
        for origin in [
            "null",
            "",
            "http://localhost:8790.evil.example",
            "https://127.0.0.1:8790",
        ] {
            assert!(
                local_guard("POST", Some("127.0.0.1:8790"), Some(origin), 8790).is_err(),
                "{origin:?}"
            );
        }
        assert!(local_guard("DELETE", Some("localhost:8790"), Some("http://evil"), 8790).is_err());
        assert!(local_guard("POST", Some("localhost:8790"), None, 8790).is_ok());
    }

    #[test]
    fn local_guard_df_allowed_hosts_wildcard_and_origin() {
        // 1. Unset or empty DF_ALLOWED_HOSTS keeps strict loopback-only behavior
        for extra in [None, Some(""), Some("   ,  ")] {
            assert!(local_guard_with_extra(
                "GET",
                Some("demo-7878.app.github.dev"),
                None,
                7878,
                extra
            )
            .is_err());
            assert!(
                local_guard_with_extra("GET", Some("127.0.0.1:7878"), None, 7878, extra).is_ok()
            );
        }

        // 2. Wildcard pattern *.app.github.dev allows valid subdomains on GET and same-origin POST
        let cs = Some("*.app.github.dev");
        assert!(local_guard_with_extra(
            "GET",
            Some("my-space-7878.app.github.dev"),
            None,
            7878,
            cs
        )
        .is_ok());
        assert!(local_guard_with_extra(
            "POST",
            Some("my-space-7878.app.github.dev"),
            Some("https://my-space-7878.app.github.dev"),
            7878,
            cs
        )
        .is_ok());
        assert!(local_guard_with_extra(
            "POST",
            Some("my-space-7878.app.github.dev"),
            Some("http://my-space-7878.app.github.dev"),
            7878,
            cs
        )
        .is_ok());
        // Loopback still works alongside DF_ALLOWED_HOSTS
        assert!(local_guard_with_extra("GET", Some("localhost:7878"), None, 7878, cs).is_ok());

        // 3. Disallowed hosts and spoofing attempts must be rejected
        for bad_host in [
            "app.github.dev",
            ".app.github.dev",
            "evilapp.github.dev",
            "my-space.app.github.dev.evil.example",
            "my-space.app.github.dev@evil.example",
            "my-space.app.github.dev/path",
            "-bad.app.github.dev",
            "bad..app.github.dev",
            "evil.example",
        ] {
            assert!(
                local_guard_with_extra("GET", Some(bad_host), None, 7878, cs).is_err(),
                "expected reject for host {bad_host:?}"
            );
        }

        // 4. Cross-origin and cross-Codespace CSRF must be refused
        for bad_origin in [
            "https://evil.example",
            "https://other-space-7878.app.github.dev",
            "https://my-space-7878.app.github.dev.evil.example",
            "null",
            "",
        ] {
            assert!(
                local_guard_with_extra(
                    "POST",
                    Some("my-space-7878.app.github.dev"),
                    Some(bad_origin),
                    7878,
                    cs
                )
                .is_err(),
                "expected CSRF reject for origin {bad_origin:?}"
            );
        }

        // 5. Overly broad / invalid patterns (*, *.dev, a*b.example) are rejected
        for bad_pat in ["*", "*.", "*.dev", "foo*bar.example.com"] {
            assert!(
                local_guard_with_extra("GET", Some("sub.dev"), None, 7878, Some(bad_pat)).is_err(),
                "pattern {bad_pat:?} must never match"
            );
        }

        // 6. Comma-separated list with exact host + wildcard
        let multi = Some("preview.lab.internal:7878, *.app.github.dev");
        assert!(local_guard_with_extra(
            "GET",
            Some("preview.lab.internal:7878"),
            None,
            7878,
            multi
        )
        .is_ok());
        assert!(local_guard_with_extra(
            "GET",
            Some("preview.lab.internal:9999"),
            None,
            7878,
            multi
        )
        .is_err());
        assert!(local_guard_with_extra(
            "POST",
            Some("space-7878.app.github.dev"),
            Some("https://space-7878.app.github.dev"),
            7878,
            multi
        )
        .is_ok());

        // 7. Codespaces / port-forward proxy rewriting Host to localhost while preserving Origin
        assert!(local_guard_with_extra(
            "POST",
            Some("localhost:7878"),
            Some("https://my-space-7878.app.github.dev"),
            7878,
            cs
        )
        .is_ok());
        assert!(local_guard_with_extra(
            "POST",
            Some("127.0.0.1:7878"),
            Some("https://my-space-7878.app.github.dev"),
            7878,
            cs
        )
        .is_ok());
        // Must still reject Codespaces Origin when DF_ALLOWED_HOSTS is unset
        assert!(local_guard_with_extra(
            "POST",
            Some("localhost:7878"),
            Some("https://my-space-7878.app.github.dev"),
            7878,
            None
        )
        .is_err());
        // Must still reject foreign Origin even when DF_ALLOWED_HOSTS is set
        assert!(local_guard_with_extra(
            "POST",
            Some("localhost:7878"),
            Some("https://evil.example"),
            7878,
            cs
        )
        .is_err());
    }

    #[test]
    fn ui_subpath_hostile_inputs() {
        for p in [
            "/..",
            "/a/../b",
            "/..%2f",
            "//etc/passwd",
            "/a\\b",
            "/%2e%2e/x",
        ] {
            let r = sanitize_ui_subpath(p);
            // percent-escapes are never decoded, so they stay literal file names (not found).
            if let Some(s) = r {
                assert!(!s.contains("..") || s.contains('%'), "{p}");
                assert!(!s.starts_with('/'), "{p}");
            }
        }
        assert!(sanitize_ui_subpath("/a/../b").is_none());
        // leading slashes are stripped; the result is always joined under `ui/`.
        assert_eq!(
            sanitize_ui_subpath("//etc/passwd").as_deref(),
            Some("etc/passwd")
        );
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        for p in ["/../Cargo.toml", "/..\\Cargo.toml", "/%2e%2e/Cargo.toml"] {
            assert_ne!(static_ui_response(&root, p).code, 200, "{p}");
        }
    }

    #[test]
    fn legacy_server_applies_local_guard_to_posts() {
        let post = |host: &str, origin: &str| {
            format!("POST /api/shutdown HTTP/1.1\r\nHost: {host}\r\n{origin}Content-Length: 2\r\n\r\n{{}}")
        };
        assert!(legacy_status(&post("evil.example", "")).contains("403"));
        let foreign = post("127.0.0.1:{port}", "Origin: http://evil.example\r\n");
        assert!(legacy_status(&foreign).contains("403"));
        let get = |host: &str| format!("GET /api/state HTTP/1.1\r\nHost: {host}\r\n\r\n");
        assert!(legacy_status(&get("evil.example")).contains("403"));
        assert!(legacy_status(&get("127.0.0.1:{port}")).contains("200"));
    }

    #[test]
    fn rejects_path_traversal_and_maps_mime_types() {
        assert_eq!(sanitize_ui_subpath("/").as_deref(), Some("index.html"));
        assert_eq!(sanitize_ui_subpath("/app.js").as_deref(), Some("app.js"));
        assert!(sanitize_ui_subpath("/../Cargo.toml").is_none());
        assert!(sanitize_ui_subpath("/a\\b").is_none());
        assert_eq!(
            content_type_for_path("app.js"),
            "application/javascript; charset=utf-8"
        );
        assert_eq!(
            content_type_for_path("styles.css"),
            "text/css; charset=utf-8"
        );
    }

    #[test]
    fn gallery_entries_all_work_or_are_blocked() {
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("..");
        let resp = workbench_route("GET", "/api/gallery", b"", &root).unwrap();
        assert_eq!(resp.code, 200, "{}", String::from_utf8_lossy(&resp.body));
        let v: serde_json::Value = serde_json::from_slice(&resp.body).unwrap();
        let entries = v["entries"].as_array().unwrap();
        let ids: Vec<&str> = entries.iter().map(|e| e["id"].as_str().unwrap()).collect();
        assert_eq!(
            ids,
            [
                "lyso_sipm_tia",
                "muon_telescope",
                "nai_cs137",
                "bgo_pmt_cs137"
            ]
        );
        let catalog = Catalog::load_from_dir(&root.join("library")).unwrap();
        for e in entries {
            let id = e["id"].as_str().unwrap();
            if e["status"] == "blocked" {
                assert_eq!(id, "nai_cs137");
                assert!(catalog.get("scint.nai_tl").is_err());
                continue;
            }
            match e["kind"].as_str().unwrap() {
                "dfproj" => {
                    let name = e["project"].as_str().unwrap();
                    let raw = fs::read_to_string(root.join("examples").join(name)).unwrap();
                    let p: ProjectFile = serde_json::from_str(&raw).unwrap();
                    p.validate().unwrap_or_else(|er| panic!("{id}: {er}"));
                }
                "coinc" => {
                    let mut args = e["args"].clone();
                    args["events"] = serde_json::json!(600);
                    let rep = handle_coinc(&root, &serde_json::to_vec(&args).unwrap())
                        .unwrap_or_else(|er| panic!("{id}: {er}"));
                    assert!(rep.true_coincidences > 0, "{id}: no coincidences");
                }
                k => panic!("{id}: kind {k}"),
            }
        }
    }

    #[test]
    fn gallery_rejects_bad_manifest() {
        let tmp = std::env::temp_dir().join(format!("df_gallery_bad_{}", std::process::id()));
        let real = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("..");
        fs::create_dir_all(tmp.join("examples")).unwrap();
        assert!(gallery::gallery_json(&tmp).is_err(), "missing manifest");
        fs::write(
            tmp.join("examples/gallery.json"),
            r#"{"schema":1,"entries":[{"id":"../x","title_tr":"a","title_en":"b","status":"ok","kind":"coinc","args":{"mode":"pet-511"}}]}"#,
        )
        .unwrap();
        assert!(gallery::gallery_json(&tmp).is_err());
        let _ = fs::remove_dir_all(&tmp);
        assert!(gallery::gallery_json(&real).is_ok());
    }

    #[test]
    fn handles_coinc_api_request() {
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("..");
        let body = serde_json::to_vec(&serde_json::json!({
            "mode": "pet-511",
            // 6000 events: the centroid error (~0.024 ns) stays well inside the 0.08 ns tolerance
            // now that accidentals follow R_acc/R_true (benchmark m4)
            "events": 6000,
            "source_offset_mm": 30.0,
            "discriminator": "cfd"
        }))
        .unwrap();
        let rep = handle_coinc(&root, &body).unwrap();
        assert!(rep.true_coincidences > 50);
        let fit = rep.tof_fit.expect("TOF fit expected");
        assert!((fit.mean_dt_ns - (-2.0 * 30.0 / 299.792_458)).abs() < 0.08);
    }

    #[test]
    fn uploads_and_reads_generic_external_file() {
        let root = std::env::temp_dir().join("df_studio_upload_test_m7b");
        let _ = fs::remove_dir_all(&root);
        let _ = fs::create_dir_all(&root);
        let body = serde_json::to_vec(&serde_json::json!({
            "filename": "sensor_notes.dat",
            "content_base64": "RGV0Rm9yZ2UgYnkgQnVyaGFuIEthcmFkdW1hbg=="
        }))
        .unwrap();
        let up = handle_upload_file(&root, &body).unwrap();
        assert_eq!(up.kind, "generic");
        assert_eq!(up.rel_path, "library/user_files/sensor_notes.dat");
        assert!(up.preview.unwrap().contains("Burhan Karaduman"));
        let rd_body = serde_json::to_vec(&serde_json::json!({ "rel_path": up.rel_path })).unwrap();
        let rd = handle_read_user_file(&root, &rd_body).unwrap();
        assert!(rd.is_text);
        assert!(rd.preview.contains("Burhan Karaduman"));
        let _ = fs::remove_dir_all(&root);
    }

    fn upload(root: &Path, name: &str, bytes: &[u8]) -> Result<UploadFileResponseDto, String> {
        let b64: String = {
            const T: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
            let mut o = String::new();
            for c in bytes.chunks(3) {
                let n = (c[0] as u32) << 16
                    | (*c.get(1).unwrap_or(&0) as u32) << 8
                    | *c.get(2).unwrap_or(&0) as u32;
                for i in 0..4 {
                    if i <= c.len() {
                        o.push(T[(n >> (18 - 6 * i) & 63) as usize] as char);
                    } else {
                        o.push('=');
                    }
                }
            }
            o
        };
        let body =
            serde_json::to_vec(&serde_json::json!({ "filename": name, "content_base64": b64 }))
                .unwrap();
        handle_upload_file(root, &body)
    }

    #[test]
    fn api_version_reports_build_and_changelog() {
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
        let text = fs::read_to_string(root.join("CHANGELOG.md")).ok();
        let v = df_core::version::version_json(text.as_deref(), 3);
        assert_eq!(v["version"], env!("CARGO_PKG_VERSION"));
        assert!(!v["build"].as_str().unwrap().is_empty());
        assert_eq!(v["changelog_available"], true);
        assert!(v["changelog"].as_array().unwrap().len() <= 3);
    }

    #[test]
    fn file_types_each_example_loads_or_is_refused_clearly() {
        let repo = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
        let tmp = std::env::temp_dir().join("df_studio_filetypes_v12");
        let _ = fs::remove_dir_all(&tmp);
        fs::create_dir_all(&tmp).unwrap();
        for t in filetypes::FILE_TYPES {
            let path = repo.join(t.example);
            let bytes = fs::read(&path).unwrap();
            let name = path.file_name().unwrap().to_str().unwrap();
            let text = String::from_utf8_lossy(&bytes).to_string();
            match t.id {
                "dfproj" => assert_eq!(upload(&tmp, name, &bytes).unwrap().kind, "project"),
                "csv-spectrum" | "mca" | "npes" => {
                    let us = df_calib::userdata::import_user_spectrum(&text, name)
                        .unwrap_or_else(|e| panic!("{}: {e}", t.id));
                    assert!(!us.spectrum.counts.is_empty(), "{}", t.id);
                }
                "xlsx" => {
                    let m = df_calib::import::import_file(&path).unwrap();
                    assert!(!m.is_empty());
                }
                "scope-csv" => {
                    let req: df_academic::HardwareBridgeRequest =
                        serde_json::from_value(serde_json::json!({ "csv_text": text })).unwrap();
                    analyze_hardware_csv(&req).unwrap();
                }
                "spice" => assert_eq!(upload(&tmp, name, &bytes).unwrap().kind, "spice"),
                "stl" => assert_eq!(upload(&tmp, name, &bytes).unwrap().kind, "cad"),
                "comsol-field" => assert_eq!(upload(&tmp, name, &bytes).unwrap().kind, "field"),
                _ => {
                    let e = upload(&tmp, name, &bytes).unwrap_err();
                    assert!(
                        e.contains("Desteklenmeyen") && e.contains(".dfproj.json"),
                        "{e}"
                    );
                    assert!(!tmp.join("library/user_files").join(name).exists());
                }
            }
        }
        // JSON that is neither a project nor NPES: clear error, nothing saved.
        let e = upload(&tmp, "random.json", b"{\"a\":1}").unwrap_err();
        assert!(e.contains("ne DetForge projesi ne de NPESv2"), "{e}");
        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn decodes_base64_cleanly() {
        assert_eq!(decode_base64("RGV0Rm9yZ2U=").unwrap(), b"DetForge");
        assert!(decode_base64("!!!").is_err());
    }

    #[test]
    fn loads_workspace_state_cad_mesh_and_field_sim() {
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("..");
        let st = handle_state(&root).unwrap();
        assert!(st.catalog.len() >= 5);
        assert!(st
            .sample_cad_files
            .iter()
            .any(|p| p.ends_with("hex_lyso_prism.stl")));
        assert!(st
            .sample_field_files
            .iter()
            .any(|p| p.ends_with("si_pin_300um_comsol.txt")));

        let cad_req = serde_json::to_vec(
            &serde_json::json!({ "path": "examples/cad/hex_lyso_prism.stl", "unit": "mm" }),
        )
        .unwrap();
        let cad = handle_cad_mesh(&root, &cad_req).unwrap();
        assert_eq!(cad.summary.triangle_count, 24);
        assert_eq!(cad.triangles.len(), 24);

        let fld_req = serde_json::to_vec(&serde_json::json!({
            "path": "examples/fields/si_pin_300um_comsol.txt",
            "edep_kev": 59.5,
            "depth_um": 150.0,
            "material": "si",
            "rf_ohm": 100000.0,
            "spice": "none"
        }))
        .unwrap();
        let fld = handle_field_sim(&root, &fld_req).unwrap();
        assert_eq!(fld.grid_dims, [5, 1, 61]);
        assert!(fld.ramo.ramo_relative_error_pct < 0.1);
        assert_eq!(fld.profile_z_um.len(), 61);
    }

    /// PERF.1: /api/state gecikme regresyonu - ısıtılmış çağrılar < 300 ms ve
    /// mtime değişimi TTL geçince state'e yansır.
    #[test]
    fn state_cache_warm_latency_under_300ms_and_mtime_invalidation() {
        let tmp = std::env::temp_dir().join(format!("df_state_cache_perf_{}", std::process::id()));
        let _ = fs::remove_dir_all(&tmp);
        fs::create_dir_all(tmp.join("library")).unwrap();
        fs::create_dir_all(tmp.join("examples")).unwrap();
        fs::write(
            tmp.join("examples").join("lyso_sipm_tia.dfproj.json"),
            concat!(
                "{\"schema_version\":\"detforge.studio.project/v1\",\"name\":\"minimal\",",
                "\"parameters\":{},\"geometry\":[],",
                "\"source\":{\"particle\":\"gamma\",\"energy_kev\":\"511.0\",\"events\":10},",
                "\"scintillator_component_id\":\"x\",\"sensor\":{\"component_id\":\"x\",\"bias_v\":\"100\"},",
                "\"electronics\":{\"circuit_component_id\":\"x\",\"feedback_r_ohm\":\"1e6\",\"bandwidth_mhz\":\"10\"},",
                "\"study\":{}}\n"
            ),
        )
        .unwrap();
        *STATE_CACHE.lock().unwrap() = None;

        // Soğuk çağrı: önbelleği kurar.
        let st0 = handle_state(&tmp).unwrap();
        assert!(st0.user_files.is_empty());

        // Gecikme regresyonu: her ısıtılmış çağrı < 300 ms olmalı.
        let mut worst = std::time::Duration::ZERO;
        for _ in 0..20 {
            let t = std::time::Instant::now();
            let st = handle_state(&tmp).unwrap();
            worst = worst.max(t.elapsed());
            assert_eq!(st.catalog.len(), st0.catalog.len());
        }
        assert!(
            worst < std::time::Duration::from_millis(300),
            "warm handle_state must stay under 300 ms, worst was {worst:?}"
        );

        // mtime geçersiz kılma: TTL dolunca yeni kullanıcı dosyası state'e yansır.
        fs::create_dir_all(tmp.join("library").join("user_files")).unwrap();
        fs::write(
            tmp.join("library").join("user_files").join("note.txt"),
            b"x",
        )
        .unwrap();
        std::thread::sleep(STATE_CACHE_TTL + std::time::Duration::from_millis(150));
        let st1 = handle_state(&tmp).unwrap();
        assert!(
            st1.user_files.iter().any(|f| f.name == "note.txt"),
            "new user file must appear after TTL + mtime change"
        );

        *STATE_CACHE.lock().unwrap() = None;
        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn exports_reproducible_dfbundle_zip_with_real_repo_calibration_and_citation() {
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("..");
        let body = serde_json::to_vec(&serde_json::json!({
            "project_name": "LYSO Benchmark",
            "project_json": "{\"schema_version\":\"detforge.studio.project/v1\",\"name\":\"LYSO\"}\n"
        }))
        .unwrap();
        let resp = workbench_route("POST", "/api/export-bundle", &body, &root)
            .expect("route must match /api/export-bundle");
        assert_eq!(resp.code, 200);
        assert_eq!(resp.content_type, "application/zip");
        assert_eq!(&resp.body[0..4], b"PK\x03\x04");
        let text = String::from_utf8_lossy(&resp.body);
        assert!(text.contains("calibration_report.json"));
        assert!(text.contains("cff-version: 1.2.0"));
        assert!(text.contains("SHA256SUMS.json"));
    }

    #[test]
    fn saves_project_and_adds_custom_catalog_component_safely() {
        let src_root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("..");
        let tmp_root = std::env::temp_dir().join("df_studio_save_and_catalog_test");
        let _ = fs::remove_dir_all(&tmp_root);
        fs::create_dir_all(tmp_root.join("examples")).unwrap();
        fs::create_dir_all(tmp_root.join("library")).unwrap();
        fs::copy(
            src_root.join("examples/lyso_sipm_tia.dfproj.json"),
            tmp_root.join("examples/lyso_sipm_tia.dfproj.json"),
        )
        .unwrap();

        // Reject path traversal on /api/save-project
        let proj_raw =
            fs::read_to_string(src_root.join("examples/lyso_sipm_tia.dfproj.json")).unwrap();
        let proj: ProjectFile = serde_json::from_str(&proj_raw).unwrap();
        let bad_save = serde_json::to_vec(&serde_json::json!({
            "filename": "../escape.dfproj.json",
            "project": proj,
        }))
        .unwrap();
        let bad_resp = workbench_route("POST", "/api/save-project", &bad_save, &tmp_root).unwrap();
        assert_eq!(bad_resp.code, 400);

        // Valid save + reload
        let mut custom_proj = proj.clone();
        custom_proj.name = "CsI Custom Bench".to_string();
        let good_save = serde_json::to_vec(&serde_json::json!({
            "filename": "csi_custom_bench",
            "project": custom_proj,
        }))
        .unwrap();
        let save_resp =
            workbench_route("POST", "/api/save-project", &good_save, &tmp_root).unwrap();
        assert_eq!(save_resp.code, 200);
        let save_json: serde_json::Value = serde_json::from_slice(&save_resp.body).unwrap();
        assert_eq!(
            save_json["rel_path"].as_str(),
            Some("library/user_projects/csi_custom_bench.dfproj.json")
        );
        assert!(save_json["sample_projects"]
            .as_array()
            .unwrap()
            .iter()
            .any(|v| v.as_str() == Some("library/user_projects/csi_custom_bench.dfproj.json")));

        let load_body = serde_json::to_vec(&serde_json::json!({
            "path": "library/user_projects/csi_custom_bench.dfproj.json"
        }))
        .unwrap();
        let loaded = handle_load_project(&tmp_root, &load_body).unwrap().0;
        assert_eq!(loaded.name, "CsI Custom Bench");

        // Add custom scintillator via /api/catalog/add + reject traversal ID
        let bad_comp = serde_json::to_vec(&serde_json::json!({
            "category": "scintillator",
            "id": "../bad",
            "vendor": "Saint-Gobain",
            "part_number": "CsI(Tl)",
            "parameters": { "light_yield_ph_per_mev": 54000.0 }
        }))
        .unwrap();
        assert_eq!(
            workbench_route("POST", "/api/catalog/add", &bad_comp, &tmp_root)
                .unwrap()
                .code,
            400
        );

        let add_comp = serde_json::to_vec(&serde_json::json!({
            "category": "scintillator",
            "vendor": "Saint-Gobain",
            "part_number": "CsI(Tl)",
            "description": "High light-yield CsI(Tl) crystal",
            "peak_wavelength_nm": 550.0,
            "parameters": {
                "density_g_cm3": 4.51,
                "refractive_index": 1.79,
                "light_yield_ph_per_mev": 54000.0,
                "decay_time_ns": 1000.0,
                "mu_511kev_per_cm": 0.44,
                "photofraction_511kev": 0.22,
                "intrinsic_resolution_sigma": 0.028
            }
        }))
        .unwrap();
        let comp_resp = workbench_route("POST", "/api/catalog/add", &add_comp, &tmp_root).unwrap();
        assert_eq!(comp_resp.code, 200);
        let comp_json: serde_json::Value = serde_json::from_slice(&comp_resp.body).unwrap();
        assert_eq!(
            comp_json["component_id"].as_str(),
            Some("scint.saint_gobain_csi_tl")
        );
        let cat = Catalog::load_from_dir(&tmp_root.join("library")).unwrap();
        let csi = cat.get("scint.saint_gobain_csi_tl").unwrap();
        assert!(csi.curves.contains_key("emission_spectrum"));

        let _ = fs::remove_dir_all(&tmp_root);
    }

    #[test]
    fn e2e_v1_shielding_and_diagnostics_via_handle_run() {
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("..");
        let raw_proj = fs::read_to_string(root.join("examples/lyso_sipm_tia.dfproj.json")).unwrap();
        let mut proj: serde_json::Value = serde_json::from_str(&raw_proj).unwrap();
        proj["source"]["events"] = serde_json::json!(4000);

        // 1. Baseline unshielded run
        let body_unshielded = serde_json::to_vec(&serde_json::json!({
            "project": proj,
            "lod": "0",
            "spice": "behavioral"
        }))
        .unwrap();
        let resp_un = serde_json::to_value(handle_run(&root, &body_unshielded).unwrap()).unwrap();
        let eff_un = resp_un["report"]["analysis"]["detected_fraction_pct"]
            .as_f64()
            .unwrap();
        assert!(
            eff_un > 20.0,
            "unshielded LYSO efficiency should exceed 20%, got {eff_un:.2}%"
        );
        assert!(resp_un["report"]["shielding"].is_null());
        let diag_un = &resp_un["report"]["diagnostics"];
        assert_eq!(diag_un["items"].as_array().unwrap().len(), 6);

        // 2. Shielded run with 4.0 mm Pb (~1 HVL at 511 keV -> ~49% narrow-beam transmission)
        let mut proj_sh = proj.clone();
        proj_sh["shielding_layers"] = serde_json::json!([
            { "material": "Pb", "thickness_mm": 4.0 }
        ]);
        let body_sh = serde_json::to_vec(&serde_json::json!({
            "project": proj_sh,
            "lod": "0",
            "spice": "behavioral"
        }))
        .unwrap();
        let resp_sh = serde_json::to_value(handle_run(&root, &body_sh).unwrap()).unwrap();
        let tx = resp_sh["report"]["shielding"]["total_transmission"]
            .as_f64()
            .unwrap();
        assert!(
            (0.45..0.55).contains(&tx),
            "4.0 mm Pb @ 511 keV transmission should be ~0.49, got {tx:.4}"
        );
        let eff_sh = resp_sh["report"]["analysis"]["detected_fraction_pct"]
            .as_f64()
            .unwrap();
        let ratio = eff_sh / eff_un;
        assert!(
            (0.40..0.60).contains(&ratio),
            "4.0 mm Pb should roughly halve detected efficiency (ratio={ratio:.3})"
        );

        // 3. Diagnostics flags critical TIA rail clipping (R_f = 5000 Ohm) & SiPM bias below V_br
        let mut proj_bad = proj.clone();
        proj_bad["parameters"]["R_f"]["expr"] = serde_json::json!("5000.0");
        let body_clip = serde_json::to_vec(&serde_json::json!({
            "project": proj_bad,
            "lod": "0",
            "spice": "behavioral"
        }))
        .unwrap();
        let resp_clip = serde_json::to_value(handle_run(&root, &body_clip).unwrap()).unwrap();
        assert_eq!(
            resp_clip["report"]["diagnostics"]["overall_status"],
            "critical"
        );
        let rail_item = resp_clip["report"]["diagnostics"]["items"]
            .as_array()
            .unwrap()
            .iter()
            .find(|i| i["code"] == "rail_clipping")
            .unwrap();
        assert_eq!(rail_item["severity"], "critical");

        let mut proj_low_v = proj;
        proj_low_v["parameters"]["V_bias"]["expr"] = serde_json::json!("20.0");
        let body_low_v = serde_json::to_vec(&serde_json::json!({
            "project": proj_low_v,
            "lod": "0",
            "spice": "behavioral"
        }))
        .unwrap();
        let resp_low_v = serde_json::to_value(handle_run(&root, &body_low_v).unwrap()).unwrap();
        let bias_item = resp_low_v["report"]["diagnostics"]["items"]
            .as_array()
            .unwrap()
            .iter()
            .find(|i| i["code"] == "bias_mismatch")
            .unwrap();
        assert_eq!(bias_item["severity"], "critical");
    }

    #[test]
    fn handles_multi_isotope_run_and_spectroscopy_analyze_endpoint() {
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("..");
        let raw_proj = fs::read_to_string(root.join("examples/lyso_sipm_tia.dfproj.json")).unwrap();
        let mut proj: serde_json::Value = serde_json::from_str(&raw_proj).unwrap();
        proj["study"]["mca_bins"] = serde_json::json!(96);
        proj["source"]["events"] = serde_json::json!(6000);
        proj["source"]["isotope_mix"] = serde_json::json!([
            { "isotope": "Cs-137", "weight": 1.0 },
            { "isotope": "Co-60", "weight": 1.0 }
        ]);
        let run_body = serde_json::to_vec(&serde_json::json!({
            "project": proj,
            "lod": "0",
            "spice": "behavioral"
        }))
        .unwrap();
        let run_resp = serde_json::to_value(handle_run(&root, &run_body).unwrap()).unwrap();
        let markers = run_resp["report"]["analysis"]["spectral_markers"]
            .as_array()
            .unwrap();
        assert!(markers.len() >= 3);

        let x_mv = run_resp["report"]["analysis"]["mca"]["bin_centers_mv"].clone();
        let counts = run_resp["report"]["analysis"]["mca"]["counts"].clone();
        let n_bins = x_mv.as_array().unwrap().len();
        let bg_counts = vec![4.0_f64; n_bins];
        let spec_req = serde_json::to_vec(&serde_json::json!({
            "x_mv": x_mv,
            "counts": counts,
            "bg_counts": bg_counts,
            "bg_alpha": 0.5,
            "calibration_order": "quadratic",
            "calibration_peaks": [
                { "x_mv": 100.0, "energy_kev": 200.0 },
                { "x_mv": 330.0, "energy_kev": 661.66 },
                { "x_mv": 665.0, "energy_kev": 1332.49 }
            ],
            "roi": {
                "roi_low": 600.0,
                "roi_high": 720.0,
                "roi_in_kev": true,
                "sideband_bins": 2,
                "efficiency": 0.12,
                "live_time_s": 300.0,
                "branching_ratio": 0.851
            }
        }))
        .unwrap();
        let api_resp = workbench_route("POST", "/api/spectroscopy-analyze", &spec_req, &root)
            .expect("route must match");
        assert_eq!(api_resp.code, 200);
        let spec_val: serde_json::Value = serde_json::from_slice(&api_resp.body).unwrap();
        assert!(spec_val["calibration"]["r_squared"].as_f64().unwrap() > 0.9999);
        assert!(spec_val["background"]["total_net_sigma"].as_f64().unwrap() > 0.0);
        assert!(spec_val["roi_mda"]["critical_limit_lc"].as_f64().unwrap() > 0.0);
        assert!(spec_val["roi_mda"]["detection_limit_ld"].as_f64().unwrap() > 0.0);
        assert!(spec_val["roi_mda"]["mda_bq"].as_f64().unwrap() > 0.0);
    }

    #[test]
    fn e2e_v1_1_deadtime_and_multi_isotope_via_handle_run() {
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("..");
        let raw_proj = fs::read_to_string(root.join("examples/lyso_sipm_tia.dfproj.json")).unwrap();
        let mut proj: serde_json::Value = serde_json::from_str(&raw_proj).unwrap();
        proj["source"]["events"] = serde_json::json!(4000);
        proj["source"]["isotope"] = serde_json::Value::Null;
        proj["source"]["isotope_mix"] = serde_json::json!([
            { "isotope": "Cs-137", "weight": 0.5 },
            { "isotope": "Co-60", "weight": 0.5 }
        ]);
        proj["source"]["activity_bq"] = serde_json::json!(5_000_000.0);
        proj["source"]["distance_mm"] = serde_json::json!(20.0);
        proj["source"]["dead_time_model"] = serde_json::json!("paralyzable");

        let body = serde_json::to_vec(&serde_json::json!({
            "project": proj,
            "lod": "0",
            "spice": "behavioral"
        }))
        .unwrap();
        let resp = serde_json::to_value(handle_run(&root, &body).unwrap()).unwrap();
        let an = &resp["report"]["analysis"];
        assert!(an["detected_fraction_pct"].as_f64().unwrap() > 5.0);
        assert!(
            !an["dead_time"].is_null(),
            "High-rate paralyzable run must populate analysis.dead_time"
        );
    }

    #[test]
    fn cad_feature_tree_api_lists_builds_overrides_suppresses_and_previews() {
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");

        // 1. Static WebGL/feature-tree module is served cleanly.
        let js_resp = workbench_route("GET", "/cad3d.js", b"", &root).unwrap();
        assert_eq!(js_resp.code, 200);
        assert_eq!(
            js_resp.content_type,
            "application/javascript; charset=utf-8"
        );

        // 2. List available feature-tree examples.
        let list_resp = workbench_route("GET", "/api/cad-feature-trees", b"", &root).unwrap();
        assert_eq!(list_resp.code, 200);
        let list_json: serde_json::Value = serde_json::from_slice(&list_resp.body).unwrap();
        let trees = list_json["trees"].as_array().unwrap();
        assert!(
            trees.iter().any(|t| {
                t.as_str() == Some("examples/cad/scintillator_array_housing.dfcad_tree.json")
            }),
            "expected scintillator_array_housing.dfcad_tree.json in {trees:?}"
        );

        // 3. Build default parametric scintillator array housing.
        let req_default = serde_json::to_vec(&serde_json::json!({
            "path": "examples/cad/scintillator_array_housing.dfcad_tree.json"
        }))
        .unwrap();
        let resp_default =
            workbench_route("POST", "/api/cad-feature-tree", &req_default, &root).unwrap();
        assert_eq!(
            resp_default.code,
            200,
            "{}",
            String::from_utf8_lossy(&resp_default.body)
        );
        let base: serde_json::Value = serde_json::from_slice(&resp_default.body).unwrap();
        assert_eq!(base["output_id"], "final_housing");
        assert_eq!(base["active_feature"], "final_housing");
        assert_eq!(base["validation"]["is_watertight"], true);
        assert_eq!(base["steps"].as_array().unwrap().len(), 12);
        let base_vol = base["validation"]["signed_volume_mm3"].as_f64().unwrap();
        assert!(base_vol > 1000.0, "base_vol={base_vol}");
        assert!(!base["vertices"].as_array().unwrap().is_empty());
        assert!(!base["triangles"].as_array().unwrap().is_empty());

        // 4. Parametric override (`cols: 3`) expands housing_x and changes volume deterministically.
        let req_override = serde_json::to_vec(&serde_json::json!({
            "path": "examples/cad/scintillator_array_housing.dfcad_tree.json",
            "overrides": { "cols": 3.0 }
        }))
        .unwrap();
        let resp_ov =
            workbench_route("POST", "/api/cad-feature-tree", &req_override, &root).unwrap();
        assert_eq!(resp_ov.code, 200);
        let ov: serde_json::Value = serde_json::from_slice(&resp_ov.body).unwrap();
        assert_eq!(ov["validation"]["is_watertight"], true);
        assert!((ov["resolved_parameters"]["housing_x"].as_f64().unwrap() - 20.0).abs() < 1e-9);
        assert!(ov["validation"]["signed_volume_mm3"].as_f64().unwrap() > base_vol);

        // 5. Suppressing top chamfer restores removed chamfer volume cleanly.
        let req_sup = serde_json::to_vec(&serde_json::json!({
            "path": "examples/cad/scintillator_array_housing.dfcad_tree.json",
            "suppressed": ["housing_chamfered"]
        }))
        .unwrap();
        let resp_sup = workbench_route("POST", "/api/cad-feature-tree", &req_sup, &root).unwrap();
        assert_eq!(resp_sup.code, 200);
        let sup: serde_json::Value = serde_json::from_slice(&resp_sup.body).unwrap();
        assert_eq!(sup["validation"]["is_watertight"], true);
        assert!(sup["validation"]["signed_volume_mm3"].as_f64().unwrap() > base_vol);
        let chamfer_step = sup["steps"]
            .as_array()
            .unwrap()
            .iter()
            .find(|s| s["id"] == "housing_chamfered")
            .unwrap();
        assert_eq!(chamfer_step["suppressed"], true);

        // 6. Intermediate preview (`housing_outer`) returns exact extruded box (12 tris, chi=2).
        let req_prev = serde_json::to_vec(&serde_json::json!({
            "path": "examples/cad/scintillator_array_housing.dfcad_tree.json",
            "preview_feature": "housing_outer"
        }))
        .unwrap();
        let resp_prev = workbench_route("POST", "/api/cad-feature-tree", &req_prev, &root).unwrap();
        assert_eq!(resp_prev.code, 200);
        let prev: serde_json::Value = serde_json::from_slice(&resp_prev.body).unwrap();
        assert_eq!(prev["active_feature"], "housing_outer");
        assert_eq!(prev["validation"]["is_watertight"], true);
        assert_eq!(prev["validation"]["triangle_count"], 12);
        assert_eq!(prev["validation"]["euler_characteristic"], 2);
        // housing_x = 15, housing_y = 15, housing_h = 16 -> V = 3600 mm^3
        assert!((prev["validation"]["signed_volume_mm3"].as_f64().unwrap() - 3600.0).abs() < 1e-6);

        // 7. Hostile / invalid inputs return HTTP 400 without panicking.
        for bad in [
            serde_json::json!({ "path": "../Cargo.toml" }),
            serde_json::json!({ "path": "examples/lyso_sipm_tia.dfproj.json" }),
            serde_json::json!({
                "path": "examples/cad/scintillator_array_housing.dfcad_tree.json",
                "preview_feature": "does_not_exist"
            }),
            serde_json::json!({
                "path": "examples/cad/scintillator_array_housing.dfcad_tree.json",
                "suppressed": ["does_not_exist"]
            }),
            serde_json::json!({}),
        ] {
            let body = serde_json::to_vec(&bad).unwrap();
            let r = workbench_route("POST", "/api/cad-feature-tree", &body, &root).unwrap();
            assert_eq!(r.code, 400, "must reject {bad}");
        }
        let bad_json =
            workbench_route("POST", "/api/cad-feature-tree", b"{not json", &root).unwrap();
        assert_eq!(bad_json.code, 400);
    }

    #[test]
    fn analytic_planar_fields_ramo_and_gallery_clean() {
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("..");
        for (path, mat, depth_um) in [
            ("examples/fields/czt_planar_5mm_analytic.txt", "czt", 2500.0),
            (
                "examples/fields/cdte_planar_1mm_analytic.txt",
                "cdte",
                500.0,
            ),
            (
                "examples/fields/hpge_planar_10mm_analytic.txt",
                "hpge",
                5000.0,
            ),
        ] {
            let body = serde_json::to_vec(&serde_json::json!({
                "path": path,
                "edep_kev": 59.5,
                "depth_um": depth_um,
                "material": mat,
                "rf_ohm": 100000.0,
                "spice": "none"
            }))
            .unwrap();
            let rep = handle_field_sim(&root, &body).unwrap();
            assert!(
                rep.ramo.ramo_relative_error_pct < 0.5,
                "{mat} Ramo error too high: {:.3}%",
                rep.ramo.ramo_relative_error_pct
            );
        }

        let gallery_raw = fs::read_to_string(root.join("examples/gallery.json")).unwrap();
        assert!(
            !gallery_raw.contains("K17"),
            "stale internal plan code in gallery.json"
        );
    }
}
