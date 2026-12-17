//! LOD-1.5 optics API for the workbench UI.
//!
//! - `POST /api/optics`: one optical simulation (crystal + wrap finish + grease + SiPM),
//!   answered synchronously with LCE, status counts, the arrival-time histogram and the
//!   ray-trace preview tracks.
//! - `POST /api/optics/compare`: the same run for all five wrap finishes
//!   (Polished / Ground / Teflon / ESR / LUT-Davis) -> surface comparison table rows.
//!
//! The simulation itself lives in `df-optics` (`df_optics::sim::simulate`); this module only
//! validates and maps the request. Limits are enforced here (photon count, indices, PDE) so
//! the browser cannot ask for an unbounded run.

use df_optics::medium::{common_media, Medium, MediumType};
use df_optics::sim::{simulate, SimRequest};
use df_optics::surface::SurfaceFinish;
use serde::Deserialize;
use serde_json::{json, Value};

/// Accepted `crystal` presets.
pub const CRYSTALS: [&str; 5] = ["lyso", "bgo", "nai", "ej200", "custom"];
/// Accepted `finish` values, in UI display order.
pub const FINISHES: [&str; 5] = ["polished", "ground", "teflon", "esr", "lut_davis"];
/// Hard ceiling on one simulation, so a typo cannot freeze the server.
pub const MAX_PHOTONS: u64 = 1_000_000;

/// Request body of `POST /api/optics` and `POST /api/optics/compare`.
///
/// Missing fields fall back to [`OpticsRequest::default`] (`#[serde(default)]`).
#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct OpticsRequest {
    /// Crystal preset: lyso | bgo | nai | ej200 | custom
    pub crystal: String,
    /// Wrap finish on the five non-detector faces (see [`FINISHES`])
    pub finish: String,
    /// Optical grease on the detector face (index matching instead of an air gap)
    pub grease: bool,
    /// SiPM/PMT detector sits on the +Z face
    pub detector: bool,
    /// Photon detection efficiency of the detector face (0..=1)
    pub pde: f64,
    /// Number of photons to launch (1..=MAX_PHOTONS)
    pub photons: u64,
    /// Deterministic seed
    pub seed: u64,
    /// Crystal half sizes in mm (x, y, z), all > 0
    pub half_sizes: [f64; 3],
    /// Arrival-time histogram bins (1..=1000)
    pub time_bins: usize,
    /// Arrival histogram range in ns; <= 0 selects an auto range from the data
    pub t_max_ns: f64,
    /// Custom crystal index of refraction (used when `crystal == "custom"`)
    pub n: f64,
    /// Custom crystal absorption length in um
    pub absorption_um: f64,
    /// Custom crystal scintillation yield (photons per MeV)
    pub yield_per_me_v: f64,
    /// Custom crystal decay time in ns
    pub decay_ns: f64,
    /// ESR wrap reflectivity (0..=1)
    pub esr_reflectivity: f64,
    /// Ground wrap micro-facet sigma in rad (>= 0)
    pub ground_sigma_rad: f64,
}

impl Default for OpticsRequest {
    fn default() -> Self {
        Self {
            crystal: "lyso".to_string(),
            finish: "teflon".to_string(),
            grease: false,
            detector: true,
            pde: 0.3,
            photons: 2000,
            seed: 42,
            half_sizes: [3.0, 3.0, 20.0],
            time_bins: 40,
            t_max_ns: 0.0,
            n: 1.58,
            absorption_um: 500.0,
            yield_per_me_v: 20000.0,
            decay_ns: 40.0,
            esr_reflectivity: 0.98,
            ground_sigma_rad: 0.1,
        }
    }
}

fn finite_in(v: f64, lo: f64, hi: f64, name: &str) -> Result<(), String> {
    if v.is_finite() && (lo..=hi).contains(&v) {
        Ok(())
    } else {
        Err(format!(
            "{name} must be a finite number in [{lo}, {hi}], got {v}"
        ))
    }
}

/// Validate every field; the error message names the offending field.
pub fn validate(req: &OpticsRequest) -> Result<(), String> {
    if !CRYSTALS.contains(&req.crystal.as_str()) {
        return Err(format!(
            "crystal '{}` is not one of {CRYSTALS:?}",
            req.crystal
        ));
    }
    if !FINISHES.contains(&req.finish.as_str()) {
        return Err(format!(
            "finish '{}` is not one of {FINISHES:?}",
            req.finish
        ));
    }
    if req.crystal == "custom" {
        finite_in(req.n, 1.0, 10.0, "n")?;
        finite_in(req.absorption_um, f64::EPSILON, 1.0e9, "absorption_um")?;
        finite_in(req.yield_per_me_v, 0.0, 1.0e9, "yield_per_me_v")?;
        finite_in(req.decay_ns, f64::EPSILON, 1.0e9, "decay_ns")?;
    }
    finite_in(req.pde, 0.0, 1.0, "pde")?;
    if req.photons == 0 || req.photons > MAX_PHOTONS {
        return Err(format!(
            "photons must be in 1..={MAX_PHOTONS}, got {}",
            req.photons
        ));
    }
    for (i, h) in req.half_sizes.iter().enumerate() {
        if !h.is_finite() || *h <= 0.0 {
            return Err(format!("half_sizes[{i}] must be > 0, got {h}"));
        }
    }
    if req.time_bins == 0 || req.time_bins > 1000 {
        return Err(format!(
            "time_bins must be in 1..=1000, got {}",
            req.time_bins
        ));
    }
    finite_in(req.t_max_ns, 0.0, 1.0e9, "t_max_ns")?;
    finite_in(req.esr_reflectivity, 0.0, 1.0, "esr_reflectivity")?;
    finite_in(
        req.ground_sigma_rad,
        0.0,
        std::f64::consts::FRAC_PI_2,
        "ground_sigma_rad",
    )?;
    Ok(())
}

/// Crystal medium for a request: catalog presets from `df-optics`, or the custom block.
pub fn medium_for(req: &OpticsRequest) -> Medium {
    match req.crystal.as_str() {
        "lyso" => common_media::lyso(),
        "bgo" => common_media::bgo(),
        "nai" => common_media::nai_tl(),
        "ej200" => common_media::ej_200(),
        // "custom": validate() has already checked the ranges
        _ => Medium::new("CUSTOM", MediumType::Scintillator, req.n)
            .with_absorption_length(req.absorption_um)
            .with_scintillation_yield(req.yield_per_me_v)
            .with_decay_time(req.decay_ns),
    }
}

/// Wrap finish for a request; `teflon` is the ideal Lambertian wrap of the engine.
pub fn finish_for(req: &OpticsRequest, finish: &str) -> SurfaceFinish {
    match finish {
        "polished" => SurfaceFinish::Polished,
        "ground" => SurfaceFinish::Ground {
            sigma_alpha_rad: req.ground_sigma_rad,
        },
        "teflon" => SurfaceFinish::Lambertian,
        "esr" => SurfaceFinish::ESR {
            reflectivity: req.esr_reflectivity,
        },
        // "lut_davis": the Davis LUT has not shipped yet; the engine falls back
        // to a diffuse approximation (sigma = 0.1 rad), see df-optics::sim docs.
        _ => SurfaceFinish::LutDavis {
            lut_path: String::new(),
        },
    }
}

/// Build the engine request for one finish; UI preview limits stay fixed here.
pub fn sim_request(req: &OpticsRequest, finish: SurfaceFinish) -> SimRequest {
    SimRequest {
        crystal: medium_for(req),
        finish,
        grease: req.grease,
        detector_enabled: req.detector,
        pde: req.pde,
        photons: req.photons,
        seed: req.seed,
        half_sizes: req.half_sizes,
        time_bins: req.time_bins,
        t_max_ns: req.t_max_ns,
        max_tracks: 200,
        max_track_points: 64,
        max_steps: 10_000,
    }
}

/// One surface-comparison row: the finish name plus the aggregated outcome.
fn compare_row(finish: &str, res: &df_optics::sim::SimResult) -> Value {
    json!({
        "finish": finish,
        "emitted": res.emitted,
        "detected": res.detected,
        "absorbed": res.absorbed,
        "escaped": res.escaped,
        "lost": res.lost,
        "lce": res.lce,
        "mean_arrival_ns": res.mean_arrival_ns,
    })
}

/// `POST /api/optics`: validate, simulate, serialize. `Err((status, message))` maps to the
/// server error contract (`df_core::error_body`).
pub fn handle_single(body: &str) -> Result<Value, (u16, String)> {
    let req: OpticsRequest =
        serde_json::from_str(body).map_err(|e| (400u16, format!("bad request body: {e}")))?;
    validate(&req).map_err(|e| (422u16, e))?;
    let res = simulate(&sim_request(&req, finish_for(&req, &req.finish)));
    serde_json::to_value(&res).map_err(|e| (500u16, e.to_string()))
}

/// `POST /api/optics/compare`: the same crystal/grease/detector run for all five finishes.
pub fn handle_compare(body: &str) -> Result<Value, (u16, String)> {
    let req: OpticsRequest =
        serde_json::from_str(body).map_err(|e| (400u16, format!("bad request body: {e}")))?;
    validate(&req).map_err(|e| (422u16, e))?;
    let rows: Vec<Value> = FINISHES
        .iter()
        .map(|f| compare_row(f, &simulate(&sim_request(&req, finish_for(&req, f)))))
        .collect();
    Ok(json!({ "rows": rows }))
}
