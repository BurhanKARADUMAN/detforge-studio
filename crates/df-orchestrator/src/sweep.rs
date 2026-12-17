use crate::{Orchestrator, RunHooks, RunOptions, StageRecord, StageStatus};
use df_catalog::Catalog;
use df_schema::ProjectFile;
use serde::{Deserialize, Serialize};
use std::time::Instant;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SweepRequest {
    pub parameter: String,
    pub values: Vec<f64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SweepPoint {
    pub value: f64,
    pub interaction_eff_pct: f64,
    pub mean_charge_pc: f64,
    pub photopeak_mv: Option<f64>,
    pub fwhm_mv: Option<f64>,
    pub resolution_pct: Option<f64>,
    pub r_squared: Option<f64>,
    /// Events clipped at the rail in the SPICE subset (0 without SPICE).
    pub clipped_events: usize,
    /// Pulse peaks within 8 % of the output rail (clipped or compressed), all events.
    #[serde(default)]
    pub clipped_fraction_pct: f64,
    pub cache_hits: usize,
    pub total_stages: usize,
    pub elapsed_ms: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SweepReport {
    pub project_name: String,
    pub parameter: String,
    pub unit: String,
    pub transport_backend: String,
    pub electronics_backend: String,
    pub points: Vec<SweepPoint>,
    pub total_elapsed_ms: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Sweep2dRequest {
    pub param_x: String,
    pub values_x: Vec<f64>,
    pub param_y: String,
    pub values_y: Vec<f64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Sweep2dCell {
    pub ix: usize,
    pub iy: usize,
    pub x: f64,
    pub y: f64,
    pub interaction_eff_pct: f64,
    pub mean_charge_pc: f64,
    pub photopeak_mv: Option<f64>,
    pub fwhm_mv: Option<f64>,
    pub resolution_pct: Option<f64>,
    pub snr: f64,
    pub clipped_events: usize,
    pub cache_hits: usize,
    pub total_stages: usize,
    pub elapsed_ms: f64,
    pub is_pareto_optimal: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Sweep2dReport {
    pub project_name: String,
    pub param_x: String,
    pub unit_x: String,
    pub param_y: String,
    pub unit_y: String,
    pub values_x: Vec<f64>,
    pub values_y: Vec<f64>,
    pub transport_backend: String,
    pub electronics_backend: String,
    pub cells: Vec<Sweep2dCell>,
    pub pareto_indices: Vec<usize>,
    pub pareto_x_metric: String,
    pub total_elapsed_ms: f64,
}

fn resolve_sweep_unit(
    project: &ProjectFile,
    catalog: &Catalog,
    param: &str,
) -> Result<(String, Option<f64>), String> {
    if param == "V_ov" {
        if !project.parameters.contains_key("V_bias") {
            return Err("Virtual parameter 'V_ov' requires project parameter 'V_bias'".to_string());
        }
        let sen = catalog.get(&project.sensor.component_id)?;
        if sen.manifest.category == df_schema::ComponentCategory::Pmt {
            return Err(
                "Virtual parameter 'V_ov' applies to SiPM sensors only; sweep 'V_bias' (e.g. 780..1000 V HV) for PMT sensors"
                    .to_string(),
            );
        }
        let v_br = sen
            .manifest
            .parameters
            .get("breakdown_v")
            .copied()
            .filter(|&v| v > 0.0)
            .unwrap_or(38.0);
        return Ok(("V".to_string(), Some(v_br)));
    }
    let def = project
        .parameters
        .get(param)
        .ok_or_else(|| format!("Unknown sweep parameter '{param}'"))?;
    Ok((def.unit.clone(), None))
}

fn set_sweep_param(project: &mut ProjectFile, param: &str, val: f64, v_br_opt: Option<f64>) {
    if param == "V_ov" {
        if let Some(p) = project.parameters.get_mut("V_bias") {
            let v_bias = v_br_opt.unwrap_or(38.0) + val;
            p.expr = format!("{v_bias:.6}");
        }
    } else if let Some(p) = project.parameters.get_mut(param) {
        p.expr = format!("{val}");
    }
}

/// Computes non-dominated Pareto front indices maximizing `x_score` (efficiency or SNR)
/// and minimizing `resolution_pct` (FWHM %), excluding clipped solutions if any unclipped exist.
fn compute_pareto_front(cells: &mut [Sweep2dCell]) -> (Vec<usize>, String) {
    let eff_min = cells
        .iter()
        .map(|c| c.interaction_eff_pct)
        .fold(f64::INFINITY, f64::min);
    let eff_max = cells
        .iter()
        .map(|c| c.interaction_eff_pct)
        .fold(f64::NEG_INFINITY, f64::max);
    let use_eff = (eff_max - eff_min) > 0.25;
    let x_metric = if use_eff {
        "interaction_eff_pct".to_string()
    } else {
        "snr".to_string()
    };

    let any_unclipped = cells
        .iter()
        .any(|c| c.clipped_events == 0 && c.resolution_pct.is_some());
    let valid_indices: Vec<usize> = cells
        .iter()
        .enumerate()
        .filter(|(_, c)| c.resolution_pct.is_some() && (!any_unclipped || c.clipped_events == 0))
        .map(|(i, _)| i)
        .collect();

    let mut pareto = Vec::new();
    for &i in &valid_indices {
        let xi = if use_eff {
            cells[i].interaction_eff_pct
        } else {
            cells[i].snr
        };
        let yi = cells[i].resolution_pct.unwrap_or(f64::INFINITY);
        let dominated = valid_indices.iter().any(|&j| {
            if j == i {
                return false;
            }
            let xj = if use_eff {
                cells[j].interaction_eff_pct
            } else {
                cells[j].snr
            };
            let yj = cells[j].resolution_pct.unwrap_or(f64::INFINITY);
            (xj >= xi && yj <= yi) && (xj > xi + 1e-9 || yj < yi - 1e-9)
        });
        if !dominated {
            cells[i].is_pareto_optimal = true;
            pareto.push(i);
        }
    }
    pareto.sort_by(|&a, &b| {
        let xa = if use_eff {
            cells[a].interaction_eff_pct
        } else {
            cells[a].snr
        };
        let xb = if use_eff {
            cells[b].interaction_eff_pct
        } else {
            cells[b].snr
        };
        xa.total_cmp(&xb)
    });
    (pareto, x_metric)
}

/// Error text of a sweep stopped by its hooks.
pub const SWEEP_CANCELLED: &str = "sweep cancelled";

/// Per-point hooks: single-point stage records are not forwarded; they only poll the outer
/// hooks for cancellation (progress stays at the last finished point).
struct PointHooks<'a> {
    outer: &'a mut dyn RunHooks,
    done: u64,
    total: u64,
}

impl RunHooks for PointHooks<'_> {
    fn stage_done(&mut self, _rec: &StageRecord) -> bool {
        self.outer.progress("sweep", self.done, self.total)
    }

    fn progress(&mut self, _stage: &str, _done: u64, _total: u64) -> bool {
        self.outer.progress("sweep", self.done, self.total)
    }
}

impl Orchestrator {
    /// Runs a COMSOL-style parametric sweep over a global project parameter,
    /// reusing upstream SHA-256 stage caches automatically across sweep points.
    pub fn run_sweep(
        &self,
        project: &ProjectFile,
        catalog: &Catalog,
        sweep: &SweepRequest,
        opts: &RunOptions,
    ) -> Result<SweepReport, String> {
        self.run_sweep_with_hooks(project, catalog, sweep, opts, &mut ())
    }

    /// Like [`Self::run_sweep`], reporting `("sweep", points_done, points_total)` progress.
    /// A hook returning `false` cancels the sweep (checked between points and inside them);
    /// the error is then [`SWEEP_CANCELLED`].
    pub fn run_sweep_with_hooks(
        &self,
        project: &ProjectFile,
        catalog: &Catalog,
        sweep: &SweepRequest,
        opts: &RunOptions,
        hooks: &mut dyn RunHooks,
    ) -> Result<SweepReport, String> {
        let param_def = project
            .parameters
            .get(&sweep.parameter)
            .ok_or_else(|| format!("Unknown sweep parameter '{}'", sweep.parameter))?;
        if sweep.values.is_empty() {
            return Err("Parametric sweep requires at least one value".to_string());
        }
        if sweep.values.len() > 32 {
            return Err("Parametric sweep is limited to 32 points per request".to_string());
        }

        let t_all = Instant::now();
        let mut points = Vec::with_capacity(sweep.values.len());
        let mut tr_backend = String::new();
        let mut el_backend = String::new();

        let total = sweep.values.len() as u64;
        for (i, &val) in sweep.values.iter().enumerate() {
            if !val.is_finite() {
                return Err(format!("Non-finite sweep value for '{}'", sweep.parameter));
            }
            if !hooks.progress("sweep", i as u64, total) {
                return Err(SWEEP_CANCELLED.to_string());
            }
            let t0 = Instant::now();
            let mut mutated = project.clone();
            if let Some(p) = mutated.parameters.get_mut(&sweep.parameter) {
                p.expr = format!("{val}");
            }
            let rep = self.run_with_hooks(
                &mutated,
                catalog,
                opts,
                &mut PointHooks {
                    outer: &mut *hooks,
                    done: i as u64,
                    total,
                },
            )?;
            tr_backend = rep.transport_backend.clone();
            el_backend = rep.electronics_backend.clone();

            let cache_hits = rep
                .stages
                .iter()
                .filter(|s| s.status == StageStatus::CacheHit)
                .count();
            let fit = rep.analysis.mca.fit.as_ref();
            let clipped = rep
                .spice_summary
                .as_ref()
                .map_or(0, |sp| sp.rail_clipped_events);

            points.push(SweepPoint {
                value: val,
                interaction_eff_pct: rep.analysis.detected_fraction_pct,
                mean_charge_pc: rep.analysis.mean_charge_pc,
                photopeak_mv: fit.map(|f| f.mean_mv),
                fwhm_mv: fit.map(|f| f.fwhm_mv),
                resolution_pct: fit.map(|f| f.resolution_pct),
                r_squared: fit.map(|f| f.r_squared),
                clipped_events: clipped,
                clipped_fraction_pct: rep.analysis.clipped_fraction_pct,
                cache_hits,
                total_stages: rep.stages.len(),
                elapsed_ms: t0.elapsed().as_secs_f64() * 1000.0,
            });
            if !hooks.progress("sweep", i as u64 + 1, total) {
                return Err(SWEEP_CANCELLED.to_string());
            }
        }

        Ok(SweepReport {
            project_name: project.name.clone(),
            parameter: sweep.parameter.clone(),
            unit: param_def.unit.clone(),
            transport_backend: tr_backend,
            electronics_backend: el_backend,
            points,
            total_elapsed_ms: t_all.elapsed().as_secs_f64() * 1000.0,
        })
    }

    /// Runs a 2D parametric grid sweep (e.g. V_ov x T_op or L_scint x R_f) with automatic
    /// SHA-256 stage cache reuse and exact Pareto trade-off frontier extraction.
    pub fn run_sweep_2d(
        &self,
        project: &ProjectFile,
        catalog: &Catalog,
        sweep: &Sweep2dRequest,
        opts: &RunOptions,
    ) -> Result<Sweep2dReport, String> {
        if sweep.param_x == sweep.param_y {
            return Err("2D sweep requires two distinct parameters".to_string());
        }
        let (unit_x, vbr_x) = resolve_sweep_unit(project, catalog, &sweep.param_x)?;
        let (unit_y, vbr_y) = resolve_sweep_unit(project, catalog, &sweep.param_y)?;
        if sweep.values_x.len() < 2 || sweep.values_y.len() < 2 {
            return Err("2D sweep requires at least 2 values on each axis".to_string());
        }
        let total_cells = sweep.values_x.len() * sweep.values_y.len();
        if total_cells > 64 {
            return Err("2D parametric sweep is limited to 64 grid cells per request".to_string());
        }

        let t_all = Instant::now();
        let mut cells = Vec::with_capacity(total_cells);
        let mut tr_backend = String::new();
        let mut el_backend = String::new();

        for (iy, &vy) in sweep.values_y.iter().enumerate() {
            if !vy.is_finite() {
                return Err(format!("Non-finite sweep value for '{}'", sweep.param_y));
            }
            for (ix, &vx) in sweep.values_x.iter().enumerate() {
                if !vx.is_finite() {
                    return Err(format!("Non-finite sweep value for '{}'", sweep.param_x));
                }
                let t0 = Instant::now();
                let mut mutated = project.clone();
                set_sweep_param(&mut mutated, &sweep.param_x, vx, vbr_x);
                set_sweep_param(&mut mutated, &sweep.param_y, vy, vbr_y);

                let rep = self.run(&mutated, catalog, opts)?;
                tr_backend = rep.transport_backend.clone();
                el_backend = rep.electronics_backend.clone();

                let cache_hits = rep
                    .stages
                    .iter()
                    .filter(|s| s.status == StageStatus::CacheHit)
                    .count();
                let fit = rep.analysis.mca.fit.as_ref();
                let clipped = rep
                    .spice_summary
                    .as_ref()
                    .map_or(0, |sp| sp.rail_clipped_events);
                let pk = fit.map(|f| f.mean_mv).unwrap_or(rep.analysis.mean_peak_mv);
                let snr = pk / rep.analysis.baseline_noise_rms_mv.max(1e-6);

                cells.push(Sweep2dCell {
                    ix,
                    iy,
                    x: vx,
                    y: vy,
                    interaction_eff_pct: rep.analysis.detected_fraction_pct,
                    mean_charge_pc: rep.analysis.mean_charge_pc,
                    photopeak_mv: fit.map(|f| f.mean_mv),
                    fwhm_mv: fit.map(|f| f.fwhm_mv),
                    resolution_pct: fit.map(|f| f.resolution_pct),
                    snr,
                    clipped_events: clipped,
                    cache_hits,
                    total_stages: rep.stages.len(),
                    elapsed_ms: t0.elapsed().as_secs_f64() * 1000.0,
                    is_pareto_optimal: false,
                });
            }
        }

        let (pareto_indices, pareto_x_metric) = compute_pareto_front(&mut cells);

        Ok(Sweep2dReport {
            project_name: project.name.clone(),
            param_x: sweep.param_x.clone(),
            unit_x,
            param_y: sweep.param_y.clone(),
            unit_y,
            values_x: sweep.values_x.clone(),
            values_y: sweep.values_y.clone(),
            transport_backend: tr_backend,
            electronics_backend: el_backend,
            cells,
            pareto_indices,
            pareto_x_metric,
            total_elapsed_ms: t_all.elapsed().as_secs_f64() * 1000.0,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::HardwareSummary;
    use df_schema::FidelityLevel;
    use std::fs;
    use std::path::PathBuf;

    #[test]
    fn rf_sweep_hits_upstream_cache_and_scales_linearly() {
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("..");
        let catalog = Catalog::load_from_dir(&root.join("library")).unwrap();
        let proj_text =
            fs::read_to_string(root.join("examples/lyso_sipm_tia.dfproj.json")).unwrap();
        let proj: ProjectFile = serde_json::from_str(&proj_text).unwrap();

        let cache_dir = std::env::temp_dir().join("df_studio_sweep_test_m6");
        let _ = fs::remove_dir_all(&cache_dir);
        let orch = Orchestrator::new(cache_dir.clone(), HardwareSummary::default());
        let opts = RunOptions {
            lod_override: Some(FidelityLevel::Lod0),
            spice_preference: Some("behavioral".to_string()),
        };

        let req = SweepRequest {
            parameter: "R_f".to_string(),
            values: vec![100.0, 200.0, 400.0],
        };
        let rep = orch.run_sweep(&proj, &catalog, &req, &opts).unwrap();
        assert_eq!(rep.points.len(), 3);
        assert_eq!(rep.points[0].cache_hits, 0);
        // Points 2 and 3 must reuse 1_geometry, 2_transport, 3_sensor from cache!
        assert_eq!(rep.points[1].cache_hits, 3);
        assert_eq!(rep.points[2].cache_hits, 3);

        let p0 = rep.points[0].photopeak_mv.unwrap();
        let p1 = rep.points[1].photopeak_mv.unwrap();
        let ratio = p1 / p0;
        assert!(
            (ratio - 2.0).abs() < 0.08,
            "Expected 2x photopeak scaling on R_f sweep, got {ratio:.3}"
        );

        let _ = fs::remove_dir_all(&cache_dir);
    }

    #[test]
    fn sweep_2d_computes_vov_temp_and_lscint_pareto_front() {
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("..");
        let catalog = Catalog::load_from_dir(&root.join("library")).unwrap();
        let proj_text =
            fs::read_to_string(root.join("examples/lyso_sipm_tia.dfproj.json")).unwrap();
        let mut proj: ProjectFile = serde_json::from_str(&proj_text).unwrap();
        proj.source.events = 800;

        let cache_dir = std::env::temp_dir().join("df_studio_sweep_2d_test");
        let _ = fs::remove_dir_all(&cache_dir);
        let orch = Orchestrator::new(cache_dir.clone(), HardwareSummary::default());
        let opts = RunOptions {
            lod_override: Some(FidelityLevel::Lod0),
            spice_preference: Some("behavioral".to_string()),
        };

        let rep_vov = orch
            .run_sweep_2d(
                &proj,
                &catalog,
                &Sweep2dRequest {
                    param_x: "V_ov".to_string(),
                    values_x: vec![2.0, 3.5],
                    param_y: "T_op".to_string(),
                    values_y: vec![253.15, 293.15],
                },
                &opts,
            )
            .unwrap();
        assert_eq!(rep_vov.cells.len(), 4);
        assert!(!rep_vov.pareto_indices.is_empty());
        assert_eq!(rep_vov.pareto_x_metric, "snr");
        // Higher overvoltage produces higher photopeak
        assert!(rep_vov.cells[1].photopeak_mv.unwrap() > rep_vov.cells[0].photopeak_mv.unwrap());

        let rep_l = orch
            .run_sweep_2d(
                &proj,
                &catalog,
                &Sweep2dRequest {
                    param_x: "L_scint".to_string(),
                    values_x: vec![5.0, 20.0],
                    param_y: "R_f".to_string(),
                    values_y: vec![50.0, 100.0],
                },
                &opts,
            )
            .unwrap();
        assert_eq!(rep_l.cells.len(), 4);
        assert_eq!(rep_l.pareto_x_metric, "interaction_eff_pct");
        assert!(rep_l.cells[1].interaction_eff_pct > rep_l.cells[0].interaction_eff_pct);

        let _ = fs::remove_dir_all(&cache_dir);
    }
}
