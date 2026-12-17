//! `df-opt` example: çok-amaçlı Pareto cephesi + Monte Carlo UQ / Sobol
//! küresel duyarlılık.
//!
//! Run with: `cargo run -p df-opt --example pareto_uq_demo`

use df_opt::{
    confidence_intervals, pareto_front, sample_correlated, sample_inputs, sobol_indices, Sampling,
};

fn main() -> Result<(), df_opt::OptError> {
    println!("=== df-opt Pareto + UQ Demo ===");

    // 1) Pareto cephesi: CTR, enerji çözünürlüğü, maliyet/ağırlık
    //    (tüm hedefler minimize).
    let candidates = vec![
        vec![0.72, 0.55, 1.20],
        vec![0.80, 0.40, 2.10],
        vec![0.65, 0.60, 1.50],
        vec![0.75, 0.55, 1.30],
    ];
    let front = pareto_front(&candidates)?;
    println!(
        "Pareto cephesi: {} nokta, {} baskılan",
        front.points.len(),
        front.dominated
    );
    for p in &front.points {
        println!("  {:?}", p);
    }

    // Kullanılabilir fonksiyon: f(x) = x[0] + 0.5 * x[1].
    // 2) MC / LHS / Sobol örneklemesi (girdi kutusunda [0,1]).
    for (label, scheme) in [
        ("Mcm", Sampling::Mcm),
        ("Lhs", Sampling::Lhs),
        ("Sobol", Sampling::Sobol),
    ] {
        let xs = sample_inputs(3, 16, 2, scheme)?;
        println!("{label}: {} nokta, ilk satır {:?}", xs.len(), xs[0]);
    }

    // 3) Birincil (`S_i`) ve toplam (`S_Ti`) duyarlılık indeksleri.
    let xs = sample_inputs(3, 16, 2, Sampling::Mcm)?;
    let idx = sobol_indices(|x: &[f64]| x[0] + 0.5 * x[1], &xs)?;
    println!("S_i = {:?}", idx.s_first);
    println!("S_Ti = {:?}", idx.s_total);

    // 4) %68 / %95 güven aralıkları (MC değerleri için).
    let ys: Vec<f64> = xs.iter().map(|x| x[0] + 0.5 * x[1]).collect();
    let ci = confidence_intervals(&ys);
    println!(
        "%68: [{:.4}, {:.4}], %95: [{:.4}, {:.4}]",
        ci.lower68, ci.upper68, ci.lower95, ci.upper95
    );

    // 5) Korelasyonlu (ortak faktör) girdi örnekleme (rho = 0.7).
    let xc = sample_correlated(5, 200, 3, 0.7)?;
    println!(
        "korelasyonlu örnek: {} satır, ilk satır {:?}",
        xc.len(),
        xc[0]
    );

    Ok(())
}
