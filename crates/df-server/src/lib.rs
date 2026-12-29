use df_academic::{
    analyze_hardware_csv, analyze_spectroscopy, build_reproducible_bundle, generate_coinc_vcd,
    generate_latex_report, ingest_live_daq_stream, BundleExportRequest, CoincVcdRequest,
    HardwareBridgeReport, HardwareBridgeRequest, LatexExportResponse, LatexReportRequest,
    LiveDaqIngestRequest, LiveDaqReport, SpectroscopyAnalyzeReport, SpectroscopyAnalyzeRequest,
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

pub mod assembly_api;
pub mod bounds;
pub mod bridge_api;
pub mod chain_api;
pub mod daq_api;
pub mod diagnostics;
pub mod filetypes;
pub mod gallery;
pub mod imaging_api;
pub mod neutron_api;
pub mod opt_api;
pub mod optics_api;
pub mod parts_api;
pub mod pcb_api;
pub mod pcb_doc_api;
pub mod pcb_io_api;
pub mod pcb_sim_api;
pub mod perf_bench;
pub mod radiation_api;
pub mod session;
pub mod spectro_api;
pub mod uq_budget_api;
pub mod validation_status;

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

/// Metadata-fingerprint validated component catalog cache (`library/`).
/// Always checks directory metadata stats (no blind TTL skip) so any file change on disk
/// triggers a reload while repeated validates/plans/runs avoid re-reading and re-hashing
/// every component manifest and CSV table.
struct CatalogCache {
    fingerprint: u64,
    catalog: Arc<Catalog>,
}

const MAX_CATALOG_CACHE_ROOTS: usize = 8;

static CATALOG_CACHE: std::sync::Mutex<BTreeMap<PathBuf, CatalogCache>> =
    std::sync::Mutex::new(BTreeMap::new());

/// Clears cached catalog and state entries for `root` (called after library mutations).
pub fn invalidate_catalog_cache_for(root: &Path) {
    CATALOG_CACHE
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .remove(root);
    let mut state = STATE_CACHE
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if state.as_ref().is_some_and(|s| s.root == root) {
        *state = None;
    }
}

/// Loads `root/library` as a shared `Arc<Catalog>`, reusing the parsed catalog when the
/// metadata fingerprint (paths, mtimes, byte lengths) of `root/library` is unchanged.
pub fn load_catalog_cached(root: &Path) -> Result<Arc<Catalog>, String> {
    let lib_dir = root.join("library");
    let mut fp = fnv1a64(lib_dir.to_string_lossy().as_bytes());
    fingerprint_tree(&mut fp, &lib_dir);
    {
        let cache = CATALOG_CACHE
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(entry) = cache.get(root) {
            if entry.fingerprint == fp {
                return Ok(Arc::clone(&entry.catalog));
            }
        }
    }
    let catalog = Arc::new(Catalog::load_from_dir(&lib_dir)?);
    let mut fp_after = fnv1a64(lib_dir.to_string_lossy().as_bytes());
    fingerprint_tree(&mut fp_after, &lib_dir);
    let mut cache = CATALOG_CACHE
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if cache.len() >= MAX_CATALOG_CACHE_ROOTS && !cache.contains_key(root) {
        if let Some(first_key) = cache.keys().next().cloned() {
            cache.remove(&first_key);
        }
    }
    cache.insert(
        root.to_path_buf(),
        CatalogCache {
            fingerprint: fp_after,
            catalog: Arc::clone(&catalog),
        },
    );
    Ok(catalog)
}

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

pub(crate) fn resolve_safe_workspace_path(root: &Path, rel: &str) -> Result<PathBuf, String> {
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
                invalidate_catalog_cache_for(root);
                let catalog = load_catalog_cached(root)?;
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

    if kind == "generic" && low.ends_with(".chn") {
        let stem = Path::new(&fname)
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("spectrum");
        let spec = df_calib::import::parse_ortec_chn(&bytes, stem)?;
        let dest_dir = root.join("library").join("user_files");
        fs::create_dir_all(&dest_dir).map_err(|e| e.to_string())?;
        fs::write(dest_dir.join(&fname), &bytes).map_err(|e| e.to_string())?;
        kind = "spectrum".to_string();
        rel_path = format!("library/user_files/{fname}");
        message = format!(
            "Imported ORTEC .chn spectrum '{fname}' ({} channels, {:.0} counts, axis: {}).",
            spec.counts.len(),
            spec.total(),
            spec.x_unit
        );
    }

    if kind == "generic"
        && (low.ends_with(".n42")
            || (low.ends_with(".xml")
                && std::str::from_utf8(&bytes).is_ok_and(|t| t.contains("ChannelData"))))
    {
        let txt = std::str::from_utf8(&bytes)
            .map_err(|e| format!("N42 file '{fname}' is not valid UTF-8: {e}"))?;
        let stem = Path::new(&fname)
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("spectrum");
        let ds = df_calib::import::parse_n42_spectrum(txt, stem)?;
        let (n_ch, total, x_unit) = match &ds.measurement {
            df_calib::measurement::Measurement::Spectrum(s) => {
                (s.counts.len(), s.total(), s.x_unit.clone())
            }
            _ => (0, 0.0, "channel".to_string()),
        };
        let dest_dir = root.join("library").join("user_files");
        fs::create_dir_all(&dest_dir).map_err(|e| e.to_string())?;
        fs::write(dest_dir.join(&fname), &bytes).map_err(|e| e.to_string())?;
        kind = "spectrum".to_string();
        rel_path = format!("library/user_files/{fname}");
        message = format!(
            "Imported ANSI N42.42 spectrum '{fname}' ({n_ch} channels, {total:.0} counts, axis: {x_unit})."
        );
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

    // Katalog yüklemesi - library/ klasöründeki tüm component.json dosyalarını parmak izi
    // değişmediyse önbellekten paylaşır
    let catalog = load_catalog_cached(root)?;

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

    invalidate_catalog_cache_for(root);
    let catalog = load_catalog_cached(root)?;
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

fn handle_fem_export_field(root: &Path, body: &[u8]) -> Result<serde_json::Value, String> {
    #[derive(Deserialize)]
    struct FemExportReq {
        project: ProjectFile,
        #[serde(default)]
        filename: Option<String>,
        #[serde(default)]
        nx: Option<usize>,
        #[serde(default)]
        nz: Option<usize>,
    }
    let req: FemExportReq =
        serde_json::from_slice(body).map_err(|e| format!("Invalid fem-export-field JSON: {e}"))?;
    bounds::check_project_composite(&req.project, root)?;
    let exp = df_orchestrator::physics::export_electrostatics_comsol_text(
        &req.project,
        root,
        req.nx.unwrap_or(21),
        req.nz.unwrap_or(41),
    )?;

    let raw_slug = req
        .filename
        .as_deref()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or(&req.project.name);
    let mut slug: String = raw_slug
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() {
                c.to_ascii_lowercase()
            } else {
                '_'
            }
        })
        .collect();
    while slug.contains("__") {
        slug = slug.replace("__", "_");
    }
    let slug = slug.trim_matches('_');
    let slug = if slug.is_empty() {
        format!("{}_fem_field", exp.material)
    } else if slug.len() > 44 {
        slug[..44].trim_end_matches('_').to_string()
    } else {
        slug.to_string()
    };
    let fname = if slug.contains(&exp.material) {
        format!("{slug}_fem.txt")
    } else {
        format!("{}_{slug}_fem.txt", exp.material)
    };
    let dest_dir = root.join("library").join("user_fields");
    fs::create_dir_all(&dest_dir).map_err(|e| format!("Cannot create user_fields dir: {e}"))?;
    fs::write(dest_dir.join(&fname), &exp.text)
        .map_err(|e| format!("Cannot save exported FEM field: {e}"))?;
    let rel_path = format!("library/user_fields/{fname}");

    Ok(serde_json::json!({
        "rel_path": rel_path,
        "material": exp.material,
        "phi_w_mid": exp.phi_w_mid,
        "max_field_kv_cm": exp.max_field_kv_cm,
        "nx": exp.nx,
        "nz": exp.nz,
        "bytes": exp.text.len(),
    }))
}

fn handle_fem_compare_czt(_root: &Path, body: &[u8]) -> Result<serde_json::Value, String> {
    #[derive(Deserialize, Default)]
    #[serde(default)]
    struct CztCompareReq {
        energy_kev: Option<f64>,
        width_mm: Option<f64>,
        thickness_mm: Option<f64>,
        pixel_mm: Option<f64>,
        pixel_pitch_mm: Option<f64>,
        bias_v: Option<f64>,
        irradiation: Option<String>,
        events: Option<usize>,
        cells: Option<usize>,
        tau_e_us: Option<f64>,
        tau_h_us: Option<f64>,
        enc_electrons: Option<f64>,
        single_pixel_only: Option<bool>,
        doi_correction: Option<bool>,
    }

    let req: CztCompareReq = if body.is_empty() {
        CztCompareReq::default()
    } else {
        serde_json::from_slice(body).map_err(|e| format!("Invalid fem-compare-czt JSON: {e}"))?
    };

    let energy_kev = req.energy_kev.unwrap_or(661.657);
    let width_mm = req.width_mm.unwrap_or(10.0);
    let thickness_mm = req.thickness_mm.unwrap_or(5.0);
    let pixel_mm = req.pixel_mm.unwrap_or(2.0);
    let bias_v = req.bias_v.unwrap_or(-500.0);
    let irradiation =
        df_multiphysics::IrradiationSide::parse(req.irradiation.as_deref().unwrap_or("cathode"))?;
    let events = req.events.unwrap_or(6000).clamp(500, 30_000);
    let cells = req.cells.unwrap_or(12).clamp(8, 24);
    let enc_electrons = req.enc_electrons.unwrap_or(120.0);
    if !(enc_electrons.is_finite() && (0.0..=10_000.0).contains(&enc_electrons)) {
        return Err("enc_electrons must be finite and in [0, 10000]".to_string());
    }

    let base_req = df_multiphysics::Czt3dRequest {
        material: "czt".to_string(),
        energy_kev,
        width_mm,
        thickness_mm,
        pixel_mm,
        pixel_pitch_mm: req.pixel_pitch_mm,
        pixelated: false,
        bias_v,
        irradiation,
        events,
        cells,
        tau_e_us: req.tau_e_us,
        tau_h_us: req.tau_h_us,
        mu_e_cm2_vs: None,
        mu_h_cm2_vs: None,
        enc_electrons,
        temperature_k: 298.15,
        bins: 120,
        trigger_threshold_kev: 15.0,
        single_pixel_only: req.single_pixel_only.unwrap_or(false),
        doi_correction: req.doi_correction.unwrap_or(false),
        doi_cathode_cut: 0.15,
        seed: 2026_1222,
        ..Default::default()
    };

    let req_planar = df_multiphysics::Czt3dRequest {
        pixelated: false,
        ..base_req.clone()
    };
    let req_pixel = df_multiphysics::Czt3dRequest {
        pixelated: true,
        ..base_req
    };
    // Planar and pixelated solves are independent deterministic runs with identical RNG seeds;
    // executing them concurrently via `std::thread::scope` keeps all outputs bit-identical.
    let (rep_planar, rep_pixel) = std::thread::scope(|s| {
        let h_planar = s.spawn(|| df_multiphysics::run_czt_3d_simulation(&req_planar));
        let rep_pixel = df_multiphysics::run_czt_3d_simulation(&req_pixel);
        let rep_planar = h_planar
            .join()
            .unwrap_or_else(|_| Err("planar CZT FEM worker panicked".to_string()));
        (rep_planar, rep_pixel)
    });
    let rep_planar = rep_planar?;
    let rep_pixel = rep_pixel?;

    let pack = |rep: &df_multiphysics::Czt3dReport| {
        serde_json::json!({
            "phi_w_mid": rep.phi_w_mid,
            "max_field_kv_cm": rep.max_field_kv_cm,
            "mean_cce_pct": rep.mean_cce_pct,
            "mean_cce_err_pct": rep.mean_cce_err_pct,
            "peak_energy_kev": rep.peak_energy_kev,
            "peak_energy_err_kev": rep.peak_energy_err_kev,
            "fwhm_kev": rep.fwhm_kev,
            "fwhm_err_kev": rep.fwhm_err_kev,
            "resolution_pct": rep.resolution_pct,
            "resolution_err_pct": rep.resolution_err_pct,
            "tail_fraction_pct": rep.tail_fraction_pct,
            "tail_fraction_err_pct": rep.tail_fraction_err_pct,
            "full_energy_tail_fraction_pct": rep.full_energy_tail_fraction_pct,
            "compton_fraction_pct": rep.compton_fraction_pct,
            "charge_shared_fraction_pct": rep.charge_shared_fraction_pct,
            "doi_corrected_fwhm_kev": rep.doi_corrected_fwhm_kev,
            "doi_corrected_resolution_pct": rep.doi_corrected_resolution_pct,
            "lambda_e_over_l": rep.lambda_e_over_l,
            "lambda_h_over_l": rep.lambda_h_over_l,
            "cce_z_um": rep.cce_z_um,
            "cce_total": rep.cce_total,
            "cce_electron": rep.cce_electron,
            "cce_hole": rep.cce_hole,
            "ramo_phi_w": rep.ramo_phi_w,
            "mca_energy_kev": rep.mca_energy_kev,
            "mca_counts": rep.mca_counts,
            "fwhm_definition": rep.fwhm_definition,
            "tail_definition": rep.tail_definition,
        })
    };

    Ok(serde_json::json!({
        "config": {
            "energy_kev": energy_kev,
            "width_mm": width_mm,
            "thickness_mm": thickness_mm,
            "pixel_mm": pixel_mm,
            "pixel_pitch_mm": rep_pixel.pixel_pitch_mm,
            "w_over_l": pixel_mm / thickness_mm,
            "bias_v": bias_v,
            "irradiation": irradiation.as_str(),
            "events": events,
            "cells": cells,
            "model": "3D FEM + NIST XCOM + Klein-Nishina + Thermal Diffusion & Charge Sharing (simulation)",
        },
        "planar": pack(&rep_planar),
        "pixelated": pack(&rep_pixel),
        "improvement": {
            "delta_cce_pct": rep_pixel.mean_cce_pct - rep_planar.mean_cce_pct,
            "delta_tail_pct": rep_pixel.tail_fraction_pct - rep_planar.tail_fraction_pct,
            "delta_fwhm_kev": rep_pixel.fwhm_kev - rep_planar.fwhm_kev,
            "phi_w_mid_ratio": rep_pixel.phi_w_mid / rep_planar.phi_w_mid.max(1e-6),
        }
    }))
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
    let rf_ohm = check_range("rf_ohm", req.rf_ohm, 1.0, 1e9, "Ohm")?;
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
            let catalog = load_catalog_cached(root)?;
            let circuit = catalog.get("circuit.tia_fast_ideal")?;
            let pwl = ramo_to_pwl_pulse(&ramo);
            let sim_params = SpiceSimParams {
                feedback_r_ohm: rf_ohm,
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

#[derive(Debug, Deserialize)]
struct UnifiedExpCompareRequest {
    sim_x: Vec<f64>,
    sim_counts: Vec<f64>,
    #[serde(default)]
    exp_text: Option<String>,
    #[serde(default)]
    exp_base64: Option<String>,
    #[serde(default)]
    file_name: Option<String>,
    #[serde(default)]
    kind: Option<String>,
    #[serde(default)]
    label: Option<String>,
    #[serde(default)]
    normalization: Option<df_calib::compare::NormalizationMode>,
    #[serde(default)]
    uncertainty_mode: Option<df_calib::compare::UncertaintyMode>,
    #[serde(default)]
    user_uncertainty: Option<Vec<f64>>,
    #[serde(default)]
    align_photopeak: Option<bool>,
    #[serde(default)]
    extra_free_params: Option<usize>,
    #[serde(default)]
    sim_live_time_s: Option<f64>,
    #[serde(default, alias = "split", alias = "data_split")]
    dataset_role: Option<df_calib::split::DatasetSplit>,
    #[serde(default)]
    study_id: Option<String>,
    #[serde(default)]
    calibration_sha256s: Option<Vec<String>>,
}

#[derive(Debug, Serialize)]
struct UnifiedExpCompareResponse {
    // Legacy ExpCompareReport fields preserved for UI compatibility:
    label: String,
    parsed_points: usize,
    scale_factor: f64,
    chi2: f64,
    dof: usize,
    chi2_per_dof: f64,
    ks_statistic: f64,
    pearson_r: f64,
    nrmse_pct: f64,
    aligned_exp_counts: Vec<f64>,
    scaled_sim_counts: Vec<f64>,
    pull_residuals: Vec<f64>,
    summary: String,
    // Unified MW.1 comparison fields:
    format: String,
    x_unit: String,
    x: Vec<f64>,
    axis_scale: f64,
    normalization: df_calib::compare::NormalizationMode,
    normalization_description: String,
    uncertainty_model: df_calib::compare::UncertaintyModel,
    n_free_params: usize,
    used_bins: usize,
    chi2_stat: Option<f64>,
    chi2_ndf_stat: Option<f64>,
    residuals: Vec<f64>,
    sigma: Vec<f64>,
    measured_peak: Option<df_calib::compare::Peak>,
    simulated_peak: Option<df_calib::compare::Peak>,
    d_position: Option<f64>,
    d_position_pct: Option<f64>,
    d_fwhm: Option<f64>,
    d_resolution_pp: Option<f64>,
    // MW.2 calibration vs validation split separation fields:
    dataset_sha256: String,
    dataset_role: Option<df_calib::split::DatasetSplit>,
    dataset_role_label: Option<&'static str>,
    independent_validation: bool,
    validation_label: Option<&'static str>,
    leakage_detected: bool,
    warnings: Vec<String>,
    split_audit: Option<df_calib::split::SplitAudit>,
    // MW.4 comparison report export snapshot:
    comparison_report: df_calib::report::ComparisonReport,
}

fn handle_exp_compare(root: &Path, body: &[u8]) -> Result<UnifiedExpCompareResponse, String> {
    use df_calib::compare::{
        compare_measured, CompareOptions, NormalizationMode, SimulatedReference, UncertaintyMode,
    };
    use df_calib::import::import_measurement_bytes;
    use df_calib::measurement::Measurement;
    use df_calib::split::{
        normalize_sha256_list, normalize_study_id, record_and_audit_split, SplitCheckRequest,
    };

    let req: UnifiedExpCompareRequest =
        serde_json::from_slice(body).map_err(|e| format!("Invalid /api/exp-compare JSON: {e}"))?;
    let _ = normalize_study_id(req.study_id.as_deref())?;
    if let Some(ref list) = req.calibration_sha256s {
        let _ = normalize_sha256_list(list)?;
        if req.dataset_role.is_none() {
            return Err("calibration_sha256s requires dataset_role ('ayar' or 'sınama')".into());
        }
    }
    let (bytes, fname): (Vec<u8>, String) = match (&req.exp_base64, &req.exp_text) {
        (Some(b64), _) if !b64.trim().is_empty() => (
            decode_base64(b64)?,
            req.file_name
                .clone()
                .unwrap_or_else(|| "measurement.chn".to_string()),
        ),
        (_, Some(txt)) if !txt.trim().is_empty() => (
            txt.as_bytes().to_vec(),
            req.file_name
                .clone()
                .unwrap_or_else(|| "measurement.csv".to_string()),
        ),
        _ => {
            return Err("provide non-empty 'exp_text' or 'exp_base64' for /api/exp-compare".into());
        }
    };

    let mut meas = import_measurement_bytes(&bytes, &fname, req.kind.as_deref())?;
    // Backward compatibility: unnamed 1-column count-only CSV compared against a calibrated sim_x
    // grid whose domain does not overlap [0, m-1] spans the simulation x-axis range.
    if let Measurement::Spectrum(s) = &mut meas.measurement {
        if s.calibration.is_empty()
            && meas.x_centers.is_none()
            && meas.bin_edges.is_none()
            && s.x_unit == "channel"
            && req.sim_x.len() >= 2
            && s.counts.len() >= 2
            && req.sim_x.iter().all(|v| v.is_finite())
        {
            let m_lo = 0.0;
            let m_hi = (s.counts.len() - 1) as f64;
            let s_lo = req.sim_x[0];
            if let Some(&s_hi) = req.sim_x.last() {
                if s_hi > s_lo && (s_hi < m_lo || s_lo > m_hi) {
                    let dx = (s_hi - s_lo) / (s.counts.len() - 1) as f64;
                    s.calibration = vec![s_lo, dx];
                }
            }
        }
    }

    let opts = CompareOptions {
        align_photopeak: req.align_photopeak.unwrap_or(false),
        normalization: req.normalization.unwrap_or(NormalizationMode::Area),
        uncertainty_mode: req.uncertainty_mode.unwrap_or(UncertaintyMode::Auto),
        user_uncertainty: req.user_uncertainty,
        extra_free_params: req.extra_free_params.unwrap_or(0),
        sim_live_time_s: req.sim_live_time_s,
        ..Default::default()
    };

    let sim_ref = match &meas.measurement {
        Measurement::Waveform(_) => SimulatedReference::Waveform {
            t_ns: &req.sim_x,
            values: &req.sim_counts,
        },
        _ => SimulatedReference::BinnedSpectrum {
            x: &req.sim_x,
            counts: &req.sim_counts,
            bin_edges: None,
            live_time_s: req.sim_live_time_s,
        },
    };
    let cmp = compare_measured(&meas, sim_ref, &opts)?;

    let split_audit = match req.dataset_role {
        Some(role) => Some(record_and_audit_split(
            root,
            &SplitCheckRequest {
                sha256: &meas.sha256,
                role,
                file_name: &meas.file_name,
                study_id: req.study_id.as_deref(),
                endpoint: "/api/exp-compare",
                synthetic: meas.synthetic,
                calibration_sha256s: req.calibration_sha256s.as_deref(),
            },
        )?),
        None => None,
    };
    let (
        dataset_role,
        dataset_role_label,
        independent_validation,
        validation_label,
        leakage_detected,
        mut warnings,
    ) = match &split_audit {
        Some(a) => (
            Some(a.role),
            Some(a.role_label),
            a.independent_validation,
            a.validation_label,
            a.leakage_detected,
            a.warnings.clone(),
        ),
        None => (None, None, false, None, false, Vec::new()),
    };
    for w in &cmp.warnings {
        if !warnings.iter().any(|existing| existing == w) {
            warnings.push(w.clone());
        }
    }

    let n = cmp.measured.len().max(1);
    let mean_o = cmp.measured.iter().sum::<f64>() / (n as f64);
    let mean_e = cmp.simulated.iter().sum::<f64>() / (n as f64);
    let (mut cov, mut var_o, mut var_e, mut sq_err_sum) = (0.0, 0.0, 0.0, 0.0);
    for (&o, &e) in cmp.measured.iter().zip(&cmp.simulated) {
        let do_ = o - mean_o;
        let de_ = e - mean_e;
        cov += do_ * de_;
        var_o += do_ * do_;
        var_e += de_ * de_;
        sq_err_sum += (o - e) * (o - e);
    }
    let pearson_r = if var_o > 1e-12 && var_e > 1e-12 {
        (cov / (var_o * var_e).sqrt()).clamp(-1.0, 1.0)
    } else {
        0.0
    };
    let peak_o = cmp.measured.iter().map(|v| v.abs()).fold(1.0_f64, f64::max);
    let nrmse_pct = ((sq_err_sum / (n as f64)).sqrt() / peak_o) * 100.0;
    let label = req
        .label
        .unwrap_or_else(|| format!("Experimental Dataset ({})", meas.format));
    let chi2_per_dof = if cmp.chi2_ndf.is_finite() {
        cmp.chi2_ndf
    } else {
        0.0
    };
    let ks_statistic = if cmp.ks_d.is_finite() { cmp.ks_d } else { 0.0 };
    let mut summary = format!(
        "{label} [{}]: chi2/ndf = {:.3} (ndf={}, free_params={}), norm = {} ({:.4}x), r = {:.4}, NRMSE = {:.2}%.",
        meas.format,
        chi2_per_dof,
        cmp.ndf,
        cmp.n_free_params,
        cmp.normalization_description,
        cmp.norm,
        pearson_r,
        nrmse_pct
    );
    if let Some(vl) = validation_label {
        summary.push_str(&format!(" [{vl}]"));
    }
    if !warnings.is_empty() {
        summary.push(' ');
        summary.push_str(&warnings.join(" "));
    }

    let sim_ref_entry = serialize_simulated_reference_entry(&req.sim_x, &req.sim_counts)?;
    let comparison_report =
        df_calib::report::build_comparison_report(df_calib::report::ComparisonReportBuild {
            title: label.clone(),
            run_version: None,
            files: vec![
                df_calib::report::ReportFileEntry {
                    role: "measurement".to_string(),
                    name: meas.file_name.clone(),
                    format: meas.format.clone(),
                    sha256: meas.sha256.clone(),
                    size_bytes: Some(bytes.len() as u64),
                },
                sim_ref_entry,
            ],
            run_id: None,
            project_name: None,
            simulation_seed: None,
            study_id: req.study_id.clone(),
            setup: None,
            compare_options: &opts,
            extra_inputs: BTreeMap::new(),
            synthetic: meas.synthetic,
            gate: None,
            split_audit: split_audit.as_ref(),
            comparison: Some(&cmp),
            extra_warnings: Vec::new(),
            notes: None,
        });
    let _ = register_issued_report(root, &comparison_report)?;

    Ok(UnifiedExpCompareResponse {
        label,
        parsed_points: cmp.x.len(),
        scale_factor: cmp.norm,
        chi2: cmp.chi2,
        dof: cmp.ndf,
        chi2_per_dof,
        ks_statistic,
        pearson_r,
        nrmse_pct,
        aligned_exp_counts: cmp.measured,
        scaled_sim_counts: cmp.simulated,
        pull_residuals: cmp.pull,
        summary,
        format: meas.format,
        x_unit: cmp.x_unit,
        x: cmp.x,
        axis_scale: cmp.scale,
        normalization: cmp.normalization,
        normalization_description: cmp.normalization_description,
        uncertainty_model: cmp.uncertainty_model,
        n_free_params: cmp.n_free_params,
        used_bins: cmp.used_bins,
        chi2_stat: cmp.chi2_stat,
        chi2_ndf_stat: cmp.chi2_ndf_stat,
        residuals: cmp.residuals,
        sigma: cmp.sigma,
        measured_peak: cmp.measured_peak,
        simulated_peak: cmp.simulated_peak,
        d_position: cmp.d_position,
        d_position_pct: cmp.d_position_pct,
        d_fwhm: cmp.d_fwhm,
        d_resolution_pp: cmp.d_resolution_pp,
        dataset_sha256: meas.sha256,
        dataset_role,
        dataset_role_label,
        independent_validation,
        validation_label,
        leakage_detected,
        warnings,
        split_audit,
        comparison_report,
    })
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

fn handle_resolution_budget(
    _root: &Path,
    body: &[u8],
) -> Result<uq_budget_api::ResolutionBudgetApiResponse, String> {
    uq_budget_api::handle_resolution_budget_api(body)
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
    /// File content as text (CSV / NPES JSON / MCA / N42 XML).
    #[serde(default)]
    content: String,
    /// Optional base64-encoded binary content (e.g. ORTEC `.chn`).
    #[serde(default)]
    content_base64: Option<String>,
    #[serde(default)]
    setup: df_calib::userdata::UserSetup,
    /// Simulation run (`runs/<id>/events.csv`); empty = gate check only.
    #[serde(default)]
    run_id: String,
    #[serde(default)]
    normalization: Option<df_calib::compare::NormalizationMode>,
    #[serde(default)]
    uncertainty_mode: Option<df_calib::compare::UncertaintyMode>,
    #[serde(default)]
    user_uncertainty: Option<Vec<f64>>,
    #[serde(default)]
    align_photopeak: Option<bool>,
    #[serde(default)]
    extra_free_params: Option<usize>,
    #[serde(default)]
    sim_live_time_s: Option<f64>,
    #[serde(default, alias = "split", alias = "data_split")]
    dataset_role: Option<df_calib::split::DatasetSplit>,
    #[serde(default)]
    study_id: Option<String>,
    #[serde(default)]
    calibration_sha256s: Option<Vec<String>>,
}

struct RunProvenanceInfo {
    files: Vec<df_calib::report::ReportFileEntry>,
    run_version: Option<String>,
    project_name: Option<String>,
    simulation_seed: Option<u64>,
}

fn collect_run_provenance(root: &Path, run_id: &str, events_bytes: &[u8]) -> RunProvenanceInfo {
    let run_dir = root.join("runs").join(run_id);
    let mut files = vec![df_calib::report::ReportFileEntry {
        role: "simulation_events".to_string(),
        name: format!("runs/{run_id}/events.csv"),
        format: "csv".to_string(),
        sha256: sha256_bytes(events_bytes),
        size_bytes: Some(events_bytes.len() as u64),
    }];
    let mut run_version = None;
    let mut project_name = None;
    let mut simulation_seed = None;

    if let Ok(proj_bytes) = fs::read(run_dir.join("project.dfproj.json")) {
        files.push(df_calib::report::ReportFileEntry {
            role: "simulation_project".to_string(),
            name: format!("runs/{run_id}/project.dfproj.json"),
            format: "json".to_string(),
            sha256: sha256_bytes(&proj_bytes),
            size_bytes: Some(proj_bytes.len() as u64),
        });
        if let Ok(v) = serde_json::from_slice::<serde_json::Value>(&proj_bytes) {
            project_name = v
                .get("name")
                .and_then(|x| x.as_str())
                .filter(|s| !s.trim().is_empty())
                .map(str::to_string);
            simulation_seed = v.pointer("/source/seed").and_then(|x| x.as_u64());
        }
    }

    if let Some(v) = fs::read(run_dir.join("manifest.json"))
        .ok()
        .and_then(|b| serde_json::from_slice::<serde_json::Value>(&b).ok())
    {
        run_version = v
            .get("df_version")
            .and_then(|x| x.as_str())
            .filter(|s| !s.trim().is_empty())
            .map(str::to_string);
        if project_name.is_none() {
            project_name = v
                .get("project_name")
                .and_then(|x| x.as_str())
                .filter(|s| !s.trim().is_empty())
                .map(str::to_string);
        }
    }

    RunProvenanceInfo {
        files,
        run_version,
        project_name,
        simulation_seed,
    }
}

/// `POST /api/user-compare`: user measurement + setup form → gate → report. A closed gate
/// answers 200 with `gate.open=false` and the reasons; no files are written.
fn handle_user_compare(root: &Path, body: &[u8]) -> Result<df_calib::userdata::UserReport, String> {
    use df_calib::split::{
        audit_split_readonly, normalize_sha256_list, normalize_study_id, SplitCheckRequest,
    };
    use df_calib::userdata as ud;
    let req: UserCompareRequest =
        serde_json::from_slice(body).map_err(|e| format!("Invalid /api/user-compare JSON: {e}"))?;
    let _ = normalize_study_id(req.study_id.as_deref())?;
    if let Some(ref list) = req.calibration_sha256s {
        let _ = normalize_sha256_list(list)?;
        if req.dataset_role.is_none() {
            return Err("calibration_sha256s requires dataset_role ('ayar' or 'sınama')".into());
        }
    }
    let (us, meas_size_bytes) = match req.content_base64.as_deref().map(str::trim) {
        Some(b64) if !b64.is_empty() => {
            let bytes = decode_base64(b64)?;
            let sz = bytes.len() as u64;
            (ud::import_user_bytes(&bytes, &req.file_name)?, sz)
        }
        _ => {
            let sz = req.content.len() as u64;
            (ud::import_user_spectrum(&req.content, &req.file_name)?, sz)
        }
    };
    let mut opts = df_calib::compare::CompareOptions::default();
    if let Some(norm) = req.normalization {
        opts.normalization = norm;
    }
    if let Some(um) = req.uncertainty_mode {
        opts.uncertainty_mode = um;
    }
    if let Some(u) = req.user_uncertainty {
        opts.user_uncertainty = Some(u);
    }
    if let Some(a) = req.align_photopeak {
        opts.align_photopeak = a;
    }
    if let Some(k) = req.extra_free_params {
        opts.extra_free_params = k;
    }
    if let Some(lt) = req.sim_live_time_s {
        opts.sim_live_time_s = Some(lt);
    }
    if req.run_id.is_empty() {
        let gate = ud::gate(&us, &req.setup);
        let audit = match req.dataset_role {
            Some(role) => Some(audit_split_readonly(
                root,
                &SplitCheckRequest {
                    sha256: &us.sha256,
                    role,
                    file_name: &us.file_name,
                    study_id: req.study_id.as_deref(),
                    endpoint: "/api/user-compare",
                    synthetic: us.synthetic,
                    calibration_sha256s: req.calibration_sha256s.as_deref(),
                },
            )?),
            None => None,
        };
        return Ok(ud::UserReport::build(&us, gate, None, None, audit));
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
    let split_opts = req.dataset_role.map(|role| ud::UserSplitOptions {
        ledger_root: root,
        role,
        study_id: req.study_id.as_deref(),
        calibration_sha256s: req.calibration_sha256s.as_deref(),
    });
    let prov = collect_run_provenance(root, &req.run_id, text.as_bytes());
    let run_prov = ud::UserRunProvenance {
        measurement_size_bytes: Some(meas_size_bytes),
        extra_files: prov.files,
        run_version: prov.run_version,
        project_name: prov.project_name,
        simulation_seed: prov.simulation_seed,
    };
    let rep = ud::compare_user_with_provenance(
        &us,
        &req.setup,
        &sim,
        &req.run_id,
        &out,
        &opts,
        &ud::UserCompareExtras {
            split: split_opts.as_ref(),
            provenance: Some(&run_prov),
        },
    )?;
    if let Some(ref cmp_report) = rep.comparison_report {
        let _ = register_issued_report(root, cmp_report)?;
    }
    Ok(rep)
}

const MAX_ISSUED_REPORTS: usize = 256;

struct IssuedReportEntry {
    root_key: PathBuf,
    digest: String,
    report: df_calib::report::ComparisonReport,
}

static ISSUED_REPORTS: std::sync::Mutex<std::collections::VecDeque<IssuedReportEntry>> =
    std::sync::Mutex::new(std::collections::VecDeque::new());

fn normalize_root_key(root: &Path) -> PathBuf {
    fs::canonicalize(root).unwrap_or_else(|_| root.to_path_buf())
}

fn register_issued_report(
    root: &Path,
    report: &df_calib::report::ComparisonReport,
) -> Result<String, String> {
    let digest = df_calib::report::canonical_report_sha256(report)?;
    let root_key = normalize_root_key(root);
    let mut store = ISSUED_REPORTS.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(pos) = store
        .iter()
        .position(|e| e.root_key == root_key && e.digest == digest)
    {
        store.remove(pos);
    }
    store.push_back(IssuedReportEntry {
        root_key,
        digest: digest.clone(),
        report: report.clone(),
    });
    while store.len() > MAX_ISSUED_REPORTS {
        store.pop_front();
    }
    Ok(digest)
}

#[cfg(test)]
fn clear_issued_reports_for_root(root: &Path) {
    let root_key = normalize_root_key(root);
    ISSUED_REPORTS
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .retain(|e| e.root_key != root_key);
}

fn load_verified_disk_report(
    root: &Path,
    client_report: &df_calib::report::ComparisonReport,
    client_digest: &str,
) -> Option<df_calib::report::ComparisonReport> {
    let rid = client_report
        .inputs
        .run_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())?;
    if !rid
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
    {
        return None;
    }
    let disk_path = root
        .join("calibration")
        .join("reports")
        .join("user")
        .join(rid)
        .join("comparison_report.json");
    let raw = fs::read_to_string(&disk_path).ok()?;
    let disk_rep = serde_json::from_str::<df_calib::report::ComparisonReport>(&raw).ok()?;
    let disk_digest = df_calib::report::canonical_report_sha256(&disk_rep).ok()?;
    let same = df_calib::report::reports_core_equal(&disk_rep, client_report).ok()?;
    (disk_digest == client_digest && same).then_some(disk_rep)
}

fn verify_issued_report(
    root: &Path,
    client_report: &df_calib::report::ComparisonReport,
) -> Result<df_calib::report::ComparisonReport, String> {
    let client_digest = df_calib::report::canonical_report_sha256(client_report)?;
    let root_key = normalize_root_key(root);

    let found = {
        let store = ISSUED_REPORTS.lock().unwrap_or_else(|e| e.into_inner());
        store
            .iter()
            .rev()
            .find(|e| e.root_key == root_key && e.digest == client_digest)
            .map(|e| e.report.clone())
    };
    if let Some(stored) = found {
        let same = df_calib::report::reports_core_equal(&stored, client_report)?;
        if same {
            return Ok(stored);
        }
    }

    // Disk fallback for archived open-gate user comparisons (survives server restarts while
    // still rejecting any client tampering against the server-persisted comparison_report.json).
    if let Some(disk_rep) = load_verified_disk_report(root, client_report, &client_digest) {
        return Ok(disk_rep);
    }

    Err(
        "unverified or modified comparison report: client-supplied 'report' failed server integrity check; re-run comparison or supply raw measurement inputs"
            .into(),
    )
}

fn build_serialized_file_entry<T: Serialize>(
    role: &str,
    name: &str,
    format: &str,
    value: &T,
) -> Result<df_calib::report::ReportFileEntry, String> {
    let bytes = serde_json::to_vec(value)
        .map_err(|e| format!("cannot serialize {role} ('{name}') for SHA-256 provenance: {e}"))?;
    Ok(df_calib::report::ReportFileEntry {
        role: role.to_string(),
        name: name.to_string(),
        format: format.to_string(),
        sha256: sha256_bytes(&bytes),
        size_bytes: Some(bytes.len() as u64),
    })
}

fn serialize_simulated_reference_entry(
    sim_x: &[f64],
    sim_counts: &[f64],
) -> Result<df_calib::report::ReportFileEntry, String> {
    #[derive(Serialize)]
    struct SimRefPayload<'a> {
        sim_x: &'a [f64],
        sim_counts: &'a [f64],
    }
    if sim_x.iter().any(|v| !v.is_finite()) {
        return Err("simulated_reference sim_x contains non-finite values".into());
    }
    if sim_counts.iter().any(|v| !v.is_finite()) {
        return Err("simulated_reference sim_counts contains non-finite values".into());
    }
    build_serialized_file_entry(
        "simulated_reference",
        "simulated_reference.json",
        "json",
        &SimRefPayload { sim_x, sim_counts },
    )
}

fn default_report_format() -> String {
    "json".to_string()
}

#[derive(Deserialize)]
struct ComparisonReportExportRequest {
    #[serde(default = "default_report_format")]
    format: String,
    #[serde(default)]
    report: Option<df_calib::report::ComparisonReport>,
    #[serde(default)]
    file_name: Option<String>,
    #[serde(default, alias = "exp_text")]
    content: Option<String>,
    #[serde(default, alias = "exp_base64")]
    content_base64: Option<String>,
    #[serde(default)]
    kind: Option<String>,
    #[serde(default)]
    setup: Option<df_calib::userdata::UserSetup>,
    #[serde(default)]
    run_id: Option<String>,
    #[serde(default)]
    sim_x: Option<Vec<f64>>,
    #[serde(default)]
    sim_counts: Option<Vec<f64>>,
    #[serde(default)]
    normalization: Option<df_calib::compare::NormalizationMode>,
    #[serde(default)]
    uncertainty_mode: Option<df_calib::compare::UncertaintyMode>,
    #[serde(default)]
    user_uncertainty: Option<Vec<f64>>,
    #[serde(default)]
    align_photopeak: Option<bool>,
    #[serde(default)]
    extra_free_params: Option<usize>,
    #[serde(default)]
    sim_live_time_s: Option<f64>,
    #[serde(default, alias = "split", alias = "data_split")]
    dataset_role: Option<df_calib::split::DatasetSplit>,
    #[serde(default)]
    study_id: Option<String>,
    #[serde(default)]
    calibration_sha256s: Option<Vec<String>>,
    #[serde(default)]
    title: Option<String>,
    #[serde(default)]
    notes: Option<String>,
    #[serde(default)]
    warnings: Vec<String>,
    #[serde(default)]
    extra_inputs: BTreeMap<String, String>,
}

/// Server-owned report / input key names that client-supplied `extra_inputs` must never shadow
/// or overwrite.
const RESERVED_SERVER_REPORT_KEYS: &[&str] = &[
    "schema",
    "title",
    "generated_unix_s",
    "exported_unix_s",
    "exporter_version",
    "version",
    "detforge_version",
    "build_hash",
    "run_version",
    "files",
    "sha256",
    "inputs",
    "run_id",
    "project_name",
    "simulation_seed",
    "study_id",
    "setup",
    "crystal",
    "sensor",
    "bias_v",
    "temperature_c",
    "electronics",
    "compare_options",
    "normalization",
    "align_photopeak",
    "uncertainty_mode",
    "window",
    "peak_half_width",
    "peak_guess",
    "extra_free_params",
    "sim_live_time_s",
    "has_user_uncertainty",
    "extra",
    "synthetic",
    "synthetic_label",
    "gate",
    "split",
    "dataset_role",
    "dataset_role_label",
    "independent_validation",
    "validation_label",
    "leakage_detected",
    "metrics",
    "chi2",
    "ndf",
    "chi2_ndf",
    "peaks",
    "warnings",
    "notes",
    "user_notes",
    "series",
];

fn apply_client_extra_inputs(
    rep: &mut df_calib::report::ComparisonReport,
    extra_inputs: BTreeMap<String, String>,
) -> Result<(), String> {
    if extra_inputs.is_empty() {
        return Ok(());
    }
    for key in extra_inputs.keys() {
        let norm = key.trim().to_ascii_lowercase();
        if norm.is_empty() {
            return Err("extra_inputs keys must not be empty".into());
        }
        if RESERVED_SERVER_REPORT_KEYS.contains(&norm.as_str()) {
            return Err(format!(
                "extra_inputs key '{key}' collides with server-managed report key '{norm}' and cannot overwrite it"
            ));
        }
        if rep
            .inputs
            .extra
            .keys()
            .any(|existing| existing.trim().to_ascii_lowercase() == norm)
        {
            return Err(format!(
                "extra_inputs key '{key}' collides with an existing server-written input key and cannot overwrite it"
            ));
        }
    }
    rep.insert_user_notes(extra_inputs);
    Ok(())
}

fn build_export_report_from_request(
    root: &Path,
    req: ComparisonReportExportRequest,
) -> Result<(String, df_calib::report::ComparisonReport), String> {
    use df_calib::compare::{
        compare, compare_measured, CompareOptions, NormalizationMode, SimulatedReference,
        UncertaintyMode,
    };
    use df_calib::import::import_measurement_bytes;
    use df_calib::measurement::Measurement;
    use df_calib::report::{build_comparison_report, ComparisonReportBuild, ReportFileEntry};
    use df_calib::split::{
        audit_split_readonly, normalize_sha256_list, normalize_study_id, SplitCheckRequest,
    };
    use df_calib::userdata as ud;

    let fmt = req.format.trim().to_ascii_lowercase();
    if fmt != "json" && fmt != "html" {
        return Err(format!(
            "unsupported export format '{}': expected 'json' or 'html'",
            req.format
        ));
    }

    if let Some(client_rep) = req.report {
        if !req.warnings.is_empty() {
            return Err(
                "cannot modify or inject warnings when exporting a server-issued comparison report"
                    .into(),
            );
        }
        let mut rep = verify_issued_report(root, &client_rep)?;
        if let Some(t) = req.title.filter(|s| !s.trim().is_empty()) {
            rep.title = t;
        }
        if let Some(n) = req.notes {
            rep.notes = Some(n);
        }
        apply_client_extra_inputs(&mut rep, req.extra_inputs)?;
        rep.stamp_export();
        rep.validate_finite()?;
        return Ok((fmt, rep));
    }

    let _ = normalize_study_id(req.study_id.as_deref())?;
    if let Some(ref list) = req.calibration_sha256s {
        let _ = normalize_sha256_list(list)?;
        if req.dataset_role.is_none() {
            return Err("calibration_sha256s requires dataset_role ('ayar' or 'sınama')".into());
        }
    }

    let mut opts = CompareOptions::default();
    if let Some(norm) = req.normalization {
        opts.normalization = norm;
    }
    if let Some(um) = req.uncertainty_mode {
        opts.uncertainty_mode = um;
    }
    if let Some(u) = req.user_uncertainty {
        opts.user_uncertainty = Some(u);
    }
    if let Some(a) = req.align_photopeak {
        opts.align_photopeak = a;
    }
    if let Some(k) = req.extra_free_params {
        opts.extra_free_params = k;
    }
    if let Some(lt) = req.sim_live_time_s {
        opts.sim_live_time_s = Some(lt);
    }

    if let Some(rid) = req
        .run_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        if !rid
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
        {
            return Err("run_id may contain only letters, digits, '_' and '-'".into());
        }
        let fname = req
            .file_name
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .ok_or("file_name is required when exporting with run_id")?;
        let (us, meas_size) = match req.content_base64.as_deref().map(str::trim) {
            Some(b64) if !b64.is_empty() => {
                let bytes = decode_base64(b64)?;
                let sz = bytes.len() as u64;
                (ud::import_user_bytes(&bytes, fname)?, sz)
            }
            _ => {
                let txt = req.content.as_deref().unwrap_or("");
                (ud::import_user_spectrum(txt, fname)?, txt.len() as u64)
            }
        };
        let events = root.join("runs").join(rid).join("events.csv");
        let text = fs::read_to_string(&events).map_err(|e| format!("{}: {e}", events.display()))?;
        let t = df_calib::import::csv_table(&text, "events")?;
        let sim = t
            .column("peak_mv")
            .ok_or("events.csv has no peak_mv column")?;
        let setup = req.setup.unwrap_or_default();
        let gate = ud::gate(&us, &setup);
        if !gate.open {
            return Err(format!(
                "comparison gate is closed: {}",
                gate.reasons.join("; ")
            ));
        }
        let audit = match req.dataset_role {
            Some(role) => Some(audit_split_readonly(
                root,
                &SplitCheckRequest {
                    sha256: &us.sha256,
                    role,
                    file_name: &us.file_name,
                    study_id: req.study_id.as_deref(),
                    endpoint: "/api/comparison-report",
                    synthetic: us.synthetic,
                    calibration_sha256s: req.calibration_sha256s.as_deref(),
                },
            )?),
            None => None,
        };
        let cmp = compare(&us.spectrum, &sim, &opts)?;
        let prov = collect_run_provenance(root, rid, text.as_bytes());
        let mut files = vec![ReportFileEntry {
            role: "measurement".to_string(),
            name: us.file_name.clone(),
            format: us.format.to_string(),
            sha256: us.sha256.clone(),
            size_bytes: Some(meas_size),
        }];
        files.extend(prov.files);
        let title = req
            .title
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| format!("Measurement vs simulation: {}", us.file_name));
        let mut rep = build_comparison_report(ComparisonReportBuild {
            title,
            run_version: prov.run_version,
            files,
            run_id: Some(rid.to_string()),
            project_name: prov.project_name,
            simulation_seed: prov.simulation_seed,
            study_id: req.study_id,
            setup: Some(&setup),
            compare_options: &opts,
            extra_inputs: BTreeMap::new(),
            synthetic: us.synthetic,
            gate: Some(&gate),
            split_audit: audit.as_ref(),
            comparison: Some(&cmp),
            extra_warnings: req.warnings,
            notes: req.notes,
        });
        apply_client_extra_inputs(&mut rep, req.extra_inputs)?;
        rep.stamp_export();
        let _ = register_issued_report(root, &rep)?;
        return Ok((fmt, rep));
    }

    if let (Some(sim_x), Some(sim_counts)) = (req.sim_x, req.sim_counts) {
        let (bytes, fname): (Vec<u8>, String) = match (&req.content_base64, &req.content) {
            (Some(b64), _) if !b64.trim().is_empty() => (
                decode_base64(b64)?,
                req.file_name
                    .clone()
                    .unwrap_or_else(|| "measurement.chn".to_string()),
            ),
            (_, Some(txt)) if !txt.trim().is_empty() => (
                txt.as_bytes().to_vec(),
                req.file_name
                    .clone()
                    .unwrap_or_else(|| "measurement.csv".to_string()),
            ),
            _ => {
                return Err(
                    "provide non-empty 'content' or 'content_base64' for /api/comparison-report"
                        .into(),
                );
            }
        };
        let meas = import_measurement_bytes(&bytes, &fname, req.kind.as_deref())?;
        let exp_opts = CompareOptions {
            align_photopeak: req.align_photopeak.unwrap_or(false),
            normalization: req.normalization.unwrap_or(NormalizationMode::Area),
            uncertainty_mode: req.uncertainty_mode.unwrap_or(UncertaintyMode::Auto),
            ..opts
        };
        let sim_ref = match &meas.measurement {
            Measurement::Waveform(_) => SimulatedReference::Waveform {
                t_ns: &sim_x,
                values: &sim_counts,
            },
            _ => SimulatedReference::BinnedSpectrum {
                x: &sim_x,
                counts: &sim_counts,
                bin_edges: None,
                live_time_s: req.sim_live_time_s,
            },
        };
        let cmp = compare_measured(&meas, sim_ref, &exp_opts)?;
        let audit = match req.dataset_role {
            Some(role) => Some(audit_split_readonly(
                root,
                &SplitCheckRequest {
                    sha256: &meas.sha256,
                    role,
                    file_name: &meas.file_name,
                    study_id: req.study_id.as_deref(),
                    endpoint: "/api/comparison-report",
                    synthetic: meas.synthetic,
                    calibration_sha256s: req.calibration_sha256s.as_deref(),
                },
            )?),
            None => None,
        };
        let sim_ref_entry = serialize_simulated_reference_entry(&sim_x, &sim_counts)?;
        let title = req
            .title
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| format!("Experimental Comparison ({})", meas.file_name));
        let mut rep = build_comparison_report(ComparisonReportBuild {
            title,
            run_version: None,
            files: vec![
                ReportFileEntry {
                    role: "measurement".to_string(),
                    name: meas.file_name.clone(),
                    format: meas.format.clone(),
                    sha256: meas.sha256.clone(),
                    size_bytes: Some(bytes.len() as u64),
                },
                sim_ref_entry,
            ],
            run_id: None,
            project_name: None,
            simulation_seed: None,
            study_id: req.study_id,
            setup: req.setup.as_ref(),
            compare_options: &exp_opts,
            extra_inputs: BTreeMap::new(),
            synthetic: meas.synthetic,
            gate: None,
            split_audit: audit.as_ref(),
            comparison: Some(&cmp),
            extra_warnings: req.warnings,
            notes: req.notes,
        });
        apply_client_extra_inputs(&mut rep, req.extra_inputs)?;
        rep.stamp_export();
        let _ = register_issued_report(root, &rep)?;
        return Ok((fmt, rep));
    }

    Err(
        "provide 'report', or measurement + 'run_id', or measurement + 'sim_x'/'sim_counts' for /api/comparison-report"
            .into(),
    )
}

/// `POST /api/comparison-report`: exports a comparison report as pretty JSON or XSS-safe HTML.
fn handle_comparison_report(root: &Path, body: &[u8]) -> ApiResponse {
    let req: ComparisonReportExportRequest = match serde_json::from_slice(body) {
        Ok(r) => r,
        Err(e) => {
            return error_response(400, &format!("Invalid /api/comparison-report JSON: {e}"));
        }
    };
    let (fmt, rep) = match build_export_report_from_request(root, req) {
        Ok(v) => v,
        Err(e) => return error_response(400, &e),
    };
    if fmt == "html" {
        ApiResponse {
            code: 200,
            content_type: "text/html; charset=utf-8",
            body: df_calib::report::render_html(&rep).into_bytes(),
        }
    } else {
        match df_calib::report::to_json_pretty(&rep) {
            Ok(text) => ApiResponse {
                code: 200,
                content_type: "application/json; charset=utf-8",
                body: text.into_bytes(),
            },
            Err(e) => error_response(500, &e),
        }
    }
}

fn handle_semi_mca(root: &Path, body: &[u8]) -> Result<SemiMcaReport, String> {
    let req: SemiMcaRequest =
        serde_json::from_slice(body).map_err(|e| format!("Invalid /api/semi-mca JSON: {e}"))?;
    check_range("energy_kev", req.energy_kev, 1.0, 20_000.0, "keV")?;
    check_range("events", req.events as f64, 1.0, 100_000.0, "events")?;
    if let Some(te) = req.tau_e_us {
        check_range("tau_e_us", te, 1e-4, 1.0e6, "us")?;
    }
    if let Some(th) = req.tau_h_us {
        check_range("tau_h_us", th, 1e-4, 1.0e6, "us")?;
    }
    check_range("enc_electrons", req.enc_electrons, 0.0, 1.0e5, "electrons")?;
    check_range("bins", req.bins as f64, 16.0, 256.0, "bins")?;
    if let Some(th_um) = req.expected_thickness_um {
        check_range("expected_thickness_um", th_um, 1.0, 1.0e6, "um")?;
    }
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
    check_range("delta_t_ns", cfg.delta_t_ns, -13.0, 100.0, "ns")?;
    run_spice_chain(root, &cfg)
}

use bounds::check_range;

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
        cfg.source_activity_bq = check_range("source_activity_bq", act, 0.0, 1e10, "Bq")?;
    }
    if let Some(sid) = &req.sensor_id {
        if !sid.trim().is_empty() {
            cfg.sensor_id = sid.trim().to_string();
        }
    }
    if let Some(sep) = req.separation_mm {
        cfg.separation_mm = check_range("separation_mm", sep, 1.0, 10_000.0, "mm")?;
    }
    if let Some(off) = req.source_offset_mm {
        cfg.source_offset_mm = check_range("source_offset_mm", off, -10_000.0, 10_000.0, "mm")?;
    }
    if let Some(win) = req.coincidence_window_ns {
        cfg.coincidence_window_ns = check_range("coincidence_window_ns", win, 0.01, 1_000.0, "ns")?;
    }
    if let Some(d) = &req.discriminator {
        cfg.discriminator = DiscriminatorKind::parse(d)?;
    }
    if let Some(th) = req.threshold_mv {
        cfg.threshold_mv = check_range("threshold_mv", th, 0.0, 20_000.0, "mV")?;
    }
    if let Some(bg) = req.background_rate_hz {
        cfg.background_rate_hz = check_range("background_rate_hz", bg, 0.0, 1e5, "Hz")?;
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
        cfg.tracker_spacing_mm = check_range("tracker_spacing_mm", ts, 30.0, 500.0, "mm")?;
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
        for (i, v) in ec.iter().enumerate() {
            check_range(
                &format!("embedded_center_mm.{i}"),
                *v,
                -10_000.0,
                10_000.0,
                "mm",
            )?;
        }
        cfg.embedded_center_mm = ec;
    }
    if let Some(es) = req.embedded_size_mm {
        for (i, v) in es.iter().enumerate() {
            check_range(&format!("embedded_size_mm.{i}"), *v, 0.1, 2000.0, "mm")?;
        }
        cfg.embedded_size_mm = es;
    }
    if let Some(vd) = req.voxel_dims {
        cfg.voxel_dims = vd;
    }
    bounds::check_coinc_composite(&cfg)?;
    let catalog = load_catalog_cached(root)?;
    run_coincidence_sim(&catalog, &cfg)
}

/// Runs a sweep and archives it under `runs/` (default limits). The reply is the
/// `SweepReport` plus `run_id` (or `archive_error`).
fn handle_sweep(root: &Path, body: &[u8]) -> Result<serde_json::Value, String> {
    let job = parse_sweep_job(body)?;
    bounds::check_project_composite(&job.project, root)?;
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
    bounds::check_project_sync_events(&req.project)?;
    bounds::check_project_mca_bins(&req.project)?;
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
    bounds::check_project_composite(&job.project, root)?;
    let catalog = load_catalog_cached(root)?;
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
    bounds::check_project_composite(&req.project, root)?;
    bounds::check_sweep_2d_composite(req.values_x.len(), req.values_y.len())?;
    let catalog = load_catalog_cached(root)?;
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
    bounds::check_project_composite(&req.project, root)?;
    let catalog = load_catalog_cached(root)?;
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

    invalidate_catalog_cache_for(root);
    let catalog = load_catalog_cached(root)?;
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

fn parts_reply(
    body: &[u8],
    f: impl FnOnce(&str) -> Result<serde_json::Value, (u16, String)>,
) -> ApiResponse {
    match std::str::from_utf8(body) {
        Ok(text) => match f(text) {
            Ok(v) => reply(Ok::<_, String>(v), 500),
            Err((code, msg)) => error_response(code, &msg),
        },
        Err(e) => error_response(400, &format!("Invalid UTF-8 body for /api/parts: {e}")),
    }
}

fn reply<T: Serialize>(r: Result<T, String>, err_code: u16) -> ApiResponse {
    match r {
        Ok(v) => json_response(200, &v),
        Err(e) => error_response(err_code, &e),
    }
}

fn pcb_doc_reply(r: pcb_doc_api::DocApiResult) -> ApiResponse {
    match r {
        Ok(v) => json_response(200, &v),
        Err((code, issues)) => json_response(code, &df_core::error_body(&issues)),
    }
}

fn pcb_io_json_reply(r: pcb_io_api::IoJsonResult) -> ApiResponse {
    match r {
        Ok(v) => json_response(200, &v),
        Err((code, body)) => json_response(code, &body),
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
    if method == "POST" {
        if let Err(e) = bounds::check_body(path, body) {
            return Some(error_response(400, &e));
        }
    }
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
        ("GET", "/api/validation-status") => reply(
            Ok::<_, String>(validation_status::read_validation_status(root)),
            500,
        ),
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
        ("POST", "/api/fem-export-field") => reply(handle_fem_export_field(root, body), 400),
        ("POST", "/api/fem-compare-czt") => reply(handle_fem_compare_czt(root, body), 400),
        ("POST", "/api/upload-file") => reply(handle_upload_file(root, body), 400),
        ("POST", "/api/read-user-file") => reply(handle_read_user_file(root, body), 400),
        ("POST", "/api/exp-compare") => reply(handle_exp_compare(root, body), 400),
        ("POST", "/api/hardware-bridge") => reply(handle_hardware_bridge(root, body), 400),
        ("POST", "/api/hardware-live") => reply(handle_hardware_live(root, body), 400),
        ("POST", "/api/resolution-budget") => reply(handle_resolution_budget(root, body), 400),
        ("POST", "/api/uncertainty-budget") => {
            reply(uq_budget_api::handle_uncertainty_budget(body), 400)
        }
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
        ("POST", "/api/comparison-report") => handle_comparison_report(root, body),
        ("POST", "/api/semi-mca") => reply(handle_semi_mca(root, body), 400),
        ("POST", "/api/comsol-batch") => reply(handle_comsol_batch(root, body), 400),
        ("POST", "/api/root-inspect") => reply(handle_root_inspect(root, body), 400),
        ("POST", "/api/shutdown") => reply(handle_shutdown(root, body), 400),
        ("POST", "/api/spice-chain") => reply(handle_spice_chain(root, body), 400),
        ("POST", "/api/chain/v1") => match std::str::from_utf8(body) {
            Ok(text) => pcb_doc_reply(chain_api::handle(root, text)),
            Err(e) => error_response(400, &format!("Invalid UTF-8 body for /api/chain/v1: {e}")),
        },
        ("POST", "/api/assembly/check") => match std::str::from_utf8(body) {
            Ok(text) => pcb_doc_reply(assembly_api::handle(root, text)),
            Err(e) => error_response(
                400,
                &format!("Invalid UTF-8 body for /api/assembly/check: {e}"),
            ),
        },
        ("POST", "/api/assembly/enclosure-stl") => match std::str::from_utf8(body) {
            Ok(text) => pcb_doc_reply(assembly_api::export::handle_enclosure_stl(root, text)),
            Err(e) => error_response(
                400,
                &format!("Invalid UTF-8 body for /api/assembly/enclosure-stl: {e}"),
            ),
        },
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
        ("POST", "/api/imaging/import-root") => match std::str::from_utf8(body) {
            Ok(text) => match imaging_api::handle_root_import(text, root) {
                Ok(v) => reply(Ok::<_, String>(v), 500),
                Err((code, msg)) => error_response(code, &msg),
            },
            Err(e) => error_response(
                400,
                &format!("Invalid UTF-8 body for /api/imaging/import-root: {e}"),
            ),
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
        ("POST", "/api/pcb/export-gerber-zip") => match std::str::from_utf8(body) {
            Ok(text) => match pcb_api::handle_gerber_zip(text) {
                Ok(zip_bytes) => ApiResponse {
                    code: 200,
                    content_type: "application/zip",
                    body: zip_bytes,
                },
                Err((code, msg)) => error_response(code, &msg),
            },
            Err(e) => error_response(
                400,
                &format!("Invalid UTF-8 body for /api/pcb/export-gerber-zip: {e}"),
            ),
        },
        ("POST", "/api/pcb/export-kicad") => match std::str::from_utf8(body) {
            Ok(text) => match pcb_api::handle_kicad_pcb(text) {
                Ok(kicad_text) => ApiResponse {
                    code: 200,
                    content_type: "text/plain; charset=utf-8",
                    body: kicad_text.into_bytes(),
                },
                Err((code, msg)) => error_response(code, &msg),
            },
            Err(e) => error_response(
                400,
                &format!("Invalid UTF-8 body for /api/pcb/export-kicad: {e}"),
            ),
        },
        ("POST", "/api/parts/search") => parts_reply(body, |t| parts_api::handle_search(t, root)),
        ("POST", "/api/parts/preview") => parts_reply(body, |t| parts_api::handle_preview(t, root)),
        ("POST", "/api/parts/install") => parts_reply(body, |t| parts_api::handle_install(t, root)),
        ("POST", "/api/parts/terms") => parts_reply(body, parts_api::handle_terms),
        ("POST", "/api/parts/model") => parts_reply(body, |t| parts_api::handle_model(t, root)),
        ("GET", "/api/pcb/sim/references") => pcb_doc_reply(pcb_sim_api::handle_references()),
        ("POST", p) if p.starts_with("/api/pcb/sim/") => match std::str::from_utf8(body) {
            Ok(text) => pcb_doc_reply(pcb_sim_api::handle(root, p, text)),
            Err(e) => error_response(400, &format!("Invalid UTF-8 body for {p}: {e}")),
        },
        ("POST", "/api/pcb-doc/new") => match std::str::from_utf8(body) {
            Ok(text) => pcb_doc_reply(pcb_doc_api::handle_new(text)),
            Err(e) => error_response(
                400,
                &format!("Invalid UTF-8 body for /api/pcb-doc/new: {e}"),
            ),
        },
        ("POST", "/api/pcb-doc/validate") => match std::str::from_utf8(body) {
            Ok(text) => pcb_doc_reply(pcb_doc_api::handle_validate(text)),
            Err(e) => error_response(
                400,
                &format!("Invalid UTF-8 body for /api/pcb-doc/validate: {e}"),
            ),
        },
        ("GET", "/api/pcb-doc/footprints") => pcb_doc_reply(pcb_doc_api::handle_footprints()),
        ("GET", "/api/pcb-doc/example") => pcb_doc_reply(pcb_doc_api::handle_example("")),
        ("POST", "/api/pcb-doc/example") => match std::str::from_utf8(body) {
            Ok(text) => pcb_doc_reply(pcb_doc_api::handle_example(text)),
            Err(e) => error_response(
                400,
                &format!("Invalid UTF-8 body for /api/pcb-doc/example: {e}"),
            ),
        },
        ("POST", "/api/pcb-doc/convert") => match std::str::from_utf8(body) {
            Ok(text) => pcb_doc_reply(pcb_doc_api::handle_convert(text)),
            Err(e) => error_response(
                400,
                &format!("Invalid UTF-8 body for /api/pcb-doc/convert: {e}"),
            ),
        },
        ("POST", "/api/pcb-io/import") => match std::str::from_utf8(body) {
            Ok(text) => pcb_io_json_reply(pcb_io_api::handle_import(text)),
            Err(e) => error_response(
                400,
                &format!("Invalid UTF-8 body for /api/pcb-io/import: {e}"),
            ),
        },
        ("POST", "/api/pcb-io/preflight") => match std::str::from_utf8(body) {
            Ok(text) => pcb_io_json_reply(pcb_io_api::handle_preflight(text)),
            Err(e) => error_response(
                400,
                &format!("Invalid UTF-8 body for /api/pcb-io/preflight: {e}"),
            ),
        },
        ("POST", "/api/pcb-io/export") => match std::str::from_utf8(body) {
            Ok(text) => pcb_io_json_reply(pcb_io_api::handle_export(text)),
            Err(e) => error_response(
                400,
                &format!("Invalid UTF-8 body for /api/pcb-io/export: {e}"),
            ),
        },
        ("POST", "/api/pcb-io/export-zip") => match std::str::from_utf8(body) {
            Ok(text) => match pcb_io_api::handle_export_zip(text) {
                Ok(zip_bytes) => ApiResponse {
                    code: 200,
                    content_type: "application/zip",
                    body: zip_bytes,
                },
                Err((code, err_val)) => json_response(code, &err_val),
            },
            Err(e) => error_response(
                400,
                &format!("Invalid UTF-8 body for /api/pcb-io/export-zip: {e}"),
            ),
        },
        ("POST", "/api/spectro") => match std::str::from_utf8(body) {
            Ok(text) => match spectro_api::handle(text) {
                Ok(v) => reply(Ok::<_, String>(v), 500),
                Err((code, msg)) => error_response(code, &msg),
            },
            Err(e) => error_response(400, &format!("Invalid UTF-8 body for /api/spectro: {e}")),
        },
        ("GET", "/favicon.ico") => ApiResponse {
            code: 204,
            content_type: "image/x-icon",
            body: Vec::new(),
        },
        ("GET", p) => static_ui_response(root, p),
        _ => return None,
    };
    Some(resp)
}

fn status_text(code: u16) -> &'static str {
    match code {
        200 => "200 OK",
        204 => "204 No Content",
        400 => "400 Bad Request",
        403 => "403 Forbidden",
        404 => "404 Not Found",
        405 => "405 Method Not Allowed",
        409 => "409 Conflict",
        422 => "422 Unprocessable Entity",
        429 => "429 Too Many Requests",
        502 => "502 Bad Gateway",
        503 => "503 Service Unavailable",
        _ => "500 Internal Server Error",
    }
}

/// Synchronous `POST /api/run` handler shared by the legacy server (`handle_client`) and
/// integration tests: runs `bounds::check_body` and `handle_run` (including composite event,
/// MCA bin, and structured/Gmsh FEM mesh caps).
pub fn run_sync_route(root: &Path, body: &[u8]) -> ApiResponse {
    if let Err(e) = bounds::check_body("/api/run", body) {
        return error_response(400, &e);
    }
    reply(handle_run(root, body), 400)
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
        run_sync_route(root, &req.body)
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
        fn walk_ui(dir: &Path, base: &Path, out: &mut Vec<(String, std::path::PathBuf)>) {
            for entry in fs::read_dir(dir).unwrap() {
                let p = entry.unwrap().path();
                if p.is_dir() {
                    walk_ui(&p, base, out);
                } else if let Ok(rel) = p.strip_prefix(base) {
                    out.push((rel.to_string_lossy().replace('\\', "/"), p));
                }
            }
        }

        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let ui_dir = root.join("ui");
        let mut disk_files = Vec::new();
        walk_ui(&ui_dir, &ui_dir, &mut disk_files);
        assert!(!disk_files.is_empty());
        for (rel, path) in &disk_files {
            let disk = fs::read(path).unwrap();
            let embedded = embedded_ui_asset(rel)
                .unwrap_or_else(|| panic!("ui/{rel} is missing from EMBEDDED_UI"));
            assert_eq!(embedded, &disk[..], "ui/{rel} differs from EMBEDDED_UI");
        }
        let disk = fs::read(ui_dir.join("index.html")).unwrap();
        assert!(embedded_ui_asset("favicon.svg").is_some());
        assert!(embedded_ui_asset("vendor/codemirror/codemirror.min.js").is_some());
        assert!(embedded_ui_asset("pcb/parts.js").is_some());
        assert!(embedded_ui_asset("pcb/index.js").is_some());
        assert!(embedded_ui_asset("pcb/io.js").is_some());
        assert!(embedded_ui_asset("pcb/editor.css").is_some());
        assert!(embedded_ui_asset("nope.js").is_none());
        // Workspace without a ui/ folder (packaged layout) still serves the UI.
        let empty = std::env::temp_dir().join("df_embedded_ui_empty_root");
        let _ = fs::create_dir_all(&empty);
        let r = static_ui_response(&empty, "/");
        assert_eq!(r.code, 200);
        assert_eq!(r.body, disk);
        let fav = static_ui_response(&empty, "/favicon.svg");
        assert_eq!(fav.code, 200);
        assert_eq!(fav.content_type, "image/svg+xml");
        assert!(
            std::str::from_utf8(&fav.body)
                .expect("utf-8 svg")
                .contains("#FF8A2A"),
            "embedded favicon.svg should be simge_3"
        );
        let ico = workbench_route("GET", "/favicon.ico", b"", &empty).expect("favicon.ico route");
        assert_eq!(ico.code, 204);
        assert_eq!(static_ui_response(&empty, "/pcb/parts.js").code, 200);
        assert_eq!(static_ui_response(&empty, "/pcb/io.js").code, 200);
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
        assert_eq!(content_type_for_path("favicon.svg"), "image/svg+xml");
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
                "heated_sipm_board",
                "muon_telescope",
                "nai_cs137",
                "labr3_cs137",
                "bgo_pmt_cs137"
            ]
        );
        let catalog = Catalog::load_from_dir(&root.join("library")).unwrap();
        for expected_id in [
            "scint.nai_tl",
            "scint.labr3_ce",
            "scint.csi_tl",
            "scint.gagg_ce",
            "circuit.csa_cr_rc",
        ] {
            assert!(
                catalog.get(expected_id).is_ok(),
                "expected catalog component {expected_id} to load cleanly"
            );
        }
        for e in entries {
            let id = e["id"].as_str().unwrap();
            assert_eq!(
                e["status"], "ok",
                "gallery entry {id} should not be blocked"
            );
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
                "pcb-sim" => {
                    // The whole click is covered by tools/playwright_gallery.py
                    let body = serde_json::json!({"kind": e["args"]["board"], "routed": true});
                    let resp = workbench_route(
                        "POST",
                        "/api/pcb-doc/example",
                        &serde_json::to_vec(&body).unwrap(),
                        &root,
                    )
                    .unwrap();
                    assert_eq!(resp.code, 200, "{id}: board");
                    let v: serde_json::Value = serde_json::from_slice(&resp.body).unwrap();
                    let parts = v["doc"]["parts"].as_array().unwrap();
                    let sim = &e["args"]["simulation"];
                    for r in [
                        &sim["thermal"]["parts"][0]["refdes"],
                        &serde_json::json!(sim["sipm"]["temp"]["pad"]
                            .as_str()
                            .unwrap()
                            .split('.')
                            .next()
                            .unwrap()),
                    ] {
                        assert!(
                            parts.iter().any(|p| &p["refdes"] == r),
                            "{id}: part {r} is not on the board"
                        );
                    }
                    for k in ["vbr_source", "dcr_source"] {
                        assert_eq!(sim["sipm"][k], "illustrative", "{id}: {k} is not labelled");
                    }
                }
                k => panic!("{id}: kind {k}"),
            }
        }
    }

    #[test]
    fn new_scintillators_and_csa_pass_diagnostics_and_run_cleanly() {
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("..");
        let catalog = Catalog::load_from_dir(&root.join("library")).unwrap();

        // 1. Every new NIST XCOM scintillator loads cleanly with valid positive 511 keV mu & tables
        for id in [
            "scint.nai_tl",
            "scint.labr3_ce",
            "scint.csi_tl",
            "scint.gagg_ce",
        ] {
            let comp = catalog.get(id).unwrap_or_else(|e| panic!("{id}: {e}"));
            let mu_pe = comp.curves.get("mu_pe_per_cm").expect("mu_pe_per_cm");
            let mu_cmp = comp
                .curves
                .get("mu_compton_per_cm")
                .expect("mu_compton_per_cm");
            let mu_ray = comp
                .curves
                .get("mu_rayleigh_per_cm")
                .expect("mu_rayleigh_per_cm");
            assert!(mu_pe.points.len() >= 20, "{id} mu_pe points");
            assert!(mu_cmp.points.len() >= 20, "{id} mu_compton points");
            assert!(mu_ray.points.len() >= 20, "{id} mu_rayleigh points");
            assert!(mu_pe.points.iter().all(|p| p.y > 0.0));
            assert!(mu_cmp.points.iter().all(|p| p.y > 0.0));
        }

        // 2. CSA+CR-RC circuit builds a valid SPICE deck
        let csa = catalog.get("circuit.csa_cr_rc").expect("circuit.csa_cr_rc");
        let pwl = df_spice_bridge::PwlPulse {
            times_s: vec![0.0, 1e-9, 10e-9, 100e-9],
            currents_a: vec![0.0, 1e-4, 2e-5, 0.0],
            target_charge_c: 1.49e-12,
            integrated_charge_c: 1.49e-12,
            relative_charge_error: 0.0,
        };
        let spice_params = df_spice_bridge::SpiceSimParams {
            feedback_r_ohm: 50_000.0,
            bandwidth_mhz: 1.6,
            temperature_k: 298.15,
            rail_v: 3.3,
            anchor_count: 1,
            seed: 42,
        };
        let deck = df_spice_bridge::build_spice_deck(csa, &pwl, &spice_params, true, "csa.dat")
            .expect("csa deck");
        assert!(deck.contains("DF_CSA_CR_RC"));

        // 3. Both new Cs-137 example projects run end-to-end LOD-0 transport + MCA
        //    and pass Physics Check cleanly (0 critical, 0 warnings).
        for proj_name in ["nai_tl_cs137.dfproj.json", "labr3_sipm_cs137.dfproj.json"] {
            let raw = fs::read_to_string(root.join("examples").join(proj_name)).unwrap();
            let mut project: ProjectFile = serde_json::from_str(&raw).unwrap();
            project.source.events = 800;

            let run_body = serde_json::to_vec(&serde_json::json!({
                "project": project,
                "lod": "lod0",
                "spice": "behavioral"
            }))
            .unwrap();
            let run_out = handle_run(&root, &run_body)
                .unwrap_or_else(|e| panic!("{proj_name} handle_run failed: {e}"));
            assert!(
                run_out.report.analysis.detected_fraction_pct > 10.0,
                "{proj_name} expected >10% detected fraction, got {}",
                run_out.report.analysis.detected_fraction_pct
            );
            assert!(
                run_out.report.analysis.mean_peak_mv > 1.0,
                "{proj_name} expected >1 mV mean peak, got {}",
                run_out.report.analysis.mean_peak_mv
            );
            let diag = run_out
                .report
                .diagnostics
                .as_ref()
                .unwrap_or_else(|| panic!("{proj_name} missing diagnostics"));
            let crit = diag
                .items
                .iter()
                .filter(|i| {
                    matches!(
                        i.severity,
                        df_orchestrator::diagnostics::DiagnosticSeverity::Critical
                    )
                })
                .count();
            let warn = diag
                .items
                .iter()
                .filter(|i| {
                    matches!(
                        i.severity,
                        df_orchestrator::diagnostics::DiagnosticSeverity::Warning
                    )
                })
                .count();
            assert_eq!(
                crit, 0,
                "{proj_name} unexpected critical diagnostics: {diag:?}"
            );
            assert_eq!(
                warn, 0,
                "{proj_name} unexpected warning diagnostics: {diag:?}"
            );
        }
    }

    #[test]
    fn fem_export_field_bridges_pixelated_czt_to_ramo_sim() {
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("..");
        let raw = fs::read_to_string(root.join("examples").join("fem_czt_pixelated.dfproj.json"))
            .expect("fem_czt_pixelated example");
        let mut proj: ProjectFile = serde_json::from_str(&raw).expect("parse fem_czt_pixelated");
        proj.validate().expect("validate fem_czt_pixelated");
        // Use a compact 10x10x10 mesh in unit test for fast execution while preserving 2mm/5mm aspect ratio
        if let Some(ref mut ph) = proj.physics {
            if let df_schema::physics::MeshConfig::Box { ref mut cells, .. } = ph.mesh {
                *cells = [10, 10, 10];
            }
        }
        let tmp = std::env::temp_dir().join(format!("df_fem_export_{}", std::process::id()));
        let _ = fs::remove_dir_all(&tmp);
        fs::create_dir_all(&tmp).unwrap();

        let body = serde_json::to_vec(&serde_json::json!({
            "project": proj,
            "filename": "czt_pix_test"
        }))
        .unwrap();
        let resp = workbench_route("POST", "/api/fem-export-field", &body, &tmp)
            .expect("route /api/fem-export-field");
        assert_eq!(resp.code, 200, "{}", String::from_utf8_lossy(&resp.body));
        let v: serde_json::Value = serde_json::from_slice(&resp.body).unwrap();
        assert_eq!(v["material"], "czt");
        assert!(
            v["phi_w_mid"].as_f64().unwrap() < 0.25,
            "Small-Pixel Effect expected phi_w_mid < 0.25, got {}",
            v["phi_w_mid"]
        );
        let rel_path = v["rel_path"].as_str().unwrap().to_string();
        assert!(tmp.join(&rel_path).exists());

        let exported_text = fs::read_to_string(tmp.join(&rel_path)).unwrap();

        // Now run Shockley-Ramo directly on the exported 3D FEM field against the real catalog!
        let sim_body = serde_json::to_vec(&serde_json::json!({
            "content": exported_text,
            "material": "czt",
            "edep_kev": 661.657,
            "depth_um": 3500.0,
            "rf_ohm": 1000.0,
            "bandwidth_mhz": 50.0,
            "spice": "behavioral"
        }))
        .unwrap();
        let sim_resp = workbench_route("POST", "/api/field-sim", &sim_body, &root)
            .expect("route /api/field-sim");
        assert_eq!(
            sim_resp.code,
            200,
            "{}",
            String::from_utf8_lossy(&sim_resp.body)
        );
        let sv: serde_json::Value = serde_json::from_slice(&sim_resp.body).unwrap();
        assert!(sv["ramo"]["integrated_charge_fc"].as_f64().unwrap().abs() > 10.0);
        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn fem_compare_czt_proves_small_pixel_effect_suppresses_hole_tailing() {
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
        let body = serde_json::to_vec(&serde_json::json!({
            "energy_kev": 661.657,
            "width_mm": 10.0,
            "thickness_mm": 5.0,
            "pixel_mm": 2.0,
            "bias_v": -500.0,
            "events": 4000,
            "cells": 10
        }))
        .unwrap();
        let resp = workbench_route("POST", "/api/fem-compare-czt", &body, &root)
            .expect("route /api/fem-compare-czt");
        assert_eq!(resp.code, 200, "{}", String::from_utf8_lossy(&resp.body));
        let v: serde_json::Value = serde_json::from_slice(&resp.body).unwrap();
        let phi_pl = v["planar"]["phi_w_mid"].as_f64().unwrap();
        let phi_px = v["pixelated"]["phi_w_mid"].as_f64().unwrap();
        let cce_pl = v["planar"]["mean_cce_pct"].as_f64().unwrap();
        let cce_px = v["pixelated"]["mean_cce_pct"].as_f64().unwrap();
        let tail_pl = v["planar"]["tail_fraction_pct"].as_f64().unwrap();
        let tail_px = v["pixelated"]["tail_fraction_pct"].as_f64().unwrap();
        assert!(
            (phi_pl - 0.50).abs() < 0.05,
            "planar Phi_w(L/2) should be ~0.50, got {phi_pl}"
        );
        assert!(
            phi_px < 0.25,
            "pixelated Phi_w(L/2) should be < 0.25 (Small-Pixel Effect), got {phi_px}"
        );
        assert!(
            cce_px > cce_pl + 10.0,
            "pixelated mean CCE ({cce_px:.1}%) should strongly exceed planar ({cce_pl:.1}%)"
        );
        assert!(
            tail_px < tail_pl,
            "pixelated hole-tailing ({tail_px:.1}%) should be lower than planar ({tail_pl:.1}%)"
        );
    }

    #[test]
    fn fem_compare_czt_parallel_matches_sequential_within_engine_jitter() {
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
        let body = serde_json::to_vec(&serde_json::json!({
            "energy_kev": 661.657,
            "width_mm": 10.0,
            "thickness_mm": 5.0,
            "pixel_mm": 2.0,
            "bias_v": -500.0,
            "events": 600,
            "cells": 8
        }))
        .unwrap();
        let got = handle_fem_compare_czt(&root, &body).unwrap();
        let base_req = df_multiphysics::Czt3dRequest {
            material: "czt".to_string(),
            energy_kev: 661.657,
            width_mm: 10.0,
            thickness_mm: 5.0,
            pixel_mm: 2.0,
            pixel_pitch_mm: None,
            pixelated: false,
            bias_v: -500.0,
            irradiation: df_multiphysics::IrradiationSide::Cathode,
            events: 600,
            cells: 8,
            tau_e_us: None,
            tau_h_us: None,
            mu_e_cm2_vs: None,
            mu_h_cm2_vs: None,
            enc_electrons: 120.0,
            temperature_k: 298.15,
            bins: 120,
            trigger_threshold_kev: 15.0,
            single_pixel_only: false,
            doi_correction: false,
            doi_cathode_cut: 0.15,
            seed: 2026_1222,
            ..Default::default()
        };
        let seq_planar = df_multiphysics::run_czt_3d_simulation(&df_multiphysics::Czt3dRequest {
            pixelated: false,
            ..base_req.clone()
        })
        .unwrap();
        let seq_pixel = df_multiphysics::run_czt_3d_simulation(&df_multiphysics::Czt3dRequest {
            pixelated: true,
            ..base_req
        })
        .unwrap();
        // `df-fem` assembles boundary faces from a `HashMap` whose iteration order is random
        // per instance, so even two *sequential* calls differ by a few ulp (observed: 2 ulp on
        // `pixelated.mean_cce_pct`). Exact bit equality is therefore not a property of the
        // engine; require agreement within 1e-12 relative (~4500 ulp), far below any physical
        // change, which still catches a mis-wired worker (wrong request, swapped outputs).
        let close = |label: &str, key: &str, got_v: f64, seq_v: f64| {
            let tol = 1e-12 * got_v.abs().max(seq_v.abs()).max(f64::MIN_POSITIVE);
            assert!(
                (got_v - seq_v).abs() <= tol,
                "{label} {key}: parallel {got_v:e} vs sequential {seq_v:e}"
            );
        };
        for (label, got_obj, seq) in [
            ("planar", &got["planar"], &seq_planar),
            ("pixelated", &got["pixelated"], &seq_pixel),
        ] {
            let g = |k: &str| got_obj[k].as_f64().unwrap();
            close(label, "phi_w_mid", g("phi_w_mid"), seq.phi_w_mid);
            close(label, "mean_cce_pct", g("mean_cce_pct"), seq.mean_cce_pct);
            close(label, "fwhm_kev", g("fwhm_kev"), seq.fwhm_kev);
            close(
                label,
                "tail_fraction_pct",
                g("tail_fraction_pct"),
                seq.tail_fraction_pct,
            );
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

    #[test]
    fn exp_compare_user_compare_and_upload_support_csv_chn_n42_and_waveform() {
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
        let encode_b64 = |bytes: &[u8]| -> String {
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

        // 1. /api/exp-compare with CSV spectrum + user uncertainty + different bin widths
        let csv_body = serde_json::to_vec(&serde_json::json!({
            "sim_x": [5.0, 15.0, 25.0, 35.0, 45.0, 55.0, 65.0, 75.0],
            "sim_counts": [10.0, 10.0, 50.0, 50.0, 30.0, 30.0, 10.0, 10.0],
            "exp_text": "energy [keV],counts,sigma\n10,20,2\n30,100,2\n50,60,2\n70,20,2\n",
            "file_name": "coarse.csv",
            "normalization": "none",
            "uncertainty_mode": "user_only"
        }))
        .unwrap();
        let csv_rep = handle_exp_compare(&root, &csv_body).unwrap();
        assert_eq!(csv_rep.format, "csv_spectrum");
        assert_eq!(csv_rep.n_free_params, 0);
        assert!(csv_rep.normalization_description.contains("none"));
        assert!(csv_rep.chi2 < 1e-12);
        assert!(csv_rep.residuals.iter().all(|r| r.abs() < 1e-12));

        // 2. /api/exp-compare with binary ORTEC .chn (base64)
        let mut chn = vec![0u8; 32 + 10 * 4 + 512];
        chn[0..2].copy_from_slice(&(-1i16).to_le_bytes());
        chn[12..16].copy_from_slice(&15_000u32.to_le_bytes());
        chn[30..32].copy_from_slice(&10u16.to_le_bytes());
        let chn_counts = [0u32, 0, 20, 50, 100, 50, 20, 0, 0, 0];
        for (i, &c) in chn_counts.iter().enumerate() {
            chn[32 + i * 4..36 + i * 4].copy_from_slice(&c.to_le_bytes());
        }
        let tr = 32 + 10 * 4;
        chn[tr..tr + 2].copy_from_slice(&(-102i16).to_le_bytes());
        chn[tr + 4..tr + 8].copy_from_slice(&0.0f32.to_le_bytes());
        chn[tr + 8..tr + 12].copy_from_slice(&10.0f32.to_le_bytes());
        let chn_b64 = encode_b64(&chn);

        let chn_body = serde_json::to_vec(&serde_json::json!({
            "sim_x": [0.0, 10.0, 20.0, 30.0, 40.0, 50.0, 60.0, 70.0, 80.0, 90.0],
            "sim_counts": [0.0, 0.0, 20.0, 50.0, 100.0, 50.0, 20.0, 0.0, 0.0, 0.0],
            "exp_base64": chn_b64,
            "file_name": "lab.chn",
            "normalization": "area"
        }))
        .unwrap();
        let chn_rep = handle_exp_compare(&root, &chn_body).unwrap();
        assert_eq!(chn_rep.format, "ortec_chn");
        assert_eq!(chn_rep.n_free_params, 1);
        assert!(chn_rep.chi2 < 1e-12);
        assert!(chn_rep.d_position.unwrap().abs() < 1e-9);
        assert!(chn_rep.d_fwhm.unwrap().abs() < 1e-9);

        // 3. /api/exp-compare with ANSI N42.42 XML
        let n42 = r#"<RadInstrumentData>
            <EnergyCalibration id="ec"><CoefficientValues>0 10</CoefficientValues></EnergyCalibration>
            <Spectrum energyCalibrationReference="ec">
                <LiveTimeDuration>PT300S</LiveTimeDuration>
                <ChannelData>0 0 20 50 100 50 20 0 0 0</ChannelData>
            </Spectrum>
        </RadInstrumentData>"#;
        let n42_body = serde_json::to_vec(&serde_json::json!({
            "sim_x": [0.0, 10.0, 20.0, 30.0, 40.0, 50.0, 60.0, 70.0, 80.0, 90.0],
            "sim_counts": [0.0, 0.0, 40.0, 100.0, 200.0, 100.0, 40.0, 0.0, 0.0, 0.0],
            "exp_text": n42,
            "file_name": "lab.n42",
            "normalization": "live_time",
            "sim_live_time_s": 600.0
        }))
        .unwrap();
        let n42_rep = handle_exp_compare(&root, &n42_body).unwrap();
        assert_eq!(n42_rep.format, "n42");
        assert_eq!(n42_rep.n_free_params, 0);
        assert!((n42_rep.scale_factor - 0.5).abs() < 1e-12);
        assert!(n42_rep.chi2 < 1e-12);

        // 4. /api/exp-compare with CSV waveform
        let wf_body = serde_json::to_vec(&serde_json::json!({
            "sim_x": [0.0, 1.0, 2.0, 3.0, 4.0],
            "sim_counts": [0.0, 50.0, 102.0, 50.0, 0.0],
            "exp_text": "t_ns,ch1_mv,sigma_mv\n0,0,1\n1,50,1\n2,100,1\n3,50,1\n4,0,1\n",
            "file_name": "scope.csv",
            "normalization": "none"
        }))
        .unwrap();
        let wf_rep = handle_exp_compare(&root, &wf_body).unwrap();
        assert_eq!(wf_rep.format, "csv_waveform");
        assert!((wf_rep.chi2 - 4.0).abs() < 1e-12);
        assert_eq!(wf_rep.dof, 5);

        // 5. /api/exp-compare rejects empty, NaN, negative counts without panic
        for bad in [
            serde_json::json!({"sim_x":[0,1],"sim_counts":[1,2],"exp_text":""}),
            serde_json::json!({"sim_x":[0,1],"sim_counts":[1,2],"exp_text":"e,counts\n0,NaN\n1,2\n"}),
            serde_json::json!({"sim_x":[0,1],"sim_counts":[1,2],"exp_text":"e,counts\n0,-5\n1,2\n"}),
        ] {
            let b = serde_json::to_vec(&bad).unwrap();
            assert!(handle_exp_compare(&root, &b).is_err(), "{bad}");
        }

        // 6. /api/user-compare accepts binary .chn via content_base64 and .n42 via content
        let setup =
            serde_json::json!({"crystal":"LYSO","sensor":"SiPM","bias_v":29.5,"temperature_c":21});
        let uc_chn = serde_json::to_vec(&serde_json::json!({
            "file_name": "lab.chn",
            "content_base64": chn_b64,
            "setup": setup,
            "run_id": ""
        }))
        .unwrap();
        assert!(handle_user_compare(&root, &uc_chn).unwrap().gate.open);

        let uc_n42 = serde_json::to_vec(&serde_json::json!({
            "file_name": "lab.n42",
            "content": n42,
            "setup": setup,
            "run_id": ""
        }))
        .unwrap();
        assert!(handle_user_compare(&root, &uc_n42).unwrap().gate.open);

        // 7. /api/upload-file validates .chn and .n42 spectra and refuses corrupt files
        let tmp = std::env::temp_dir().join(format!("df_mw1_upload_{}", std::process::id()));
        let _ = fs::remove_dir_all(&tmp);
        fs::create_dir_all(&tmp).unwrap();
        let up_chn = upload(&tmp, "lab.chn", &chn).unwrap();
        assert_eq!(up_chn.kind, "spectrum");
        let up_n42 = upload(&tmp, "lab.n42", n42.as_bytes()).unwrap();
        assert_eq!(up_n42.kind, "spectrum");
        assert!(upload(&tmp, "bad.chn", &[0u8; 16]).is_err());
        assert!(upload(&tmp, "bad.n42", b"<broken").is_err());
        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn exp_compare_separates_calibration_and_validation_by_sha256() {
        let tmp = std::env::temp_dir().join(format!("df_mw2_exp_split_{}", std::process::id()));
        let _ = fs::remove_dir_all(&tmp);
        fs::create_dir_all(&tmp).unwrap();

        let sim_x = [10.0, 20.0, 30.0, 40.0, 50.0];
        let sim_counts = [0.0, 50.0, 100.0, 50.0, 0.0];
        let csv_a = "energy [keV],counts\n10,0\n20,50\n30,100\n40,50\n50,0\n";
        let csv_b = "energy [keV],counts\n10,0\n20,48\n30,104\n40,48\n50,0\n";
        let csv_c = "energy [keV],counts\n10,0\n20,52\n30,96\n40,52\n50,0\n";

        let post = |payload: serde_json::Value| -> serde_json::Value {
            let body = serde_json::to_vec(&payload).unwrap();
            let resp = workbench_route("POST", "/api/exp-compare", &body, &tmp)
                .expect("route /api/exp-compare");
            assert_eq!(resp.code, 200, "{}", String::from_utf8_lossy(&resp.body));
            serde_json::from_slice(&resp.body).unwrap()
        };

        // 1. File A marked as "ayar" (calibration)
        let a_cal = post(serde_json::json!({
            "sim_x": sim_x,
            "sim_counts": sim_counts,
            "exp_text": csv_a,
            "file_name": "meas_ayar.csv",
            "normalization": "none",
            "dataset_role": "ayar"
        }));
        let sha_a = a_cal["dataset_sha256"].as_str().unwrap().to_string();
        assert_eq!(sha_a.len(), 64);
        assert_eq!(a_cal["dataset_role"], "calibration");
        assert_eq!(a_cal["dataset_role_label"], "ayar");
        assert_eq!(a_cal["independent_validation"], false);
        assert!(a_cal["validation_label"].is_null());
        assert_eq!(a_cal["leakage_detected"], false);
        assert!(a_cal["warnings"].as_array().unwrap().is_empty());

        // 2. Distinct file B marked as "sınama" (validation) -> labelled "bağımsız sınama"
        let b_val = post(serde_json::json!({
            "sim_x": sim_x,
            "sim_counts": sim_counts,
            "exp_text": csv_b,
            "file_name": "meas_sinama.csv",
            "normalization": "none",
            "dataset_role": "sınama"
        }));
        assert_ne!(b_val["dataset_sha256"].as_str().unwrap(), sha_a);
        assert_eq!(b_val["dataset_role"], "validation");
        assert_eq!(b_val["dataset_role_label"], "sınama");
        assert_eq!(b_val["independent_validation"], true);
        assert_eq!(b_val["validation_label"], "bağımsız sınama");
        assert_eq!(b_val["leakage_detected"], false);
        assert!(b_val["warnings"].as_array().unwrap().is_empty());
        assert!(b_val["summary"]
            .as_str()
            .unwrap()
            .contains("bağımsız sınama"));

        // 3. Same file A (under a DIFFERENT file name!) marked as "sınama" -> explicit warning, NOT labelled "bağımsız sınama"
        let a_val = post(serde_json::json!({
            "sim_x": sim_x,
            "sim_counts": sim_counts,
            "exp_text": csv_a,
            "file_name": "totally_different_name.csv",
            "normalization": "none",
            "dataset_role": "sınama"
        }));
        assert_eq!(a_val["dataset_sha256"], sha_a);
        assert_eq!(a_val["dataset_role"], "validation");
        assert_eq!(a_val["dataset_role_label"], "sınama");
        assert_eq!(a_val["independent_validation"], false);
        assert!(a_val["validation_label"].is_null());
        assert_eq!(a_val["leakage_detected"], true);
        assert_eq!(a_val["split_audit"]["prior_calibration_uses"], 1);
        let warns = a_val["warnings"].as_array().unwrap();
        assert!(!warns.is_empty());
        assert!(warns[0].as_str().unwrap().contains("UYARI:"));
        assert!(warns[0].as_str().unwrap().contains(&sha_a));
        let summary_a = a_val["summary"].as_str().unwrap();
        assert!(summary_a.contains("UYARI:"));
        assert!(
            !summary_a.contains("bağımsız sınama"),
            "contaminated summary must not carry independent validation label: {summary_a}"
        );

        // 4. Reverse order on binary ORTEC .chn: validation first (independent), then calibration (leakage), then validation again (contaminated)
        let mut chn = vec![0u8; 32 + 5 * 4 + 512];
        chn[0..2].copy_from_slice(&(-1i16).to_le_bytes());
        chn[30..32].copy_from_slice(&5u16.to_le_bytes());
        for (i, &c) in [0u32, 50, 100, 50, 0].iter().enumerate() {
            chn[32 + i * 4..36 + i * 4].copy_from_slice(&c.to_le_bytes());
        }
        let tr = 32 + 5 * 4;
        chn[tr..tr + 2].copy_from_slice(&(-102i16).to_le_bytes());
        chn[tr + 4..tr + 8].copy_from_slice(&10.0f32.to_le_bytes());
        chn[tr + 8..tr + 12].copy_from_slice(&10.0f32.to_le_bytes());
        let chn_b64: String = {
            const T: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
            let mut o = String::new();
            for chunk in chn.chunks(3) {
                let n = (chunk[0] as u32) << 16
                    | (*chunk.get(1).unwrap_or(&0) as u32) << 8
                    | *chunk.get(2).unwrap_or(&0) as u32;
                for i in 0..4 {
                    if i <= chunk.len() {
                        o.push(T[(n >> (18 - 6 * i) & 63) as usize] as char);
                    } else {
                        o.push('=');
                    }
                }
            }
            o
        };
        let chn_val1 = post(serde_json::json!({
            "sim_x": sim_x,
            "sim_counts": sim_counts,
            "exp_base64": chn_b64,
            "file_name": "run1.chn",
            "normalization": "none",
            "dataset_role": "validation"
        }));
        assert_eq!(chn_val1["independent_validation"], true);
        assert_eq!(chn_val1["validation_label"], "bağımsız sınama");

        let chn_cal = post(serde_json::json!({
            "sim_x": sim_x,
            "sim_counts": sim_counts,
            "exp_base64": chn_b64,
            "file_name": "run1_cal.chn",
            "normalization": "none",
            "dataset_role": "calibration"
        }));
        assert_eq!(chn_cal["leakage_detected"], true);
        assert_eq!(chn_cal["independent_validation"], false);
        assert!(chn_cal["validation_label"].is_null());
        assert!(!chn_cal["warnings"].as_array().unwrap().is_empty());

        let chn_val2 = post(serde_json::json!({
            "sim_x": sim_x,
            "sim_counts": sim_counts,
            "exp_base64": chn_b64,
            "file_name": "run1_retest.chn",
            "normalization": "none",
            "dataset_role": "sinama"
        }));
        assert_eq!(chn_val2["leakage_detected"], true);
        assert_eq!(chn_val2["independent_validation"], false);
        assert!(chn_val2["validation_label"].is_null());

        // 5. Explicit calibration_sha256s detects leakage even in a fresh study_id scope
        let sha_c = sha256_bytes(csv_c.as_bytes());
        let c_explicit = post(serde_json::json!({
            "sim_x": sim_x,
            "sim_counts": sim_counts,
            "exp_text": csv_c,
            "file_name": "c.csv",
            "normalization": "none",
            "dataset_role": "sınama",
            "study_id": "fresh_scope",
            "calibration_sha256s": [sha_c.to_uppercase()]
        }));
        assert_eq!(c_explicit["leakage_detected"], true);
        assert_eq!(c_explicit["independent_validation"], false);
        assert!(c_explicit["validation_label"].is_null());
        assert!(!c_explicit["warnings"].as_array().unwrap().is_empty());

        // 6. Synthetic file marked as "sınama" must NOT be labelled "bağımsız sınama"
        let syn_csv = "# SYNTHETIC NOT A MEASUREMENT\nenergy [keV],counts\n10,0\n20,50\n30,100\n40,50\n50,0\n";
        let syn_val = post(serde_json::json!({
            "sim_x": sim_x,
            "sim_counts": sim_counts,
            "exp_text": syn_csv,
            "file_name": "syn.csv",
            "normalization": "none",
            "dataset_role": "sınama",
            "study_id": "syn_scope"
        }));
        assert_eq!(syn_val["independent_validation"], false);
        assert!(syn_val["validation_label"].is_null());
        assert!(!syn_val["warnings"].as_array().unwrap().is_empty());

        // 7. Legacy request without dataset_role keeps backward compatibility and never claims independent validation
        let legacy = post(serde_json::json!({
            "sim_x": sim_x,
            "sim_counts": sim_counts,
            "exp_text": csv_b,
            "file_name": "legacy.csv",
            "normalization": "none"
        }));
        assert!(legacy["dataset_role"].is_null());
        assert!(legacy["validation_label"].is_null());
        assert_eq!(legacy["independent_validation"], false);
        assert_eq!(legacy["leakage_detected"], false);
        assert!(legacy["split_audit"].is_null());
        assert_eq!(legacy["dataset_sha256"].as_str().unwrap().len(), 64);

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn user_compare_separates_calibration_and_validation_by_sha256() {
        let tmp = std::env::temp_dir().join(format!("df_mw2_user_split_{}", std::process::id()));
        let _ = fs::remove_dir_all(&tmp);

        // Deterministic events.csv for three run IDs
        let mut seed = 12345u64;
        let mut next_u = || {
            seed = seed
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            (seed >> 11) as f64 / (1u64 << 53) as f64
        };
        let mut events_csv = String::from("peak_mv\n");
        for _ in 0..4_000 {
            let v = if next_u() < 0.4 {
                let g: f64 = (0..12).map(|_| next_u()).sum::<f64>() - 6.0;
                100.0 + 3.5 * g
            } else {
                70.0 * next_u()
            };
            events_csv.push_str(&format!("{v:.4}\n"));
        }
        for rid in ["run_cal_a", "run_val_b", "run_val_a"] {
            let rdir = tmp.join("runs").join(rid);
            fs::create_dir_all(&rdir).unwrap();
            fs::write(rdir.join("events.csv"), &events_csv).unwrap();
        }

        let build_spec = |shift: f64| -> String {
            let mut s = String::from("energy [keV],counts\n");
            for ch in 0..120 {
                let x = ch as f64 * 5.0;
                let g = 400.0 * (-0.5 * ((x - (300.0 + shift)) / 18.0).powi(2)).exp();
                let bg = if x < 240.0 { 40.0 } else { 2.0 };
                s.push_str(&format!("{x:.1},{:.0}\n", (g + bg).round()));
            }
            s
        };
        let csv_a = build_spec(0.0);
        let csv_b = build_spec(12.0);
        let setup =
            serde_json::json!({"crystal":"LYSO","sensor":"SiPM","bias_v":29.5,"temperature_c":21});

        let post = |payload: serde_json::Value| -> serde_json::Value {
            let body = serde_json::to_vec(&payload).unwrap();
            let resp = workbench_route("POST", "/api/user-compare", &body, &tmp)
                .expect("route /api/user-compare");
            assert_eq!(resp.code, 200, "{}", String::from_utf8_lossy(&resp.body));
            serde_json::from_slice(&resp.body).unwrap()
        };

        // 1. A marked as "ayar"
        let r_cal = post(serde_json::json!({
            "file_name": "lab_a.csv",
            "content": csv_a,
            "setup": setup,
            "run_id": "run_cal_a",
            "dataset_role": "ayar"
        }));
        let sha_a = r_cal["dataset_sha256"].as_str().unwrap().to_string();
        assert_eq!(r_cal["gate"]["open"], true);
        assert_eq!(r_cal["dataset_role"], "calibration");
        assert_eq!(r_cal["dataset_role_label"], "ayar");
        assert_eq!(r_cal["independent_validation"], false);
        assert!(r_cal["validation_label"].is_null());
        assert_eq!(r_cal["leakage_detected"], false);

        // 2. B marked as "sınama" -> independent validation
        let r_val_b = post(serde_json::json!({
            "file_name": "lab_b.csv",
            "content": csv_b,
            "setup": setup,
            "run_id": "run_val_b",
            "dataset_role": "sınama"
        }));
        assert_eq!(r_val_b["independent_validation"], true);
        assert_eq!(r_val_b["validation_label"], "bağımsız sınama");
        assert_eq!(r_val_b["leakage_detected"], false);
        let md_b =
            fs::read_to_string(tmp.join("calibration/reports/user/run_val_b/report.md")).unwrap();
        assert!(md_b.contains("bağımsız sınama"));

        // 3. Same content as A (renamed) marked as "sınama" -> warning, NOT "bağımsız sınama"
        let r_val_a = post(serde_json::json!({
            "file_name": "lab_a_renamed.csv",
            "content": csv_a,
            "setup": setup,
            "run_id": "run_val_a",
            "dataset_role": "sınama"
        }));
        assert_eq!(r_val_a["dataset_sha256"], sha_a);
        assert_eq!(r_val_a["independent_validation"], false);
        assert!(r_val_a["validation_label"].is_null());
        assert_eq!(r_val_a["leakage_detected"], true);
        assert!(r_val_a["warnings"][0].as_str().unwrap().contains(&sha_a));
        let md_a =
            fs::read_to_string(tmp.join("calibration/reports/user/run_val_a/report.md")).unwrap();
        assert!(md_a.contains("UYARI:"));
        assert!(md_a.contains(&sha_a));
        assert!(!md_a.contains("bağımsız sınama"));
        let import_json: serde_json::Value = serde_json::from_str(
            &fs::read_to_string(tmp.join("calibration/reports/user/run_val_a/user_import.json"))
                .unwrap(),
        )
        .unwrap();
        assert_eq!(import_json["leakage_detected"], true);
        assert!(import_json["validation_label"].is_null());

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn compare_endpoints_reject_malformed_split_and_bad_requests() {
        let tmp = std::env::temp_dir().join(format!("df_mw2_bad_req_{}", std::process::id()));
        let _ = fs::remove_dir_all(&tmp);
        fs::create_dir_all(&tmp).unwrap();

        let sim_x = [10.0, 20.0, 30.0, 40.0, 50.0];
        let sim_counts = [0.0, 50.0, 100.0, 50.0, 0.0];
        let ok_csv = "energy [keV],counts\n10,0\n20,50\n30,100\n40,50\n50,0\n";
        let valid_sha = "0".repeat(64);
        let long_study = "s".repeat(65);
        let bad_hex_sha = "z".repeat(64);

        let exp_bad_payloads = [
            // Invalid dataset_role values and wrong types
            serde_json::json!({"sim_x":sim_x,"sim_counts":sim_counts,"exp_text":ok_csv,"dataset_role":""}),
            serde_json::json!({"sim_x":sim_x,"sim_counts":sim_counts,"exp_text":ok_csv,"dataset_role":"   "}),
            serde_json::json!({"sim_x":sim_x,"sim_counts":sim_counts,"exp_text":ok_csv,"dataset_role":"bilinmeyen"}),
            serde_json::json!({"sim_x":sim_x,"sim_counts":sim_counts,"exp_text":ok_csv,"dataset_role":"both"}),
            serde_json::json!({"sim_x":sim_x,"sim_counts":sim_counts,"exp_text":ok_csv,"dataset_role":123}),
            serde_json::json!({"sim_x":sim_x,"sim_counts":sim_counts,"exp_text":ok_csv,"dataset_role":true}),
            serde_json::json!({"sim_x":sim_x,"sim_counts":sim_counts,"exp_text":ok_csv,"dataset_role":[]}),
            // Invalid study_id values (traversal / empty / too long)
            serde_json::json!({"sim_x":sim_x,"sim_counts":sim_counts,"exp_text":ok_csv,"dataset_role":"ayar","study_id":""}),
            serde_json::json!({"sim_x":sim_x,"sim_counts":sim_counts,"exp_text":ok_csv,"dataset_role":"ayar","study_id":"../escape"}),
            serde_json::json!({"sim_x":sim_x,"sim_counts":sim_counts,"exp_text":ok_csv,"dataset_role":"ayar","study_id":"a/b"}),
            serde_json::json!({"sim_x":sim_x,"sim_counts":sim_counts,"exp_text":ok_csv,"dataset_role":"ayar","study_id":long_study}),
            // Invalid calibration_sha256s and calibration_sha256s without dataset_role
            serde_json::json!({"sim_x":sim_x,"sim_counts":sim_counts,"exp_text":ok_csv,"dataset_role":"sınama","calibration_sha256s":["abcd"]}),
            serde_json::json!({"sim_x":sim_x,"sim_counts":sim_counts,"exp_text":ok_csv,"dataset_role":"sınama","calibration_sha256s":[bad_hex_sha]}),
            serde_json::json!({"sim_x":sim_x,"sim_counts":sim_counts,"exp_text":ok_csv,"dataset_role":"sınama","calibration_sha256s":[""]}),
            serde_json::json!({"sim_x":sim_x,"sim_counts":sim_counts,"exp_text":ok_csv,"calibration_sha256s":[valid_sha]}),
            // Malformed measurement / normalization / base64 payloads
            serde_json::json!({"sim_x":sim_x,"sim_counts":sim_counts,"exp_text":ok_csv,"dataset_role":"ayar","normalization":"magic"}),
            serde_json::json!({"sim_x":sim_x,"sim_counts":sim_counts,"exp_text":ok_csv,"dataset_role":"ayar","uncertainty_mode":"guess"}),
            serde_json::json!({"sim_x":sim_x,"sim_counts":sim_counts,"exp_base64":"!!!bad!!!","dataset_role":"ayar"}),
            serde_json::json!({"sim_x":sim_x,"sim_counts":sim_counts,"dataset_role":"ayar"}),
            serde_json::json!({"sim_x":sim_x,"sim_counts":[1.0],"exp_text":ok_csv,"dataset_role":"ayar"}),
            serde_json::json!({"sim_x":sim_x,"sim_counts":sim_counts,"exp_text":"e,counts\n10,-1\n20,5\n","dataset_role":"ayar"}),
        ];

        for bad in &exp_bad_payloads {
            let body = serde_json::to_vec(bad).unwrap();
            let resp = workbench_route("POST", "/api/exp-compare", &body, &tmp)
                .expect("route /api/exp-compare");
            assert_eq!(resp.code, 400, "expected 400 for {bad}");
            let v: serde_json::Value = serde_json::from_slice(&resp.body).unwrap();
            assert_eq!(v["ok"], false, "expected ok=false for {bad}");
        }

        let setup =
            serde_json::json!({"crystal":"LYSO","sensor":"SiPM","bias_v":29.5,"temperature_c":21});
        let ok_user_csv =
            "energy [keV],counts\n0,1\n1,2\n2,3\n3,4\n4,5\n5,6\n6,7\n7,8\n8,9\n9,10\n";
        let user_bad_payloads = [
            serde_json::json!({"file_name":"u.csv","content":ok_user_csv,"setup":setup,"run_id":"","dataset_role":""}),
            serde_json::json!({"file_name":"u.csv","content":ok_user_csv,"setup":setup,"run_id":"","dataset_role":"unknown"}),
            serde_json::json!({"file_name":"u.csv","content":ok_user_csv,"setup":setup,"run_id":"","dataset_role":42}),
            serde_json::json!({"file_name":"u.csv","content":ok_user_csv,"setup":setup,"run_id":"","dataset_role":"sınama","study_id":"../bad"}),
            serde_json::json!({"file_name":"u.csv","content":ok_user_csv,"setup":setup,"run_id":"","dataset_role":"sınama","calibration_sha256s":["not-hex"]}),
            serde_json::json!({"file_name":"u.csv","content":ok_user_csv,"setup":setup,"run_id":"","calibration_sha256s":[valid_sha]}),
            serde_json::json!({"file_name":"u.chn","content_base64":"!!!","setup":setup,"run_id":"","dataset_role":"ayar"}),
            serde_json::json!({"file_name":"u.csv","content":ok_user_csv,"setup":setup,"run_id":"../escape","dataset_role":"ayar"}),
        ];

        for bad in &user_bad_payloads {
            let body = serde_json::to_vec(bad).unwrap();
            let resp = workbench_route("POST", "/api/user-compare", &body, &tmp)
                .expect("route /api/user-compare");
            assert_eq!(resp.code, 400, "expected 400 for {bad}");
            let v: serde_json::Value = serde_json::from_slice(&resp.body).unwrap();
            assert_eq!(v["ok"], false, "expected ok=false for {bad}");
        }

        // Raw broken JSON strings on both endpoints
        for raw in ["", "{", "null", "[]", "{\"dataset_role\":"] {
            for ep in ["/api/exp-compare", "/api/user-compare"] {
                let resp = workbench_route("POST", ep, raw.as_bytes(), &tmp).unwrap();
                assert_eq!(resp.code, 400, "{ep} raw={raw:?}");
            }
        }

        // None of the malformed requests may touch or create the split ledger
        assert!(
            !tmp.join(df_calib::split::SPLIT_LEDGER).exists(),
            "malformed requests must never write to the dataset split ledger"
        );
        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn split_hardening_cross_study_corrupt_and_unreadable_ledger() {
        let tmp = std::env::temp_dir().join(format!("df_dz1_split_api_{}", std::process::id()));
        let _ = fs::remove_dir_all(&tmp);
        fs::create_dir_all(&tmp).unwrap();

        let sim_x = [10.0, 20.0, 30.0, 40.0, 50.0];
        let sim_counts = [0.0, 50.0, 100.0, 50.0, 0.0];
        let csv_a = "energy [keV],counts\n10,0\n20,50\n30,100\n40,50\n50,0\n";
        let csv_b = "energy [keV],counts\n10,0\n20,45\n30,110\n40,45\n50,0\n";

        // 1. Calibrate csv_a under study_cal_x
        let cal_body = serde_json::to_vec(&serde_json::json!({
            "sim_x": sim_x,
            "sim_counts": sim_counts,
            "exp_text": csv_a,
            "file_name": "a.csv",
            "normalization": "none",
            "dataset_role": "ayar",
            "study_id": "study_cal_x"
        }))
        .unwrap();
        let cal_resp = workbench_route("POST", "/api/exp-compare", &cal_body, &tmp).unwrap();
        assert_eq!(cal_resp.code, 200);

        // 2. Validate csv_a under a different study_id -> leakage detected, names study_cal_x, no independent label
        let val_body = serde_json::to_vec(&serde_json::json!({
            "sim_x": sim_x,
            "sim_counts": sim_counts,
            "exp_text": csv_a,
            "file_name": "a_val.csv",
            "normalization": "none",
            "dataset_role": "sınama",
            "study_id": "study_val_y"
        }))
        .unwrap();
        let val_resp = workbench_route("POST", "/api/exp-compare", &val_body, &tmp).unwrap();
        assert_eq!(val_resp.code, 200);
        let val_json: serde_json::Value = serde_json::from_slice(&val_resp.body).unwrap();
        assert_eq!(val_json["leakage_detected"], true);
        assert_eq!(val_json["independent_validation"], false);
        assert!(val_json["validation_label"].is_null());
        let warnings = val_json["warnings"].as_array().unwrap();
        let names_prior = warnings
            .iter()
            .any(|w| w.as_str().unwrap_or("").contains("study_cal_x"));
        assert!(names_prior, "expected study_cal_x in {warnings:?}");
        let val_summary = val_json["summary"].as_str().unwrap();
        assert!(!val_summary.contains("bağımsız sınama"));

        // 3. Corrupt JSONL line in ledger withholds independent validation label and warns
        let ledger_path = tmp.join(df_calib::split::SPLIT_LEDGER);
        let mut ledger_txt = fs::read_to_string(&ledger_path).unwrap();
        ledger_txt.push_str("{corrupt_line\n");
        fs::write(&ledger_path, ledger_txt).unwrap();

        let b_body = serde_json::to_vec(&serde_json::json!({
            "sim_x": sim_x,
            "sim_counts": sim_counts,
            "exp_text": csv_b,
            "file_name": "b.csv",
            "normalization": "none",
            "dataset_role": "sınama",
            "study_id": "study_val_z"
        }))
        .unwrap();
        let b_resp = workbench_route("POST", "/api/exp-compare", &b_body, &tmp).unwrap();
        assert_eq!(b_resp.code, 200);
        let b_json: serde_json::Value = serde_json::from_slice(&b_resp.body).unwrap();
        assert_eq!(b_json["independent_validation"], false);
        assert!(b_json["validation_label"].is_null());
        let b_warnings = b_json["warnings"].as_array().unwrap();
        let has_corrupt_warn = b_warnings
            .iter()
            .any(|w| w.as_str().unwrap_or("").contains("bozuk JSONL"));
        assert!(
            has_corrupt_warn,
            "expected corrupt JSONL warning: {b_warnings:?}"
        );
        let b_summary = b_json["summary"].as_str().unwrap();
        assert!(!b_summary.contains("bağımsız sınama"));

        // 4. Unreadable ledger (invalid UTF-8 bytes) fails explicitly instead of treating ledger as empty
        fs::write(&ledger_path, [0xff_u8, 0xfe, 0xfd]).unwrap();
        let err_resp = workbench_route("POST", "/api/exp-compare", &b_body, &tmp).unwrap();
        assert_eq!(err_resp.code, 400);
        let err_json: serde_json::Value = serde_json::from_slice(&err_resp.body).unwrap();
        assert_eq!(err_json["ok"], false);

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn comparison_report_exports_json_and_html_with_provenance_and_blocks_xss() {
        let tmp = std::env::temp_dir().join(format!("df_mw4_report_{}", std::process::id()));
        let _ = fs::remove_dir_all(&tmp);

        // Build an archived simulation run with events.csv, project.dfproj.json, and manifest.json
        let mut seed = 777u64;
        let mut next_u = || {
            seed = seed
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            (seed >> 11) as f64 / (1u64 << 53) as f64
        };
        let mut events_csv = String::from("peak_mv\n");
        for _ in 0..4_000 {
            let v = if next_u() < 0.42 {
                let g: f64 = (0..12).map(|_| next_u()).sum::<f64>() - 6.0;
                100.0 + 3.4 * g
            } else {
                70.0 * next_u()
            };
            events_csv.push_str(&format!("{v:.4}\n"));
        }
        let proj_json = serde_json::json!({
            "name": "LYSO Bench Study",
            "source": { "seed": 20261223u64, "events": 4000 }
        })
        .to_string();
        let manifest_json = serde_json::json!({
            "df_version": "1.0.3",
            "project_name": "LYSO Bench Study"
        })
        .to_string();
        let rdir = tmp.join("runs").join("run_mw4");
        fs::create_dir_all(&rdir).unwrap();
        fs::write(rdir.join("events.csv"), &events_csv).unwrap();
        fs::write(rdir.join("project.dfproj.json"), &proj_json).unwrap();
        fs::write(rdir.join("manifest.json"), &manifest_json).unwrap();

        let expected_events_sha = sha256_bytes(events_csv.as_bytes());
        let expected_proj_sha = sha256_bytes(proj_json.as_bytes());

        let mut meas_csv = String::from("energy [keV],counts\n");
        for ch in 0..120 {
            let x = ch as f64 * 5.0;
            let g = 400.0 * (-0.5 * ((x - 300.0) / 18.0).powi(2)).exp();
            let bg = if x < 240.0 { 40.0 } else { 2.0 };
            meas_csv.push_str(&format!("{x:.1},{:.0}\n", (g + bg).round()));
        }
        let expected_meas_sha = sha256_bytes(meas_csv.as_bytes());

        // 1. Run /api/user-compare as clean independent validation ("sınama")
        let uc_body = serde_json::to_vec(&serde_json::json!({
            "file_name": "bench_val.csv",
            "content": meas_csv,
            "setup": {
                "crystal": "LYSO 3x3x20 mm",
                "sensor": "SiPM 6 mm",
                "bias_v": 29.5,
                "temperature_c": 21.0,
                "electronics": "Fast TIA"
            },
            "run_id": "run_mw4",
            "normalization": "area",
            "align_photopeak": true,
            "dataset_role": "sınama",
            "study_id": "mw4_study"
        }))
        .unwrap();
        let uc_resp = workbench_route("POST", "/api/user-compare", &uc_body, &tmp).unwrap();
        assert_eq!(
            uc_resp.code,
            200,
            "{}",
            String::from_utf8_lossy(&uc_resp.body)
        );
        let uc_val: serde_json::Value = serde_json::from_slice(&uc_resp.body).unwrap();
        let rep_obj = uc_val["comparison_report"].clone();
        assert_eq!(
            rep_obj["schema"],
            df_calib::report::COMPARISON_REPORT_SCHEMA
        );
        assert_eq!(
            rep_obj["version"]["detforge_version"],
            df_core::version::VERSION
        );
        assert_eq!(rep_obj["version"]["run_version"], "1.0.3");
        assert_eq!(rep_obj["inputs"]["simulation_seed"], 20261223u64);
        assert_eq!(rep_obj["split"]["independent_validation"], true);
        assert_eq!(rep_obj["split"]["validation_label"], "bağımsız sınama");

        // Verify disk files were written with full SHA-256 provenance
        let report_dir = tmp.join("calibration/reports/user/run_mw4");
        let disk_json = fs::read_to_string(report_dir.join("comparison_report.json")).unwrap();
        let disk_html = fs::read_to_string(report_dir.join("comparison_report.html")).unwrap();
        for sha in [&expected_meas_sha, &expected_events_sha, &expected_proj_sha] {
            assert!(disk_json.contains(sha), "disk JSON missing sha {sha}");
            assert!(disk_html.contains(sha), "disk HTML missing sha {sha}");
        }

        // Count ledger lines before export to verify export does not pollute the split ledger
        let ledger_path = tmp.join(df_calib::split::SPLIT_LEDGER);
        let ledger_lines_before = fs::read_to_string(&ledger_path).unwrap().lines().count();

        // 2. Export JSON via POST /api/comparison-report
        let exp_json_req = serde_json::to_vec(&serde_json::json!({
            "format": "json",
            "report": rep_obj,
            "notes": "Bench export note"
        }))
        .unwrap();
        let exp_json_resp =
            workbench_route("POST", "/api/comparison-report", &exp_json_req, &tmp).unwrap();
        assert_eq!(exp_json_resp.code, 200);
        assert_eq!(
            exp_json_resp.content_type,
            "application/json; charset=utf-8"
        );
        let exported: df_calib::report::ComparisonReport =
            serde_json::from_slice(&exp_json_resp.body).unwrap();
        assert_eq!(exported.files.len(), 3);
        assert!(exported.metrics.as_ref().unwrap().chi2_ndf.is_some());
        assert!(exported.peaks.as_ref().unwrap().d_position.is_some());
        assert!(exported.peaks.as_ref().unwrap().d_fwhm.is_some());
        assert_eq!(exported.notes.as_deref(), Some("Bench export note"));
        let exp_ts = exported.exported_unix_s.expect("exported_unix_s");
        assert!(exp_ts >= exported.generated_unix_s);
        assert_eq!(
            exported.exporter_version.as_deref(),
            Some(df_calib::report::current_exporter_version().as_str())
        );

        // 3. Export HTML via POST /api/comparison-report with XSS payloads in user fields
        let xss_req = serde_json::to_vec(&serde_json::json!({
            "format": "html",
            "file_name": "evil_<img src=x onerror=alert(1)>.csv",
            "content": meas_csv,
            "setup": {
                "crystal": "<script>alert('crystal')</script>",
                "sensor": "\"><img src=x onerror=\"alert('sensor')\">",
                "bias_v": 29.5,
                "temperature_c": 21.0,
                "electronics": "'><svg onload=alert('elec')>"
            },
            "run_id": "run_mw4",
            "dataset_role": "sınama",
            "study_id": "mw4_study",
            "title": "</title><script>alert('title')</script>",
            "notes": "<iframe src=\"javascript:alert('note')\"></iframe> & 'quote'",
            "warnings": ["<script>alert('warn')</script>"],
            "extra_inputs": {
                "<b onmouseover=\"alert('k')\">k</b>": "<script>alert('v')</script>"
            }
        }))
        .unwrap();
        let xss_resp = workbench_route("POST", "/api/comparison-report", &xss_req, &tmp).unwrap();
        assert_eq!(
            xss_resp.code,
            200,
            "{}",
            String::from_utf8_lossy(&xss_resp.body)
        );
        assert_eq!(xss_resp.content_type, "text/html; charset=utf-8");
        let html = String::from_utf8(xss_resp.body).unwrap();
        let lower = html.to_ascii_lowercase();
        assert!(html.starts_with("<!DOCTYPE html>"));
        for forbidden in [
            "<script",
            "</script>",
            "<img ",
            "<iframe",
            "<svg onload",
            "</title><script",
            "<b onmouseover",
        ] {
            assert!(
                !lower.contains(forbidden),
                "unescaped XSS token {forbidden:?} found in /api/comparison-report HTML"
            );
        }
        for escaped in [
            "&lt;script&gt;alert(&#39;crystal&#39;)&lt;/script&gt;",
            "&quot;&gt;&lt;img src=x onerror=&quot;alert(&#39;sensor&#39;)&quot;&gt;",
            "&#39;&gt;&lt;svg onload=alert(&#39;elec&#39;)&gt;",
            "&lt;/title&gt;&lt;script&gt;alert(&#39;title&#39;)&lt;/script&gt;",
            "&lt;iframe src=&quot;javascript:alert(&#39;note&#39;)&quot;&gt;&lt;/iframe&gt;",
            "&lt;script&gt;alert(&#39;warn&#39;)&lt;/script&gt;",
            &expected_meas_sha,
            &expected_events_sha,
            &expected_proj_sha,
        ] {
            assert!(
                html.contains(escaped),
                "missing escaped content {escaped:?}"
            );
        }

        assert!(
            html.contains("<code>user_notes</code>") && html.contains("kullanıcı beyanı"),
            "run_id export must place client extra_inputs under user_notes / kullanıcı beyanı"
        );

        // Export must NOT have mutated the split ledger
        let ledger_lines_after = fs::read_to_string(&ledger_path).unwrap().lines().count();
        assert_eq!(ledger_lines_before, ledger_lines_after);

        // 4. Reject invalid format / malformed JSON / traversal run_id with HTTP 400
        for bad in [
            serde_json::json!({ "format": "pdf", "report": rep_obj }),
            serde_json::json!({ "format": "", "report": rep_obj }),
            serde_json::json!({ "format": "html" }),
            serde_json::json!({
                "format": "html",
                "file_name": "a.csv",
                "content": meas_csv,
                "run_id": "../escape"
            }),
        ] {
            let b = serde_json::to_vec(&bad).unwrap();
            let r = workbench_route("POST", "/api/comparison-report", &b, &tmp).unwrap();
            assert_eq!(r.code, 400, "expected 400 for {bad}");
        }
        assert_eq!(
            workbench_route("POST", "/api/comparison-report", b"{bad", &tmp)
                .unwrap()
                .code,
            400
        );

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn comparison_report_rejects_client_tampering_and_forged_reports() {
        let tmp = std::env::temp_dir().join(format!("df_dz3_tamper_{}", std::process::id()));
        let _ = fs::remove_dir_all(&tmp);

        let mut seed = 4321u64;
        let mut next_u = || {
            seed = seed
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            (seed >> 11) as f64 / (1u64 << 53) as f64
        };
        let mut events_csv = String::from("peak_mv\n");
        for _ in 0..4_000 {
            let v = if next_u() < 0.42 {
                let g: f64 = (0..12).map(|_| next_u()).sum::<f64>() - 6.0;
                100.0 + 3.4 * g
            } else {
                70.0 * next_u()
            };
            events_csv.push_str(&format!("{v:.4}\n"));
        }
        for rid in ["run_dz3_syn", "run_dz3_cal", "run_dz3_leak"] {
            let rdir = tmp.join("runs").join(rid);
            fs::create_dir_all(&rdir).unwrap();
            fs::write(rdir.join("events.csv"), &events_csv).unwrap();
        }

        let mut body_csv = String::from("energy [keV],counts\n");
        for ch in 0..120 {
            let x = ch as f64 * 5.0;
            let g = 400.0 * (-0.5 * ((x - 300.0) / 18.0).powi(2)).exp();
            let bg = if x < 240.0 { 40.0 } else { 2.0 };
            body_csv.push_str(&format!("{x:.1},{:.0}\n", (g + bg).round()));
        }
        let synth_csv = format!("# SYNTHETIC NOT A MEASUREMENT\n{body_csv}");
        let setup = serde_json::json!({
            "crystal": "LYSO 3x3x20 mm",
            "sensor": "SiPM 6 mm",
            "bias_v": 29.5,
            "temperature_c": 21.0,
            "electronics": "Fast TIA"
        });

        let post_json = |path: &str, payload: &serde_json::Value| -> ApiResponse {
            let body = serde_json::to_vec(payload).unwrap();
            workbench_route("POST", path, &body, &tmp).expect("route must exist")
        };

        // Issue a synthetic comparison report via /api/user-compare.
        let syn_uc = post_json(
            "/api/user-compare",
            &serde_json::json!({
                "file_name": "synthetic_demo.csv",
                "content": synth_csv,
                "setup": setup,
                "run_id": "run_dz3_syn",
                "dataset_role": "sınama",
                "study_id": "dz3_s1"
            }),
        );
        assert_eq!(syn_uc.code, 200);
        let syn_val: serde_json::Value = serde_json::from_slice(&syn_uc.body).unwrap();
        let syn_rep = syn_val["comparison_report"].clone();
        assert_eq!(syn_rep["synthetic"], true);
        assert!(!syn_rep["warnings"].as_array().unwrap().is_empty());

        // Issue a leaked non-synthetic report (first ayar, then sınama -> leakage_detected = true).
        let cal_uc = post_json(
            "/api/user-compare",
            &serde_json::json!({
                "file_name": "real_a.csv",
                "content": body_csv,
                "setup": setup,
                "run_id": "run_dz3_cal",
                "dataset_role": "ayar",
                "study_id": "dz3_s2"
            }),
        );
        assert_eq!(cal_uc.code, 200);
        let leak_uc = post_json(
            "/api/user-compare",
            &serde_json::json!({
                "file_name": "real_a_val.csv",
                "content": body_csv,
                "setup": setup,
                "run_id": "run_dz3_leak",
                "dataset_role": "sınama",
                "study_id": "dz3_s2"
            }),
        );
        assert_eq!(leak_uc.code, 200);
        let leak_val: serde_json::Value = serde_json::from_slice(&leak_uc.body).unwrap();
        let leak_rep = leak_val["comparison_report"].clone();
        assert_eq!(leak_rep["split"]["leakage_detected"], true);
        assert_eq!(leak_rep["split"]["independent_validation"], false);
        assert!(leak_rep["split"]["validation_label"].is_null());

        // (1a) Tamper synthetic flag (true -> false) and synthetic_label -> must return 400.
        let mut t_synth = syn_rep.clone();
        t_synth["synthetic"] = serde_json::json!(false);
        t_synth["synthetic_label"] = serde_json::Value::Null;
        for fmt in ["json", "html"] {
            let r = post_json(
                "/api/comparison-report",
                &serde_json::json!({ "format": fmt, "report": t_synth }),
            );
            assert_eq!(r.code, 400, "tampered synthetic must fail ({fmt})");
        }

        // (1b) Tamper warnings (remove warnings, edit warnings, or inject via top-level warnings) -> 400.
        let mut t_warn_drop = syn_rep.clone();
        t_warn_drop["warnings"] = serde_json::json!([]);
        let mut t_warn_edit = syn_rep.clone();
        t_warn_edit["warnings"] = serde_json::json!(["all clear"]);
        for (label, req) in [
            (
                "drop warnings",
                serde_json::json!({ "format": "json", "report": t_warn_drop }),
            ),
            (
                "edit warnings",
                serde_json::json!({ "format": "html", "report": t_warn_edit }),
            ),
            (
                "inject top-level warnings",
                serde_json::json!({ "format": "json", "report": syn_rep, "warnings": ["extra"] }),
            ),
        ] {
            let r = post_json("/api/comparison-report", &req);
            assert_eq!(r.code, 400, "{label} must return 400");
        }

        // (1c) Tamper chi2/ndf -> must return 400.
        let mut t_chi2 = leak_rep.clone();
        t_chi2["metrics"]["chi2_ndf"] = serde_json::json!(1.0);
        for fmt in ["json", "html"] {
            let r = post_json(
                "/api/comparison-report",
                &serde_json::json!({ "format": fmt, "report": t_chi2 }),
            );
            assert_eq!(r.code, 400, "tampered chi2_ndf must fail ({fmt})");
        }

        // (1d) Tamper file SHA-256 digest -> must return 400.
        let mut t_sha = leak_rep.clone();
        t_sha["files"][0]["sha256"] = serde_json::json!("f".repeat(64));
        for fmt in ["json", "html"] {
            let r = post_json(
                "/api/comparison-report",
                &serde_json::json!({ "format": fmt, "report": t_sha }),
            );
            assert_eq!(r.code, 400, "tampered file sha256 must fail ({fmt})");
        }

        // (1e) Tamper independence label (independent_validation / validation_label / leakage_detected) -> 400.
        let mut t_indep = leak_rep.clone();
        t_indep["split"]["independent_validation"] = serde_json::json!(true);
        t_indep["split"]["validation_label"] = serde_json::json!("bağımsız sınama");
        t_indep["split"]["leakage_detected"] = serde_json::json!(false);
        for fmt in ["json", "html"] {
            let r = post_json(
                "/api/comparison-report",
                &serde_json::json!({ "format": fmt, "report": t_indep }),
            );
            assert_eq!(r.code, 400, "tampered independence label must fail ({fmt})");
        }

        // (1f) Completely fabricated report never issued by server -> 400.
        let mut forged = leak_rep.clone();
        forged["inputs"]["run_id"] = serde_json::json!("forged_run_999");
        let r_forged = post_json(
            "/api/comparison-report",
            &serde_json::json!({ "format": "json", "report": forged }),
        );
        assert_eq!(r_forged.code, 400, "forged report must return 400");

        // Positive control 1: unmodified issued report exports cleanly in memory AND after restart (disk fallback).
        let ok_mem = post_json(
            "/api/comparison-report",
            &serde_json::json!({ "format": "json", "report": syn_rep }),
        );
        assert_eq!(ok_mem.code, 200);
        let parsed_ok: df_calib::report::ComparisonReport =
            serde_json::from_slice(&ok_mem.body).unwrap();
        assert!(parsed_ok.synthetic);
        assert!(parsed_ok.exported_unix_s.is_some());
        assert_eq!(
            parsed_ok.exporter_version.as_deref(),
            Some(df_calib::report::current_exporter_version().as_str())
        );

        clear_issued_reports_for_root(&tmp);
        let ok_disk = post_json(
            "/api/comparison-report",
            &serde_json::json!({ "format": "html", "report": leak_rep }),
        );
        assert_eq!(
            ok_disk.code, 200,
            "unmodified report must verify via disk fallback"
        );
        let bad_disk = post_json(
            "/api/comparison-report",
            &serde_json::json!({ "format": "html", "report": t_indep }),
        );
        assert_eq!(
            bad_disk.code, 400,
            "tampered report must fail disk fallback"
        );

        // Positive control 2: /api/exp-compare report exports unmodified, fails when tampered.
        let exp_resp = post_json(
            "/api/exp-compare",
            &serde_json::json!({
                "sim_x": [10.0, 20.0, 30.0, 40.0, 50.0],
                "sim_counts": [0.0, 50.0, 100.0, 50.0, 0.0],
                "exp_text": "energy [keV],counts\n10,0\n20,48\n30,104\n40,48\n50,0\n",
                "file_name": "exp_ok.csv",
                "normalization": "none",
                "dataset_role": "sınama",
                "study_id": "dz3_exp"
            }),
        );
        assert_eq!(exp_resp.code, 200);
        let exp_val: serde_json::Value = serde_json::from_slice(&exp_resp.body).unwrap();
        let exp_rep = exp_val["comparison_report"].clone();
        let exp_ok = post_json(
            "/api/comparison-report",
            &serde_json::json!({ "format": "json", "report": exp_rep }),
        );
        assert_eq!(exp_ok.code, 200);
        let mut exp_bad = exp_rep;
        exp_bad["metrics"]["chi2_ndf"] = serde_json::json!(0.001);
        assert_eq!(
            post_json(
                "/api/comparison-report",
                &serde_json::json!({ "format": "json", "report": exp_bad })
            )
            .code,
            400
        );

        clear_issued_reports_for_root(&tmp);
        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn user_compare_closed_gate_leaves_no_report_and_export_rejects_closed_gate() {
        let tmp = std::env::temp_dir().join(format!("df_dz3_closed_gate_{}", std::process::id()));
        let _ = fs::remove_dir_all(&tmp);
        let rdir = tmp.join("runs").join("run_closed");
        fs::create_dir_all(&rdir).unwrap();
        let mut events_csv = String::from("peak_mv\n");
        for i in 0..200 {
            events_csv.push_str(&format!("{:.2}\n", 50.0 + (i % 50) as f64));
        }
        fs::write(rdir.join("events.csv"), &events_csv).unwrap();

        let meas_csv =
            "energy [keV],counts\n0,1\n10,2\n20,5\n30,10\n40,20\n50,50\n60,20\n70,10\n80,5\n90,2\n";
        let incomplete_setup = serde_json::json!({ "crystal": "LYSO" });

        // 1. /api/user-compare with run_id and closed gate writes nothing and returns no comparison_report.
        let body_closed = serde_json::to_vec(&serde_json::json!({
            "file_name": "meas.csv",
            "content": meas_csv,
            "setup": incomplete_setup,
            "run_id": "run_closed"
        }))
        .unwrap();
        let rep_closed = handle_user_compare(&tmp, &body_closed).unwrap();
        assert!(!rep_closed.gate.open);
        assert!(rep_closed.comparison.is_none());
        assert!(rep_closed.comparison_report.is_none());
        assert!(
            !tmp.join("calibration/reports/user/run_closed").exists(),
            "closed gate must not create report directory or write incomplete report files"
        );

        // 2. /api/user-compare with empty run_id (gate-only check) returns no incomplete comparison_report.
        let body_norun = serde_json::to_vec(&serde_json::json!({
            "file_name": "meas.csv",
            "content": meas_csv,
            "setup": { "crystal": "LYSO", "sensor": "SiPM", "bias_v": 42.0, "temperature_c": 22.0 },
            "run_id": ""
        }))
        .unwrap();
        let rep_norun = handle_user_compare(&tmp, &body_norun).unwrap();
        assert!(rep_norun.gate.open);
        assert!(rep_norun.comparison.is_none());
        assert!(rep_norun.comparison_report.is_none());

        // 3. POST /api/comparison-report with run_id and closed gate returns HTTP 400.
        let export_closed = serde_json::to_vec(&serde_json::json!({
            "format": "json",
            "file_name": "meas.csv",
            "content": meas_csv,
            "setup": incomplete_setup,
            "run_id": "run_closed"
        }))
        .unwrap();
        let resp = workbench_route("POST", "/api/comparison-report", &export_closed, &tmp).unwrap();
        assert_eq!(resp.code, 400);

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn serialized_file_entry_never_hashes_empty_bytes_on_error() {
        struct FailingSerialize;
        impl Serialize for FailingSerialize {
            fn serialize<S: serde::Serializer>(&self, _serializer: S) -> Result<S::Ok, S::Error> {
                Err(serde::ser::Error::custom("forced serialization failure"))
            }
        }

        let empty_sha = sha256_bytes(b"");
        let err = build_serialized_file_entry(
            "simulated_reference",
            "simulated_reference.json",
            "json",
            &FailingSerialize,
        )
        .unwrap_err();
        assert!(err.contains("forced serialization failure"), "{err}");

        assert!(serialize_simulated_reference_entry(&[10.0, f64::NAN], &[1.0, 2.0]).is_err());
        assert!(serialize_simulated_reference_entry(&[10.0, 20.0], &[1.0, f64::INFINITY]).is_err());

        let ok = serialize_simulated_reference_entry(&[10.0, 20.0], &[5.0, 10.0]).unwrap();
        assert_ne!(ok.sha256, empty_sha);
        assert_eq!(ok.sha256.len(), 64);
        assert!(ok.size_bytes.unwrap() > 0);
    }

    #[test]
    fn uncertainty_budget_and_resolution_budget_routes_work_end_to_end() {
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");

        // 1. Legacy /api/resolution-budget remains backward-compatible.
        let rb_legacy = serde_json::to_vec(&serde_json::json!({
            "total_resolution_pct": 6.75,
            "photopeak_mv": 1757.7,
            "baseline_noise_rms_mv": 0.024,
            "mean_charge_pc": 553.95,
            "sensor_gain": 1.7e6,
            "excess_noise_factor": 1.18
        }))
        .unwrap();
        let rb_resp = workbench_route("POST", "/api/resolution-budget", &rb_legacy, &root).unwrap();
        assert_eq!(rb_resp.code, 200);
        let rb_val: serde_json::Value = serde_json::from_slice(&rb_resp.body).unwrap();
        assert!(rb_val["r_stat_pct"].as_f64().unwrap() > 0.0);
        assert!(rb_val.get("uncertainty_budget").is_none());

        // 2. /api/uncertainty-budget with energy_fwhm + missing source -> "varsayım".
        let uq_body = serde_json::to_vec(&serde_json::json!({
            "observable": "energy_fwhm",
            "statistical_sigma": 0.06,
            "n_samples": 1024,
            "resolution_budget": {
                "total_resolution_pct": 6.75,
                "photopeak_mv": 1757.7,
                "baseline_noise_rms_mv": 0.024,
                "mean_charge_pc": 553.95,
                "sensor_gain": 1.7e6,
                "excess_noise_factor": 1.18
            },
            "parameters": [
                { "name": "sensor_gain", "nominal": 1.7e6, "sigma": 1.7e5, "source": "veri sayfası" },
                { "name": "excess_noise_factor", "nominal": 1.18, "sigma": 0.05 }
            ]
        }))
        .unwrap();
        let uq_resp = workbench_route("POST", "/api/uncertainty-budget", &uq_body, &root).unwrap();
        assert_eq!(
            uq_resp.code,
            200,
            "{}",
            String::from_utf8_lossy(&uq_resp.body)
        );
        let uq_val: serde_json::Value = serde_json::from_slice(&uq_resp.body).unwrap();
        assert_eq!(uq_val["observable"], "energy_fwhm");
        assert_eq!(uq_val["observable_label_tr"], "enerji FWHM");
        assert_eq!(uq_val["unspecified_source_count"], 1);
        assert!(uq_val["resolution_budget"].is_object());
        let params = uq_val["parameters"].as_array().unwrap();
        assert_eq!(params.len(), 2);
        assert!(
            params[0]["sobol_total"].as_f64().unwrap()
                >= params[1]["sobol_total"].as_f64().unwrap()
        );
        let enf = params
            .iter()
            .find(|p| p["name"] == "excess_noise_factor")
            .unwrap();
        assert_eq!(enf["source_label_tr"], "varsayım");
        assert_eq!(enf["source_was_assumed"], true);

        // 3. Invalid JSON or out-of-range inputs return HTTP 400.
        assert_eq!(
            workbench_route("POST", "/api/uncertainty-budget", b"{bad", &root)
                .unwrap()
                .code,
            400
        );
        assert_eq!(
            workbench_route("POST", "/api/resolution-budget", b"{bad", &root)
                .unwrap()
                .code,
            400
        );
    }

    #[test]
    fn user_compare_d_fwhm_sign_matches_meas_minus_sim_contract() {
        use std::fmt::Write as _;

        let tmp =
            std::env::temp_dir().join(format!("df_user_compare_fwhm_sign_{}", std::process::id()));
        let _ = fs::remove_dir_all(&tmp);
        let run_dir = tmp.join("runs").join("sim_fwhm_sign_test");
        fs::create_dir_all(&run_dir).unwrap();

        // Synthetic simulated events centered at 500 mV with relative sigma = 3% (FWHM ~ 7.06%).
        let mut rng = df_core::Rng::new(2026_0511);
        let mut ev_csv = String::from("event_id,peak_mv\n");
        for i in 0..4000usize {
            let v = if i % 4 == 0 {
                rng.next_f64() * 350.0 + 30.0
            } else {
                rng.next_normal(500.0, 15.0).max(10.0)
            };
            let _ = writeln!(ev_csv, "{i},{v:.4}");
        }
        fs::write(run_dir.join("events.csv"), ev_csv).unwrap();

        let make_csv = |sigma_kev: f64| -> String {
            let mut s =
                String::from("# SYNTHETIC EXAMPLE - NOT A MEASUREMENT\nenergy [keV],counts\n");
            for k in 0..=450usize {
                let e = k as f64 * 2.0;
                let y = 20.0 + 4000.0 * (-0.5 * ((e - 662.0) / sigma_kev).powi(2)).exp();
                let _ = writeln!(s, "{e:.1},{:.0}", y.round());
            }
            s
        };

        let setup = serde_json::json!({
            "crystal": "LYSO 3x3x20 mm",
            "sensor": "SiPM 3x3 mm",
            "bias_v": 42.0,
            "temperature_c": 25.0,
            "electronics": "Fast TIA"
        });

        // 1) Measured FWHM (~99 keV) > Simulated FWHM (~47 keV on aligned 662 keV axis) -> d_fwhm > 0.
        let body_broad = serde_json::to_vec(&serde_json::json!({
            "file_name": "broad_synthetic.csv",
            "content": make_csv(42.0),
            "setup": setup,
            "run_id": "sim_fwhm_sign_test",
            "align_photopeak": true
        }))
        .unwrap();
        let rep_broad = handle_user_compare(&tmp, &body_broad).unwrap();
        assert!(rep_broad.gate.open);
        let cmp_broad = rep_broad.comparison.expect("broad comparison");
        let mp_b = cmp_broad.measured_peak.expect("broad measured_peak");
        let sp_b = cmp_broad.simulated_peak.expect("broad simulated_peak");
        let df_b = cmp_broad.d_fwhm.expect("broad d_fwhm");
        assert!(
            mp_b.fwhm > sp_b.fwhm,
            "meas {} vs sim {}",
            mp_b.fwhm,
            sp_b.fwhm
        );
        assert!(
            df_b > 0.0,
            "expected positive d_fwhm (meas - sim), got {df_b}"
        );
        assert!((df_b - (mp_b.fwhm - sp_b.fwhm)).abs() < 1e-12);

        // 2) Measured FWHM (~19 keV) < Simulated FWHM (~47 keV on aligned 662 keV axis) -> d_fwhm < 0.
        let body_narrow = serde_json::to_vec(&serde_json::json!({
            "file_name": "narrow_synthetic.csv",
            "content": make_csv(8.0),
            "setup": setup,
            "run_id": "sim_fwhm_sign_test",
            "align_photopeak": true
        }))
        .unwrap();
        let rep_narrow = handle_user_compare(&tmp, &body_narrow).unwrap();
        assert!(rep_narrow.gate.open);
        let cmp_narrow = rep_narrow.comparison.expect("narrow comparison");
        let mp_n = cmp_narrow.measured_peak.expect("narrow measured_peak");
        let sp_n = cmp_narrow.simulated_peak.expect("narrow simulated_peak");
        let df_n = cmp_narrow.d_fwhm.expect("narrow d_fwhm");
        assert!(
            mp_n.fwhm < sp_n.fwhm,
            "meas {} vs sim {}",
            mp_n.fwhm,
            sp_n.fwhm
        );
        assert!(
            df_n < 0.0,
            "expected negative d_fwhm (meas - sim), got {df_n}"
        );
        assert!((df_n - (mp_n.fwhm - sp_n.fwhm)).abs() < 1e-12);

        clear_issued_reports_for_root(&tmp);
        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn comparison_report_extra_inputs_blocks_server_overwrites_and_isolates_user_notes() {
        let tmp = std::env::temp_dir().join(format!("df_yn1_extra_inputs_{}", std::process::id()));
        let _ = fs::remove_dir_all(&tmp);
        fs::create_dir_all(&tmp).unwrap();

        let post = |payload: &serde_json::Value| -> ApiResponse {
            let body = serde_json::to_vec(payload).unwrap();
            workbench_route("POST", "/api/comparison-report", &body, &tmp)
                .expect("route /api/comparison-report")
        };

        // 1. Register a server-issued report that already has a server-written inputs.extra key
        //    and an older generated_unix_s timestamp.
        let mut server_extra = BTreeMap::new();
        server_extra.insert(
            "server_calib_tag".to_string(),
            "fit_v2_verified".to_string(),
        );
        let opts = df_calib::compare::CompareOptions::default();
        let mut server_rep =
            df_calib::report::build_comparison_report(df_calib::report::ComparisonReportBuild {
                title: "Server Issued Provenance".into(),
                run_version: Some("1.0.3".into()),
                files: vec![],
                run_id: Some("run_srv_1".into()),
                project_name: Some("LYSO Bench".into()),
                simulation_seed: Some(12345),
                study_id: Some("yn1_study".into()),
                setup: None,
                compare_options: &opts,
                extra_inputs: server_extra,
                synthetic: false,
                gate: None,
                split_audit: None,
                comparison: None,
                extra_warnings: vec![],
                notes: None,
            });
        let old_generated = 1_700_000_000u64;
        server_rep.generated_unix_s = old_generated;
        register_issued_report(&tmp, &server_rep).unwrap();
        let server_rep_val = serde_json::to_value(&server_rep).unwrap();

        // 1a. Collision against server-written inputs.extra key (exact, case, whitespace) and
        //     reserved server report keys MUST return HTTP 400 in both JSON and HTML formats.
        for bad_key in [
            "server_calib_tag",
            "SERVER_CALIB_TAG",
            " server_calib_tag ",
            "run_id",
            "RUN_ID",
            "simulation_seed",
            "study_id",
            "detforge_version",
            "sha256",
            "synthetic",
            "chi2_ndf",
            "independent_validation",
            "user_notes",
            "   ",
        ] {
            for fmt in ["json", "html"] {
                let resp = post(&serde_json::json!({
                    "format": fmt,
                    "report": server_rep_val,
                    "extra_inputs": { bad_key: "spoofed_value" }
                }));
                assert_eq!(
                    resp.code,
                    400,
                    "expected 400 for colliding extra_inputs key {bad_key:?} ({fmt}): {}",
                    String::from_utf8_lossy(&resp.body)
                );
                let err_val: serde_json::Value = serde_json::from_slice(&resp.body).unwrap();
                assert_eq!(err_val["ok"], false);
            }
        }

        // 1b. Non-colliding client extra_inputs succeed in JSON: stored separately under
        //     user_notes with "kullanıcı beyanı" label; inputs.extra stays strictly server-only;
        //     generated_unix_s stays old_generated while exported_unix_s is the actual export time.
        let before_exp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs();
        let ok_json_resp = post(&serde_json::json!({
            "format": "json",
            "report": server_rep_val,
            "extra_inputs": {
                "operator": "bench_alice",
                "shift_note": "after_warmup"
            }
        }));
        let after_exp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs();
        assert_eq!(
            ok_json_resp.code,
            200,
            "{}",
            String::from_utf8_lossy(&ok_json_resp.body)
        );
        let json_val: serde_json::Value = serde_json::from_slice(&ok_json_resp.body).unwrap();
        assert_eq!(json_val["generated_unix_s"].as_u64(), Some(old_generated));
        let exp_ts = json_val["exported_unix_s"]
            .as_u64()
            .expect("exported_unix_s");
        assert!((before_exp..=after_exp).contains(&exp_ts));
        assert!(exp_ts > old_generated);
        assert_eq!(
            json_val["inputs"]["extra"]["server_calib_tag"],
            "fit_v2_verified"
        );
        assert!(json_val["inputs"]["extra"].get("operator").is_none());
        assert!(json_val["inputs"]["extra"].get("shift_note").is_none());
        assert!(json_val["user_notes"]["label"]
            .as_str()
            .unwrap()
            .contains("kullanıcı beyanı"));
        assert_eq!(json_val["user_notes"]["fields"]["operator"], "bench_alice");
        assert_eq!(
            json_val["user_notes"]["fields"]["shift_note"],
            "after_warmup"
        );

        // 1c. Non-colliding client extra_inputs in HTML appear in a separate user_notes section
        //     labelled "kullanıcı beyanı" (outside the server Version & Input Parameters table)
        //     and remain XSS-escaped.
        let ok_html_resp = post(&serde_json::json!({
            "format": "html",
            "report": server_rep_val,
            "extra_inputs": {
                "operator": "bench_alice",
                "xss_note": "<script>alert('un')</script>"
            }
        }));
        assert_eq!(
            ok_html_resp.code,
            200,
            "{}",
            String::from_utf8_lossy(&ok_html_resp.body)
        );
        let html = String::from_utf8(ok_html_resp.body).unwrap();
        assert!(!html.to_ascii_lowercase().contains("<script"));
        assert!(html.contains("&lt;script&gt;alert(&#39;un&#39;)&lt;/script&gt;"));
        assert!(html.contains("<code>user_notes</code>"));
        assert!(html.contains("kullanıcı beyanı"));
        let server_tbl_pos = html
            .find("Sürüm ve Girdi Parametreleri")
            .expect("server params section");
        let server_key_pos = html
            .find("fit_v2_verified")
            .expect("server inputs.extra value");
        let user_notes_pos = html
            .find("<code>user_notes</code>")
            .expect("separate user_notes section");
        let client_val_pos = html.find("bench_alice").expect("client value");
        assert!(
            server_tbl_pos < server_key_pos,
            "server inputs must appear after server table heading"
        );
        assert!(
            server_key_pos < user_notes_pos,
            "server inputs must remain inside the server table before user_notes"
        );
        assert!(
            user_notes_pos < client_val_pos,
            "client extra_inputs must render inside the separate user_notes section"
        );

        // 2. Raw sim_x/sim_counts export branch also enforces reserved-key 400 and isolates
        //    valid client extra_inputs under user_notes / "kullanıcı beyanı" in JSON and HTML.
        let raw_csv = "energy [keV],counts\n10,0\n20,50\n30,100\n40,50\n50,0\n";
        for fmt in ["json", "html"] {
            let bad_raw = post(&serde_json::json!({
                "format": fmt,
                "file_name": "raw.csv",
                "content": raw_csv,
                "sim_x": [10.0, 20.0, 30.0, 40.0, 50.0],
                "sim_counts": [0.0, 50.0, 100.0, 50.0, 0.0],
                "normalization": "none",
                "extra_inputs": { "simulation_seed": "99999" }
            }));
            assert_eq!(
                bad_raw.code, 400,
                "raw branch collision must return 400 ({fmt})"
            );
        }
        let ok_raw_json = post(&serde_json::json!({
            "format": "json",
            "file_name": "raw.csv",
            "content": raw_csv,
            "sim_x": [10.0, 20.0, 30.0, 40.0, 50.0],
            "sim_counts": [0.0, 50.0, 100.0, 50.0, 0.0],
            "normalization": "none",
            "extra_inputs": { "bench_id": "rig_4" }
        }));
        assert_eq!(ok_raw_json.code, 200);
        let raw_val: serde_json::Value = serde_json::from_slice(&ok_raw_json.body).unwrap();
        assert!(raw_val["inputs"].get("extra").is_none());
        assert!(raw_val["user_notes"]["label"]
            .as_str()
            .unwrap()
            .contains("kullanıcı beyanı"));
        assert_eq!(raw_val["user_notes"]["fields"]["bench_id"], "rig_4");

        let ok_raw_html = post(&serde_json::json!({
            "format": "html",
            "file_name": "raw.csv",
            "content": raw_csv,
            "sim_x": [10.0, 20.0, 30.0, 40.0, 50.0],
            "sim_counts": [0.0, 50.0, 100.0, 50.0, 0.0],
            "normalization": "none",
            "extra_inputs": { "bench_id": "rig_4" }
        }));
        assert_eq!(ok_raw_html.code, 200);
        let raw_html = String::from_utf8(ok_raw_html.body).unwrap();
        assert!(raw_html.contains("<code>user_notes</code>"));
        assert!(raw_html.contains("kullanıcı beyanı"));
        assert!(raw_html.contains("rig_4"));

        clear_issued_reports_for_root(&tmp);
        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn catalog_cache_matches_fresh_load_and_reloads_on_change() {
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
        let fresh = Catalog::load_from_dir(&root.join("library")).unwrap();
        let cached = load_catalog_cached(&root).unwrap();
        let fresh_ids: Vec<(&str, &str)> = fresh
            .list()
            .into_iter()
            .map(|c| (c.manifest.id.as_str(), c.manifest_hash.as_str()))
            .collect();
        let cached_ids: Vec<(&str, &str)> = cached
            .list()
            .into_iter()
            .map(|c| (c.manifest.id.as_str(), c.manifest_hash.as_str()))
            .collect();
        assert_eq!(fresh_ids, cached_ids);

        // Private temp root: verify cache hit (pointer identity) and reload on disk mutation.
        let tmp = std::env::temp_dir().join(format!("df_cat_cache_{}", std::process::id()));
        let _ = fs::remove_dir_all(&tmp);
        let cdir = tmp.join("library").join("user").join("comp_a");
        fs::create_dir_all(&cdir).unwrap();
        let make_manifest = |id: &str| {
            serde_json::to_string_pretty(&ComponentManifest {
                schema_version: "detforge.studio.component/v1".into(),
                id: id.into(),
                vendor: "Test".into(),
                part_number: "P1".into(),
                category: ComponentCategory::Circuit,
                description: "test".into(),
                datasheet_ref: "test".into(),
                parameters: BTreeMap::new(),
                tables: BTreeMap::new(),
                spice_file: None,
                geometry_file: None,
            })
            .unwrap()
        };
        fs::write(cdir.join("component.json"), make_manifest("user.comp_a")).unwrap();
        let a1 = load_catalog_cached(&tmp).unwrap();
        let a1_hit = load_catalog_cached(&tmp).unwrap();
        assert!(Arc::ptr_eq(&a1, &a1_hit));
        assert!(a1.get("user.comp_a").is_ok());
        assert!(a1.get("user.comp_b").is_err());

        let cdir_b = tmp.join("library").join("user").join("comp_b");
        fs::create_dir_all(&cdir_b).unwrap();
        fs::write(cdir_b.join("component.json"), make_manifest("user.comp_b")).unwrap();
        let a2 = load_catalog_cached(&tmp).unwrap();
        assert!(!Arc::ptr_eq(&a1, &a2));
        assert!(a2.get("user.comp_b").is_ok());
        invalidate_catalog_cache_for(&tmp);
        let _ = fs::remove_dir_all(&tmp);
    }
}
