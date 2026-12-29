//! FEM multiphysics stages: `0_fem_heat`, `0_fem_structural`, `0_fem_electrostatics`.
//! They run before the detector chain when the project has a `physics` block. Couplings:
//! heat → structural (thermal strain) and heat → sensor (`heat.sensor_region` mean temperature
//! replaces `sensor.temperature_k`, so the SiPM breakdown voltage and DCR follow it).

use crate::{Orchestrator, StageRecord};
use df_core::{sha256_bytes, sha256_json};
use df_fem::driver::{
    build_mesh, run_electrostatics, run_heat, run_structural, ElectrostaticsArtifact, HeatArtifact,
    StructuralArtifact, FEM_MODEL_VERSION,
};
use df_fem::mesh::Mesh;
use df_fem::sparse::Pcg;
use df_field_bridge::fem_field::FemField;
use df_field_bridge::{simulate_ramo_pulse, RamoPulseResult, RamoSimConfig, SemiconductorMaterial};
use df_schema::physics::{MeshConfig, PhysicsConfig};
use df_schema::ProjectFile;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::Path;

pub const STAGE_HEAT: &str = "0_fem_heat";
pub const STAGE_STRUCTURAL: &str = "0_fem_structural";
pub const STAGE_ELECTROSTATICS: &str = "0_fem_electrostatics";

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ElectrostaticsStage {
    pub field: ElectrostaticsArtifact,
    /// Sample Shockley-Ramo pulse at the deposit position (if a semiconductor is set).
    pub ramo: Option<RamoPulseResult>,
}

/// FEM results in the study report. The heat artifact's nodal temperature is dropped here
/// (it stays in the stage cache).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct PhysicsReport {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub heat: Option<HeatArtifact>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub structural: Option<StructuralArtifact>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub electrostatics: Option<ElectrostaticsStage>,
}

/// True when the heat solution sets the sensor temperature.
pub fn sensor_coupled(project: &ProjectFile) -> bool {
    project
        .physics
        .as_ref()
        .and_then(|p| p.heat.as_ref())
        .is_some_and(|h| h.sensor_region.is_some())
}

/// Cache keys of the enabled FEM stages. The mesh key covers the mesh description, the
/// region boxes, the Gmsh file content and the model version.
pub fn fem_keys(ph: &PhysicsConfig, root: &Path) -> Result<BTreeMap<String, String>, String> {
    let file_hash = match &ph.mesh {
        MeshConfig::Gmsh { path, .. } => {
            if !df_schema::physics::safe_relative_path(path) {
                return Err(format!(
                    "physics.mesh.path '{path}' must be a relative path inside the project"
                ));
            }
            let b = std::fs::read(root.join(path))
                .map_err(|e| format!("cannot read mesh {path}: {e}"))?;
            sha256_bytes(&b)
        }
        _ => String::new(),
    };
    let k_mesh = sha256_json(&(&ph.mesh, &ph.regions, &file_hash, FEM_MODEL_VERSION))?;
    let mut keys = BTreeMap::new();
    let k_heat = match &ph.heat {
        Some(h) => {
            let k = sha256_json(&(&k_mesh, &ph.materials, h))?;
            keys.insert(STAGE_HEAT.to_string(), k.clone());
            k
        }
        None => String::new(),
    };
    if let Some(s) = &ph.structural {
        keys.insert(
            STAGE_STRUCTURAL.to_string(),
            sha256_json(&(&k_mesh, &ph.materials, s, &k_heat))?,
        );
    }
    if let Some(e) = &ph.electrostatics {
        keys.insert(
            STAGE_ELECTROSTATICS.to_string(),
            sha256_json(&(&k_mesh, &ph.materials, e))?,
        );
    }
    Ok(keys)
}

/// Sample pulse: deposit at `deposit_mm` (default: mesh centre); time step from the faster
/// carrier, window from the slower one (drift length ΔV / E_max).
fn ramo_sample(
    ph: &PhysicsConfig,
    mesh: Mesh,
    drift: &df_fem::electrostatics::Field,
    w: &df_fem::electrostatics::Field,
    art: &ElectrostaticsArtifact,
) -> Result<Option<RamoPulseResult>, String> {
    let Some(es) = &ph.electrostatics else {
        return Ok(None);
    };
    let Some(name) = &es.semiconductor else {
        return Ok(None);
    };
    let material = SemiconductorMaterial::parse(name)?;
    let b = art.mesh.bounds_mm;
    let deposit_mm = es
        .deposit_mm
        .unwrap_or([0, 1, 2].map(|k| 0.5 * (b[0][k] + b[1][k])));
    // drift length: ΔV / E_max (the thickness of a planar detector); step from the fast
    // carrier (≥ 400 steps per transit), window 10 slow-carrier transits, ≤ 200 000 steps
    let dv = (art.potential_range_v[1] - art.potential_range_v[0]).abs();
    let e_max = art.max_field_v_per_m.max(1e-12);
    let d = (dv / e_max).max(1e-9);
    let speeds: Vec<f64> = [true, false]
        .iter()
        .map(|&el| {
            let v = material.drift_velocity([0.0, 0.0, e_max], el);
            (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt().max(1e-3)
        })
        .collect();
    let (v_fast, v_slow) = (speeds[0].max(speeds[1]), speeds[0].min(speeds[1]));
    let max_time_s = 10.0 * d / v_slow;
    let dt_s = (d / v_fast / 400.0).max(max_time_s / 200_000.0);
    let field = FemField::new(mesh, drift, w)?;
    let cfg = RamoSimConfig {
        deposit_pos_m: deposit_mm.map(|v| v * 1e-3),
        edep_kev: es.edep_kev,
        material,
        dt_s,
        max_time_s,
    };
    simulate_ramo_pulse(&field, &cfg).map(Some)
}

impl Orchestrator {
    /// Runs only the FEM stages of `project` (`df-studio fem`, `POST /api/fem`). `hooks` sees
    /// each finished stage and can cancel between stages. The heat artifact's nodal field is
    /// dropped from the returned report.
    pub fn run_fem(
        &self,
        project: &ProjectFile,
        hooks: &mut dyn crate::RunHooks,
    ) -> Result<(Vec<StageRecord>, PhysicsReport), String> {
        let ph = project
            .physics
            .as_ref()
            .ok_or("the project has no physics block")?;
        let issues = ph.issues();
        if !issues.is_empty() {
            return Err(df_schema::join_issues(&issues));
        }
        let keys = fem_keys(ph, &self.project_root())?;
        let (records, mut report) = self.run_physics(ph, &keys)?;
        for r in &records {
            if !hooks.stage_done(r) {
                return Err("cancelled".to_string());
            }
        }
        if let Some(h) = &mut report.heat {
            h.temperature_k.clear();
        }
        Ok((records, report))
    }

    /// Runs the enabled FEM stages (cached) and returns their records and the report part.
    pub(crate) fn run_physics(
        &self,
        ph: &PhysicsConfig,
        keys: &BTreeMap<String, String>,
    ) -> Result<(Vec<StageRecord>, PhysicsReport), String> {
        let root = self.project_root();
        let solver = Pcg::default();
        let mesh = || build_mesh(ph, &root).map(|(m, _)| m);
        let mut records = Vec::new();
        let mut report = PhysicsReport::default();
        if ph.heat.is_some() {
            let (h, rec): (HeatArtifact, _) =
                self.load_or_compute(STAGE_HEAT, &keys[STAGE_HEAT], |_| {
                    run_heat(ph, &mesh()?, &solver)
                })?;
            records.push(rec);
            report.heat = Some(h);
        }
        if ph.structural.is_some() {
            let temp = report.heat.as_ref().map(|h| h.temperature_k.clone());
            let (s, rec): (StructuralArtifact, _) =
                self.load_or_compute(STAGE_STRUCTURAL, &keys[STAGE_STRUCTURAL], |_| {
                    run_structural(ph, &mesh()?, temp.as_deref(), &solver)
                })?;
            records.push(rec);
            report.structural = Some(s);
        }
        if ph.electrostatics.is_some() {
            let (e, rec): (ElectrostaticsStage, _) =
                self.load_or_compute(STAGE_ELECTROSTATICS, &keys[STAGE_ELECTROSTATICS], |_| {
                    let m = mesh()?;
                    let (field, drift, w) = run_electrostatics(ph, &m, &solver)?;
                    let ramo = ramo_sample(ph, m, &drift, &w, &field)?;
                    Ok(ElectrostaticsStage { field, ramo })
                })?;
            records.push(rec);
            report.electrostatics = Some(e);
        }
        Ok((records, report))
    }
}

/// Summary and COMSOL-compatible X-Z text exported from a project's 3D FEM electrostatics solve.
#[derive(Debug, Clone)]
pub struct FemFieldExport {
    pub text: String,
    pub material: String,
    pub phi_w_mid: f64,
    pub max_field_kv_cm: f64,
    pub nx: usize,
    pub nz: usize,
}

/// Solves `project.physics.electrostatics` and exports the mid-plane (`y = centre`) X-Z slice in
/// DetForge's 8-column COMSOL-compatible grid format for `tab-field` and `tab-suite` (3D MCA).
pub fn export_electrostatics_comsol_text(
    project: &ProjectFile,
    root: &Path,
    nx: usize,
    nz: usize,
) -> Result<FemFieldExport, String> {
    use df_field_bridge::FieldSource;

    let ph = project
        .physics
        .as_ref()
        .ok_or("the project has no physics block")?;
    let es = ph
        .electrostatics
        .as_ref()
        .ok_or("the project has no physics.electrostatics block")?;
    let issues = ph.issues();
    if !issues.is_empty() {
        return Err(df_schema::join_issues(&issues));
    }
    let (mesh, _) = build_mesh(ph, root)?;
    let solver = Pcg::default();
    let (art, drift, w) = run_electrostatics(ph, &mesh, &solver)?;
    let fem = FemField::new(mesh, &drift, &w)?;

    let b = art.mesh.bounds_mm;
    let mid_m = [0, 1, 2].map(|k| 0.5 * (b[0][k] + b[1][k]) * 1e-3);
    let phi_w_mid = fem.sample(mid_m).phi_w;
    let max_field_kv_cm = art.max_field_v_per_m / 1e5;

    let nx = nx.clamp(5, 81);
    let nz = nz.clamp(9, 121);
    let text = fem.export_xz_slice_comsol_text(&project.name, nx, nz);
    let mat_raw = es
        .semiconductor
        .as_deref()
        .unwrap_or("czt")
        .to_ascii_lowercase();
    let material = match mat_raw.as_str() {
        "silicon" | "si" => "si",
        "cdte" => "cdte",
        "czt" | "cdznte" => "czt",
        "hpge" | "ge" => "hpge",
        _ => "czt",
    }
    .to_string();

    Ok(FemFieldExport {
        text,
        material,
        phi_w_mid,
        max_field_kv_cm,
        nx,
        nz,
    })
}
