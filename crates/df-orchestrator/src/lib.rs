pub mod cache;
pub mod diagnostics;
pub mod physics;
pub mod sweep;

use df_cad_bridge::{convert_step_to_stl, generate_prism_binary_stl, load_stl, LoadedMesh};
use df_catalog::{Catalog, LoadedComponent};
use df_core::sha256_json;
use df_engine_lod0::timing::{run_timing, TimingArtifact, TimingParams, TimingSummary};
use df_engine_lod0::{
    run_analysis, run_lod0_electronics, run_sensor_response, AnalysisArtifact, ElectronicsArtifact,
    SensorArtifact, SensorCalibOverride, TransportArtifact,
};
use df_g4_bridge::{
    detect_g4_runner, run_geant4_transport_with, win_path_to_wsl, G4Progress, G4RunRequest,
    G4RunSummary,
};
use df_schema::{eval_expression, FidelityLevel, GeometryShape, ProjectFile};
use df_spice_bridge::{
    detect_spice_engine, run_spice_cosim, SpiceCoSimSummary, SpiceEngine, SpiceSimParams,
};
pub use diagnostics::{
    evaluate_physics_diagnostics, DiagnosticItem, DiagnosticSeverity, DiagnosticsInput,
    PhysicsDiagnostics,
};
use serde::{de::DeserializeOwned, Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Instant;
pub use sweep::{
    Sweep2dCell, Sweep2dReport, Sweep2dRequest, SweepPoint, SweepReport, SweepRequest,
};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HardwareSummary {
    pub cpu_logical_cores: usize,
    pub ram_total_gb: f64,
    pub has_wsl_geant4: bool,
    pub has_wsl_root: bool,
    pub has_ngspice: bool,
    pub has_ltspice: bool,
}

impl Default for HardwareSummary {
    fn default() -> Self {
        Self {
            cpu_logical_cores: 4,
            ram_total_gb: 16.0,
            has_wsl_geant4: false,
            has_wsl_root: false,
            has_ngspice: false,
            has_ltspice: false,
        }
    }
}

impl HardwareSummary {
    pub fn load_or_default(env_profile_path: &Path) -> Self {
        let Ok(raw) = fs::read_to_string(env_profile_path) else {
            return Self::default();
        };
        let Ok(v) = serde_json::from_str::<serde_json::Value>(&raw) else {
            return Self::default();
        };
        let cores = v["hardware"]["cpu_logical_cores"].as_u64().unwrap_or(4) as usize;
        let ram = v["hardware"]["ram_total_gb"].as_f64().unwrap_or(16.0);
        let has_wsl_g4 = v["wsl2"]["tools"]["geant4-config"].is_string();
        let has_wsl_root = v["wsl2"]["tools"]["root"].is_string();
        let has_ngspice = v["windows_path_tools"]["ngspice"].is_string()
            || v["wsl2"]["tools"]["ngspice"].is_string();
        let has_ltspice = v["windows_path_tools"]["ltspice"].is_string()
            || v["windows_detected_dirs"]["ltspice_dirs"]
                .as_array()
                .is_some_and(|a| !a.is_empty());
        Self {
            cpu_logical_cores: cores,
            ram_total_gb: ram,
            has_wsl_geant4: has_wsl_g4,
            has_wsl_root,
            has_ngspice,
            has_ltspice,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum StageStatus {
    CacheHit,
    Computed,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StageRecord {
    pub stage: String,
    pub cache_key: String,
    pub status: StageStatus,
    pub elapsed_ms: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PlanReport {
    pub project_name: String,
    pub requested_lod: FidelityLevel,
    pub resolved_lod: FidelityLevel,
    pub transport_backend: String,
    pub electronics_backend: String,
    pub resolved_parameters: BTreeMap<String, f64>,
    pub stage_keys: BTreeMap<String, String>,
    pub hardware: HardwareSummary,
    pub advisories: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SampleWaveform {
    pub t_ns: Vec<f64>,
    pub current_ua: Vec<f64>,
    pub voltage_mv: Vec<f64>,
    pub rail_v: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StudyReport {
    pub project_name: String,
    pub resolved_lod: FidelityLevel,
    pub transport_backend: String,
    pub electronics_backend: String,
    pub stages: Vec<StageRecord>,
    pub analysis: AnalysisArtifact,
    pub sample_waveform: SampleWaveform,
    pub g4_summary: Option<G4RunSummary>,
    pub spice_summary: Option<SpiceCoSimSummary>,
    /// Effective sensor parameters at the simulated temperature and bias.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sensor_operating_point: Option<df_engine_lod0::SensorOperatingPoint>,
    /// Leading-edge / CFD time resolution and CTR of the timed events (stage `6_timing`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timing: Option<TimingSummary>,
    /// FEM multiphysics results (stages `0_fem_*`), when the project has a `physics` block.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub physics: Option<physics::PhysicsReport>,
    pub advisories: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shielding: Option<df_engine_lod0::ShieldingReport>,
    /// Broad-beam build-up factor `observed_g4_transmission / narrow_beam_beer_lambert` when running Geant4 physical shielding (LOD-1/LOD-2).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub build_up_factor: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub diagnostics: Option<PhysicsDiagnostics>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct GeometryArtifact {
    shape: String,
    x_mm: f64,
    y_mm: f64,
    z_mm: f64,
    r_mm: f64,
    node_count: usize,
    /// Mesh crystals (STL, STEP, hex prism): face planes `[nx, ny, nz, d]` and readout-face area if
    /// the mesh is convex; LOD-0 then walks photons in the real shape instead of the bounding box.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    polyhedron: Option<(Vec<[f64; 4]>, f64)>,
    /// Why a mesh crystal has no polyhedron (e.g. "mesh is not convex").
    #[serde(default, skip_serializing_if = "Option::is_none")]
    polyhedron_error: Option<String>,
}

impl GeometryArtifact {
    /// Primary source: geometry from the project, cone towards a disk that covers the crystal
    /// cross-section, gamma lines of the nuclide or the single `energy_kev`.
    fn source_model(
        &self,
        src: &df_schema::SourceConfig,
        e_kev: f64,
    ) -> Result<df_engine_lod0::SourceModel, String> {
        let lines = match &src.nuclide {
            Some(n) => {
                df_engine_lod0::nuclide_lines(n).ok_or_else(|| format!("unknown nuclide '{n}'"))?
            }
            None => vec![(e_kev, 1.0)],
        };
        let r_acc = if self.shape == "cylinder" {
            self.r_mm
        } else {
            (0.5 * self.x_mm).hypot(0.5 * self.y_mm)
        };
        Ok(df_engine_lod0::SourceModel::new(
            &src.geometry,
            r_acc,
            lines,
        ))
    }

    /// Crystal shape for LOD-0 (bounding box for a non-convex mesh).
    fn crystal_shape(&self) -> df_engine_lod0::CrystalShape {
        match &self.polyhedron {
            Some((planes, area)) => df_engine_lod0::CrystalShape::Polyhedron {
                planes: planes.clone(),
                readout_area_mm2: *area,
            },
            None => df_engine_lod0::CrystalShape::from_dims(
                &self.shape,
                self.x_mm,
                self.y_mm,
                self.r_mm,
            ),
        }
    }

    /// Scintillator from a triangle mesh: G4 gets the STL, LOD-0 the convex polyhedron.
    fn set_mesh(&mut self, stl_path: &Path, loaded: &LoadedMesh) -> Result<(), String> {
        let g4_path = if cfg!(windows) {
            win_path_to_wsl(stl_path)?
        } else {
            stl_path.display().to_string()
        };
        self.shape = format!("stl:{g4_path}");
        self.x_mm = loaded.summary.size_mm[0].max(0.5);
        self.y_mm = loaded.summary.size_mm[1].max(0.5);
        self.z_mm = loaded.summary.size_mm[2].max(0.5);
        let tris: Vec<[[f64; 3]; 3]> = loaded
            .triangles
            .iter()
            .map(|t| [t.v0, t.v1, t.v2])
            .collect();
        match df_engine_lod0::CrystalShape::convex_from_triangles(&tris) {
            Ok(df_engine_lod0::CrystalShape::Polyhedron {
                planes,
                readout_area_mm2,
            }) => {
                self.polyhedron = Some((planes, readout_area_mm2));
                self.polyhedron_error = None;
            }
            Ok(_) => {}
            Err(e) => {
                self.polyhedron = None;
                self.polyhedron_error = Some(e);
            }
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct TransportStageBundle {
    transport: TransportArtifact,
    g4_summary: Option<G4RunSummary>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct ElectronicsStageBundle {
    electronics: ElectronicsArtifact,
    spice_summary: Option<SpiceCoSimSummary>,
}

#[derive(Debug, Clone, Default)]
pub struct RunOptions {
    pub lod_override: Option<FidelityLevel>,
    pub spice_preference: Option<String>,
}

/// Per-event stage artifacts behind a [`StudyReport`] (for archiving and export).
/// Events are aligned 1:1 by index across transport, sensor and electronics.
#[derive(Debug, Clone)]
pub struct StudyData {
    pub transport: TransportArtifact,
    pub sensor: SensorArtifact,
    pub electronics: ElectronicsArtifact,
    /// Per-event time stamps of the timed events (None if timing is disabled).
    pub timing: Option<TimingArtifact>,
}

/// Observer for a running study. Returning `false` from either method cancels the study.
pub trait RunHooks {
    /// Called after each finished stage.
    fn stage_done(&mut self, rec: &StageRecord) -> bool;
    /// Called periodically from inside long stages (e.g. Geant4 transport).
    fn progress(&mut self, _stage: &str, _done: u64, _total: u64) -> bool {
        true
    }
}

/// No observer: never cancels.
impl RunHooks for () {
    fn stage_done(&mut self, _rec: &StageRecord) -> bool {
        true
    }
}

struct ClosureHooks<'a>(&'a mut dyn FnMut(&StageRecord) -> bool);

impl RunHooks for ClosureHooks<'_> {
    fn stage_done(&mut self, rec: &StageRecord) -> bool {
        (self.0)(rec)
    }
}

pub struct Orchestrator {
    cache_dir: PathBuf,
    hardware: HardwareSummary,
    /// Cache writes (hash + disk) running behind the next stage; joined before a run returns.
    pending_writes: std::sync::Mutex<Vec<std::thread::JoinHandle<Result<(), String>>>>,
}

impl Orchestrator {
    pub fn new(cache_dir: PathBuf, hardware: HardwareSummary) -> Self {
        Self {
            cache_dir,
            hardware,
            pending_writes: std::sync::Mutex::new(Vec::new()),
        }
    }

    /// Waits for every deferred cache write of this orchestrator and returns the first error.
    fn join_pending_writes(&self) -> Result<(), String> {
        let handles = std::mem::take(&mut *self.pending_writes.lock().unwrap());
        let mut first = Ok(());
        for h in handles {
            let r = h
                .join()
                .unwrap_or_else(|_| Err("cache writer panicked".to_string()));
            if first.is_ok() {
                first = r;
            }
        }
        first
    }

    fn project_root(&self) -> PathBuf {
        self.cache_dir
            .parent()
            .map(Path::to_path_buf)
            .unwrap_or_else(|| PathBuf::from("."))
    }

    fn resolve_execution(
        &self,
        requested: FidelityLevel,
        spice_pref: Option<&str>,
    ) -> (
        FidelityLevel,
        Option<PathBuf>,
        Option<SpiceEngine>,
        Vec<String>,
    ) {
        let mut advisories = Vec::new();
        let force_behavioral = spice_pref.is_some_and(|p| p.eq_ignore_ascii_case("behavioral"));
        let detected_spice = if force_behavioral {
            None
        } else {
            detect_spice_engine(spice_pref)
        };
        let detected_g4 = detect_g4_runner(&self.project_root());

        match requested {
            FidelityLevel::Lod0 => (FidelityLevel::Lod0, None, None, advisories),
            FidelityLevel::Auto => {
                if detected_g4.is_some() || detected_spice.is_some() {
                    (FidelityLevel::Lod1, detected_g4, detected_spice, advisories)
                } else {
                    advisories.push(
                        "Neither df-g4-runner nor SPICE binary detected; running LOD-0."
                            .to_string(),
                    );
                    (FidelityLevel::Lod0, None, None, advisories)
                }
            }
            FidelityLevel::Lod1 | FidelityLevel::Lod2 | FidelityLevel::Lod3 => {
                if requested == FidelityLevel::Lod3 {
                    advisories.push(
                        "Requested Lod3: running LOD-2 Geant4 Optical + SPICE (use field-sim or COMSOL Field tab for FEM Shockley-Ramo)."
                            .to_string(),
                    );
                }
                if detected_g4.is_none() {
                    advisories.push(
                        "df-g4-runner binary not found; using LOD-0 analytic transport."
                            .to_string(),
                    );
                }
                if detected_spice.is_none() {
                    advisories.push(
                        "SPICE engine unavailable; using LOD-0 behavioral electronics.".to_string(),
                    );
                }
                let eff_lod = if (requested == FidelityLevel::Lod2
                    || requested == FidelityLevel::Lod3)
                    && detected_g4.is_some()
                {
                    FidelityLevel::Lod2
                } else if detected_g4.is_some() || detected_spice.is_some() {
                    FidelityLevel::Lod1
                } else {
                    FidelityLevel::Lod0
                };
                (eff_lod, detected_g4, detected_spice, advisories)
            }
        }
    }

    fn resolve_stage_keys(
        &self,
        project: &ProjectFile,
        catalog: &Catalog,
        resolved_params: &BTreeMap<String, f64>,
        resolved_lod: FidelityLevel,
        transport_backend: &str,
        electronics_backend: &str,
    ) -> Result<(BTreeMap<String, String>, GeometryArtifact), String> {
        let scint = catalog.get(&project.scintillator_component_id)?;
        let (sensor, sensor_temp_k) = effective_sensor(catalog, project, resolved_params)?;
        let sensor = &sensor;
        let circuit = catalog.get(&project.electronics.circuit_component_id)?;

        let mut geo_art = GeometryArtifact {
            shape: "box".to_string(),
            x_mm: 3.0,
            y_mm: 3.0,
            z_mm: 20.0,
            r_mm: 10.0,
            node_count: project.geometry.len(),
            polyhedron: None,
            polyhedron_error: None,
        };
        let mut resolved_geo = Vec::new();
        for node in &project.geometry {
            let desc = match &node.shape {
                GeometryShape::Box { x_mm, y_mm, z_mm } => {
                    let x = eval_expression(x_mm, resolved_params)?;
                    let y = eval_expression(y_mm, resolved_params)?;
                    let z = eval_expression(z_mm, resolved_params)?;
                    if node.role == "scintillator" {
                        geo_art.shape = "box".to_string();
                        geo_art.x_mm = x;
                        geo_art.y_mm = y;
                        geo_art.z_mm = z;
                    }
                    format!("box:{x:.6}:{y:.6}:{z:.6}")
                }
                GeometryShape::Cylinder {
                    radius_mm,
                    length_mm,
                } => {
                    let r = eval_expression(radius_mm, resolved_params)?;
                    let l = eval_expression(length_mm, resolved_params)?;
                    if node.role == "scintillator" {
                        geo_art.shape = "cylinder".to_string();
                        geo_art.r_mm = r;
                        geo_art.z_mm = l;
                    }
                    format!("cyl:{r:.6}:{l:.6}")
                }
                GeometryShape::HexPrism {
                    across_flats_mm,
                    length_mm,
                } => {
                    let af = eval_expression(across_flats_mm, resolved_params)?;
                    let l = eval_expression(length_mm, resolved_params)?;
                    if node.role == "scintillator" {
                        // circumradius = across-flats / √3; the STL is shared by G4 and LOD-0
                        let bytes = generate_prism_binary_stl(6, af / 3f64.sqrt(), l);
                        let stl_path = self
                            .cache_dir
                            .join("_shapes")
                            .join(format!("hex_{}.stl", &df_core::sha256_bytes(&bytes)[..16]));
                        if !stl_path.exists() {
                            if let Some(dir) = stl_path.parent() {
                                fs::create_dir_all(dir).map_err(|e| format!("{e}"))?;
                            }
                            crate::cache::atomic_write(&stl_path, &bytes)?;
                        }
                        let loaded = load_stl(&stl_path, "mm")?;
                        geo_art.set_mesh(&stl_path, &loaded)?;
                    }
                    format!("hex:{af:.6}:{l:.6}")
                }
                GeometryShape::ExternalCad { format, path, unit } => {
                    let raw_path = Path::new(path);
                    let abs_path = if raw_path.is_absolute() {
                        raw_path.to_path_buf()
                    } else {
                        self.project_root().join(raw_path)
                    };
                    let fmt_low = format.trim().to_ascii_lowercase();
                    let stl_path = if fmt_low == "step" || fmt_low == "stp" {
                        let out_stl = self.cache_dir.join("_cad_step").join(
                            abs_path
                                .file_stem()
                                .and_then(|s| s.to_str())
                                .unwrap_or("model")
                                .to_string()
                                + ".stl",
                        );
                        if let Some(p) = out_stl.parent() {
                            let _ = fs::create_dir_all(p);
                        }
                        convert_step_to_stl(&abs_path, &out_stl)?
                    } else {
                        abs_path
                    };
                    let loaded = load_stl(&stl_path, unit)?;
                    if node.role == "scintillator" {
                        geo_art.set_mesh(&stl_path, &loaded)?;
                    }
                    // "cad2": geometry artifacts now carry the LOD-0 polyhedron
                    format!(
                        "cad2:{}:{}:{}:{:.6}",
                        loaded.summary.format,
                        loaded.summary.sha256,
                        unit,
                        loaded.summary.volume_mm3
                    )
                }
            };
            resolved_geo.push((
                node.id.clone(),
                node.role.clone(),
                node.component_ref.clone(),
                desc,
                node.position_mm,
                node.rotation_deg,
            ));
        }

        let k_geo = sha256_json(&resolved_geo)?;

        let e_kev = eval_expression(&project.source.energy_kev, resolved_params)?;
        let g4_bin_hash = if transport_backend.starts_with("geant4") {
            detect_g4_runner(&self.project_root())
                .and_then(|p| fs::read(p).ok())
                .map(|b| df_core::sha256_bytes(&b))
                .unwrap_or_default()
        } else {
            String::new()
        };
        let k_transport = sha256_json(&(
            &g4_bin_hash,
            &k_geo,
            &scint.manifest_hash,
            &project.source.particle,
            &project.source.isotope,
            &project.source.isotope_mix,
            &project.shielding_layers,
            e_kev.to_bits(),
            (&project.source.geometry, &project.source.nuclide),
            project.source.events,
            project.source.seed,
            transport_backend,
            df_engine_lod0::ENGINE_VERSION,
        ))?;

        let bias_v = eval_expression(&project.sensor.bias_v, resolved_params)?;
        let temp_k = eval_expression(&project.electronics.temperature_k, resolved_params)?;
        let k_deadtime = sha256_json(&(
            project.source.activity_bq.map(f64::to_bits),
            project.source.distance_mm.map(f64::to_bits),
            project.source.dead_time_model,
            project.source.dead_time_ns.map(f64::to_bits),
            project.source.pileup_resolving_ns.map(f64::to_bits),
        ))?;
        let k_sensor = sha256_json(&(
            &k_transport,
            &k_deadtime,
            &scint.manifest_hash,
            &sensor.manifest_hash,
            bias_v.to_bits(),
            temp_k.to_bits(),
            project.sensor.calibrated_dcr_kcps.map(f64::to_bits),
            project
                .sensor
                .calibrated_dcr_temp_coeff_per_k
                .map(f64::to_bits),
            project
                .sensor
                .calibrated_pmt_gain_at_v0_1e6
                .map(f64::to_bits),
            project.sensor.calibrated_pmt_hv_exponent.map(f64::to_bits),
            project.sensor.calibrated_pmt_tts_sigma_ns.map(f64::to_bits),
            project.sensor.calibrated_pmt_dcr_hz.map(f64::to_bits),
            project.sensor.optical_collection_eff.to_bits(),
            project.source.seed,
            sensor_temp_k.to_bits(),
        ))?;
        let fem_keys = match &project.physics {
            Some(ph) => physics::fem_keys(ph, &self.project_root())?,
            None => BTreeMap::new(),
        };
        // the heat solution replaces the sensor temperature: key the sensor stage on it
        let k_sensor = if physics::sensor_coupled(project) {
            sha256_json(&(&k_sensor, &fem_keys[physics::STAGE_HEAT]))?
        } else {
            k_sensor
        };

        let rf = eval_expression(&project.electronics.feedback_r_ohm, resolved_params)?;
        let bw = eval_expression(&project.electronics.bandwidth_mhz, resolved_params)?;
        let spice_hashes: Vec<&str> = circuit
            .spice_subcircuits
            .iter()
            .map(|s| s.sha256.as_str())
            .collect();
        let k_electronics = sha256_json(&(
            &k_sensor,
            &circuit.manifest_hash,
            &spice_hashes,
            rf.to_bits(),
            bw.to_bits(),
            temp_k.to_bits(),
            project.electronics.rail_v.to_bits(),
            project.electronics.spice_event_subset,
            resolved_lod,
            electronics_backend,
        ))?;

        let k_analysis = sha256_json(&(&k_electronics, project.study.mca_bins))?;
        let k_timing = sha256_json(&(
            &k_analysis,
            &project.study.timing,
            &scint.manifest_hash,
            TIMING_MODEL_VERSION,
        ))?;

        let mut keys = BTreeMap::new();
        keys.insert("1_geometry".to_string(), k_geo);
        keys.insert("2_transport".to_string(), k_transport);
        keys.insert("3_sensor".to_string(), k_sensor);
        keys.insert("4_electronics".to_string(), k_electronics);
        keys.insert("5_analysis".to_string(), k_analysis);
        keys.insert("6_timing".to_string(), k_timing);
        keys.extend(fem_keys);
        Ok((keys, geo_art))
    }

    fn load_or_compute_with_policy<T, F>(
        &self,
        stage: &str,
        key: &str,
        use_disk_cache: bool,
        compute: F,
    ) -> Result<(T, StageRecord), String>
    where
        T: Serialize + DeserializeOwned,
        F: FnOnce(&Path) -> Result<T, String>,
    {
        if !use_disk_cache {
            let t0 = Instant::now();
            let dir = self.cache_dir.join(stage).join(&key[..16]);
            let val = compute(&dir)?;
            return Ok((
                val,
                StageRecord {
                    stage: stage.to_string(),
                    cache_key: key[..16].to_string(),
                    status: StageStatus::Computed,
                    elapsed_ms: t0.elapsed().as_secs_f64() * 1000.0,
                },
            ));
        }
        self.load_or_compute(stage, key, compute)
    }

    fn load_or_compute<T, F>(
        &self,
        stage: &str,
        key: &str,
        compute: F,
    ) -> Result<(T, StageRecord), String>
    where
        T: Serialize + DeserializeOwned,
        F: FnOnce(&Path) -> Result<T, String>,
    {
        let t0 = Instant::now();
        let dir = self.cache_dir.join(stage).join(&key[..16]);

        if let Ok(val) = cache::read_entry::<T>(&dir, key) {
            return Ok((
                val,
                StageRecord {
                    stage: stage.to_string(),
                    cache_key: key[..16].to_string(),
                    status: StageStatus::CacheHit,
                    elapsed_ms: t0.elapsed().as_secs_f64() * 1000.0,
                },
            ));
        }

        fs::create_dir_all(&dir)
            .map_err(|e| format!("Failed creating cache dir '{}': {e}", dir.display()))?;
        let val = compute(&dir)?;
        // Serialize here (needs `val`), hash and write on a helper thread behind the next stage.
        let bytes = cache::serialize_artifact(stage, &val)?;
        let (stage_owned, key_owned) = (stage.to_string(), key.to_string());
        let handle = std::thread::spawn(move || {
            cache::write_entry_bytes(&dir, &stage_owned, &key_owned, &bytes)
        });
        self.pending_writes.lock().unwrap().push(handle);

        Ok((
            val,
            StageRecord {
                stage: stage.to_string(),
                cache_key: key[..16].to_string(),
                status: StageStatus::Computed,
                elapsed_ms: t0.elapsed().as_secs_f64() * 1000.0,
            },
        ))
    }

    pub fn plan(
        &self,
        project: &ProjectFile,
        catalog: &Catalog,
        opts: &RunOptions,
    ) -> Result<PlanReport, String> {
        let resolved_params = catalog.validate_project_str(project)?;
        let requested = opts.lod_override.unwrap_or(project.study.fidelity);
        let (resolved_lod, g4_runner, spice_engine, advisories) =
            self.resolve_execution(requested, opts.spice_preference.as_deref());
        let tr_backend = if g4_runner.is_some() {
            if resolved_lod == FidelityLevel::Lod2 {
                "geant4-11.2-wsl2-optical".to_string()
            } else {
                "geant4-11.2-wsl2".to_string()
            }
        } else {
            "lod0-rust-analytic-mc".to_string()
        };
        let elec_backend = spice_engine
            .as_ref()
            .map(|e| format!("spice:{}", e.label()))
            .unwrap_or_else(|| "lod0-behavioral-tia".to_string());
        let (stage_keys, _) = self.resolve_stage_keys(
            project,
            catalog,
            &resolved_params,
            resolved_lod,
            &tr_backend,
            &elec_backend,
        )?;

        Ok(PlanReport {
            project_name: project.name.clone(),
            requested_lod: requested,
            resolved_lod,
            transport_backend: tr_backend,
            electronics_backend: elec_backend,
            resolved_parameters: resolved_params,
            stage_keys,
            hardware: self.hardware.clone(),
            advisories,
        })
    }

    pub fn run(
        &self,
        project: &ProjectFile,
        catalog: &Catalog,
        opts: &RunOptions,
    ) -> Result<StudyReport, String> {
        self.run_with_progress(project, catalog, opts, &mut |_| true)
    }

    /// Like `run`, but calls `on_stage` after each finished stage. Returning `false`
    /// from the callback aborts the study with `Err("cancelled")`.
    pub fn run_with_progress(
        &self,
        project: &ProjectFile,
        catalog: &Catalog,
        opts: &RunOptions,
        on_stage: &mut dyn FnMut(&StageRecord) -> bool,
    ) -> Result<StudyReport, String> {
        self.run_with_hooks(project, catalog, opts, &mut ClosureHooks(on_stage))
    }

    /// Full-control variant: `hooks` sees finished stages and in-stage progress, and can cancel.
    pub fn run_with_hooks(
        &self,
        project: &ProjectFile,
        catalog: &Catalog,
        opts: &RunOptions,
        hooks: &mut dyn RunHooks,
    ) -> Result<StudyReport, String> {
        self.run_detailed(project, catalog, opts, hooks)
            .map(|(report, _)| report)
    }

    /// Like `run_with_hooks`, but also returns the per-event stage artifacts.
    pub fn run_detailed(
        &self,
        project: &ProjectFile,
        catalog: &Catalog,
        opts: &RunOptions,
        hooks: &mut dyn RunHooks,
    ) -> Result<(StudyReport, StudyData), String> {
        // RefCell: the transport closure and the stage-boundary calls both need the hooks.
        let hooks = std::cell::RefCell::new(hooks);
        let resolved_params = catalog.validate_project_str(project)?;
        let requested = opts.lod_override.unwrap_or(project.study.fidelity);
        let (resolved_lod, g4_runner, spice_engine, mut advisories) =
            self.resolve_execution(requested, opts.spice_preference.as_deref());
        let tr_backend = if g4_runner.is_some() {
            if resolved_lod == FidelityLevel::Lod2 {
                "geant4-11.2-wsl2-optical".to_string()
            } else {
                "geant4-11.2-wsl2".to_string()
            }
        } else {
            "lod0-rust-analytic-mc".to_string()
        };
        let elec_backend = spice_engine
            .as_ref()
            .map(|e| format!("spice:{}", e.label()))
            .unwrap_or_else(|| "lod0-behavioral-tia".to_string());

        let (keys, geo_resolved) = self.resolve_stage_keys(
            project,
            catalog,
            &resolved_params,
            resolved_lod,
            &tr_backend,
            &elec_backend,
        )?;

        let scint = catalog.get(&project.scintillator_component_id)?;
        let (sensor, mut sensor_temp_k) = effective_sensor(catalog, project, &resolved_params)?;
        let sensor = &sensor;
        let circuit = catalog.get(&project.electronics.circuit_component_id)?;
        let e_kev = eval_expression(&project.source.energy_kev, &resolved_params)?;
        let rf = eval_expression(&project.electronics.feedback_r_ohm, &resolved_params)?;
        let bw = eval_expression(&project.electronics.bandwidth_mhz, &resolved_params)?;
        let temp_k = eval_expression(&project.electronics.temperature_k, &resolved_params)?;

        let mut stages = Vec::with_capacity(9);

        let physics_report = match &project.physics {
            Some(ph) => {
                let (records, rep) = self.run_physics(ph, &keys)?;
                for r in records {
                    stages.push(r);
                    if !hooks.borrow_mut().stage_done(&stages[stages.len() - 1]) {
                        return Err("cancelled".to_string());
                    }
                }
                if physics::sensor_coupled(project) {
                    if let Some(t) = rep.heat.as_ref().and_then(|h| h.sensor_temperature_k) {
                        sensor_temp_k = t;
                    }
                }
                Some(rep)
            }
            None => None,
        };

        let (geo_art, rec1): (GeometryArtifact, _) =
            self.load_or_compute("1_geometry", &keys["1_geometry"], |_| {
                Ok(geo_resolved.clone())
            })?;
        stages.push(rec1);
        if !hooks.borrow_mut().stage_done(&stages[stages.len() - 1]) {
            return Err("cancelled".to_string());
        }

        // For large (>20k events) pure LOD-0 runs with behavioral electronics, serializing and
        // writing ~30 MB of per-event JSON cache artifacts costs ~2.5x more wall time than
        // recomputing the fast analytic stages from scratch (cache inversion). Keep disk caching
        // on for all <=20k runs, Geant4 LOD-1/2 runs, and SPICE co-simulations.
        let cache_per_event_stages = !(resolved_lod == FidelityLevel::Lod0
            && spice_engine.is_none()
            && project.source.events > 20_000);

        let source = geo_art.source_model(&project.source, e_kev)?;
        let (tr_bundle, rec2): (TransportStageBundle, _) = self.load_or_compute_with_policy(
            "2_transport",
            &keys["2_transport"],
            cache_per_event_stages,
            |stage_dir| {
                if let Some(runner_bin) = &g4_runner {
                    let req = G4RunRequest {
                        particle: project.source.particle.clone(),
                        energy_kev: source.max_energy_kev(),
                        events: project.source.events,
                        seed: project.source.seed,
                        material: project.scintillator_component_id.clone(),
                        shape: geo_art.shape.clone(),
                        x_mm: geo_art.x_mm,
                        y_mm: geo_art.y_mm,
                        z_mm: geo_art.z_mm,
                        r_mm: geo_art.r_mm,
                        optical_mode: resolved_lod == FidelityLevel::Lod2,
                        optical_yield_scale: if project.source.events >= 1000 {
                            0.015
                        } else {
                            0.05
                        },
                        source_config: if source.is_mono_pencil() {
                            String::new()
                        } else {
                            source.g4_config()
                        },
                        geometric_efficiency: source.geometric_efficiency(),
                        isotope: project.source.isotope.clone(),
                        isotope_mix: project.source.isotope_mix.clone(),
                        shielding_layers: project.shielding_layers.clone(),
                    };
                    let out = run_geant4_transport_with(
                        runner_bin,
                        stage_dir,
                        &req,
                        &mut |p: G4Progress| {
                            hooks.borrow_mut().progress(
                                "2_transport",
                                p.events_done,
                                p.events_total,
                            )
                        },
                    )?;
                    Ok(TransportStageBundle {
                        transport: out.transport,
                        g4_summary: Some(out.summary),
                    })
                } else {
                    let face_area = if geo_art.shape.eq_ignore_ascii_case("cylinder") {
                        std::f64::consts::PI * geo_art.r_mm.max(0.1) * geo_art.r_mm.max(0.1)
                    } else {
                        geo_art.x_mm.max(0.1) * geo_art.y_mm.max(0.1)
                    };
                    Ok(TransportStageBundle {
                        transport: if project.source.isotope.is_none()
                            && project.source.isotope_mix.is_empty()
                            && project.shielding_layers.is_empty()
                        {
                            df_engine_lod0::run_lod0_transport_source(
                                &source,
                                project.source.events,
                                geo_art.z_mm,
                                geo_art.crystal_shape(),
                                scint,
                                project.source.seed,
                            )
                        } else {
                            df_engine_lod0::run_lod0_source_transport_mixed(
                                &project.source.particle,
                                e_kev,
                                project.source.isotope.as_deref(),
                                &project.source.isotope_mix,
                                project.source.events,
                                geo_art.z_mm,
                                geo_art.crystal_shape(),
                                scint,
                                &project.shielding_layers,
                                face_area,
                                project.source.seed,
                            )
                        },
                        g4_summary: None,
                    })
                }
            },
        )?;
        stages.push(rec2);
        if !hooks.borrow_mut().stage_done(&stages[stages.len() - 1]) {
            return Err("cancelled".to_string());
        }

        let bias_v = eval_expression(&project.sensor.bias_v, &resolved_params)?;
        if sensor.manifest.category == df_schema::ComponentCategory::Pmt && bias_v.abs() < 200.0 {
            advisories.push(format!(
                "BIAS MISMATCH WARNING: PMT '{}' is biased at {:.1} V (SiPM range). Typical dynode PMT HV is 750–1200 V.",
                sensor.manifest.part_number, bias_v
            ));
        } else if sensor.manifest.category == df_schema::ComponentCategory::Sipm
            && bias_v.abs() > 120.0
        {
            advisories.push(format!(
                "BIAS MISMATCH WARNING: SiPM '{}' is biased at {:.1} V (PMT HV range). Typical SiPM bias is 30–65 V.",
                sensor.manifest.part_number, bias_v
            ));
        }
        let sensor_side_mm = sensor
            .manifest
            .parameters
            .get("active_area_mm")
            .copied()
            .unwrap_or(3.0);
        let coupling =
            df_engine_lod0::coupling_area_factor(&geo_art.crystal_shape(), sensor_side_mm);
        if let Some(e) = &geo_art.polyhedron_error {
            if tr_bundle.g4_summary.is_none() {
                advisories.push(format!(
                    "LOD-0 crystal mesh: {e}; the photon walk uses the bounding box instead."
                ));
            }
        }
        let eff_coupled = project.sensor.optical_collection_eff * coupling;
        let mut effective_lce = eff_coupled;
        if let Some(opt) = tr_bundle
            .g4_summary
            .as_ref()
            .and_then(|g| g.optical_summary.as_ref())
        {
            if opt.measured_lce > 0.005 {
                effective_lce = opt.measured_lce.clamp(0.01, 0.99);
                advisories.push(format!(
                    "LOD-2 Geant4 Optical Tracking: {} / {} photons reached SiPM -> measured LCE = {:.1}% (replacing {:.1}% estimate), mean arrival = {:.2} ns.",
                    opt.total_detected,
                    opt.total_created,
                    effective_lce * 100.0,
                    eff_coupled * 100.0,
                    opt.mean_arrival_ns
                ));
            }
        }

        let decay_ns = scint
            .manifest
            .parameters
            .get("decay_time_ns")
            .copied()
            .unwrap_or(40.0);
        let sensor_fall_ns = sensor
            .manifest
            .parameters
            .get("tau_fall_ns")
            .copied()
            .unwrap_or(30.0);
        // Engineering defaults, not taken from a reference (benchmark i lists them as not benchmarked).
        // Pulse width is set by the slower of scintillator decay and sensor fall time t.
        // Dead time 6t: the pulse is back to e^-6 = 0.25% of its peak before the next trigger;
        // the 250 ns floor stands for a typical digitizer conversion/readout time.
        // Pile-up window 2.5t: a gated integrator over 2.5t collects 1 - e^-2.5 = 92% of the
        // charge, so a second pulse inside it adds (almost) its full energy. Capped at 0.6 of the
        // dead time so that tau_p <= tau holds for the event-by-event model.
        let default_dead_ns = (6.0 * decay_ns.max(sensor_fall_ns)).max(250.0);
        let dead_time_ns = project.source.dead_time_ns.unwrap_or(default_dead_ns);
        let default_pileup_ns = (2.5 * decay_ns.max(sensor_fall_ns)).min(0.6 * dead_time_ns);
        let pileup_resolving_ns = project.source.pileup_resolving_ns.unwrap_or(
            if project.source.dead_time_model != df_schema::DeadTimeModel::None {
                default_pileup_ns
            } else {
                0.0
            },
        );
        let eff_activity_bq = project.source.activity_bq.unwrap_or(
            if project.source.dead_time_model != df_schema::DeadTimeModel::None {
                500_000.0
            } else {
                0.0
            },
        );
        let eff_distance_mm = project.source.distance_mm.unwrap_or(50.0);
        let gamma_mult = if !project.source.isotope_mix.is_empty() {
            let active: Vec<(&df_schema::IsotopeSpec, f64)> = project
                .source
                .isotope_mix
                .iter()
                .filter(|e| e.weight.is_finite() && e.weight > 0.0)
                .filter_map(|e| df_schema::lookup_isotope(&e.isotope).map(|s| (s, e.weight)))
                .collect();
            let w_tot: f64 = active.iter().map(|(_, w)| *w).sum();
            if w_tot > 0.0 {
                active
                    .iter()
                    .map(|(s, w)| {
                        let m = if s.lines.is_empty() {
                            1.0
                        } else {
                            s.lines.iter().map(|l| l.intensity).sum::<f64>()
                        };
                        m * (*w / w_tot)
                    })
                    .sum::<f64>()
                    .max(0.01)
            } else {
                1.0
            }
        } else {
            project
                .source
                .isotope
                .as_deref()
                .and_then(df_schema::lookup_isotope)
                .filter(|s| !s.lines.is_empty())
                .map(|s| s.lines.iter().map(|l| l.intensity).sum::<f64>())
                .unwrap_or(1.0)
        };
        let (eff_transport, dt_report) = df_engine_lod0::apply_dead_time_and_pileup_cow(
            &tr_bundle.transport,
            &df_engine_lod0::DeadTimeSimParams {
                model: project.source.dead_time_model,
                activity_bq: eff_activity_bq,
                distance_mm: eff_distance_mm,
                shape: geo_art.crystal_shape(),
                dead_time_ns,
                pileup_resolving_ns,
                gamma_multiplicity: gamma_mult,
                seed: project.source.seed,
            },
        );
        if dt_report.dead_time_loss_pct >= 5.0 || dt_report.pileup_events > 0 {
            advisories.push(format!(
                "High-Rate Readout ({}): n = {:.2} kHz -> m = {:.2} kHz (dead-time loss {:.1}%, piled-up pulses = {}).",
                dt_report.model.as_str(),
                dt_report.true_rate_hz / 1e3,
                dt_report.analytic_observed_rate_hz / 1e3,
                dt_report.dead_time_loss_pct,
                dt_report.pileup_events
            ));
        }

        let (sen_art, rec3): (SensorArtifact, _) = self.load_or_compute_with_policy(
            "3_sensor",
            &keys["3_sensor"],
            cache_per_event_stages,
            |_| {
                Ok(run_sensor_response(
                    &eff_transport,
                    scint,
                    sensor,
                    effective_lce,
                    bias_v,
                    sensor_temp_k,
                    SensorCalibOverride {
                        dcr_kcps: project.sensor.calibrated_dcr_kcps,
                        dcr_temp_coeff_per_k: project.sensor.calibrated_dcr_temp_coeff_per_k,
                        pmt_gain_at_v0_1e6: project.sensor.calibrated_pmt_gain_at_v0_1e6,
                        pmt_hv_exponent: project.sensor.calibrated_pmt_hv_exponent,
                        pmt_tts_sigma_ns: project.sensor.calibrated_pmt_tts_sigma_ns,
                        pmt_dcr_hz: project.sensor.calibrated_pmt_dcr_hz,
                    },
                    project.source.seed,
                ))
            },
        )?;
        stages.push(rec3);
        if !hooks.borrow_mut().stage_done(&stages[stages.len() - 1]) {
            return Err("cancelled".to_string());
        }

        let (elec_bundle, rec4): (ElectronicsStageBundle, _) = self.load_or_compute_with_policy(
            "4_electronics",
            &keys["4_electronics"],
            cache_per_event_stages,
            |stage_dir| {
                if let Some(eng) = &spice_engine {
                    let sim_params = SpiceSimParams {
                        feedback_r_ohm: rf,
                        bandwidth_mhz: bw,
                        temperature_k: temp_k,
                        rail_v: project.electronics.rail_v,
                        anchor_count: 7,
                        seed: project.source.seed,
                    };
                    let out = run_spice_cosim(eng, stage_dir, &sen_art, circuit, &sim_params)?;
                    Ok(ElectronicsStageBundle {
                        electronics: out.electronics,
                        spice_summary: Some(out.summary),
                    })
                } else {
                    Ok(ElectronicsStageBundle {
                        electronics: run_lod0_electronics(
                            &sen_art,
                            rf,
                            bw,
                            temp_k,
                            project.electronics.rail_v * 1e3,
                            project.source.seed,
                        ),
                        spice_summary: None,
                    })
                }
            },
        )?;
        stages.push(rec4);
        if !hooks.borrow_mut().stage_done(&stages[stages.len() - 1]) {
            return Err("cancelled".to_string());
        }

        if let Some(sp) = &elec_bundle.spice_summary {
            if sp.rail_clipped_events > 0 {
                advisories.push(format!(
                    "SPICE Rail Saturation Detected: {} events clipped near +/-{:.1} V rail! Reduce R_f (e.g. --set R_f=150) for linear MCA spectroscopy.",
                    sp.rail_clipped_events, project.electronics.rail_v
                ));
            }
        }

        let dt_for_analysis = dt_report.clone();
        let (anl_art, rec5): (AnalysisArtifact, _) =
            self.load_or_compute("5_analysis", &keys["5_analysis"], |_| {
                let mut art = run_analysis(
                    &eff_transport,
                    &sen_art,
                    &elec_bundle.electronics,
                    project.study.mca_bins,
                );
                art.dead_time = Some(dt_for_analysis);
                Ok(art)
            })?;
        stages.push(rec5);
        if !hooks.borrow_mut().stage_done(&stages[stages.len() - 1]) {
            return Err("cancelled".to_string());
        }

        let (timing, rec6): (Option<TimingArtifact>, _) =
            self.load_or_compute("6_timing", &keys["6_timing"], |_| {
                Ok(study_timing(
                    project,
                    scint,
                    sensor,
                    &sen_art,
                    &elec_bundle.electronics,
                    &anl_art,
                ))
            })?;
        stages.push(rec6);
        if !hooks.borrow_mut().stage_done(&stages[stages.len() - 1]) {
            return Err("cancelled".to_string());
        }

        let face_area_mm2 = if geo_art.shape.eq_ignore_ascii_case("cylinder") {
            std::f64::consts::PI * geo_art.r_mm.max(0.1) * geo_art.r_mm.max(0.1)
        } else {
            geo_art.x_mm.max(0.1) * geo_art.y_mm.max(0.1)
        };
        let mut build_up_factor = None;
        let shielding = if project.shielding_layers.is_empty() {
            None
        } else {
            let mut sh_rep = df_engine_lod0::compute_shielding_report(
                &project.shielding_layers,
                &project.source.particle,
                tr_bundle
                    .transport
                    .isotope
                    .as_deref()
                    .or(project.source.isotope.as_deref()),
                e_kev,
                face_area_mm2,
            );
            if let Some(gs) = tr_bundle
                .g4_summary
                .as_ref()
                .and_then(|g| g.shielding_summary.as_ref())
            {
                if gs.physical_shielding && gs.n_primaries > 0 {
                    sh_rep.observed_g4_transmission = Some(gs.observed_g4_transmission);
                    sh_rep.fluorescence_events = Some(gs.n_fluorescence_entering_crystal);
                    sh_rep.model =
                        "Geant4 11.2 3D physical CSG volumes (broad-beam + fluorescence) vs NIST XCOM narrow-beam"
                            .to_string();
                    if sh_rep.photon_attenuation_applied && sh_rep.weighted_transmission > 1e-9 {
                        let b = gs.observed_g4_transmission / sh_rep.weighted_transmission;
                        sh_rep.build_up_factor = Some(b);
                        build_up_factor = Some(b);
                        advisories.push(format!(
                            "Geant4 3D Shielding: observed broad-beam transmission {:.2}% vs narrow-beam Beer-Lambert {:.2}% (build-up factor B = {:.3}, fluorescence X-ray hits = {}). B is specific to this geometry: events reaching the crystal over the narrow-beam value, not a tabulated exposure build-up factor.",
                            gs.observed_g4_transmission * 100.0,
                            sh_rep.weighted_transmission * 100.0,
                            b,
                            gs.n_fluorescence_entering_crystal
                        ));
                    }
                }
            }
            Some(sh_rep)
        };
        let fired_counts: Vec<u64> = sen_art.events.iter().map(|e| e.n_fired_or_pe).collect();
        let diagnostics = Some(evaluate_physics_diagnostics(&DiagnosticsInput {
            scint,
            sensor,
            bias_v,
            temp_k,
            rf_ohm: rf,
            bw_mhz: bw,
            rail_mv: project.electronics.rail_v * 1e3,
            clipped_fraction_pct: anl_art.clipped_fraction_pct,
            mean_peak_mv: anl_art.mean_peak_mv,
            fit_mean_mv: anl_art.mca.fit.as_ref().map(|f| f.mean_mv),
            baseline_noise_rms_mv: anl_art.baseline_noise_rms_mv,
            effective_qe_or_pde: anl_art.effective_qe_or_pde,
            fired_counts: &fired_counts,
            calibrated_dcr_kcps: project.sensor.calibrated_dcr_kcps,
            calibrated_dcr_alpha: project.sensor.calibrated_dcr_temp_coeff_per_k,
            dead_time: anl_art.dead_time.as_ref(),
            trigger_threshold_mv: timing
                .as_ref()
                .map(|t| t.summary.le_threshold_mv)
                .or(project.study.timing.le_threshold_mv),
            single_pe_mv: timing.as_ref().map(|t| t.summary.single_pe_amplitude_mv),
            crosstalk_prob: sen_art.operating_point.as_ref().map(|op| op.crosstalk_prob),
            photopeak_pe: timing.as_ref().map(|t| t.summary.mean_pe),
        }));
        let electronics = elec_bundle.electronics;
        let report = StudyReport {
            project_name: project.name.clone(),
            resolved_lod,
            transport_backend: tr_bundle.transport.engine.clone(),
            electronics_backend: electronics.backend.clone(),
            stages,
            analysis: anl_art,
            sample_waveform: SampleWaveform {
                t_ns: electronics.sample_t_ns.clone(),
                current_ua: electronics.sample_current_ua.clone(),
                voltage_mv: electronics.sample_voltage_mv.clone(),
                rail_v: project.electronics.rail_v,
            },
            g4_summary: tr_bundle.g4_summary,
            spice_summary: elec_bundle.spice_summary,
            sensor_operating_point: sen_art.operating_point.clone(),
            timing: timing.as_ref().map(|t| t.summary.clone()),
            physics: physics_report.map(|mut p| {
                if let Some(h) = &mut p.heat {
                    h.temperature_k.clear();
                }
                p
            }),
            advisories,
            shielding,
            build_up_factor,
            diagnostics,
        };
        let data = StudyData {
            transport: tr_bundle.transport,
            sensor: sen_art,
            electronics,
            timing,
        };
        self.join_pending_writes()?;
        Ok((report, data))
    }
}

/// Bumped when the timing model changes in a way the cache key cannot see.
const TIMING_MODEL_VERSION: u32 = 2;

/// Timing stage: picks the events (photopeak ± 2σ by default) and runs the timing model with
/// the scintillator/sensor time constants and the behavioral front end's bandwidth and noise.
fn study_timing(
    project: &ProjectFile,
    scint: &LoadedComponent,
    sensor: &LoadedComponent,
    sen: &SensorArtifact,
    el: &ElectronicsArtifact,
    anl: &AnalysisArtifact,
) -> Option<TimingArtifact> {
    let cfg = &project.study.timing;
    if !cfg.enabled {
        return None;
    }
    let sp = |k: &str, d: f64| scint.manifest.parameters.get(k).copied().unwrap_or(d);
    let np = |k: &str, d: f64| sensor.manifest.parameters.get(k).copied().unwrap_or(d);
    let params = TimingParams {
        scint_rise_ns: sp("rise_time_ns", 0.0),
        scint_decay_ns: sp("decay_time_ns", 40.0),
        transit_sigma_ns: np("transit_time_spread_ns", 0.0),
        sensor_rise_ns: np("tau_rise_ns", 2.0),
        sensor_fall_ns: np("tau_fall_ns", 35.0),
        feedback_r_ohm: el.feedback_r_ohm,
        bandwidth_mhz: el.bandwidth_mhz,
        noise_rms_mv: el.baseline_noise_rms_mv,
        le_threshold_mv: cfg.le_threshold_mv,
        cfd_fraction: cfg.cfd_fraction,
        dt_ns: cfg.dt_ns,
    };
    let peaks = &el.peak_voltages_mv;
    let window = anl
        .mca
        .fit
        .as_ref()
        .filter(|_| cfg.photopeak_only)
        .map(|f| (f.mean_mv, 2.0 * f.fwhm_mv / 2.3548));
    let selection = match window {
        Some((m, w)) => format!("photopeak {:.1} ± {:.1} mV", m, w),
        None => "all events with photoelectrons".to_string(),
    };
    let idx: Vec<usize> = sen
        .events
        .iter()
        .enumerate()
        .filter(|(i, e)| {
            e.n_fired_or_pe > 0
                && window.is_none_or(|(m, w)| peaks.get(*i).is_some_and(|p| (p - m).abs() <= w))
        })
        .map(|(i, _)| i)
        .take(cfg.max_events)
        .collect();
    Some(run_timing(
        sen,
        &idx,
        &selection,
        &params,
        project.source.seed,
    ))
}

/// The project's sensor component with `sensor.parameter_overrides` applied (its manifest hash
/// then also covers the overrides) and the sensor temperature [K] (`sensor.temperature_k`,
/// default `electronics.temperature_k`).
pub fn effective_sensor(
    catalog: &Catalog,
    project: &ProjectFile,
    params: &BTreeMap<String, f64>,
) -> Result<(LoadedComponent, f64), String> {
    let mut sensor = catalog.get(&project.sensor.component_id)?.clone();
    let temp_expr = project
        .sensor
        .temperature_k
        .as_deref()
        .unwrap_or(&project.electronics.temperature_k);
    let temp_k = eval_expression(temp_expr, params)?;
    if !project.sensor.parameter_overrides.is_empty() {
        let mut resolved = BTreeMap::new();
        for (name, expr) in &project.sensor.parameter_overrides {
            let v = eval_expression(expr, params)
                .map_err(|e| format!("sensor.parameter_overrides.{name}: {e}"))?;
            sensor.manifest.parameters.insert(name.clone(), v);
            resolved.insert(name.clone(), v.to_bits());
        }
        sensor.manifest_hash = sha256_json(&(&sensor.manifest_hash, &resolved))?;
    }
    Ok((sensor, temp_k))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    #[test]
    fn changing_rf_reuses_geometry_transport_and_sensor_caches_and_scales_photopeak() {
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("..");
        let catalog = Catalog::load_from_dir(&root.join("library")).unwrap();
        let proj_text =
            fs::read_to_string(root.join("examples/lyso_sipm_tia.dfproj.json")).unwrap();
        let mut proj: ProjectFile = serde_json::from_str(&proj_text).unwrap();

        let cache_dir = std::env::temp_dir().join("df_studio_cache_test_m3");
        let _ = fs::remove_dir_all(&cache_dir);

        let orch = Orchestrator::new(cache_dir.clone(), HardwareSummary::default());
        let opts = RunOptions {
            lod_override: Some(FidelityLevel::Lod0),
            spice_preference: Some("behavioral".to_string()),
        };

        proj.parameters.get_mut("R_f").unwrap().expr = "50".to_string();
        let r1 = orch.run(&proj, &catalog, &opts).unwrap();
        assert!(r1.stages.iter().all(|s| s.status == StageStatus::Computed));
        let fit1 = r1.analysis.mca.fit.expect("photopeak fit must succeed");
        assert!(fit1.r_squared > 0.80, "R^2 too low: {}", fit1.r_squared);

        proj.parameters.get_mut("R_f").unwrap().expr = "100".to_string();
        let r2 = orch.run(&proj, &catalog, &opts).unwrap();
        assert_eq!(r2.stages[0].status, StageStatus::CacheHit);
        assert_eq!(r2.stages[1].status, StageStatus::CacheHit);
        assert_eq!(r2.stages[2].status, StageStatus::CacheHit);
        assert_eq!(r2.stages[3].status, StageStatus::Computed);
        assert_eq!(r2.stages[4].status, StageStatus::Computed);

        let fit2 = r2.analysis.mca.fit.expect("photopeak fit 2 must succeed");
        let ratio = fit2.mean_mv / fit1.mean_mv;
        assert!(
            (ratio - 2.0).abs() < 0.08,
            "Doubling R_f must double photopeak mV, got ratio {ratio:.3}"
        );

        let _ = fs::remove_dir_all(&cache_dir);
    }

    #[test]
    fn sensor_overrides_and_temperature_recompute_only_from_sensor_stage() {
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
        let catalog = Catalog::load_from_dir(&root.join("library")).unwrap();
        let proj_text =
            fs::read_to_string(root.join("examples/lyso_sipm_tia.dfproj.json")).unwrap();
        let mut proj: ProjectFile = serde_json::from_str(&proj_text).unwrap();
        // Exercise temperature-shifted V_br and overrides on the 50 um S14160-3050HS datasheet.
        proj.sensor.component_id = "hamamatsu.s14160_3050hs".to_string();
        proj.parameters.get_mut("V_bias").unwrap().expr = "40.7".to_string();
        proj.parameters.get_mut("T_op").unwrap().expr = "300.0".to_string();
        proj.parameters.get_mut("R_f").unwrap().expr = "50.0".to_string();
        let cache_dir = std::env::temp_dir().join("df_studio_cache_test_e04_overrides");
        let _ = fs::remove_dir_all(&cache_dir);
        let orch = Orchestrator::new(cache_dir.clone(), HardwareSummary::default());
        let opts = RunOptions {
            lod_override: Some(FidelityLevel::Lod0),
            spice_preference: Some("behavioral".to_string()),
        };

        let r1 = orch.run(&proj, &catalog, &opts).unwrap();
        let op1 = r1.sensor_operating_point.clone().unwrap();
        // T_op = 300 K, datasheet V_br at 298.15 K with 34 mV/K → Vov = 2.7 - 0.0629 V.
        let ov1 = op1.overvoltage_v.unwrap();
        assert!((ov1 - (2.7 - 0.0629)).abs() < 1e-9, "{op1:?}");
        assert!(
            (op1.crosstalk_prob - 0.07 * ov1 / 2.7).abs() < 1e-9,
            "{op1:?}"
        );

        // Halving the gain through an override: transport is reused, the photopeak halves.
        proj.sensor
            .parameter_overrides
            .insert("gain".into(), "1.25e6".into());
        assert!(catalog.validate_project(&proj).1.is_empty());
        let r2 = orch.run(&proj, &catalog, &opts).unwrap();
        assert_eq!(r2.stages[1].status, StageStatus::CacheHit);
        assert_eq!(r2.stages[2].status, StageStatus::Computed);
        let ratio = r2.analysis.mca.fit.unwrap().mean_mv / r1.analysis.mca.fit.unwrap().mean_mv;
        assert!((ratio - 0.5).abs() < 0.04, "gain override ratio {ratio:.3}");

        // Same project again: everything from cache (override is part of the key, not noise).
        let r3 = orch.run(&proj, &catalog, &opts).unwrap();
        assert!(r3.stages.iter().all(|s| s.status == StageStatus::CacheHit));

        // Temperature-dependent DCR via override of an optional parameter + sensor.temperature_k.
        proj.sensor
            .parameter_overrides
            .insert("dcr_doubling_temperature_k".into(), "8".into());
        proj.sensor.temperature_k = Some("298.15 + 16".into());
        let r4 = orch.run(&proj, &catalog, &opts).unwrap();
        assert_eq!(r4.stages[1].status, StageStatus::CacheHit);
        let op4 = r4.sensor_operating_point.unwrap();
        assert_eq!(op4.temperature_k, 314.15);
        // DCR ~ Vov · 2^((T - 298.15 K) / 8 K); r1 had no doubling parameter.
        let expect = 4.0 * op4.overvoltage_v.unwrap() / ov1;
        assert!(
            (op4.dark_count_rate_kcps / op1.dark_count_rate_kcps - expect).abs() < 1e-9,
            "{op4:?}"
        );

        // Unknown parameter names are rejected with a path.
        proj.sensor
            .parameter_overrides
            .insert("gian".into(), "1".into());
        let issues = catalog.validate_project(&proj).1;
        assert_eq!(issues.len(), 1, "{issues:?}");
        assert_eq!(
            issues[0].path.as_deref(),
            Some("sensor.parameter_overrides.gian")
        );
        let _ = fs::remove_dir_all(&cache_dir);
    }

    #[test]
    fn timing_stage_reports_ctr_and_reuses_upstream_caches() {
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
        let catalog = Catalog::load_from_dir(&root.join("library")).unwrap();
        let proj_text =
            fs::read_to_string(root.join("examples/lyso_sipm_tia.dfproj.json")).unwrap();
        let mut proj: ProjectFile = serde_json::from_str(&proj_text).unwrap();
        proj.study.timing.max_events = 300;
        let cache_dir = std::env::temp_dir().join("df_studio_cache_test_e04_timing");
        let _ = fs::remove_dir_all(&cache_dir);
        let orch = Orchestrator::new(cache_dir.clone(), HardwareSummary::default());
        let opts = RunOptions {
            lod_override: Some(FidelityLevel::Lod0),
            spice_preference: Some("behavioral".to_string()),
        };
        let (r1, d1) = orch.run_detailed(&proj, &catalog, &opts, &mut ()).unwrap();
        assert_eq!(r1.stages.len(), 6);
        assert_eq!(r1.stages[5].stage, "6_timing");
        let t1 = r1.timing.clone().unwrap();
        assert_eq!(t1.events, 300);
        assert!(t1.selection.starts_with("photopeak"));
        let le = t1.leading_edge.clone().unwrap();
        assert!((le.ctr_fwhm_ps - le.fwhm_ps * 2f64.sqrt()).abs() < 1e-9);
        assert!(le.sigma_ps > 1.0 && le.sigma_ps < 1000.0, "{le:?}");
        assert_eq!(d1.timing.unwrap().events.len(), 300);

        // Only the timing stage depends on the timing settings.
        proj.study.timing.cfd_fraction = 0.1;
        let r2 = orch.run(&proj, &catalog, &opts).unwrap();
        assert!(r2.stages[..5]
            .iter()
            .all(|s| s.status == StageStatus::CacheHit));
        assert_eq!(r2.stages[5].status, StageStatus::Computed);
        assert_eq!(
            r2.timing.as_ref().unwrap().leading_edge,
            t1.leading_edge,
            "LE does not depend on the CFD fraction"
        );

        proj.study.timing.enabled = false;
        let r3 = orch.run(&proj, &catalog, &opts).unwrap();
        assert!(r3.timing.is_none());
        let _ = fs::remove_dir_all(&cache_dir);
    }

    #[test]
    fn corrupted_transport_artifact_is_recomputed_not_trusted() {
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
        let catalog = Catalog::load_from_dir(&root.join("library")).unwrap();
        let proj_text =
            fs::read_to_string(root.join("examples/lyso_sipm_tia.dfproj.json")).unwrap();
        let mut proj: ProjectFile = serde_json::from_str(&proj_text).unwrap();
        proj.source.events = 500;
        let cache_dir = std::env::temp_dir().join("df_studio_cache_test_corrupt");
        let _ = fs::remove_dir_all(&cache_dir);
        let orch = Orchestrator::new(cache_dir.clone(), HardwareSummary::default());
        let opts = RunOptions {
            lod_override: Some(FidelityLevel::Lod0),
            spice_preference: Some("behavioral".to_string()),
        };
        let r1 = orch.run(&proj, &catalog, &opts).unwrap();

        // Tamper: still valid JSON, but every deposit zeroed.
        let art = cache_dir
            .join("2_transport")
            .join(&r1.stages[1].cache_key)
            .join(cache::ARTIFACT_FILE);
        let mut v: serde_json::Value =
            serde_json::from_str(&fs::read_to_string(&art).unwrap()).unwrap();
        v["events"] = serde_json::json!([]);
        fs::write(&art, v.to_string()).unwrap();

        let r2 = orch.run(&proj, &catalog, &opts).unwrap();
        assert_eq!(r2.stages[0].status, StageStatus::CacheHit);
        assert_eq!(r2.stages[1].status, StageStatus::Computed);
        assert_eq!(
            serde_json::to_value(&r1.analysis).unwrap(),
            serde_json::to_value(&r2.analysis).unwrap(),
            "recomputed transport must reproduce the original result"
        );
        let r3 = orch.run(&proj, &catalog, &opts).unwrap();
        assert!(r3.stages.iter().all(|s| s.status == StageStatus::CacheHit));
        let _ = fs::remove_dir_all(&cache_dir);
    }

    /// the heat stage sets the sensor temperature (breakdown voltage follows it), the
    /// structural stage gets the temperature field, and changing only the dissipated power
    /// reuses geometry and transport.
    #[test]
    fn fem_heat_couples_to_sensor_and_structure_and_keeps_transport_cached() {
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
        let catalog = Catalog::load_from_dir(&root.join("library")).unwrap();
        let mut proj: ProjectFile = serde_json::from_str(
            &fs::read_to_string(root.join("examples/lyso_sipm_tia.dfproj.json")).unwrap(),
        )
        .unwrap();
        proj.study.timing.enabled = false;
        let physics = |power: f64| -> df_schema::physics::PhysicsConfig {
            serde_json::from_value(serde_json::json!({
                "mesh": {"kind": "box", "size_mm": [10, 10, 2], "cells": [8, 8, 4]},
                "regions": [{"tag": 2, "min_mm": [3, 3, 1.5], "max_mm": [7, 7, 2]}],
                "materials": {
                    "1": {"k_w_mk": 0.3, "young_pa": 2.2e10, "poisson": 0.15, "alpha_per_k": 1.4e-5},
                    "2": {"k_w_mk": 150, "young_pa": 1.3e11, "poisson": 0.27, "alpha_per_k": 2.6e-6, "power_w": power}
                },
                "heat": {"boundaries": {"5": {"type": "convection", "h_w_m2k": 500, "t_ambient_k": 300}}, "sensor_region": 2},
                "structural": {"constraints": {"5": [null, null, 0], "1": [0, null, null], "3": [null, 0, null]}}
            }))
            .unwrap()
        };
        proj.physics = Some(physics(0.05));
        let cache_dir = std::env::temp_dir().join("df_studio_cache_test_e17_fem");
        let _ = fs::remove_dir_all(&cache_dir);
        let orch = Orchestrator::new(cache_dir.clone(), HardwareSummary::default());
        let opts = RunOptions {
            lod_override: Some(FidelityLevel::Lod0),
            spice_preference: Some("behavioral".to_string()),
        };
        let r1 = orch.run(&proj, &catalog, &opts).unwrap();
        let names: Vec<&str> = r1.stages.iter().map(|s| s.stage.as_str()).collect();
        assert_eq!(&names[..2], ["0_fem_heat", "0_fem_structural"]);
        let ph = r1.physics.as_ref().unwrap();
        let heat = ph.heat.as_ref().unwrap();
        let t1 = heat.sensor_temperature_k.unwrap();
        assert!(t1 > 300.0 + 0.5, "{t1}");
        assert!(
            heat.temperature_k.is_empty(),
            "nodal field stays in the cache"
        );
        assert!(ph.structural.as_ref().unwrap().thermal_coupling);
        let op1 = r1.sensor_operating_point.clone().unwrap();
        assert!((op1.temperature_k - t1).abs() < 1e-9, "{op1:?}");

        proj.physics = Some(physics(0.2));
        let r2 = orch.run(&proj, &catalog, &opts).unwrap();
        let st = |r: &StudyReport, n: &str| r.stages.iter().find(|s| s.stage == n).unwrap().status;
        assert_eq!(st(&r2, "0_fem_heat"), StageStatus::Computed);
        assert_eq!(st(&r2, "1_geometry"), StageStatus::CacheHit);
        assert_eq!(st(&r2, "2_transport"), StageStatus::CacheHit);
        assert_eq!(st(&r2, "3_sensor"), StageStatus::Computed);
        let op2 = r2.sensor_operating_point.clone().unwrap();
        let t2 = r2
            .physics
            .as_ref()
            .unwrap()
            .heat
            .as_ref()
            .unwrap()
            .sensor_temperature_k
            .unwrap();
        // linear problem: the temperature rise scales with the power
        assert!(
            ((t2 - 300.0) / (t1 - 300.0) - 4.0).abs() < 1e-6,
            "{t1} {t2}"
        );
        // V_br rises 34 mV/K → overvoltage drops by 34 mV per kelvin
        let dov = op1.overvoltage_v.unwrap() - op2.overvoltage_v.unwrap();
        assert!((dov - 0.034 * (t2 - t1)).abs() < 1e-9, "{dov}");

        let r3 = orch.run(&proj, &catalog, &opts).unwrap();
        assert!(r3.stages.iter().all(|s| s.status == StageStatus::CacheHit));
        let _ = fs::remove_dir_all(&cache_dir);
    }
}
