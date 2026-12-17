use pyo3::exceptions::PyValueError;
use pyo3::prelude::*;
use pyo3::types::{PyDict, PyList};
use std::path::Path;

/// Convert a serde_json::Value recursively into native Python objects.
fn json_to_py(py: Python<'_>, val: &serde_json::Value) -> PyResult<PyObject> {
    match val {
        serde_json::Value::Null => Ok(py.None()),
        serde_json::Value::Bool(b) => Ok(b.into_pyobject(py)?.to_owned().into_any().unbind()),
        serde_json::Value::Number(n) => {
            if let Some(i) = n.as_i64() {
                Ok(i.into_pyobject(py)?.into_any().unbind())
            } else if let Some(u) = n.as_u64() {
                Ok(u.into_pyobject(py)?.into_any().unbind())
            } else {
                Ok(n.as_f64()
                    .unwrap_or(0.0)
                    .into_pyobject(py)?
                    .into_any()
                    .unbind())
            }
        }
        serde_json::Value::String(s) => Ok(s.into_pyobject(py)?.into_any().unbind()),
        serde_json::Value::Array(arr) => {
            let list = PyList::empty(py);
            for item in arr {
                list.append(json_to_py(py, item)?)?;
            }
            Ok(list.into_any().unbind())
        }
        serde_json::Value::Object(map) => {
            let dict = PyDict::new(py);
            for (k, v) in map {
                dict.set_item(k, json_to_py(py, v)?)?;
            }
            Ok(dict.into_any().unbind())
        }
    }
}

/// Return the DetForge Studio core version string.
#[pyfunction]
fn version() -> String {
    df_core::version::VERSION.to_string()
}

/// Run parallel LOD-1.5 3D optical photon ray-tracing in a scintillator crystal.
#[pyfunction]
#[pyo3(signature = (
    crystal = "lyso",
    finish = "esr",
    photons = 100_000,
    half_sizes = (3.0, 3.0, 20.0),
    grease = false,
    pde = 0.35,
    reflectivity = 0.98,
    sigma_alpha_rad = 0.1,
    time_bins = 40,
    max_tracks = 100,
    seed = 2026
))]
#[allow(clippy::too_many_arguments)]
fn simulate_optics(
    py: Python<'_>,
    crystal: &str,
    finish: &str,
    photons: u64,
    half_sizes: (f64, f64, f64),
    grease: bool,
    pde: f64,
    reflectivity: f64,
    sigma_alpha_rad: f64,
    time_bins: usize,
    max_tracks: usize,
    seed: u64,
) -> PyResult<PyObject> {
    let med = match crystal.to_ascii_lowercase().as_str() {
        "lyso" | "lyso:ce" => df_optics::medium::common_media::lyso(),
        "bgo" => df_optics::medium::common_media::bgo(),
        "nai" | "nai(tl)" | "nai_tl" => df_optics::medium::common_media::nai_tl(),
        "ej200" | "ej-200" | "ej_200" => df_optics::medium::common_media::ej_200(),
        other => {
            return Err(PyValueError::new_err(format!(
                "unknown crystal '{other}' (expected lyso | bgo | nai | ej200)"
            )))
        }
    };
    let surf = match finish.to_ascii_lowercase().as_str() {
        "polished" => df_optics::surface::SurfaceFinish::Polished,
        "ground" => df_optics::surface::SurfaceFinish::Ground { sigma_alpha_rad },
        "lambertian" | "teflon" => df_optics::surface::SurfaceFinish::Lambertian,
        "esr" => df_optics::surface::SurfaceFinish::ESR {
            reflectivity: reflectivity.clamp(0.0, 1.0),
        },
        "lut_davis" | "davis" => df_optics::surface::SurfaceFinish::LutDavis {
            lut_path: "builtin_davis_esr".to_string(),
        },
        other => {
            return Err(PyValueError::new_err(format!(
                "unknown finish '{other}' (expected polished | ground | lambertian | esr | lut_davis)"
            )))
        }
    };

    let mut req = df_optics::sim::SimRequest::new(med, surf, photons, seed);
    req.half_sizes = [half_sizes.0, half_sizes.1, half_sizes.2];
    req.grease = grease;
    req.pde = pde;
    req.time_bins = time_bins;
    req.max_tracks = max_tracks;

    let res = py.allow_threads(move || df_optics::sim::simulate(&req));
    let val = serde_json::to_value(&res).map_err(|e| PyValueError::new_err(e.to_string()))?;
    json_to_py(py, &val)
}

/// Run 2D parallel-beam Filtered Back-Projection (FBP) on a Shepp-Logan phantom.
#[pyfunction]
#[pyo3(signature = (n = 64, n_angles = 90, filter = "shepp_logan"))]
fn reconstruct_fbp2d(
    py: Python<'_>,
    n: usize,
    n_angles: usize,
    filter: &str,
) -> PyResult<PyObject> {
    let fkind = match filter.to_ascii_lowercase().as_str() {
        "ramlak" | "ram_lak" => df_imaging::FilterKind::RamLak,
        "shepp_logan" => df_imaging::FilterKind::SheppLogan,
        "hann" => df_imaging::FilterKind::Hann,
        other => {
            return Err(PyValueError::new_err(format!(
                "unknown filter '{other}' (expected ramlak | shepp_logan | hann)"
            )))
        }
    };
    let out = py
        .allow_threads(move || -> Result<serde_json::Value, String> {
            let geom = df_imaging::ParallelBeamGeometry::uniform(n_angles, n)
                .ok_or_else(|| "invalid geometry".to_string())?;
            let truth = df_imaging::shepp_logan_2d(n);
            let sino = df_imaging::forward_project_2d(&truth, &geom, n)?;
            let image = df_imaging::fbp2d(&sino, &geom, fkind)?;
            let psnr_db = df_imaging::psnr(&image, &truth)?;
            let ssim = df_imaging::ssim(&image, &truth)?;
            Ok(serde_json::json!({
                "dims": [n, n],
                "image": image,
                "truth": truth,
                "sinogram": sino,
                "psnr_db": psnr_db,
                "ssim": ssim,
            }))
        })
        .map_err(PyValueError::new_err)?;
    json_to_py(py, &out)
}

/// Run sparse-CSR 2D OSEM or MLEM iterative tomographic reconstruction.
#[pyfunction]
#[pyo3(signature = (n = 64, n_angles = 90, iterations = 20, n_subsets = 8, method = "osem"))]
fn reconstruct_osem2d(
    py: Python<'_>,
    n: usize,
    n_angles: usize,
    iterations: usize,
    n_subsets: usize,
    method: &str,
) -> PyResult<PyObject> {
    let mkind = match method.to_ascii_lowercase().as_str() {
        "osem" => df_imaging::IterativeMethod::Osem,
        "mlem" => df_imaging::IterativeMethod::Mlem,
        other => {
            return Err(PyValueError::new_err(format!(
                "unknown method '{other}' (expected osem | mlem)"
            )))
        }
    };
    let out = py
        .allow_threads(move || -> Result<serde_json::Value, String> {
            let geom = df_imaging::ParallelBeamGeometry::uniform(n_angles, n)
                .ok_or_else(|| "invalid geometry".to_string())?;
            let truth = df_imaging::shepp_logan_2d(n);
            let sino = df_imaging::forward_project_2d(&truth, &geom, n)?;
            let rep = df_imaging::iterative_reconstruct(&df_imaging::IterativeRequest {
                n,
                geom,
                data: sino,
                method: mkind,
                iterations,
                n_subsets,
                initial: Vec::new(),
            })?;
            let psnr_db = df_imaging::psnr(&rep.image, &truth)?;
            let ssim = df_imaging::ssim(&rep.image, &truth)?;
            Ok(serde_json::json!({
                "dims": [n, n],
                "image": rep.image,
                "truth": truth,
                "iterations": rep.iterations,
                "total_activity": rep.total_activity,
                "psnr_db": psnr_db,
                "ssim": ssim,
            }))
        })
        .map_err(PyValueError::new_err)?;
    json_to_py(py, &out)
}

/// Run 3D PoCA + Poisson-EM cosmic muon scattering tomography.
#[pyfunction]
#[pyo3(signature = (n = 24, tracks = 2000, voxel_mm = 5.0, momentum_mev_c = 3000.0, iterations = 10, seed = 42))]
fn reconstruct_muon3d(
    py: Python<'_>,
    n: usize,
    tracks: usize,
    voxel_mm: f64,
    momentum_mev_c: f64,
    iterations: usize,
    seed: u64,
) -> PyResult<PyObject> {
    let out = py
        .allow_threads(move || -> Result<serde_json::Value, String> {
            if n < 4 || n > 64 {
                return Err(format!("n must be in 4..=64, got {n}"));
            }
            let half = voxel_mm * n as f64 / 2.0;
            let origin = [-half, -half, -half];
            let lo = (n / 4).max(1);
            let hi = ((n * 3) / 4).max(lo + 1);
            let thickness_mm = (hi - lo) as f64 * voxel_mm;
            let theta0 = df_imaging::highland_theta0_rad(thickness_mm, 18.21, momentum_mev_c, 1.0);
            let mut rng = df_imaging::Rng::new(seed);
            let mut trs = Vec::with_capacity(tracks);
            let n_block = tracks / 2;
            for k in 0..tracks {
                let x = (rng.next_f64() - 0.5) * 2.0 * half;
                let y = (rng.next_f64() - 0.5) * 2.0 * half;
                let ang = if k < n_block {
                    rng.next_normal(0.0, theta0)
                } else {
                    rng.next_normal(0.0, 0.01)
                };
                trs.push(df_imaging::MuonTrack {
                    p_in: [x, y, -half],
                    u_in: [0.0, 0.0, 1.0],
                    p_out: [x + ang * half, y, half],
                    u_out: [ang.sin(), 0.0, ang.cos()],
                });
            }
            let rep = df_imaging::muon_scattering_tomography(&df_imaging::MuonTomographyRequest {
                dims: [n, n, n],
                voxel_mm,
                origin_mm: origin,
                tracks: trs,
                iterations,
                blur_sigma_vox: 0.0,
                initial: Vec::new(),
            })?;
            Ok(serde_json::json!({
                "dims": [n, n, n],
                "density": rep.density,
                "counts": rep.counts,
                "exposure": rep.exposure,
                "vertices_count": rep.vertices.len(),
                "iterations": rep.iterations,
            }))
        })
        .map_err(PyValueError::new_err)?;
    json_to_py(py, &out)
}

/// Analyze a gamma spectrum (user-supplied counts or synthetic library isotopes).
#[pyfunction]
#[pyo3(signature = (
    counts = None,
    isotopes = None,
    n_channels = 2048,
    kev_per_channel = 0.75,
    total_peak_counts = 200_000.0,
    background_counts = 20_000.0,
    compton_counts = 20_000.0,
    seed = 42
))]
#[allow(clippy::too_many_arguments)]
fn spectro_analyze(
    py: Python<'_>,
    counts: Option<Vec<f64>>,
    isotopes: Option<Vec<String>>,
    n_channels: usize,
    kev_per_channel: f64,
    total_peak_counts: f64,
    background_counts: f64,
    compton_counts: f64,
    seed: u64,
) -> PyResult<PyObject> {
    let out = py
        .allow_threads(move || -> Result<serde_json::Value, String> {
            let spec = if let Some(c) = counts {
                if c.len() < 16 {
                    return Err("counts must have at least 16 channels".into());
                }
                c
            } else {
                let names = isotopes.unwrap_or_else(|| vec!["Cs-137".into(), "Co-60".into()]);
                let mut lines = Vec::new();
                for name in &names {
                    let iso = df_spectro::find_isotope(name)
                        .ok_or_else(|| format!("unknown isotope '{name}'"))?;
                    for &line in iso.lines {
                        lines.push(line);
                    }
                }
                let compton_source = lines.first().map(|l| l.energy);
                let cfg = df_spectro::SynthConfig {
                    n_channels,
                    kev_per_channel,
                    e_offset: 0.0,
                    fwhm_a: 2.0,
                    fwhm_b: 0.003,
                    total_peak_counts,
                    background_counts,
                    compton_counts,
                    compton_source,
                };
                let mut rng = df_core::Rng::new(seed);
                df_spectro::synth_spectrum(&cfg, &lines, &mut rng)
            };
            let peaks = df_spectro::find_peaks(&spec, 5, 10, 3.0);
            let obs: Vec<df_spectro::ObservedPeak> = peaks
                .iter()
                .map(|p| df_spectro::ObservedPeak {
                    energy_kev: p.index as f64 * kev_per_channel,
                    area: p.height.max(1.0),
                })
                .collect();
            let idents = df_spectro::identify(&obs, &df_spectro::IdentifyOptions::default());
            let peaks_json: Vec<serde_json::Value> = peaks
                .iter()
                .map(|p| {
                    serde_json::json!({
                        "channel": p.index,
                        "energy_kev": p.index as f64 * kev_per_channel,
                        "height": p.height,
                        "prominence": p.prominence,
                    })
                })
                .collect();
            let idents_json: Vec<serde_json::Value> = idents
                .iter()
                .map(|id| {
                    serde_json::json!({
                        "name": id.name,
                        "posterior": id.posterior,
                        "matched_lines": id.matched_line_indices.len(),
                        "missed_strong": id.missed_strong,
                    })
                })
                .collect();
            Ok(serde_json::json!({
                "n_channels": spec.len(),
                "counts": spec,
                "peaks": peaks_json,
                "identifications": idents_json,
                "top_isotope": idents.first().map(|i| i.name.clone()),
            }))
        })
        .map_err(PyValueError::new_err)?;
    json_to_py(py, &out)
}

/// Apply Jordanov-Knoll causal trapezoidal shaper to a 1D detector waveform.
#[pyfunction]
#[pyo3(signature = (signal, rise_samples = 16, flat_top_samples = 8, fall_samples = 16))]
fn daq_trapezoid(
    py: Python<'_>,
    signal: Vec<f64>,
    rise_samples: usize,
    flat_top_samples: usize,
    fall_samples: usize,
) -> PyResult<Vec<f64>> {
    py.allow_threads(move || {
        let cfg = df_daq::dsp::TrapezoidConfig::new(rise_samples, flat_top_samples, fall_samples);
        df_daq::dsp::trapezoid_filter_f64(&signal, &cfg).map_err(|e| e.0)
    })
    .map_err(PyValueError::new_err)
}

/// Compute digital Constant-Fraction Discriminator (dCFD) sub-sample trigger times.
#[pyfunction]
#[pyo3(signature = (signal, fraction = 0.3, threshold = 0.1))]
fn daq_dcfd(py: Python<'_>, signal: Vec<f64>, fraction: f64, threshold: f64) -> PyResult<Vec<f64>> {
    py.allow_threads(move || {
        let cfg = df_daq::dsp::DcfdConfig {
            fraction,
            threshold,
        };
        df_daq::dsp::dcfd_triggers(&signal, &cfg).map_err(|e| e.0)
    })
    .map_err(PyValueError::new_err)
}

/// Simulate elastic neutron scattering energy chains (`E_in` in MeV).
#[pyfunction]
#[pyo3(signature = (e_in_mev = 2.0, n_chains = 50_000, seed = 42))]
fn neutron_scattering(
    py: Python<'_>,
    e_in_mev: f64,
    n_chains: usize,
    seed: u64,
) -> PyResult<Vec<f64>> {
    Ok(py.allow_threads(move || {
        let mut rng = df_core::Rng::new(seed);
        df_neutron::simulate_scattering_energies(e_in_mev, n_chains, &mut rng)
    }))
}

/// Compute Pulse-Shape Discrimination Figure-of-Merit (`FOM = |mu_n - mu_g| / (FWHM_n + FWHM_g)`).
#[pyfunction]
fn neutron_fom(neutron_vals: Vec<f64>, gamma_vals: Vec<f64>) -> Option<f64> {
    df_neutron::psd::separation_fom(&neutron_vals, &gamma_vals)
}

/// Analytical planar Hecht charge-collection efficiency CCE(z).
#[pyfunction]
#[pyo3(signature = (z_um, thick_um, lambda_e_um, lambda_h_um, anode_at_top = true))]
fn hecht_cce(
    z_um: f64,
    thick_um: f64,
    lambda_e_um: f64,
    lambda_h_um: f64,
    anode_at_top: bool,
) -> f64 {
    df_multiphysics::analytical_planar_hecht_cce(
        z_um,
        thick_um,
        lambda_e_um,
        lambda_h_um,
        anode_at_top,
    )
}

/// Compton edge energy [keV] for an incident gamma of `energy_kev`.
#[pyfunction]
fn compton_edge_kev(energy_kev: f64) -> f64 {
    df_spectro::compton_edge_energy(energy_kev)
}

/// Sample `n` Klein-Nishina Compton scattering angles `cos(theta)` in `O(1)` per event.
#[pyfunction]
#[pyo3(signature = (energy_kev, n = 1000, seed = 42))]
fn sample_compton_cos_theta(
    py: Python<'_>,
    energy_kev: f64,
    n: usize,
    seed: u64,
) -> PyResult<Vec<f64>> {
    if !energy_kev.is_finite() || energy_kev <= 0.0 {
        return Err(PyValueError::new_err("energy_kev must be finite and > 0"));
    }
    Ok(py.allow_threads(move || {
        let mut rng = df_core::Rng::new(seed);
        (0..n)
            .map(|_| df_spectro::sample_compton_cos_theta(energy_kev, &mut rng))
            .collect()
    }))
}

/// Run a complete `.dfproj.json` study (file path or raw JSON string) through `df-orchestrator`.
#[pyfunction]
#[pyo3(signature = (project_json_or_path, library_dir, lod = "lod0", spice = "behavioral", events = None))]
fn run_project(
    py: Python<'_>,
    project_json_or_path: &str,
    library_dir: &str,
    lod: &str,
    spice: &str,
    events: Option<u64>,
) -> PyResult<PyObject> {
    let raw_in = project_json_or_path.to_string();
    let lib_dir = library_dir.to_string();
    let lod_str = lod.to_string();
    let spice_str = spice.to_string();

    let out = py
        .allow_threads(move || -> Result<serde_json::Value, String> {
            let text = if raw_in.trim_start().starts_with('{') {
                raw_in
            } else {
                std::fs::read_to_string(&raw_in)
                    .map_err(|e| format!("failed to read project '{raw_in}': {e}"))?
            };
            let mut proj: df_schema::ProjectFile =
                serde_json::from_str(&text).map_err(|e| format!("invalid project JSON: {e}"))?;
            if let Some(ev) = events {
                proj.source.events = ev as usize;
            }
            let catalog = df_catalog::Catalog::load_from_dir(Path::new(&lib_dir))?;
            let hw = df_orchestrator::HardwareSummary::default();
            let cache_dir = std::env::temp_dir().join("detforge_py_cache");
            let orch = df_orchestrator::Orchestrator::new(cache_dir, hw);
            let lod_override = if lod_str.trim().is_empty() {
                None
            } else {
                Some(df_schema::FidelityLevel::parse(&lod_str)?)
            };
            let opts = df_orchestrator::RunOptions {
                lod_override,
                spice_preference: if spice_str.trim().is_empty() {
                    None
                } else {
                    Some(spice_str)
                },
            };
            let rep = orch.run(&proj, &catalog, &opts)?;
            serde_json::to_value(&rep).map_err(|e| e.to_string())
        })
        .map_err(PyValueError::new_err)?;
    json_to_py(py, &out)
}

/// Run parallel BVH 3D triangle-mesh optical ray-tracing (hexagonal / cylinder / tapered crystal)
/// with real UC Davis LUT support, Rayleigh scattering, and Cauchy wavelength dispersion.
#[pyfunction]
#[pyo3(signature = (
    shape = "hex",
    r_bottom_mm = 3.0,
    r_top_mm = 3.0,
    length_mm = 20.0,
    crystal = "lyso",
    finish = "lut_davis",
    lut_profile = "polished_esr_air",
    photons = 50_000,
    grease = true,
    pde = 0.35,
    enable_rayleigh = true,
    seed = 2026
))]
#[allow(clippy::too_many_arguments)]
fn simulate_mesh_optics(
    py: Python<'_>,
    shape: &str,
    r_bottom_mm: f64,
    r_top_mm: f64,
    length_mm: f64,
    crystal: &str,
    finish: &str,
    lut_profile: &str,
    photons: u64,
    grease: bool,
    pde: f64,
    enable_rayleigh: bool,
    seed: u64,
) -> PyResult<PyObject> {
    let med = match crystal.to_ascii_lowercase().as_str() {
        "lyso" | "lyso:ce" => df_optics::medium::common_media::lyso(),
        "bgo" => df_optics::medium::common_media::bgo(),
        "nai" | "nai(tl)" | "nai_tl" => df_optics::medium::common_media::nai_tl(),
        "ej200" | "ej-200" | "ej_200" => df_optics::medium::common_media::ej_200(),
        other => return Err(PyValueError::new_err(format!("unknown crystal '{other}'"))),
    };
    let surf = match finish.to_ascii_lowercase().as_str() {
        "polished" => df_optics::surface::SurfaceFinish::Polished,
        "ground" => df_optics::surface::SurfaceFinish::Ground { sigma_alpha_rad: 0.1 },
        "lambertian" | "teflon" => df_optics::surface::SurfaceFinish::Lambertian,
        "esr" => df_optics::surface::SurfaceFinish::ESR { reflectivity: 0.98 },
        "lut_davis" | "davis" => df_optics::surface::SurfaceFinish::LutDavis {
            lut_path: lut_profile.to_string(),
        },
        other => return Err(PyValueError::new_err(format!("unknown finish '{other}'"))),
    };
    let n_sides = match shape.to_ascii_lowercase().as_str() {
        "hex" | "hexagonal" => 6usize,
        "cylinder" | "cyl" => 24usize,
        "tapered" | "cone" => 12usize,
        "square" | "box" => 4usize,
        other => return Err(PyValueError::new_err(format!("unknown shape '{other}'"))),
    };
    let out = py
        .allow_threads(move || -> Result<serde_json::Value, String> {
            let (v, t, d) =
                df_optics::mesh_bvh::tapered_prism_mesh(n_sides, r_bottom_mm, r_top_mm, length_mm);
            let bvh = df_optics::mesh_bvh::MeshBvh::build(&v, &t, &d)?;
            let mut req = df_optics::mesh_bvh::MeshSimRequest::new(med, surf, photons, seed);
            req.grease = grease;
            req.pde = pde;
            req.enable_rayleigh = enable_rayleigh;
            let res = df_optics::mesh_bvh::simulate_mesh(&bvh, &req);
            serde_json::to_value(&res).map_err(|e| e.to_string())
        })
        .map_err(PyValueError::new_err)?;
    json_to_py(py, &out)
}

/// Run multi-objective inverse detector design (CTR vs FWHM vs Cost Pareto front).
#[pyfunction]
#[pyo3(signature = (
    energy_kev = 511.0,
    max_ctr_ps = 150.0,
    max_fwhm_pct = 12.0,
    min_efficiency_pct = 35.0,
    max_budget_usd = 400.0,
    max_length_mm = 30.0
))]
fn inverse_design(
    py: Python<'_>,
    energy_kev: f64,
    max_ctr_ps: f64,
    max_fwhm_pct: f64,
    min_efficiency_pct: f64,
    max_budget_usd: f64,
    max_length_mm: f64,
) -> PyResult<PyObject> {
    let spec = df_opt::InverseDesignSpec {
        energy_kev,
        max_ctr_ps,
        max_fwhm_pct,
        min_efficiency_pct,
        max_budget_usd,
        max_length_mm,
    };
    let rep = py
        .allow_threads(move || df_opt::run_inverse_design(&spec))
        .map_err(PyValueError::new_err)?;
    let val = serde_json::to_value(&rep).map_err(|e| PyValueError::new_err(e.to_string()))?;
    json_to_py(py, &val)
}

/// Export a 3D detector geometry primitive (`box`, `hex`, `cylinder`, `sphere`) to ISO 10303-21 STEP AP214.
#[pyfunction]
#[pyo3(signature = (shape = "hex", x_mm = 6.0, y_mm = 6.0, z_mm = 20.0, name = "DetForge_Crystal"))]
fn export_step(
    shape: &str,
    x_mm: f64,
    y_mm: f64,
    z_mm: f64,
    name: &str,
) -> PyResult<String> {
    let mesh = match shape.to_ascii_lowercase().as_str() {
        "box" => df_cad::box_mesh(x_mm, y_mm, z_mm),
        "hex" => df_cad::hex_prism_mesh(x_mm, z_mm),
        "cylinder" => df_cad::cylinder_mesh(x_mm * 0.5, z_mm, 32),
        "sphere" => df_cad::sphere_mesh(x_mm * 0.5, 24, 16),
        other => Err(format!("unknown shape '{other}'")),
    }
    .map_err(PyValueError::new_err)?;
    df_cad::export_step_ap214(&mesh, name).map_err(PyValueError::new_err)
}

#[pymodule]
fn _detforge(m: &Bound<'_, PyModule>) -> PyResult<()> {
    m.add_function(wrap_pyfunction!(version, m)?)?;
    m.add_function(wrap_pyfunction!(simulate_optics, m)?)?;
    m.add_function(wrap_pyfunction!(simulate_mesh_optics, m)?)?;
    m.add_function(wrap_pyfunction!(inverse_design, m)?)?;
    m.add_function(wrap_pyfunction!(export_step, m)?)?;
    m.add_function(wrap_pyfunction!(reconstruct_fbp2d, m)?)?;
    m.add_function(wrap_pyfunction!(reconstruct_osem2d, m)?)?;
    m.add_function(wrap_pyfunction!(reconstruct_muon3d, m)?)?;
    m.add_function(wrap_pyfunction!(spectro_analyze, m)?)?;
    m.add_function(wrap_pyfunction!(daq_trapezoid, m)?)?;
    m.add_function(wrap_pyfunction!(daq_dcfd, m)?)?;
    m.add_function(wrap_pyfunction!(neutron_scattering, m)?)?;
    m.add_function(wrap_pyfunction!(neutron_fom, m)?)?;
    m.add_function(wrap_pyfunction!(hecht_cce, m)?)?;
    m.add_function(wrap_pyfunction!(compton_edge_kev, m)?)?;
    m.add_function(wrap_pyfunction!(sample_compton_cos_theta, m)?)?;
    m.add_function(wrap_pyfunction!(run_project, m)?)?;
    Ok(())
}
