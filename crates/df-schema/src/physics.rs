//! Optional `physics` block of a project: FEM mesh, regions, materials and the
//! electrostatic, heat and structural problems solved by `df-fem` in the `0_fem_*` stages.
//! Lengths in the project file are millimetres; everything else is SI.

use df_core::DfError;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PhysicsConfig {
    pub mesh: MeshConfig,
    /// Region re-tagging by element centroid, applied in order (later boxes win).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub regions: Vec<RegionBox>,
    /// Material per region tag (key: tag as a decimal string).
    pub materials: BTreeMap<String, FemMaterial>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub electrostatics: Option<ElectrostaticsConfig>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub heat: Option<HeatConfig>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub structural: Option<StructuralConfig>,
}

/// Structured meshes: box boundary tags 1/2 x-, x+, 3/4 y-, y+, 5/6 z-, z+; cylinder (axis z)
/// 1 inner, 2 outer, 3 z = 0, 4 z = height. Region tag 1 before re-tagging.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum MeshConfig {
    Box {
        size_mm: [f64; 3],
        cells: [usize; 3],
        /// Optional central rectangular readout pixel `[px_mm, py_mm]` on the `z = 0` face.
        /// When set, boundary faces on `z = 0` inside `[lx/2 ± px/2, ly/2 ± py/2]` receive
        /// boundary tag `7`, while surrounding `z = 0` faces keep tag `5` (guard/neighbor anode).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pixel_anode_mm: Option<[f64; 2]>,
    },
    Cylinder {
        #[serde(default)]
        r_inner_mm: f64,
        r_outer_mm: f64,
        height_mm: f64,
        /// [radial, azimuthal, axial]
        cells: [usize; 3],
    },
    /// Gmsh `.msh` 4.x ASCII, path relative to the project root (no `..`).
    Gmsh {
        path: String,
        #[serde(default = "default_unit")]
        unit: String,
    },
}

fn default_unit() -> String {
    "mm".into()
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RegionBox {
    pub tag: u32,
    pub min_mm: [f64; 3],
    pub max_mm: [f64; 3],
}

/// Material properties; each problem needs its own subset.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FemMaterial {
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub eps_r: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub charge_density_c_m3: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub k_w_mk: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rho_cp_j_m3k: Option<f64>,
    /// Total heat dissipated in the region [W] (spread uniformly over its volume).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub power_w: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub young_pa: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub poisson: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub alpha_per_k: Option<f64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ElectrostaticsConfig {
    /// Electrode potential [V] per boundary tag.
    pub electrodes: BTreeMap<String, f64>,
    /// Readout electrode (weighting potential); default: the electrode with the highest |V|.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub readout: Option<u32>,
    /// Semiconductor for a sample Shockley-Ramo pulse (`silicon`, `cdte`, `czt`, `hpge`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub semiconductor: Option<String>,
    /// Deposit position of the sample pulse [mm]; default: mesh centre.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub deposit_mm: Option<[f64; 3]>,
    #[serde(default = "default_edep")]
    pub edep_kev: f64,
}

fn default_edep() -> f64 {
    59.5
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum HeatBoundary {
    Temperature {
        t_k: f64,
    },
    /// Outward heat flux [W/m²] (negative = heat entering).
    Flux {
        q_w_m2: f64,
    },
    Convection {
        h_w_m2k: f64,
        t_ambient_k: f64,
    },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HeatTransient {
    pub dt_s: f64,
    pub steps: usize,
    pub initial_k: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HeatConfig {
    /// Boundary condition per boundary tag; untagged boundaries are insulated.
    pub boundaries: BTreeMap<String, HeatBoundary>,
    /// Steady state if absent; otherwise the final step feeds the coupled stages.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub transient: Option<HeatTransient>,
    /// Region whose volume-averaged temperature becomes the sensor temperature
    /// (overrides `sensor.temperature_k`, so the SiPM breakdown voltage follows the heat).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sensor_region: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StructuralConfig {
    /// Prescribed displacement [mm] per boundary tag and component (null = free).
    pub constraints: BTreeMap<String, [Option<f64>; 3]>,
    /// Surface traction [Pa] per boundary tag.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub tractions_pa: BTreeMap<String, [f64; 3]>,
    /// Stress-free temperature; thermal strain uses the heat solution when present.
    #[serde(default = "default_ref_t")]
    pub reference_temperature_k: f64,
}

fn default_ref_t() -> f64 {
    293.15
}

pub const SEMICONDUCTORS: &[&str] = &["silicon", "si", "cdte", "czt", "cdznte", "hpge", "ge"];
pub const MESH_UNITS: &[(&str, f64)] = &[("m", 1.0), ("mm", 1e-3), ("cm", 1e-2), ("um", 1e-6)];

/// Parses a tag key ("6") of a map in the physics block.
pub fn parse_tag(s: &str) -> Option<u32> {
    s.parse().ok().filter(|t| *t > 0)
}

/// Rejects absolute paths, drive letters, `..` and backslash tricks in a mesh path.
pub fn safe_relative_path(p: &str) -> bool {
    !p.is_empty()
        && !p.starts_with('/')
        && !p.starts_with('\\')
        && !p.contains(':')
        && p.split(['/', '\\'])
            .all(|c| !c.is_empty() && c != ".." && c != ".")
}

impl PhysicsConfig {
    /// Structural checks with dotted paths (`physics.heat.boundaries.5`).
    pub fn issues(&self) -> Vec<DfError> {
        let mut out = Vec::new();
        let mut bad = |p: String, m: String| out.push(DfError::invalid(format!("physics.{p}"), m));
        let pos = |v: f64| v.is_finite() && v > 0.0;
        match &self.mesh {
            MeshConfig::Box {
                size_mm,
                cells,
                pixel_anode_mm,
            } => {
                if !size_mm.iter().all(|v| pos(*v)) {
                    bad("mesh.size_mm".into(), "sizes must be > 0".into());
                }
                if cells.contains(&0) || cells.iter().product::<usize>() > 400_000 {
                    bad(
                        "mesh.cells".into(),
                        "cells must be ≥ 1 and at most 400 000 in total".into(),
                    );
                }
                if let Some([px, py]) = pixel_anode_mm {
                    if !(pos(*px) && pos(*py) && *px < size_mm[0] && *py < size_mm[1]) {
                        bad(
                            "mesh.pixel_anode_mm".into(),
                            "pixel_anode_mm must satisfy 0 < px < size_mm[0] and 0 < py < size_mm[1]"
                                .into(),
                        );
                    }
                }
            }
            MeshConfig::Cylinder {
                r_inner_mm,
                r_outer_mm,
                height_mm,
                cells,
            } => {
                if !(r_inner_mm.is_finite()
                    && *r_inner_mm >= 0.0
                    && pos(*r_outer_mm)
                    && r_inner_mm < r_outer_mm)
                {
                    bad(
                        "mesh.r_outer_mm".into(),
                        "need 0 ≤ r_inner_mm < r_outer_mm".into(),
                    );
                }
                if !pos(*height_mm) {
                    bad("mesh.height_mm".into(), "must be > 0".into());
                }
                if cells.contains(&0) || cells.iter().product::<usize>() > 400_000 {
                    bad(
                        "mesh.cells".into(),
                        "cells must be ≥ 1 and at most 400 000 in total".into(),
                    );
                }
            }
            MeshConfig::Gmsh { path, unit } => {
                if !safe_relative_path(path) {
                    bad(
                        "mesh.path".into(),
                        "must be a relative path inside the project (no '..')".into(),
                    );
                }
                if !MESH_UNITS.iter().any(|(u, _)| u == unit) {
                    bad(
                        "mesh.unit".into(),
                        format!("unsupported unit '{unit}' (use m|mm|cm|um)"),
                    );
                }
            }
        }
        for (i, r) in self.regions.iter().enumerate() {
            if r.tag == 0 || (0..3).any(|k| r.min_mm[k] >= r.max_mm[k]) {
                bad(
                    format!("regions[{i}]"),
                    "tag must be > 0 and min_mm < max_mm".into(),
                );
            }
        }
        let mut mats: BTreeMap<u32, &FemMaterial> = BTreeMap::new();
        for (k, m) in &self.materials {
            match parse_tag(k) {
                Some(t) => {
                    mats.insert(t, m);
                }
                None => bad(
                    format!("materials.{k}"),
                    "keys are region tags (integers > 0)".into(),
                ),
            }
        }
        if mats.is_empty() {
            bad(
                "materials".into(),
                "at least one region material is required".into(),
            );
        }
        let need = |prop: &str,
                    ok: &dyn Fn(&FemMaterial) -> bool,
                    problem: &str,
                    bad: &mut dyn FnMut(String, String)| {
            for (t, m) in &mats {
                if !ok(m) {
                    bad(
                        format!("materials.{t}.{prop}"),
                        format!("required (> 0) for {problem}"),
                    );
                }
            }
        };
        if let Some(es) = &self.electrostatics {
            need(
                "eps_r",
                &|m| m.eps_r.is_some_and(pos),
                "electrostatics",
                &mut bad,
            );
            if es.electrodes.is_empty() {
                bad(
                    "electrostatics.electrodes".into(),
                    "at least one electrode is required".into(),
                );
            }
            for (k, v) in &es.electrodes {
                if parse_tag(k).is_none() || !v.is_finite() {
                    bad(
                        format!("electrostatics.electrodes.{k}"),
                        "boundary tag → finite potential [V]".into(),
                    );
                }
            }
            if let Some(r) = es.readout {
                if !es.electrodes.contains_key(&r.to_string()) {
                    bad(
                        "electrostatics.readout".into(),
                        format!("{r} is not an electrode"),
                    );
                }
            }
            if let Some(s) = &es.semiconductor {
                if !SEMICONDUCTORS.contains(&s.to_ascii_lowercase().as_str()) {
                    bad(
                        "electrostatics.semiconductor".into(),
                        format!("unknown '{s}' (silicon|cdte|czt|hpge)"),
                    );
                }
            }
            if !pos(es.edep_kev) {
                bad("electrostatics.edep_kev".into(), "must be > 0".into());
            }
        }
        if let Some(h) = &self.heat {
            need("k_w_mk", &|m| m.k_w_mk.is_some_and(pos), "heat", &mut bad);
            if h.transient.is_some() {
                need(
                    "rho_cp_j_m3k",
                    &|m| m.rho_cp_j_m3k.is_some_and(pos),
                    "transient heat",
                    &mut bad,
                );
            }
            let mut anchored = false;
            for (k, b) in &h.boundaries {
                let ok = parse_tag(k).is_some()
                    && match b {
                        HeatBoundary::Temperature { t_k } => {
                            anchored = true;
                            pos(*t_k)
                        }
                        HeatBoundary::Flux { q_w_m2 } => q_w_m2.is_finite(),
                        HeatBoundary::Convection {
                            h_w_m2k,
                            t_ambient_k,
                        } => {
                            anchored = true;
                            pos(*h_w_m2k) && pos(*t_ambient_k)
                        }
                    };
                if !ok {
                    bad(
                        format!("heat.boundaries.{k}"),
                        "invalid tag or values".into(),
                    );
                }
            }
            if !anchored && h.transient.is_none() {
                bad(
                    "heat.boundaries".into(),
                    "steady heat needs a temperature or convection boundary".into(),
                );
            }
            if let Some(t) = &h.transient {
                if !pos(t.dt_s) || t.steps == 0 || t.steps > 100_000 || !pos(t.initial_k) {
                    bad(
                        "heat.transient".into(),
                        "need dt_s > 0, 1 ≤ steps ≤ 100 000, initial_k > 0".into(),
                    );
                }
            }
            if let Some(r) = h.sensor_region {
                if !mats.contains_key(&r) {
                    bad(
                        "heat.sensor_region".into(),
                        format!("region {r} has no material"),
                    );
                }
            }
            for (t, m) in &mats {
                if m.power_w.is_some_and(|p| !p.is_finite()) {
                    bad(format!("materials.{t}.power_w"), "must be finite".into());
                }
            }
        }
        if let Some(s) = &self.structural {
            need(
                "young_pa",
                &|m| m.young_pa.is_some_and(pos),
                "structural",
                &mut bad,
            );
            need(
                "poisson",
                &|m| m.poisson.is_some_and(|v| (0.0..0.5).contains(&v)),
                "structural (0 ≤ ν < 0.5)",
                &mut bad,
            );
            if self.heat.is_some() {
                need(
                    "alpha_per_k",
                    &|m| m.alpha_per_k.is_some_and(|a| a.is_finite() && a >= 0.0),
                    "thermal expansion",
                    &mut bad,
                );
            }
            if s.constraints.is_empty() {
                bad(
                    "structural.constraints".into(),
                    "constraints are required (rigid-body modes)".into(),
                );
            }
            for k in s.constraints.keys().chain(s.tractions_pa.keys()) {
                if parse_tag(k).is_none() {
                    bad(
                        format!("structural.{k}"),
                        "keys are boundary tags (integers > 0)".into(),
                    );
                }
            }
            if !pos(s.reference_temperature_k) {
                bad(
                    "structural.reference_temperature_k".into(),
                    "must be > 0".into(),
                );
            }
        }
        if self.electrostatics.is_none() && self.heat.is_none() && self.structural.is_none() {
            bad(
                "physics".into(),
                "enable at least one of electrostatics, heat, structural".into(),
            );
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths_and_required_properties_are_checked() {
        for p in [
            "../x.msh",
            "/etc/x",
            "C:/x.msh",
            "a/../b.msh",
            "a\\..\\b",
            "",
            "./a.msh",
        ] {
            assert!(!safe_relative_path(p), "{p}");
        }
        assert!(safe_relative_path("meshes/detector.msh"));
        let cfg: PhysicsConfig = serde_json::from_str(
            r#"{"mesh":{"kind":"box","size_mm":[1,1,1],"cells":[2,2,2]},
                "materials":{"1":{"k_w_mk":1.0}},
                "heat":{"boundaries":{"5":{"type":"convection","h_w_m2k":10,"t_ambient_k":300}},"sensor_region":2},
                "structural":{"constraints":{"5":[0,0,0]}}}"#,
        )
        .unwrap();
        let paths: Vec<String> = cfg.issues().iter().filter_map(|e| e.path.clone()).collect();
        for p in [
            "physics.heat.sensor_region",
            "physics.materials.1.young_pa",
            "physics.materials.1.alpha_per_k",
        ] {
            assert!(paths.iter().any(|x| x == p), "{p} missing in {paths:?}");
        }
        assert!(serde_json::from_str::<PhysicsConfig>(
            r#"{"mesh":{"kind":"box","size_mm":[1,1,1],"cells":[1,1,1]},"materials":{},"bogus":1}"#
        )
        .is_err());
    }
}
