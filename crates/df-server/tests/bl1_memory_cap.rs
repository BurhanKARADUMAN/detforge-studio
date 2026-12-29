//! BL.1 — per-request peak heap allocation cap (<= 512 MiB) enforced with a counting
//! `#[global_allocator]`, plus composite-size 400 rejection checks and physics invariance tests.

use serde_json::{json, Value};
use std::alloc::{GlobalAlloc, Layout, System};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;

const MAX_REQUEST_BYTES: u64 = 512 * 1024 * 1024;
const MAX_REJECT_BYTES: u64 = 16 * 1024 * 1024;

struct PeakAlloc {
    live_bytes: AtomicU64,
    window_peak_bytes: AtomicU64,
    process_peak_bytes: AtomicU64,
}

impl PeakAlloc {
    const fn new() -> Self {
        Self {
            live_bytes: AtomicU64::new(0),
            window_peak_bytes: AtomicU64::new(0),
            process_peak_bytes: AtomicU64::new(0),
        }
    }

    fn reset_window(&self) -> u64 {
        let cur = self.live_bytes.load(Ordering::SeqCst);
        self.window_peak_bytes.store(cur, Ordering::SeqCst);
        cur
    }

    fn sample_window_peak(&self) -> u64 {
        self.window_peak_bytes.load(Ordering::SeqCst)
    }

    fn process_peak(&self) -> u64 {
        self.process_peak_bytes.load(Ordering::SeqCst)
    }

    fn record_add(&self, size: usize) {
        let sz = size as u64;
        let cur = self
            .live_bytes
            .fetch_add(sz, Ordering::Relaxed)
            .saturating_add(sz);
        self.window_peak_bytes.fetch_max(cur, Ordering::Relaxed);
        self.process_peak_bytes.fetch_max(cur, Ordering::Relaxed);
    }

    fn record_sub(&self, size: usize) {
        let sz = size as u64;
        let mut cur = self.live_bytes.load(Ordering::Relaxed);
        loop {
            match self.live_bytes.compare_exchange_weak(
                cur,
                cur.saturating_sub(sz),
                Ordering::Relaxed,
                Ordering::Relaxed,
            ) {
                Ok(_) => break,
                Err(actual) => cur = actual,
            }
        }
    }
}

unsafe impl GlobalAlloc for PeakAlloc {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        let ptr = System.alloc(layout);
        if !ptr.is_null() {
            self.record_add(layout.size());
        }
        ptr
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        System.dealloc(ptr, layout);
        self.record_sub(layout.size());
    }

    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        let ptr = System.alloc_zeroed(layout);
        if !ptr.is_null() {
            self.record_add(layout.size());
        }
        ptr
    }

    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        // Count the new block before releasing the old block so peak captures transient
        // old+new overlap during Vec doubling.
        let out = System.realloc(ptr, layout, new_size);
        if !out.is_null() {
            self.record_add(new_size);
            self.record_sub(layout.size());
        }
        out
    }
}

#[global_allocator]
static ALLOC: PeakAlloc = PeakAlloc::new();

static MEASURE_LOCK: Mutex<()> = Mutex::new(());
static TEMP_SEQ: AtomicU64 = AtomicU64::new(0);

fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn copy_library_tree(src: &Path, dst: &Path) {
    fs::create_dir_all(dst).expect("create temp library dir");
    for entry in fs::read_dir(src).expect("read library dir").flatten() {
        let name = entry.file_name();
        let name_str = name.to_string_lossy();
        if name_str.starts_with("user") {
            continue;
        }
        let from = entry.path();
        let to = dst.join(&name);
        if from.is_dir() {
            copy_library_tree(&from, &to);
        } else if from.is_file() {
            fs::copy(&from, &to).expect("copy library file");
        }
    }
}

/// Throwaway workspace under `std::env::temp_dir()` removed on drop so tests that write
/// caches, runs, or exported fields never mutate the repository working tree.
struct TempWorkspace {
    path: PathBuf,
}

impl TempWorkspace {
    fn empty(tag: &str) -> Self {
        let seq = TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let path =
            std::env::temp_dir().join(format!("df_bl1_{tag}_{}_{}", std::process::id(), seq));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).expect("create temp workspace");
        Self { path }
    }

    fn with_library(tag: &str) -> Self {
        let ws = Self::empty(tag);
        copy_library_tree(&repo_root().join("library"), &ws.path.join("library"));
        ws
    }

    fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for TempWorkspace {
    fn drop(&mut self) {
        df_server::invalidate_catalog_cache_for(&self.path);
        let _ = fs::remove_dir_all(&self.path);
    }
}

fn post_measured_in(path: &str, body: &Value, root: &Path) -> (u16, String, u64) {
    let raw = serde_json::to_vec(body).unwrap();
    let _guard = MEASURE_LOCK
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let baseline = ALLOC.reset_window();
    let resp = df_server::workbench_route("POST", path, &raw, root).expect("route exists");
    let peak = ALLOC.sample_window_peak();
    let delta = peak.saturating_sub(baseline);
    assert!(
        peak <= MAX_REQUEST_BYTES,
        "process live peak {peak} B exceeded 512 MiB on {path}"
    );
    (
        resp.code,
        String::from_utf8_lossy(&resp.body).into_owned(),
        delta,
    )
}

fn post_run_measured_in(body: &Value, root: &Path) -> (u16, String, u64) {
    let raw = serde_json::to_vec(body).unwrap();
    let _guard = MEASURE_LOCK
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let baseline = ALLOC.reset_window();
    let resp = df_server::run_sync_route(root, &raw);
    let peak = ALLOC.sample_window_peak();
    let delta = peak.saturating_sub(baseline);
    assert!(
        peak <= MAX_REQUEST_BYTES,
        "process live peak {peak} B exceeded 512 MiB on /api/run"
    );
    (
        resp.code,
        String::from_utf8_lossy(&resp.body).into_owned(),
        delta,
    )
}

fn post_measured(path: &str, body: &Value) -> (u16, String, u64) {
    post_measured_in(path, body, &repo_root())
}

fn base_coinc() -> Value {
    json!({
        "mode": "muon-hodoscope",
        "separation_mm": 300.0,
        "source_offset_mm": 0.0,
        "coincidence_window_ns": 20.0,
        "discriminator": "leading-edge",
        "events": 1000,
        "det_x_mm": 100.0,
        "det_y_mm": 100.0,
        "det_thick_mm": 10.0,
        "n_planes": 2,
        "source_activity_bq": 370_000.0,
        "background_rate_hz": 250.0,
        "sensor_id": "hamamatsu.r9880u_110",
        "target_material": "Pb",
        "target_thick_mm": 50.0,
        "muon_momentum_mev_c": 3000.0,
        "tracker_spacing_mm": 100.0
    })
}

#[test]
fn bl1_coinc_av1_extremes_and_edges_stay_under_512mb() {
    // Warm catalog cache once so measurements focus on request allocations.
    let _ = df_server::load_catalog_cached(&repo_root()).unwrap();

    // 1. Exact 6 combinations from av1_bounds.rs (previously peaked at 1.85 GB).
    for (win, bg, act, sep) in [(1_000.0, 1e4, 1e10, 10_000.0), (100.0, 1e5, 1e10, 1.0)] {
        for mode in ["muon-hodoscope", "pet-511", "muon-tomography"] {
            let mut v = base_coinc();
            v["mode"] = json!(mode);
            v["events"] = json!(50_000);
            v["coincidence_window_ns"] = json!(win);
            v["background_rate_hz"] = json!(bg);
            v["source_activity_bq"] = json!(act);
            v["separation_mm"] = json!(sep);
            let (code, body, delta) = post_measured("/api/coinc", &v);
            assert!(
                code == 200 || code == 400,
                "{mode} win={win} bg={bg}: {code}: {body}"
            );
            assert!(
                delta < MAX_REQUEST_BYTES,
                "{mode} win={win} bg={bg}: peak delta {delta} B >= 512 MiB"
            );
        }
    }

    // 2. Near-boundary valid request right below MAX_COINC_EXPECTED_EVENTS (~1.87M expected):
    //    must succeed with 200 and still stay far below 512 MiB.
    let mut near_cap = base_coinc();
    near_cap["mode"] = json!("muon-hodoscope");
    near_cap["events"] = json!(50_000);
    near_cap["det_x_mm"] = json!(100.0);
    near_cap["det_y_mm"] = json!(100.0);
    near_cap["n_planes"] = json!(2);
    near_cap["coincidence_window_ns"] = json!(200.0);
    near_cap["background_rate_hz"] = json!(10_000.0);
    let (code, body, delta) = post_measured("/api/coinc", &near_cap);
    assert_eq!(code, 200, "near-boundary valid coinc failed: {body}");
    assert!(
        delta < MAX_REQUEST_BYTES,
        "near-boundary valid coinc peak {delta} B >= 512 MiB"
    );

    // 3. Max-voxel tomography + 3-plane hodoscope + high-rate clinical PET.
    let mut tomo_max = base_coinc();
    tomo_max["mode"] = json!("muon-tomography");
    tomo_max["events"] = json!(25_000);
    tomo_max["voxel_dims"] = json!([32, 32, 24]);
    tomo_max["embedded_material"] = json!("Pb");
    let (code, body, delta) = post_measured("/api/coinc", &tomo_max);
    assert_eq!(code, 200, "max-voxel tomography failed: {body}");
    assert!(delta < MAX_REQUEST_BYTES, "tomography peak {delta} B");

    assert!(
        ALLOC.process_peak() < MAX_REQUEST_BYTES,
        "overall process peak {} B >= 512 MiB",
        ALLOC.process_peak()
    );
}

#[test]
fn bl1_coinc_rejected_combinations_return_400_with_fields_and_limit() {
    let limit = df_server::bounds::MAX_COINC_EXPECTED_EVENTS.to_string();

    // Case 1: exact 1.85 GB av1_bounds.rs culprit (muon-hodoscope, 2 planes).
    let mut hodo = base_coinc();
    hodo["mode"] = json!("muon-hodoscope");
    hodo["events"] = json!(50_000);
    hodo["coincidence_window_ns"] = json!(100.0);
    hodo["background_rate_hz"] = json!(1e5);
    let (code, body, delta) = post_measured("/api/coinc", &hodo);
    assert_eq!(
        code, 400,
        "expected 400 for 91M-accidental hodoscope: {body}"
    );
    assert!(
        delta < MAX_REJECT_BYTES,
        "rejected request allocated {delta} B"
    );
    for needle in [
        "EN:",
        "TR:",
        "events",
        "coincidence_window_ns",
        "background_rate_hz",
        "det_x_mm",
        "det_y_mm",
        "n_planes",
        limit.as_str(),
    ] {
        assert!(body.contains(needle), "`{needle}` missing in: {body}");
    }

    // Case 2: tiny detector area in muon-hodoscope inflates equivalent live time.
    let mut tiny = base_coinc();
    tiny["mode"] = json!("muon-hodoscope");
    tiny["events"] = json!(50_000);
    tiny["det_x_mm"] = json!(1.0);
    tiny["det_y_mm"] = json!(1.0);
    tiny["coincidence_window_ns"] = json!(100.0);
    tiny["background_rate_hz"] = json!(1e4);
    let (code, body, delta) = post_measured("/api/coinc", &tiny);
    assert_eq!(code, 400, "expected 400 for tiny-area hodoscope: {body}");
    assert!(
        delta < MAX_REJECT_BYTES,
        "rejected tiny allocated {delta} B"
    );
    for needle in ["det_x_mm", "det_y_mm", "events", limit.as_str()] {
        assert!(body.contains(needle), "`{needle}` missing in: {body}");
    }

    // Case 3: PET high activity + close separation + wide window.
    let mut pet_hi = base_coinc();
    pet_hi["mode"] = json!("pet-511");
    pet_hi["events"] = json!(50_000);
    pet_hi["separation_mm"] = json!(1.0);
    pet_hi["source_activity_bq"] = json!(1e10);
    pet_hi["coincidence_window_ns"] = json!(100.0);
    pet_hi["background_rate_hz"] = json!(1e5);
    let (code, body, delta) = post_measured("/api/coinc", &pet_hi);
    assert_eq!(code, 400, "expected 400 for high-activity PET: {body}");
    assert!(
        delta < MAX_REJECT_BYTES,
        "rejected pet_hi allocated {delta} B"
    );
    for needle in [
        "EN:",
        "TR:",
        "source_activity_bq",
        "separation_mm",
        "source_offset_mm",
        "coincidence_window_ns",
        "background_rate_hz",
        "events",
        limit.as_str(),
    ] {
        assert!(body.contains(needle), "`{needle}` missing in: {body}");
    }

    // Case 4: PET ultra-low nonzero activity + background -> huge equivalent live time.
    let mut pet_lo = base_coinc();
    pet_lo["mode"] = json!("pet-511");
    pet_lo["events"] = json!(50_000);
    pet_lo["source_activity_bq"] = json!(1e-4);
    pet_lo["separation_mm"] = json!(10_000.0);
    pet_lo["coincidence_window_ns"] = json!(1_000.0);
    pet_lo["background_rate_hz"] = json!(1e4);
    let (code, body, delta) = post_measured("/api/coinc", &pet_lo);
    assert_eq!(code, 400, "expected 400 for ultra-low-activity PET: {body}");
    assert!(
        delta < MAX_REJECT_BYTES,
        "rejected pet_lo allocated {delta} B"
    );
    for needle in ["source_activity_bq", "separation_mm", limit.as_str()] {
        assert!(body.contains(needle), "`{needle}` missing in: {body}");
    }

    // Case 5: muon-tomography with tiny area.
    let mut tomo_tiny = base_coinc();
    tomo_tiny["mode"] = json!("muon-tomography");
    tomo_tiny["events"] = json!(50_000);
    tomo_tiny["det_x_mm"] = json!(10.0);
    tomo_tiny["det_y_mm"] = json!(10.0);
    tomo_tiny["coincidence_window_ns"] = json!(100.0);
    tomo_tiny["background_rate_hz"] = json!(1e5);
    let (code, body, delta) = post_measured("/api/coinc", &tomo_tiny);
    assert_eq!(code, 400, "expected 400 for tiny-area tomography: {body}");
    assert!(
        delta < MAX_REJECT_BYTES,
        "rejected tomo_tiny allocated {delta} B"
    );
    for needle in ["det_x_mm", "det_y_mm", "events", limit.as_str()] {
        assert!(body.contains(needle), "`{needle}` missing in: {body}");
    }
}

#[test]
fn bl1_coinc_physical_results_are_unchanged() {
    let root = repo_root();
    let catalog = df_server::load_catalog_cached(&root).unwrap();

    // 1. Default muon-hodoscope matches direct engine call bit-for-bit.
    let cfg_hodo = df_coinc_engine::CoincConfig::default_muon_hodoscope();
    let direct_hodo = df_coinc_engine::run_coincidence_sim(&catalog, &cfg_hodo).unwrap();
    let (code, body, _) = post_measured("/api/coinc", &json!({ "mode": "muon-hodoscope" }));
    assert_eq!(code, 200, "{body}");
    let api_hodo: df_coinc_engine::CoincReport = serde_json::from_str(&body).unwrap();
    assert_eq!(api_hodo.true_coincidences, direct_hodo.true_coincidences);
    assert_eq!(
        api_hodo.accidental_coincidences,
        direct_hodo.accidental_coincidences
    );
    assert_eq!(api_hodo.tof_counts, direct_hodo.tof_counts);
    assert_eq!(
        api_hodo.geometry.r_acc_hz.to_bits(),
        direct_hodo.geometry.r_acc_hz.to_bits()
    );

    // 2. Shifted PET-511 matches direct engine call bit-for-bit.
    let mut cfg_pet = df_coinc_engine::CoincConfig::default_pet_511();
    cfg_pet.events = 4_000;
    cfg_pet.source_offset_mm = 30.0;
    let direct_pet = df_coinc_engine::run_coincidence_sim(&catalog, &cfg_pet).unwrap();
    let (code, body, _) = post_measured(
        "/api/coinc",
        &json!({
            "mode": "pet-511",
            "events": 4000,
            "source_offset_mm": 30.0
        }),
    );
    assert_eq!(code, 200, "{body}");
    let api_pet: df_coinc_engine::CoincReport = serde_json::from_str(&body).unwrap();
    assert_eq!(api_pet.true_coincidences, direct_pet.true_coincidences);
    assert_eq!(
        api_pet.accidental_coincidences,
        direct_pet.accidental_coincidences
    );
    assert_eq!(api_pet.tof_counts, direct_pet.tof_counts);

    // 3. Muon tomography matches direct engine call bit-for-bit.
    let mut cfg_tomo = df_coinc_engine::CoincConfig::default_muon_tomography();
    cfg_tomo.events = 4_000;
    let direct_tomo = df_coinc_engine::run_coincidence_sim(&catalog, &cfg_tomo).unwrap();
    let (code, body, _) = post_measured(
        "/api/coinc",
        &json!({ "mode": "muon-tomography", "events": 4000 }),
    );
    assert_eq!(code, 200, "{body}");
    let api_tomo: df_coinc_engine::CoincReport = serde_json::from_str(&body).unwrap();
    assert_eq!(api_tomo.true_coincidences, direct_tomo.true_coincidences);
    assert_eq!(
        api_tomo.tomography.as_ref().unwrap().tracks_reconstructed,
        direct_tomo
            .tomography
            .as_ref()
            .unwrap()
            .tracks_reconstructed
    );
}

#[test]
fn bl1_project_composite_guards_reject_oversized_requests_with_400() {
    let raw = std::fs::read_to_string(repo_root().join("examples/lyso_sipm_tia.dfproj.json"))
        .expect("example project");
    let base_proj: Value = serde_json::from_str(&raw).unwrap();

    // Oversized source.events on /api/sweep -> 400 naming source.events and limit.
    let mut huge_events = base_proj.clone();
    huge_events["source"]["events"] = json!(5_000_000);
    let (code, body, delta) = post_measured(
        "/api/sweep",
        &json!({
            "project": huge_events,
            "parameter": "R_f",
            "values": [100.0, 200.0]
        }),
    );
    assert_eq!(code, 400, "{body}");
    assert!(delta < MAX_REJECT_BYTES, "delta {delta} B");
    assert!(
        body.contains("source.events") && body.contains("500000"),
        "{body}"
    );

    // Oversized study.mca_bins on /api/sweep -> 400 naming study.mca_bins and limit.
    let mut huge_bins = base_proj.clone();
    huge_bins["study"]["mca_bins"] = json!(5_000_000);
    let (code, body, delta) = post_measured(
        "/api/sweep",
        &json!({
            "project": huge_bins,
            "parameter": "R_f",
            "values": [100.0]
        }),
    );
    assert_eq!(code, 400, "{body}");
    assert!(delta < MAX_REJECT_BYTES, "delta {delta} B");
    assert!(
        body.contains("study.mca_bins") && body.contains("65536"),
        "{body}"
    );

    // Oversized 2D grid on /api/sweep-2d -> 400 naming values_x, values_y and 64.
    let (code, body, delta) = post_measured(
        "/api/sweep-2d",
        &json!({
            "project": base_proj,
            "param_x": "R_f",
            "values_x": [50.0, 60.0, 70.0, 80.0, 90.0, 100.0, 110.0, 120.0, 130.0],
            "param_y": "L_scint",
            "values_y": [5.0, 10.0, 15.0, 20.0, 25.0, 30.0, 35.0, 40.0]
        }),
    );
    assert_eq!(code, 400, "{body}");
    assert!(delta < MAX_REJECT_BYTES, "delta {delta} B");
    assert!(
        body.contains("values_x") && body.contains("values_y") && body.contains("64"),
        "{body}"
    );

    // Oversized physics.mesh.cells on /api/fem-export-field -> 400 naming physics.mesh.cells and limit.
    let fem_raw =
        std::fs::read_to_string(repo_root().join("examples/fem_czt_pixelated.dfproj.json"))
            .expect("fem example");
    let mut fem_proj: Value = serde_json::from_str(&fem_raw).unwrap();
    fem_proj["physics"]["mesh"]["cells"] = json!([60, 60, 60]);
    let fem_limit = df_server::bounds::MAX_FEM_MESH_CELLS.to_string();
    let (code, body, delta) = post_measured(
        "/api/fem-export-field",
        &json!({ "project": fem_proj, "filename": "too_big" }),
    );
    assert_eq!(code, 400, "{body}");
    assert!(delta < MAX_REJECT_BYTES, "delta {delta} B");
    assert!(
        body.contains("physics.mesh.cells") && body.contains(fem_limit.as_str()),
        "{body}"
    );

    // Just above MAX_FEM_MESH_CELLS (20 x 40 x 31 = 24,800 cells, 27,552 nodes <= 65,536) -> 400
    // on both /api/fem-export-field and /api/run.
    let mut just_over_fem: Value = serde_json::from_str(&fem_raw).unwrap();
    just_over_fem["physics"]["mesh"]["cells"] = json!([20, 40, 31]);
    just_over_fem["physics"]["mesh"]["pixel_anode_mm"] = Value::Null;
    let (code, body, delta) = post_measured(
        "/api/fem-export-field",
        &json!({ "project": just_over_fem, "filename": "just_over_24k" }),
    );
    assert_eq!(code, 400, "{body}");
    assert!(delta < MAX_REJECT_BYTES, "delta {delta} B");
    assert!(
        body.contains("physics.mesh.cells") && body.contains(fem_limit.as_str()),
        "{body}"
    );
    let ws_fem = TempWorkspace::empty("fem_over_24k");
    let (code, body, delta) = post_run_measured_in(
        &json!({ "project": just_over_fem, "lod": "0", "spice": "behavioral" }),
        ws_fem.path(),
    );
    assert_eq!(code, 400, "{body}");
    assert!(delta < MAX_REJECT_BYTES, "delta {delta} B");
    assert!(
        body.contains("physics.mesh.cells") && body.contains(fem_limit.as_str()),
        "{body}"
    );

    // Oversized source.events and study.mca_bins on /api/run -> 400 with field name and limit.
    let ws = TempWorkspace::empty("run_rej");
    let mut over_events = base_proj.clone();
    over_events["source"]["events"] = json!(df_server::bounds::MAX_PROJECT_SYNC_EVENTS + 1);
    let (code, body, delta) = post_run_measured_in(
        &json!({ "project": over_events, "lod": "0", "spice": "behavioral" }),
        ws.path(),
    );
    assert_eq!(code, 400, "{body}");
    assert!(delta < MAX_REJECT_BYTES, "delta {delta} B");
    assert!(
        body.contains("source.events") && body.contains("500000"),
        "{body}"
    );

    let mut over_bins = base_proj;
    over_bins["study"]["mca_bins"] = json!(df_server::bounds::MAX_PROJECT_MCA_BINS + 1);
    let (code, body, delta) = post_run_measured_in(
        &json!({ "project": over_bins, "lod": "0", "spice": "behavioral" }),
        ws.path(),
    );
    assert_eq!(code, 400, "{body}");
    assert!(delta < MAX_REJECT_BYTES, "delta {delta} B");
    assert!(
        body.contains("study.mca_bins") && body.contains("65536"),
        "{body}"
    );
}

#[test]
fn bl1_run_accepted_at_event_and_mca_caps_stays_under_512mb() {
    let ws = TempWorkspace::with_library("run_caps");
    let _ = df_server::load_catalog_cached(ws.path()).unwrap();

    let raw = fs::read_to_string(repo_root().join("examples/lyso_sipm_tia.dfproj.json"))
        .expect("example project");
    let mut proj: Value = serde_json::from_str(&raw).unwrap();
    proj["source"]["events"] = json!(df_server::bounds::MAX_PROJECT_SYNC_EVENTS);
    proj["study"]["mca_bins"] = json!(df_server::bounds::MAX_PROJECT_MCA_BINS);

    // 1. Accepted (200) /api/run at exact MAX_PROJECT_SYNC_EVENTS (500,000) + MAX_PROJECT_MCA_BINS (65,536).
    let (code, body, delta) = post_run_measured_in(
        &json!({
            "project": proj,
            "lod": "0",
            "spice": "behavioral"
        }),
        ws.path(),
    );
    assert_eq!(code, 200, "accepted /api/run at caps failed: {body}");
    assert!(
        delta < MAX_REQUEST_BYTES,
        "/api/run at event+MCA caps peak delta {delta} B >= 512 MiB"
    );
    let rep: Value = serde_json::from_str(&body).unwrap();
    // `df_engine_lod0::mca::compute_mca_spectrum` clamps output bins to 12..=128 while the
    // request itself accepts up to MAX_PROJECT_MCA_BINS (65,536) without excessive allocation.
    assert_eq!(
        rep["report"]["analysis"]["mca"]["counts"]
            .as_array()
            .unwrap()
            .len(),
        128
    );
    assert!(
        rep["report"]["analysis"]["mca"]["total_counts"]
            .as_u64()
            .unwrap()
            > 0
    );
    assert!(
        rep["report"]["analysis"]["detected_fraction_pct"]
            .as_f64()
            .unwrap()
            > 0.0
    );

    // 2. Accepted (200) /api/run combining all 3 FEM stages (heat + structural + electrostatics)
    //    together with MAX_PROJECT_SYNC_EVENTS + MAX_PROJECT_MCA_BINS.
    let mut coupled = proj.clone();
    coupled["physics"] = json!({
        "mesh": { "kind": "box", "size_mm": [10.0, 10.0, 5.0], "cells": [12, 12, 4] },
        "materials": {
            "1": {
                "name": "CZT",
                "eps_r": 10.9,
                "k_w_mk": 6.2,
                "power_w": 0.05,
                "young_pa": 6.0e10,
                "poisson": 0.35,
                "alpha_per_k": 5.0e-6
            }
        },
        "electrostatics": {
            "electrodes": { "5": 0.0, "6": -500.0 },
            "semiconductor": "czt"
        },
        "heat": {
            "boundaries": { "5": { "type": "temperature", "t_k": 298.15 } },
            "sensor_region": 1
        },
        "structural": {
            "constraints": { "5": [0.0, 0.0, 0.0] },
            "reference_temperature_k": 293.15
        }
    });
    let (code, body, delta) = post_run_measured_in(
        &json!({
            "project": coupled,
            "lod": "0",
            "spice": "behavioral"
        }),
        ws.path(),
    );
    assert_eq!(code, 200, "accepted coupled FEM+/api/run failed: {body}");
    assert!(
        delta < MAX_REQUEST_BYTES,
        "coupled FEM+/api/run peak delta {delta} B >= 512 MiB"
    );
    let rep: Value = serde_json::from_str(&body).unwrap();
    assert!(rep["report"]["physics"]["heat"].is_object());
    assert!(rep["report"]["physics"]["structural"].is_object());
    assert!(rep["report"]["physics"]["electrostatics"].is_object());

    // 3. Accepted (200) /api/run combining exact MAX_FEM_MESH_CELLS (24,000 = 100x120x2 ->
    //    144,000 tets, 36,663 nodes) electrostatics with MAX_PROJECT_SYNC_EVENTS (500,000) and
    //    MAX_PROJECT_MCA_BINS (65,536) in one request under 512 MiB.
    assert_eq!(100 * 120 * 2, df_server::bounds::MAX_FEM_MESH_CELLS);
    let mut full_cap = proj;
    full_cap["physics"] = json!({
        "mesh": { "kind": "box", "size_mm": [10.0, 10.0, 5.0], "cells": [100, 120, 2] },
        "materials": {
            "1": {
                "name": "CZT",
                "eps_r": 10.9
            }
        },
        "electrostatics": {
            "electrodes": { "5": 0.0, "6": -500.0 }
        }
    });
    let (code, body, delta) = post_run_measured_in(
        &json!({
            "project": full_cap,
            "lod": "0",
            "spice": "behavioral"
        }),
        ws.path(),
    );
    assert_eq!(code, 200, "accepted full-cap FEM+/api/run failed: {body}");
    assert!(
        delta < MAX_REQUEST_BYTES,
        "full-cap FEM+/api/run peak delta {delta} B >= 512 MiB"
    );
    let rep: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(
        rep["report"]["physics"]["electrostatics"]["field"]["mesh"]["tets"],
        df_server::bounds::MAX_FEM_MESH_TETS
    );
    assert!(
        rep["report"]["analysis"]["mca"]["total_counts"]
            .as_u64()
            .unwrap()
            > 0
    );

    assert!(
        ALLOC.process_peak() < MAX_REQUEST_BYTES,
        "overall process peak {} B >= 512 MiB",
        ALLOC.process_peak()
    );
}

#[test]
fn bl1_sweep_and_sweep_2d_accepted_at_caps_stay_under_512mb() {
    let ws = TempWorkspace::with_library("sweep_caps");
    let _ = df_server::load_catalog_cached(ws.path()).unwrap();

    let raw = fs::read_to_string(repo_root().join("examples/lyso_sipm_tia.dfproj.json"))
        .expect("example project");
    let base_proj: Value = serde_json::from_str(&raw).unwrap();

    // 1. Accepted (200) /api/sweep at exact MAX_PROJECT_SYNC_EVENTS (500,000) + MAX_PROJECT_MCA_BINS (65,536).
    let mut hi_events = base_proj.clone();
    hi_events["source"]["events"] = json!(df_server::bounds::MAX_PROJECT_SYNC_EVENTS);
    hi_events["study"]["mca_bins"] = json!(df_server::bounds::MAX_PROJECT_MCA_BINS);
    let (code, body, delta) = post_measured_in(
        "/api/sweep",
        &json!({
            "project": hi_events,
            "parameter": "R_f",
            "values": [150.0, 330.0],
            "lod": "0",
            "spice": "behavioral"
        }),
        ws.path(),
    );
    assert_eq!(
        code, 200,
        "accepted /api/sweep at event+MCA caps failed: {body}"
    );
    assert!(
        delta < MAX_REQUEST_BYTES,
        "/api/sweep at event+MCA caps peak delta {delta} B >= 512 MiB"
    );
    let sw: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(sw["points"].as_array().unwrap().len(), 2);

    // 2. Accepted (200) /api/sweep at max 32 points + MAX_PROJECT_MCA_BINS (65,536).
    let mut max_pts_proj = base_proj.clone();
    max_pts_proj["source"]["events"] = json!(2_000);
    max_pts_proj["study"]["mca_bins"] = json!(df_server::bounds::MAX_PROJECT_MCA_BINS);
    let rf_32: Vec<f64> = (0..32).map(|i| 100.0 + 10.0 * i as f64).collect();
    let (code, body, delta) = post_measured_in(
        "/api/sweep",
        &json!({
            "project": max_pts_proj,
            "parameter": "R_f",
            "values": rf_32,
            "lod": "0",
            "spice": "behavioral"
        }),
        ws.path(),
    );
    assert_eq!(code, 200, "accepted 32-point /api/sweep failed: {body}");
    assert!(
        delta < MAX_REQUEST_BYTES,
        "32-point /api/sweep peak delta {delta} B >= 512 MiB"
    );
    let sw32: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(sw32["points"].as_array().unwrap().len(), 32);

    // 3. Accepted (200) /api/sweep-2d at exact MAX_SWEEP_2D_CELLS (64 = 8x8) + MAX_PROJECT_MCA_BINS (65,536).
    let vals_x: Vec<f64> = (0..8).map(|i| 100.0 + 30.0 * i as f64).collect();
    let vals_y: Vec<f64> = (0..8).map(|i| 50.0 + 25.0 * i as f64).collect();
    assert_eq!(
        vals_x.len() * vals_y.len(),
        df_server::bounds::MAX_SWEEP_2D_CELLS
    );
    let (code, body, delta) = post_measured_in(
        "/api/sweep-2d",
        &json!({
            "project": max_pts_proj,
            "param_x": "R_f",
            "values_x": vals_x,
            "param_y": "BW_tia",
            "values_y": vals_y,
            "lod": "0",
            "spice": "behavioral"
        }),
        ws.path(),
    );
    assert_eq!(code, 200, "accepted 64-cell /api/sweep-2d failed: {body}");
    assert!(
        delta < MAX_REQUEST_BYTES,
        "64-cell /api/sweep-2d peak delta {delta} B >= 512 MiB"
    );
    let sw2d: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(
        sw2d["cells"].as_array().unwrap().len(),
        df_server::bounds::MAX_SWEEP_2D_CELLS
    );

    // 4. Accepted (200) /api/sweep-2d combining MAX_PROJECT_SYNC_EVENTS (500,000) + MAX_PROJECT_MCA_BINS (65,536).
    let (code, body, delta) = post_measured_in(
        "/api/sweep-2d",
        &json!({
            "project": hi_events,
            "param_x": "R_f",
            "values_x": [150.0, 330.0],
            "param_y": "BW_tia",
            "values_y": [100.0, 150.0],
            "lod": "0",
            "spice": "behavioral"
        }),
        ws.path(),
    );
    assert_eq!(
        code, 200,
        "accepted 500k-event /api/sweep-2d failed: {body}"
    );
    assert!(
        delta < MAX_REQUEST_BYTES,
        "500k-event /api/sweep-2d peak delta {delta} B >= 512 MiB"
    );
    let sw2d_hi: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(sw2d_hi["cells"].as_array().unwrap().len(), 4);

    assert!(
        ALLOC.process_peak() < MAX_REQUEST_BYTES,
        "overall process peak {} B >= 512 MiB",
        ALLOC.process_peak()
    );
}

#[test]
fn bl1_fem_export_field_accepted_at_mesh_cap_stays_under_512mb() {
    let ws = TempWorkspace::empty("fem_cap");
    let fem_raw = fs::read_to_string(repo_root().join("examples/fem_czt_pixelated.dfproj.json"))
        .expect("fem example");
    let mut fem_proj: Value = serde_json::from_str(&fem_raw).unwrap();

    // Exact MAX_FEM_MESH_CELLS (24,000 = 100 x 120 x 2 -> 144,000 tets, 36,663 nodes) combined
    // with MAX_PROJECT_SYNC_EVENTS and MAX_PROJECT_MCA_BINS on the same accepted (200) request.
    assert_eq!(100 * 120 * 2, df_server::bounds::MAX_FEM_MESH_CELLS);
    fem_proj["physics"]["mesh"]["cells"] = json!([100, 120, 2]);
    fem_proj["source"]["events"] = json!(df_server::bounds::MAX_PROJECT_SYNC_EVENTS);
    fem_proj["study"]["mca_bins"] = json!(df_server::bounds::MAX_PROJECT_MCA_BINS);

    let (code, body, delta) = post_measured_in(
        "/api/fem-export-field",
        &json!({ "project": fem_proj, "filename": "cap_24k" }),
        ws.path(),
    );
    assert_eq!(
        code, 200,
        "accepted /api/fem-export-field at MAX_FEM_MESH_CELLS failed: {body}"
    );
    assert!(
        delta < MAX_REQUEST_BYTES,
        "/api/fem-export-field at MAX_FEM_MESH_CELLS peak delta {delta} B >= 512 MiB"
    );
    let v: Value = serde_json::from_str(&body).unwrap();
    assert!(v["phi_w_mid"].as_f64().unwrap().is_finite());
    assert!(v["max_field_kv_cm"].as_f64().unwrap() > 0.0);
    let rel_path = v["rel_path"].as_str().unwrap();
    assert!(ws.path().join(rel_path).is_file());

    assert!(
        ALLOC.process_peak() < MAX_REQUEST_BYTES,
        "overall process peak {} B >= 512 MiB",
        ALLOC.process_peak()
    );
}

#[test]
fn bl1_fem_gmsh_and_structured_bounds_enforce_512mb_cap() {
    let ws = TempWorkspace::with_library("gmsh_caps");
    let _ = df_server::load_catalog_cached(ws.path()).unwrap();
    fs::create_dir_all(ws.path().join("meshes")).unwrap();

    // Valid 6-tet unit cube [0, 1]^3 mm with z=0 faces (tag 5) and z=1 faces (tag 6).
    let valid_msh = "\
$MeshFormat
4.1 0 8
$EndMeshFormat
$Nodes
1 8 1 8
3 1 0 8
1
2
3
4
5
6
7
8
0 0 0
1 0 0
0 1 0
1 1 0
0 0 1
1 0 1
0 1 1
1 1 1
$EndNodes
$Elements
3 10 1 10
2 5 2 2
1 1 2 4
2 1 4 3
2 6 2 2
3 5 6 8
4 5 8 7
3 1 4 6
5 1 2 4 8
6 1 2 6 8
7 1 3 4 8
8 1 3 7 8
9 1 5 6 8
10 1 5 7 8
$EndElements
";
    fs::write(ws.path().join("meshes/unit_cube.msh"), valid_msh).unwrap();

    let fem_raw = fs::read_to_string(repo_root().join("examples/fem_czt_pixelated.dfproj.json"))
        .expect("fem example");
    let mut gmsh_proj: Value = serde_json::from_str(&fem_raw).unwrap();
    gmsh_proj["source"]["events"] = json!(1_000);
    gmsh_proj["physics"]["mesh"] = json!({
        "kind": "gmsh",
        "path": "meshes/unit_cube.msh",
        "unit": "mm"
    });
    gmsh_proj["physics"]["electrostatics"] = json!({
        "electrodes": { "5": 0.0, "6": -500.0 },
        "readout": 6,
        "semiconductor": "czt"
    });

    // 1. Valid Gmsh mesh succeeds (200) on /api/fem-export-field and /api/run under 512 MiB.
    let (code, body, delta) = post_measured_in(
        "/api/fem-export-field",
        &json!({ "project": gmsh_proj, "filename": "gmsh_cube" }),
        ws.path(),
    );
    assert_eq!(code, 200, "valid Gmsh /api/fem-export-field failed: {body}");
    assert!(delta < MAX_REQUEST_BYTES, "delta {delta} B");
    let v: Value = serde_json::from_str(&body).unwrap();
    let max_e = v["max_field_kv_cm"].as_f64().unwrap();
    assert!(
        (max_e - 5.0).abs() < 0.2,
        "expected ~5 kV/cm on 1 mm / 500 V cube, got {max_e}"
    );

    let (code, body, delta) = post_run_measured_in(
        &json!({ "project": gmsh_proj, "lod": "0", "spice": "behavioral" }),
        ws.path(),
    );
    assert_eq!(code, 200, "valid Gmsh /api/run failed: {body}");
    assert!(delta < MAX_REQUEST_BYTES, "delta {delta} B");
    let run_v: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(
        run_v["report"]["physics"]["electrostatics"]["field"]["mesh"]["tets"],
        6
    );

    // 2. Oversized Gmsh node count is rejected with 400 across /api/fem-export-field, /api/run,
    //    /api/sweep, and /api/sweep-2d before reading mesh geometry into memory.
    let node_limit = df_server::bounds::MAX_FEM_MESH_NODES;
    fs::write(
        ws.path().join("meshes/too_many_nodes.msh"),
        format!(
            "$MeshFormat\n4.1 0 8\n$EndMeshFormat\n$Nodes\n1 {} 1 {}\n$EndNodes\n",
            node_limit + 1,
            node_limit + 1
        ),
    )
    .unwrap();
    let mut bad_nodes = gmsh_proj.clone();
    bad_nodes["physics"]["mesh"]["path"] = json!("meshes/too_many_nodes.msh");

    for (ep, payload) in [
        (
            "/api/fem-export-field",
            json!({ "project": bad_nodes, "filename": "reject_gmsh" }),
        ),
        (
            "/api/sweep",
            json!({
                "project": bad_nodes,
                "parameter": "R_f",
                "values": [10000.0, 20000.0],
                "lod": "0",
                "spice": "behavioral"
            }),
        ),
        (
            "/api/sweep-2d",
            json!({
                "project": bad_nodes,
                "param_x": "R_f",
                "values_x": [10000.0, 20000.0],
                "param_y": "BW_tia",
                "values_y": [1.0, 2.0],
                "lod": "0",
                "spice": "behavioral"
            }),
        ),
    ] {
        let (code, body, delta) = post_measured_in(ep, &payload, ws.path());
        assert_eq!(code, 400, "{ep} must reject oversized Gmsh nodes: {body}");
        assert!(delta < MAX_REJECT_BYTES, "{ep} reject allocated {delta} B");
        for needle in ["EN:", "TR:", "physics.mesh", &node_limit.to_string()] {
            assert!(body.contains(needle), "{ep}: `{needle}` missing in: {body}");
        }
    }
    let (code, body, delta) = post_run_measured_in(
        &json!({ "project": bad_nodes, "lod": "0", "spice": "behavioral" }),
        ws.path(),
    );
    assert_eq!(
        code, 400,
        "/api/run must reject oversized Gmsh nodes: {body}"
    );
    assert!(delta < MAX_REJECT_BYTES, "delta {delta} B");
    assert!(body.contains(&node_limit.to_string()), "{body}");

    // 3. Oversized Gmsh tetrahedron count -> 400.
    let tet_limit = df_server::bounds::MAX_FEM_MESH_TETS;
    fs::write(
        ws.path().join("meshes/too_many_tets.msh"),
        format!(
            "$MeshFormat\n4.1 0 8\n$EndMeshFormat\n\
             $Nodes\n1 4 1 4\n3 1 0 4\n1\n2\n3\n4\n0 0 0\n1 0 0\n0 1 0\n0 0 1\n$EndNodes\n\
             $Elements\n1 {} 1 {}\n3 1 4 {}\n$EndElements\n",
            tet_limit + 1,
            tet_limit + 1,
            tet_limit + 1
        ),
    )
    .unwrap();
    let mut bad_tets = gmsh_proj.clone();
    bad_tets["physics"]["mesh"]["path"] = json!("meshes/too_many_tets.msh");
    let (code, body, delta) = post_measured_in(
        "/api/fem-export-field",
        &json!({ "project": bad_tets, "filename": "reject_tets" }),
        ws.path(),
    );
    assert_eq!(code, 400, "{body}");
    assert!(delta < MAX_REJECT_BYTES, "delta {delta} B");
    assert!(
        body.contains("tetrahedra") && body.contains(&tet_limit.to_string()),
        "{body}"
    );

    // 4. Forged header (claims 4 nodes) with oversized node block -> 400.
    fs::write(
        ws.path().join("meshes/forged_nodes.msh"),
        format!(
            "$MeshFormat\n4.1 0 8\n$EndMeshFormat\n$Nodes\n1 4 1 4\n3 1 0 {}\n$EndNodes\n",
            node_limit + 1
        ),
    )
    .unwrap();
    let mut forged = gmsh_proj.clone();
    forged["physics"]["mesh"]["path"] = json!("meshes/forged_nodes.msh");
    let (code, body, delta) = post_measured_in(
        "/api/fem-export-field",
        &json!({ "project": forged, "filename": "reject_forged" }),
        ws.path(),
    );
    assert_eq!(code, 400, "{body}");
    assert!(delta < MAX_REJECT_BYTES, "delta {delta} B");

    // 5. Oversized Gmsh boundary-face count -> 400.
    let face_limit = df_server::bounds::MAX_FEM_MESH_FACES;
    fs::write(
        ws.path().join("meshes/too_many_faces.msh"),
        format!(
            "$MeshFormat\n4.1 0 8\n$EndMeshFormat\n$Elements\n1 {} 1 {}\n2 5 2 {}\n$EndElements\n",
            face_limit + 1,
            face_limit + 1,
            face_limit + 1
        ),
    )
    .unwrap();
    let mut bad_faces = gmsh_proj.clone();
    bad_faces["physics"]["mesh"]["path"] = json!("meshes/too_many_faces.msh");
    let (code, body, delta) = post_measured_in(
        "/api/fem-export-field",
        &json!({ "project": bad_faces, "filename": "reject_faces" }),
        ws.path(),
    );
    assert_eq!(code, 400, "{body}");
    assert!(delta < MAX_REJECT_BYTES, "delta {delta} B");

    // 6. Solid Cylinder quadratic expansion (r_inner_mm = 0, cells = [1, 4000, 1] -> 1,000,000 cells) -> 400.
    let mut bad_cyl = gmsh_proj.clone();
    bad_cyl["physics"]["mesh"] = json!({
        "kind": "cylinder",
        "r_inner_mm": 0.0,
        "r_outer_mm": 5.0,
        "height_mm": 5.0,
        "cells": [1, 4000, 1]
    });
    let (code, body, delta) = post_measured_in(
        "/api/fem-export-field",
        &json!({ "project": bad_cyl, "filename": "reject_cyl" }),
        ws.path(),
    );
    assert_eq!(code, 400, "{body}");
    assert!(delta < MAX_REJECT_BYTES, "delta {delta} B");
    assert!(
        body.contains("physics.mesh.cells")
            && body.contains(&df_server::bounds::MAX_FEM_MESH_CELLS.to_string()),
        "{body}"
    );

    // 7. Thin Box exceeding MAX_FEM_MESH_NODES (24,000 x 1 x 1 -> 96,004 nodes) -> 400.
    let mut bad_thin = gmsh_proj.clone();
    bad_thin["physics"]["mesh"] = json!({
        "kind": "box",
        "size_mm": [10.0, 10.0, 5.0],
        "cells": [df_server::bounds::MAX_FEM_MESH_CELLS, 1, 1]
    });
    let (code, body, delta) = post_measured_in(
        "/api/fem-export-field",
        &json!({ "project": bad_thin, "filename": "reject_thin" }),
        ws.path(),
    );
    assert_eq!(code, 400, "{body}");
    assert!(delta < MAX_REJECT_BYTES, "delta {delta} B");
    assert!(
        body.contains("physics.mesh.cells") && body.contains(&node_limit.to_string()),
        "{body}"
    );

    // 8. Pixel-aligned Box expansion (cells = [1, 1, 24_000] with pixel_anode_mm -> 4x4x24_000 = 384_000 cells) -> 400.
    let mut bad_pix = gmsh_proj.clone();
    bad_pix["physics"]["mesh"] = json!({
        "kind": "box",
        "size_mm": [10.0, 10.0, 5.0],
        "cells": [1, 1, df_server::bounds::MAX_FEM_MESH_CELLS],
        "pixel_anode_mm": [2.0, 2.0]
    });
    let (code, body, delta) = post_measured_in(
        "/api/fem-export-field",
        &json!({ "project": bad_pix, "filename": "reject_pix_expand" }),
        ws.path(),
    );
    assert_eq!(code, 400, "{body}");
    assert!(delta < MAX_REJECT_BYTES, "delta {delta} B");
    assert!(
        body.contains("physics.mesh.cells")
            && body.contains(&df_server::bounds::MAX_FEM_MESH_CELLS.to_string()),
        "{body}"
    );

    // 9. Oversized Gmsh file (> MAX_FEM_GMSH_FILE_BYTES) is rejected by metadata before reading.
    let byte_limit = df_server::bounds::MAX_FEM_GMSH_FILE_BYTES;
    fs::File::create(ws.path().join("meshes/oversized.msh"))
        .unwrap()
        .set_len(byte_limit + 1)
        .unwrap();
    let mut bad_size = gmsh_proj.clone();
    bad_size["physics"]["mesh"]["path"] = json!("meshes/oversized.msh");
    let (code, body, delta) = post_measured_in(
        "/api/fem-export-field",
        &json!({ "project": bad_size, "filename": "reject_size" }),
        ws.path(),
    );
    assert_eq!(code, 400, "{body}");
    assert!(delta < MAX_REJECT_BYTES, "delta {delta} B");
    assert!(body.contains(&byte_limit.to_string()), "{body}");
    let (code, body, delta) = post_run_measured_in(
        &json!({ "project": bad_size, "lod": "0", "spice": "behavioral" }),
        ws.path(),
    );
    assert_eq!(code, 400, "{body}");
    assert!(delta < MAX_REJECT_BYTES, "delta {delta} B");
    assert!(body.contains(&byte_limit.to_string()), "{body}");

    // 10. Oversized Gmsh total elements (type 1 line records) -> 400.
    let elem_limit = df_server::bounds::MAX_FEM_MESH_ELEMENTS;
    fs::write(
        ws.path().join("meshes/too_many_elems.msh"),
        format!(
            "$MeshFormat\n4.1 0 8\n$EndMeshFormat\n$Elements\n1 {} 1 {}\n1 1 1 {}\n$EndElements\n",
            elem_limit + 1,
            elem_limit + 1,
            elem_limit + 1
        ),
    )
    .unwrap();
    let mut bad_elems = gmsh_proj;
    bad_elems["physics"]["mesh"]["path"] = json!("meshes/too_many_elems.msh");
    let (code, body, delta) = post_measured_in(
        "/api/fem-export-field",
        &json!({ "project": bad_elems, "filename": "reject_elems" }),
        ws.path(),
    );
    assert_eq!(code, 400, "{body}");
    assert!(delta < MAX_REJECT_BYTES, "delta {delta} B");
    assert!(body.contains(&elem_limit.to_string()), "{body}");
}

/// Writes a Gmsh `.msh` 4.1 ASCII box `[0, size_mm]` meshed as `n[0] x n[1] x n[2]` Kuhn-split
/// hexahedra (6 tetrahedra each, volume entity 1), with the `z = 0` face triangles on surface
/// entity 5 and the `z = size_mm[2]` face triangles on surface entity 6.
fn kuhn_box_msh(size_mm: [f64; 3], n: [usize; 3]) -> String {
    use std::fmt::Write as _;
    const PERMS: [[usize; 3]; 6] = [
        [0, 1, 2],
        [0, 2, 1],
        [1, 0, 2],
        [1, 2, 0],
        [2, 0, 1],
        [2, 1, 0],
    ];
    let [nx, ny, nz] = n;
    let id = |i: usize, j: usize, k: usize| 1 + i + (nx + 1) * (j + (ny + 1) * k);
    let n_nodes = (nx + 1) * (ny + 1) * (nz + 1);
    let n_tets = 6 * nx * ny * nz;
    let n_faces = 2 * nx * ny;
    let total = n_tets + 2 * n_faces;
    let mut s = String::with_capacity(40 * (2 * n_nodes + total));
    s.push_str("$MeshFormat\n4.1 0 8\n$EndMeshFormat\n");
    writeln!(s, "$Nodes\n1 {n_nodes} 1 {n_nodes}\n3 1 0 {n_nodes}").unwrap();
    for t in 1..=n_nodes {
        writeln!(s, "{t}").unwrap();
    }
    for k in 0..=nz {
        for j in 0..=ny {
            for i in 0..=nx {
                writeln!(
                    s,
                    "{} {} {}",
                    size_mm[0] * i as f64 / nx as f64,
                    size_mm[1] * j as f64 / ny as f64,
                    size_mm[2] * k as f64 / nz as f64
                )
                .unwrap();
            }
        }
    }
    s.push_str("$EndNodes\n");
    writeln!(s, "$Elements\n3 {total} 1 {total}").unwrap();
    let mut tag = 0usize;
    for (surface, k) in [(5usize, 0usize), (6, nz)] {
        writeln!(s, "2 {surface} 2 {n_faces}").unwrap();
        for j in 0..ny {
            for i in 0..nx {
                let (a, b, c, d) = (
                    id(i, j, k),
                    id(i + 1, j, k),
                    id(i + 1, j + 1, k),
                    id(i, j + 1, k),
                );
                tag += 1;
                writeln!(s, "{tag} {a} {b} {c}").unwrap();
                tag += 1;
                writeln!(s, "{tag} {a} {c} {d}").unwrap();
            }
        }
    }
    writeln!(s, "3 1 4 {n_tets}").unwrap();
    for k in 0..nz {
        for j in 0..ny {
            for i in 0..nx {
                for p in PERMS {
                    let mut c = [i, j, k];
                    let mut v = [id(i, j, k); 4];
                    for (step, ax) in p.iter().enumerate() {
                        c[*ax] += 1;
                        v[step + 1] = id(c[0], c[1], c[2]);
                    }
                    tag += 1;
                    writeln!(s, "{tag} {} {} {} {}", v[0], v[1], v[2], v[3]).unwrap();
                }
            }
        }
    }
    s.push_str("$EndElements\n");
    s
}

#[test]
fn bl1_fem_gmsh_accepted_at_tet_cap_stays_under_512mb() {
    // DZ.BL.1: a Gmsh mesh exactly at MAX_FEM_MESH_TETS (40 x 40 x 15 Kuhn cells -> 144,000
    // tetrahedra, 26,896 nodes, 6,400 tagged boundary triangles) must pass the streaming
    // `check_gmsh_mesh_file` guard, be accepted (200) by /api/fem-export-field together with
    // MAX_PROJECT_SYNC_EVENTS + MAX_PROJECT_MCA_BINS, and keep the request peak under 512 MiB.
    let ws = TempWorkspace::empty("gmsh_tet_cap");
    fs::create_dir_all(ws.path().join("meshes")).unwrap();
    let cells = [40usize, 40, 15];
    assert_eq!(
        6 * cells[0] * cells[1] * cells[2],
        df_server::bounds::MAX_FEM_MESH_TETS
    );
    let msh = kuhn_box_msh([10.0, 10.0, 5.0], cells);
    fs::write(ws.path().join("meshes/cap_box.msh"), msh).unwrap();

    let counts = df_server::bounds::check_gmsh_mesh_file(ws.path(), "meshes/cap_box.msh")
        .expect("Gmsh mesh at MAX_FEM_MESH_TETS must pass the guard");
    assert_eq!(counts.tets, df_server::bounds::MAX_FEM_MESH_TETS);
    assert_eq!(counts.nodes, 41 * 41 * 16);
    assert_eq!(counts.faces, 2 * 2 * 40 * 40);
    let byte_cap = df_server::bounds::MAX_FEM_GMSH_FILE_BYTES;
    assert!(counts.file_bytes <= byte_cap);

    let fem_raw = fs::read_to_string(repo_root().join("examples/fem_czt_pixelated.dfproj.json"))
        .expect("fem example");
    let mut proj: Value = serde_json::from_str(&fem_raw).unwrap();
    proj["source"]["events"] = json!(df_server::bounds::MAX_PROJECT_SYNC_EVENTS);
    proj["study"]["mca_bins"] = json!(df_server::bounds::MAX_PROJECT_MCA_BINS);
    proj["physics"]["mesh"] = json!({
        "kind": "gmsh",
        "path": "meshes/cap_box.msh",
        "unit": "mm"
    });
    proj["physics"]["electrostatics"] = json!({
        "electrodes": { "5": 0.0, "6": -500.0 },
        "readout": 6,
        "semiconductor": "czt"
    });

    let (code, body, delta) = post_measured_in(
        "/api/fem-export-field",
        &json!({ "project": proj, "filename": "gmsh_tet_cap" }),
        ws.path(),
    );
    assert_eq!(
        code, 200,
        "accepted Gmsh /api/fem-export-field at MAX_FEM_MESH_TETS failed: {body}"
    );
    assert!(
        delta < MAX_REQUEST_BYTES,
        "Gmsh /api/fem-export-field at MAX_FEM_MESH_TETS peak delta {delta} B >= 512 MiB"
    );
    let v: Value = serde_json::from_str(&body).unwrap();
    // Planar 5 mm slab at 500 V with insulated side walls: the exact field is uniform
    // 500 V / 0.5 cm = 1 kV/cm, which P1 elements represent exactly (linear potential).
    let max_e = v["max_field_kv_cm"].as_f64().unwrap();
    assert!(
        (max_e - 1.0).abs() < 0.05,
        "expected ~1 kV/cm on 5 mm / 500 V slab, got {max_e}"
    );
    assert!(v["phi_w_mid"].as_f64().unwrap().is_finite());
    let rel_path = v["rel_path"].as_str().unwrap();
    assert!(ws.path().join(rel_path).is_file());

    assert!(
        ALLOC.process_peak() < MAX_REQUEST_BYTES,
        "overall process peak {} B >= 512 MiB",
        ALLOC.process_peak()
    );
}
