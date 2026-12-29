//! Project driver: builds the mesh of a project's `physics` block, solves the enabled
//! problems and reduces the solutions to cacheable artifacts (summaries, mid-plane slices and
//! line profiles for the UI). Couplings: heat → structural (thermal strain) and heat → sensor
//! (volume-averaged temperature of `heat.sensor_region`).

use crate::assembly::Bc;
use crate::elasticity::{Elasticity, Material};
use crate::electrostatics::{weighting_potential, Electrostatics, Field};
use crate::heat::Heat;
use crate::locate::PointLocator;
use crate::mesh::{box_mesh_with_pixel, cylinder_mesh, read_msh4, tet_volume, Mesh, Quality};
use crate::sparse::{Pcg, SolveInfo};
use df_schema::physics::{
    parse_tag, safe_relative_path, HeatBoundary, MeshConfig, PhysicsConfig, MESH_UNITS,
};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::Path;

/// Bump when solver or artifact semantics change (part of the `0_fem_*` cache keys).
pub const FEM_MODEL_VERSION: u32 = 2;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RegionInfo {
    pub tets: usize,
    pub volume_m3: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MeshInfo {
    pub nodes: usize,
    pub tets: usize,
    pub regions: BTreeMap<u32, RegionInfo>,
    pub boundary_faces: BTreeMap<u32, usize>,
    pub min_radius_ratio: f64,
    pub bounds_mm: [[f64; 3]; 2],
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Stats {
    pub min: f64,
    pub max: f64,
    /// Volume-weighted mean.
    pub mean: f64,
}

/// Regular grid of samples in the y = centre plane (u along x, v along z); `None` outside.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Slice {
    pub quantity: String,
    pub unit: String,
    pub plane: String,
    pub coord_mm: f64,
    pub nu: usize,
    pub nv: usize,
    pub u_range_mm: [f64; 2],
    pub v_range_mm: [f64; 2],
    /// Row-major, v outer: values[iv * nu + iu].
    pub values: Vec<Option<f64>>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Line {
    pub quantity: String,
    pub unit: String,
    /// "x" or "z" through the bounding-box centre.
    pub axis: String,
    pub points_mm: Vec<f64>,
    pub values: Vec<Option<f64>>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HeatArtifact {
    pub mesh: MeshInfo,
    pub transient: bool,
    /// Nodal temperature [K] (final state); input of the structural stage.
    pub temperature_k: Vec<f64>,
    pub region_temperature_k: BTreeMap<u32, Stats>,
    pub sensor_temperature_k: Option<f64>,
    /// Transient only: saved times and the sensor-region (else whole-domain) mean / max.
    pub trace_times_s: Vec<f64>,
    pub trace_mean_k: Vec<f64>,
    pub trace_max_k: Vec<f64>,
    pub total_power_w: f64,
    pub slices: Vec<Slice>,
    pub lines: Vec<Line>,
    pub iterations: usize,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct StructuralArtifact {
    pub mesh: MeshInfo,
    pub thermal_coupling: bool,
    pub max_displacement_um: f64,
    pub max_von_mises_mpa: f64,
    pub region_von_mises_mpa: BTreeMap<u32, Stats>,
    pub slices: Vec<Slice>,
    pub lines: Vec<Line>,
    pub solve: SolveInfo,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ElectrostaticsArtifact {
    pub mesh: MeshInfo,
    pub readout: u32,
    pub potential_range_v: [f64; 2],
    pub max_field_v_per_m: f64,
    pub region_field_v_per_m: BTreeMap<u32, Stats>,
    pub slices: Vec<Slice>,
    pub lines: Vec<Line>,
    pub solve: SolveInfo,
}

fn tag_map<T: Clone>(m: &BTreeMap<String, T>) -> BTreeMap<u32, T> {
    m.iter()
        .filter_map(|(k, v)| parse_tag(k).map(|t| (t, v.clone())))
        .collect()
}

/// Builds the mesh in metres (structured or Gmsh) and applies the region boxes. Gmsh paths
/// are relative to `root` and must stay inside it. Returns the mesh and the bytes hashed into
/// the cache key (the Gmsh file content, empty for structured meshes).
pub fn build_mesh(cfg: &PhysicsConfig, root: &Path) -> Result<(Mesh, Vec<u8>), String> {
    let (mut m, bytes) = match &cfg.mesh {
        MeshConfig::Box {
            size_mm,
            cells,
            pixel_anode_mm,
        } => (
            box_mesh_with_pixel(
                size_mm.map(|v| v * 1e-3),
                *cells,
                pixel_anode_mm.map(|p| p.map(|v| v * 1e-3)),
            ),
            vec![],
        ),
        MeshConfig::Cylinder {
            r_inner_mm,
            r_outer_mm,
            height_mm,
            cells,
        } => (
            cylinder_mesh(
                r_inner_mm * 1e-3,
                r_outer_mm * 1e-3,
                height_mm * 1e-3,
                cells[0],
                cells[1],
                cells[2],
            ),
            vec![],
        ),
        MeshConfig::Gmsh { path, unit } => {
            if !safe_relative_path(path) {
                return Err(format!(
                    "physics.mesh.path '{path}' must be a relative path inside the project"
                ));
            }
            let scale = MESH_UNITS
                .iter()
                .find(|(u, _)| u == unit)
                .map(|(_, s)| *s)
                .ok_or_else(|| format!("unsupported mesh unit '{unit}'"))?;
            let full = root.join(path);
            let bytes =
                std::fs::read(&full).map_err(|e| format!("cannot read mesh {path}: {e}"))?;
            let text = std::str::from_utf8(&bytes)
                .map_err(|_| format!("mesh {path} is not ASCII text"))?;
            let mut m = read_msh4(text).map_err(|e| format!("mesh {path}: {e}"))?;
            for p in &mut m.nodes {
                *p = p.map(|c| c * scale);
            }
            (m, bytes)
        }
    };
    for e in 0..m.tets.len() {
        let c = [0, 1, 2].map(|k| m.tet_points(e).iter().map(|p| p[k]).sum::<f64>() / 4.0 * 1e3);
        for r in &cfg.regions {
            if (0..3).all(|k| c[k] >= r.min_mm[k] && c[k] <= r.max_mm[k]) {
                m.tet_tags[e] = r.tag;
            }
        }
    }
    let mats = tag_map(&cfg.materials);
    if let Some(t) = m.tet_tags.iter().find(|t| !mats.contains_key(t)) {
        return Err(format!("mesh region {t} has no entry in physics.materials"));
    }
    Ok((m, bytes))
}

pub fn mesh_info(m: &Mesh) -> MeshInfo {
    let mut regions: BTreeMap<u32, RegionInfo> = BTreeMap::new();
    for e in 0..m.tets.len() {
        let r = regions.entry(m.tet_tags[e]).or_insert(RegionInfo {
            tets: 0,
            volume_m3: 0.0,
        });
        r.tets += 1;
        r.volume_m3 += tet_volume(m.tet_points(e));
    }
    let mut boundary_faces = BTreeMap::new();
    for t in &m.face_tags {
        *boundary_faces.entry(*t).or_insert(0) += 1;
    }
    let q: Quality = m.quality();
    let mut b = [[f64::MAX; 3], [f64::MIN; 3]];
    for p in &m.nodes {
        for k in 0..3 {
            b[0][k] = b[0][k].min(p[k] * 1e3);
            b[1][k] = b[1][k].max(p[k] * 1e3);
        }
    }
    MeshInfo {
        nodes: m.nodes.len(),
        tets: m.tets.len(),
        regions,
        boundary_faces,
        min_radius_ratio: q.min_radius_ratio,
        bounds_mm: b,
    }
}

/// Field to sample: nodal (P1-interpolated) or element-constant.
pub enum Sampled<'a> {
    Nodal(&'a [f64]),
    Element(&'a [f64]),
}

fn sample(m: &Mesh, loc: &PointLocator, f: &Sampled, r: [f64; 3]) -> Option<f64> {
    let (t, l) = loc.locate(m, r)?;
    Some(match f {
        Sampled::Nodal(v) => (0..4).map(|i| l[i] * v[m.tets[t][i]]).sum(),
        Sampled::Element(v) => v[t],
    })
}

/// Mid-plane (y = centre) slice, at most 80 samples along the longer axis.
pub fn slice(m: &Mesh, loc: &PointLocator, f: &Sampled, quantity: &str, unit: &str) -> Slice {
    let (lo, hi) = (loc.lo, loc.hi);
    let (dx, dz) = (hi[0] - lo[0], hi[2] - lo[2]);
    let long = dx.max(dz).max(1e-300);
    let nu = ((80.0 * dx / long).round() as usize).max(8);
    let nv = ((80.0 * dz / long).round() as usize).max(8);
    let y = 0.5 * (lo[1] + hi[1]);
    let mut values = Vec::with_capacity(nu * nv);
    for iv in 0..nv {
        let z = lo[2] + dz * (iv as f64 + 0.5) / nv as f64;
        for iu in 0..nu {
            let x = lo[0] + dx * (iu as f64 + 0.5) / nu as f64;
            values.push(sample(m, loc, f, [x, y, z]));
        }
    }
    Slice {
        quantity: quantity.into(),
        unit: unit.into(),
        plane: "xz".into(),
        coord_mm: y * 1e3,
        nu,
        nv,
        u_range_mm: [lo[0] * 1e3, hi[0] * 1e3],
        v_range_mm: [lo[2] * 1e3, hi[2] * 1e3],
        values,
    }
}

/// Lines along x and along z through the bounding-box centre (101 points each).
pub fn lines(m: &Mesh, loc: &PointLocator, f: &Sampled, quantity: &str, unit: &str) -> Vec<Line> {
    let (lo, hi) = (loc.lo, loc.hi);
    let c = [0, 1, 2].map(|k| 0.5 * (lo[k] + hi[k]));
    [(0usize, "x"), (2, "z")]
        .iter()
        .map(|&(ax, name)| {
            let mut pts = Vec::with_capacity(101);
            let mut vals = Vec::with_capacity(101);
            for i in 0..=100 {
                let mut r = c;
                // stay a hair inside the bounding box so boundary nodes are found
                let s = (i as f64 / 100.0).clamp(1e-9, 1.0 - 1e-9);
                r[ax] = lo[ax] + (hi[ax] - lo[ax]) * s;
                pts.push(r[ax] * 1e3);
                vals.push(sample(m, loc, f, r));
            }
            Line {
                quantity: quantity.into(),
                unit: unit.into(),
                axis: name.into(),
                points_mm: pts,
                values: vals,
            }
        })
        .collect()
}

/// Per-region min / max / volume-weighted mean of an element field (`nodal` values are
/// averaged over the element's four nodes first).
pub fn region_stats(m: &Mesh, f: &Sampled) -> BTreeMap<u32, Stats> {
    let mut acc: BTreeMap<u32, (f64, f64, f64, f64)> = BTreeMap::new();
    for e in 0..m.tets.len() {
        let v = match f {
            Sampled::Nodal(n) => m.tets[e].iter().map(|&i| n[i]).sum::<f64>() / 4.0,
            Sampled::Element(x) => x[e],
        };
        let vol = tet_volume(m.tet_points(e));
        let a = acc
            .entry(m.tet_tags[e])
            .or_insert((f64::MAX, f64::MIN, 0.0, 0.0));
        a.0 = a.0.min(v);
        a.1 = a.1.max(v);
        a.2 += v * vol;
        a.3 += vol;
    }
    acc.into_iter()
        .map(|(t, (lo, hi, s, v))| {
            (
                t,
                Stats {
                    min: lo,
                    max: hi,
                    mean: s / v.max(1e-300),
                },
            )
        })
        .collect()
}

/// Heat problem of the project; `mesh` from [`build_mesh`].
pub fn run_heat(cfg: &PhysicsConfig, m: &Mesh, solver: &Pcg) -> Result<HeatArtifact, String> {
    let h = cfg.heat.as_ref().ok_or("physics.heat is not set")?;
    let mats = tag_map(&cfg.materials);
    let info = mesh_info(m);
    let mut source = BTreeMap::new();
    let mut total_power = 0.0;
    for (t, mat) in &mats {
        if let Some(p) = mat.power_w {
            let v = info.regions.get(t).map_or(0.0, |r| r.volume_m3);
            if v <= 0.0 {
                return Err(format!("region {t} has power_w but no elements"));
            }
            source.insert(*t, p / v);
            total_power += p;
        }
    }
    let bcs = tag_map(&h.boundaries)
        .into_iter()
        .map(|(t, b)| {
            (
                t,
                match b {
                    HeatBoundary::Temperature { t_k } => Bc::Dirichlet(t_k),
                    HeatBoundary::Flux { q_w_m2 } => Bc::Flux(q_w_m2),
                    HeatBoundary::Convection {
                        h_w_m2k,
                        t_ambient_k,
                    } => Bc::Robin {
                        h: h_w_m2k,
                        u_inf: t_ambient_k,
                    },
                },
            )
        })
        .collect();
    let pb = Heat {
        k: mats
            .iter()
            .map(|(t, m)| (*t, m.k_w_mk.unwrap_or(0.0)))
            .collect(),
        rho_cp: mats
            .iter()
            .map(|(t, m)| (*t, m.rho_cp_j_m3k.unwrap_or(0.0)))
            .collect(),
        source,
        bcs,
    };
    let region_mean = |temp: &[f64], region: Option<u32>| -> (f64, f64) {
        let (mut s, mut v, mut mx) = (0.0, 0.0, f64::MIN);
        for e in 0..m.tets.len() {
            if region.is_none_or(|r| m.tet_tags[e] == r) {
                let te = m.tets[e].iter().map(|&i| temp[i]).sum::<f64>() / 4.0;
                let vol = tet_volume(m.tet_points(e));
                s += te * vol;
                v += vol;
                mx = mx.max(m.tets[e].iter().map(|&i| temp[i]).fold(f64::MIN, f64::max));
            }
        }
        (s / v.max(1e-300), mx)
    };
    let (temperature, iterations, trace) = match &h.transient {
        None => {
            let (t, info) = pb.steady(m, solver)?;
            (t, info.iterations, (vec![], vec![], vec![]))
        }
        Some(tr) => {
            let save = (tr.steps / 100).max(1);
            let r = pb.transient(
                m,
                &vec![tr.initial_k; m.nodes.len()],
                tr.dt_s,
                tr.steps,
                save,
                solver,
            )?;
            let (mut means, mut maxs) = (vec![], vec![]);
            for snap in &r.snapshots {
                let (a, b) = region_mean(snap, h.sensor_region);
                means.push(a);
                maxs.push(b);
            }
            (
                r.snapshots.last().cloned().unwrap_or_default(),
                r.iterations,
                (r.times, means, maxs),
            )
        }
    };
    if let Some(r) = h.sensor_region {
        if !info.regions.contains_key(&r) {
            return Err(format!(
                "heat.sensor_region {r} has no elements in the mesh"
            ));
        }
    }
    let sensor_temperature_k = h
        .sensor_region
        .map(|r| region_mean(&temperature, Some(r)).0);
    let loc = PointLocator::new(m);
    let f = Sampled::Nodal(&temperature);
    Ok(HeatArtifact {
        transient: h.transient.is_some(),
        region_temperature_k: region_stats(m, &f),
        sensor_temperature_k,
        trace_times_s: trace.0,
        trace_mean_k: trace.1,
        trace_max_k: trace.2,
        total_power_w: total_power,
        slices: vec![slice(m, &loc, &f, "temperature", "K")],
        lines: lines(m, &loc, &f, "temperature", "K"),
        iterations,
        mesh: info,
        temperature_k: temperature,
    })
}

/// Structural problem; `temperature` (nodal, from [`run_heat`]) adds thermal strain relative to
/// `structural.reference_temperature_k`.
pub fn run_structural(
    cfg: &PhysicsConfig,
    m: &Mesh,
    temperature: Option<&[f64]>,
    solver: &Pcg,
) -> Result<StructuralArtifact, String> {
    let s = cfg
        .structural
        .as_ref()
        .ok_or("physics.structural is not set")?;
    let mats = tag_map(&cfg.materials);
    let el = Elasticity {
        materials: mats
            .iter()
            .map(|(t, m)| {
                (
                    *t,
                    Material {
                        young: m.young_pa.unwrap_or(0.0),
                        poisson: m.poisson.unwrap_or(0.0),
                        alpha: m.alpha_per_k.unwrap_or(0.0),
                    },
                )
            })
            .collect(),
        body_force: BTreeMap::new(),
        tractions: tag_map(&s.tractions_pa),
        fixed: tag_map(&s.constraints)
            .into_iter()
            .map(|(t, c)| (t, c.map(|v| v.map(|x| x * 1e-3))))
            .collect(),
    };
    let dt: Option<Vec<f64>> =
        temperature.map(|t| t.iter().map(|v| v - s.reference_temperature_k).collect());
    let r = el.solve(m, dt.as_deref(), solver)?;
    let umag: Vec<f64> =
        r.u.iter()
            .map(|u| (u[0] * u[0] + u[1] * u[1] + u[2] * u[2]).sqrt() * 1e6)
            .collect();
    let vm: Vec<f64> = r.von_mises.iter().map(|v| v * 1e-6).collect();
    let loc = PointLocator::new(m);
    let (fu, fv) = (Sampled::Nodal(&umag), Sampled::Element(&vm));
    let mut slices = vec![slice(m, &loc, &fu, "displacement", "um")];
    slices.push(slice(m, &loc, &fv, "von_mises", "MPa"));
    let mut ls = lines(m, &loc, &fu, "displacement", "um");
    ls.extend(lines(m, &loc, &fv, "von_mises", "MPa"));
    Ok(StructuralArtifact {
        mesh: mesh_info(m),
        thermal_coupling: temperature.is_some(),
        max_displacement_um: umag.iter().copied().fold(0.0, f64::max),
        max_von_mises_mpa: vm.iter().copied().fold(0.0, f64::max),
        region_von_mises_mpa: region_stats(m, &fv),
        slices,
        lines: ls,
        solve: r.solve,
    })
}

/// Electrostatic problem: drift field and the weighting potential of the readout electrode
/// (default: the electrode with the largest |V|). Also returns both fields for the
/// Shockley-Ramo chain.
pub fn run_electrostatics(
    cfg: &PhysicsConfig,
    m: &Mesh,
    solver: &Pcg,
) -> Result<(ElectrostaticsArtifact, Field, Field), String> {
    let es_cfg = cfg
        .electrostatics
        .as_ref()
        .ok_or("physics.electrostatics is not set")?;
    let mats = tag_map(&cfg.materials);
    let electrodes = tag_map(&es_cfg.electrodes);
    let readout = es_cfg.readout.unwrap_or_else(|| {
        electrodes
            .iter()
            .max_by(|a, b| a.1.abs().total_cmp(&b.1.abs()))
            .map_or(0, |(t, _)| *t)
    });
    let eps: BTreeMap<u32, f64> = mats
        .iter()
        .map(|(t, m)| (*t, m.eps_r.unwrap_or(1.0)))
        .collect();
    let es = Electrostatics {
        eps_r: eps.clone(),
        rho: mats
            .iter()
            .filter_map(|(t, m)| m.charge_density_c_m3.map(|r| (*t, r)))
            .collect(),
        potentials: electrodes.clone(),
        surface_charge: BTreeMap::new(),
    };
    let drift = es.solve(m, solver)?;
    let others: Vec<u32> = electrodes
        .keys()
        .copied()
        .filter(|t| *t != readout)
        .collect();
    let w = weighting_potential(m, &eps, readout, &others, solver)?;
    let emag: Vec<f64> = drift
        .e_field
        .iter()
        .map(|e| (e[0] * e[0] + e[1] * e[1] + e[2] * e[2]).sqrt())
        .collect();
    let loc = PointLocator::new(m);
    let (fv, fe, fw) = (
        Sampled::Nodal(&drift.potential),
        Sampled::Element(&emag),
        Sampled::Nodal(&w.potential),
    );
    let slices = vec![
        slice(m, &loc, &fv, "potential", "V"),
        slice(m, &loc, &fe, "field", "V/m"),
        slice(m, &loc, &fw, "weighting_potential", "1"),
    ];
    let mut ls = lines(m, &loc, &fv, "potential", "V");
    ls.extend(lines(m, &loc, &fe, "field", "V/m"));
    ls.extend(lines(m, &loc, &fw, "weighting_potential", "1"));
    let vmin = drift.potential.iter().copied().fold(f64::MAX, f64::min);
    let vmax = drift.potential.iter().copied().fold(f64::MIN, f64::max);
    let art = ElectrostaticsArtifact {
        mesh: mesh_info(m),
        readout,
        potential_range_v: [vmin, vmax],
        max_field_v_per_m: emag.iter().copied().fold(0.0, f64::max),
        region_field_v_per_m: region_stats(m, &fe),
        slices,
        lines: ls,
        solve: drift.solve.clone(),
    };
    Ok((art, drift, w))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cfg(json: &str) -> PhysicsConfig {
        let c: PhysicsConfig = serde_json::from_str(json).unwrap();
        assert!(c.issues().is_empty(), "{:?}", c.issues());
        c
    }

    /// SiPM (region 2, 0.1 W) on a 2 mm board cooled by convection underneath: the sensor
    /// region is warmer than ambient by at least the 1D estimate P / (h A); the heat → structural
    /// coupling expands the board.
    #[test]
    fn heated_board_couples_to_sensor_and_structure() {
        let c = cfg(r#"{
            "mesh": {"kind": "box", "size_mm": [10, 10, 2], "cells": [10, 10, 4]},
            "regions": [{"tag": 2, "min_mm": [3, 3, 1.5], "max_mm": [7, 7, 2]}],
            "materials": {
                "1": {"name": "FR4", "k_w_mk": 0.3, "young_pa": 2.2e10, "poisson": 0.15, "alpha_per_k": 1.4e-5},
                "2": {"name": "Si", "k_w_mk": 150, "young_pa": 1.3e11, "poisson": 0.27, "alpha_per_k": 2.6e-6, "power_w": 0.1}
            },
            "heat": {"boundaries": {"5": {"type": "convection", "h_w_m2k": 1000, "t_ambient_k": 293.15}}, "sensor_region": 2},
            "structural": {"constraints": {"5": [null, null, 0]}, "reference_temperature_k": 293.15}
        }"#);
        // the z-constraint alone leaves in-plane rigid motions: pin x and y on the x-/y- faces
        let mut c = c;
        let s = c.structural.as_mut().unwrap();
        s.constraints.insert("1".into(), [Some(0.0), None, None]);
        s.constraints.insert("3".into(), [None, Some(0.0), None]);
        let (m, bytes) = build_mesh(&c, Path::new(".")).unwrap();
        assert!(bytes.is_empty());
        let info = mesh_info(&m);
        assert!(
            (info.regions[&2].volume_m3 - 4e-3 * 4e-3 * 0.5e-3).abs() < 1e-12,
            "{info:?}"
        );
        let h = run_heat(&c, &m, &Pcg::default()).unwrap();
        let ts = h.sensor_temperature_k.unwrap();
        // energy balance through the bottom: mean bottom rise = P/(hA) = 0.1/(1000·1e-4) = 1 K
        assert!(ts > 293.15 + 1.0 && ts < 293.15 + 30.0, "{ts}");
        assert!((h.total_power_w - 0.1).abs() < 1e-12);
        assert_eq!(h.slices[0].values.len(), h.slices[0].nu * h.slices[0].nv);
        let st = run_structural(&c, &m, Some(&h.temperature_k), &Pcg::default()).unwrap();
        assert!(st.thermal_coupling && st.max_displacement_um > 0.0 && st.max_von_mises_mpa > 0.0);
        let cold = run_structural(&c, &m, None, &Pcg::default()).unwrap();
        assert!(
            cold.max_displacement_um < 1e-9,
            "no load, no heat → no displacement"
        );
    }

    #[test]
    fn planar_detector_field_and_mesh_errors() {
        let c = cfg(r#"{
            "mesh": {"kind": "box", "size_mm": [4, 4, 2], "cells": [4, 4, 8]},
            "materials": {"1": {"name": "CdTe", "eps_r": 10.9}},
            "electrostatics": {"electrodes": {"5": 0, "6": -500}, "semiconductor": "cdte"}
        }"#);
        let (m, _) = build_mesh(&c, Path::new(".")).unwrap();
        let (a, drift, w) = run_electrostatics(&c, &m, &Pcg::default()).unwrap();
        assert_eq!(a.readout, 6);
        assert!(
            (a.max_field_v_per_m - 500.0 / 2e-3).abs() < 1e-3 * 2.5e5,
            "{}",
            a.max_field_v_per_m
        );
        assert_eq!(drift.potential.len(), w.potential.len());
        let z = a
            .lines
            .iter()
            .find(|l| l.axis == "z" && l.quantity == "weighting_potential")
            .unwrap();
        let mid = z.values[50].unwrap();
        assert!((mid - 0.5).abs() < 1e-6, "{mid}");
        let mut bad = c.clone();
        bad.regions.push(df_schema::physics::RegionBox {
            tag: 7,
            min_mm: [0.0; 3],
            max_mm: [1.0; 3],
        });
        assert!(build_mesh(&bad, Path::new("."))
            .unwrap_err()
            .contains("region 7"));
        bad.mesh = MeshConfig::Gmsh {
            path: "../x.msh".into(),
            unit: "mm".into(),
        };
        assert!(build_mesh(&bad, Path::new(".")).is_err());
    }
}
