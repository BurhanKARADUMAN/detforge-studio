//! Example: LOD-1.5 light-collection efficiency (LCE) and arrival-time histogram
//!
//! Runs the full engine driver (`df_optics::sim::simulate`) for a LYSO crystal
//! (3 x 3 x 20 mm half sizes) and prints, per wrap finish:
//! - status counts (detected / absorbed / escaped / lost),
//! - light collection efficiency LCE = detected / emitted,
//! - mean arrival time of detected photons,
//! - an ASCII arrival-time histogram.
//!
//! Same seed => same output. Run with:
//!   cargo run -p df-optics --example lyso_lce_timing [-- <photon_count>]
use df_optics::medium::common_media;
use df_optics::sim::{simulate, SimRequest};
use df_optics::surface::SurfaceFinish;
use std::env;

fn ascii_hist(values: &[(f64, f64)], width: usize) {
    if values.is_empty() {
        println!("  (no detected photons)");
        return;
    }
    let peak = values.iter().map(|&(_, c)| c).fold(0.0f64, f64::max);
    for &(t_ns, count) in values {
        let bars = if peak > 0.0 {
            (count / peak * width as f64) as usize
        } else {
            0
        };
        println!(
            "  {:8.2} ns | {:>8} {:<width$}",
            t_ns,
            count,
            "#".repeat(bars),
            width = width
        );
    }
}

fn main() {
    let photons: u64 = env::args()
        .nth(1)
        .and_then(|s| s.parse().ok())
        .unwrap_or(20_000);

    let lyso = common_media::lyso();
    let seed = 42u64;

    println!("=== LYSO LCE & arrival timing (LOD-1.5, df-optics) ===\n");
    println!(
        "Medium: {}  n={}  L_abs={} um  yield={}/MeV  tau={} ns",
        lyso.name,
        lyso.refractive_index,
        lyso.absorption_length_um,
        lyso.scintillation_yield_photons_per_me_v,
        lyso.scintillation_decay_time_ns
    );
    println!(
        "Crystal half sizes: [{}, {}, {}] mm   photons={}   seed={}\n",
        3.0, 3.0, 20.0, photons, seed
    );

    let finishes: Vec<(&str, SurfaceFinish)> = vec![
        ("polished", SurfaceFinish::Polished),
        (
            "ground(sigma=0.15)",
            SurfaceFinish::Ground {
                sigma_alpha_rad: 0.15,
            },
        ),
        ("teflon(lambertian)", SurfaceFinish::Lambertian),
        ("esr(R=0.98)", SurfaceFinish::ESR { reflectivity: 0.98 }),
        (
            "analytic_lut(rough_teflon)",
            SurfaceFinish::AnalyticLut {
                profile: "analytic_rough_teflon".to_string(),
            },
        ),
    ];

    println!(
        "{:<26} {:>9} {:>9} {:>9} {:>9} {:>9} {:>8} {:>10}",
        "finish", "emitted", "detected", "absorbed", "escaped", "lost", "LCE", "mean_t[ns]"
    );
    for (name, finish) in &finishes {
        let req = SimRequest {
            finish: finish.clone(),
            ..SimRequest::new(lyso.clone(), SurfaceFinish::Polished, photons, seed)
        };
        let res = simulate(&req);
        println!(
            "{:<26} {:>9} {:>9} {:>9} {:>9} {:>9} {:>8.4} {:>10.2}",
            name,
            res.emitted,
            res.detected,
            res.absorbed,
            res.escaped,
            res.lost,
            res.lce,
            res.mean_arrival_ns.unwrap_or(f64::NAN)
        );
    }

    // Arrival-time histogram for the Lambertian (Teflon) wrap.
    let req = SimRequest {
        finish: SurfaceFinish::Lambertian,
        ..SimRequest::new(lyso.clone(), SurfaceFinish::Polished, photons, seed)
    };
    let res = simulate(&req);
    println!("\nArrival-time histogram (teflon wrap, detected photons):");
    ascii_hist(&res.arrival_hist, 50);
    println!(
        "\nmean arrival: {:.2} ns (crystal decay tau = {:.0} ns; histogram bins = {})",
        res.mean_arrival_ns.unwrap_or(f64::NAN),
        lyso.scintillation_decay_time_ns,
        res.arrival_hist.len()
    );
}
