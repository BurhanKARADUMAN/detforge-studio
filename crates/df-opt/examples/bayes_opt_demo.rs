//! `df-opt` example: 1D toy function, RBF- GP, EI acquisition ve LHS
//! aday örneklemesi.
//!
//! Run with: `cargo run -p df-opt --example bayes_opt_demo`

use df_opt::{sample_lhs, ExpectedImprovement, GaussianProcess, Rbf};

fn main() -> Result<(), df_opt::OptError> {
    println!("=== df-opt Bayesian Optimizasyon Demo ===");

    // Eğitim noktaları: f(x) = (x - 0.5)^2, x in [0, 1].
    let xs: Vec<Vec<f64>> = (0..8).map(|i| vec![i as f64 * 0.125]).collect();
    let ys: Vec<f64> = xs
        .iter()
        .map(|x| {
            let t = x[0] - 0.5;
            t * t
        })
        .collect();
    let f_best = ys.iter().cloned().fold(f64::NEG_INFINITY, f64::max);

    // RBF çekirdeği + jitter ile GP.
    let kernel = Rbf::isotropic(0.5)?;
    let gp = GaussianProcess::new(&xs, &ys, kernel, 1e-6)?;
    println!("GP log ML = {:.4}", gp.log_marginal_likelihood());

    // EI kazanım fonksiyonu ve LHS adayları.
    let ei = ExpectedImprovement::new(f_best, 0.0);
    let candidates = sample_lhs(11, 5, 1)?;
    for c in &candidates {
        let p = gp.predict(c)?;
        let v = ei.evaluate(p.mean, p.sigma);
        println!(
            "x={:.3} mean={:.4} sigma={:.4} EI={:.4}",
            c[0], p.mean, p.sigma, v
        );
    }
    Ok(())
}
