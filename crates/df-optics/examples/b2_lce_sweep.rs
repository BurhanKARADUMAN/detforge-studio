//! B2 optical LCE prediction sweep (df-optics LOD-1.5, PDE = 1.0 geometric LCE):
//! 1) BGO 5x5x5 mm^3 (n=2.15, no LSO DAVIS tables) across undocumented wrap/finish/coupling/L_abs.
//! 2) LYSO 3x3x15 mm^3 (n=1.81, PMC7663502 setup) across ESR, Teflon, and RealSurface2.2 DAVIS.

use df_optics::medium::{Medium, MediumType};
use df_optics::realsurface::resolve_realsurface_dir;
use df_optics::sim::{simulate_checked, SimRequest};
use df_optics::surface::SurfaceFinish;
use serde_json::json;

fn run_case(
    name: &str,
    crystal: &Medium,
    half_sizes: [f64; 3],
    finish: SurfaceFinish,
    grease: bool,
    photons: u64,
    seed: u64,
) -> serde_json::Value {
    let mut req = SimRequest::new(crystal.clone(), finish, photons, seed);
    req.half_sizes = half_sizes;
    req.grease = grease;
    req.pde = 1.0;
    req.max_tracks = 0;
    let res = simulate_checked(&req).expect("optical simulation should succeed");
    let sigma_lce = (res.lce * (1.0 - res.lce) / (photons as f64)).sqrt();
    json!({
        "case": name,
        "grease": grease,
        "l_abs_mm": crystal.absorption_length_um / 1000.0,
        "lce": (res.lce * 10000.0).round() / 10000.0,
        "lce_stat_1sigma": (sigma_lce * 10000.0).round() / 10000.0,
        "detected": res.detected,
        "absorbed": res.absorbed,
        "escaped": res.escaped,
        "lost": res.lost,
        "step_limit_lost": res.step_limit_lost,
    })
}

fn main() {
    let photons = 50_000_u64;
    let seed = 2026_1223_u64;

    // 1. BGO 5x5x5 mm^3 (n = 2.15, Luxium datasheet; strictly NO LSO DAVIS tables!)
    let mut bgo_cases = Vec::new();
    for &l_abs_mm in &[150.0_f64, 300.0, 400.0] {
        let bgo = Medium::new("BGO", MediumType::Scintillator, 2.15)
            .with_absorption_length(l_abs_mm * 1000.0)
            .with_scintillation_yield(9000.0)
            .with_decay_time(300.0);
        let finishes: Vec<(&str, SurfaceFinish)> = vec![
            ("lambertian_teflon", SurfaceFinish::Lambertian),
            (
                "analytic_rough_teflon",
                SurfaceFinish::AnalyticLut {
                    profile: "analytic_rough_teflon".to_string(),
                },
            ),
            (
                "ground_s0.10",
                SurfaceFinish::Ground {
                    sigma_alpha_rad: 0.10,
                },
            ),
            (
                "ground_s0.20",
                SurfaceFinish::Ground {
                    sigma_alpha_rad: 0.20,
                },
            ),
            (
                "ground_s0.30",
                SurfaceFinish::Ground {
                    sigma_alpha_rad: 0.30,
                },
            ),
            ("polished_bare", SurfaceFinish::Polished),
        ];
        for (fname, fin) in finishes {
            for &grease in &[true, false] {
                if !grease && (l_abs_mm != 300.0 || fname != "lambertian_teflon") {
                    continue;
                }
                bgo_cases.push(run_case(
                    fname,
                    &bgo,
                    [2.5, 2.5, 2.5],
                    fin.clone(),
                    grease,
                    photons,
                    seed,
                ));
            }
        }
    }

    // 2. LYSO 3x3x15 mm^3 (n = 1.81, PMC7663502 blind setup)
    let mut lyso_cases = Vec::new();
    let has_rs = resolve_realsurface_dir(None).is_some();
    for &l_abs_mm in &[200.0_f64, 400.0] {
        let lyso = Medium::new("LYSO", MediumType::Scintillator, 1.81)
            .with_absorption_length(l_abs_mm * 1000.0)
            .with_scintillation_yield(32000.0)
            .with_decay_time(40.0);
        let mut finishes: Vec<(&str, SurfaceFinish)> = vec![
            ("esr_r0.98", SurfaceFinish::ESR { reflectivity: 0.98 }),
            ("lambertian_teflon", SurfaceFinish::Lambertian),
            (
                "analytic_rough_teflon",
                SurfaceFinish::AnalyticLut {
                    profile: "analytic_rough_teflon".to_string(),
                },
            ),
        ];
        if has_rs {
            finishes.push((
                "realsurface_PolishedESR",
                SurfaceFinish::RealSurfaceDavis {
                    surface: "PolishedESR".to_string(),
                    data_dir: None,
                },
            ));
            finishes.push((
                "realsurface_RoughTeflon",
                SurfaceFinish::RealSurfaceDavis {
                    surface: "RoughTeflon".to_string(),
                    data_dir: None,
                },
            ));
        }
        for (fname, fin) in finishes {
            lyso_cases.push(run_case(
                fname,
                &lyso,
                [1.5, 1.5, 7.5],
                fin,
                true,
                photons,
                seed,
            ));
        }
    }

    let out = json!({
        "photons_per_case": photons,
        "seed": seed,
        "realsurface_available": has_rs,
        "bgo_5x5x5_df_optics": bgo_cases,
        "lyso_3x3x15_df_optics": lyso_cases,
    });
    println!("{}", serde_json::to_string_pretty(&out).unwrap());
}
