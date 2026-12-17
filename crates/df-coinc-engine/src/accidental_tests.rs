//! Benchmark m (validation/benchmarks/m_accidental_coincidence_mc): accidental coincidence rates
//! vs a Monte Carlo of independent Poisson pulse trains with timestamps.

use super::*;
use std::path::PathBuf;

/// Sorted Poisson arrival times on [0, t_s).
fn train(rng: &mut Rng, rate_hz: f64, t_s: f64) -> Vec<f64> {
    let mut v = Vec::with_capacity((rate_hz * t_s * 1.05) as usize + 16);
    let mut t = 0.0;
    loop {
        t += -(1.0 - rng.next_f64()).ln() / rate_hz;
        if t >= t_s {
            return v;
        }
        v.push(t);
    }
}

/// Is there an element of the sorted `v` inside [lo, hi]?
fn any_in(v: &[f64], lo: f64, hi: f64) -> bool {
    let i = v.partition_point(|&x| x < lo);
    i < v.len() && v[i] <= hi
}

/// Two-fold: number of ch1 pulses with at least one ch2 pulse within ±tau, simulated in 1 s blocks.
fn mc_twofold(seed: u64, r1: f64, r2: f64, tau_s: f64, t_total_s: f64) -> f64 {
    let mut rng = Rng::new(seed);
    let block = 1.0f64.min(t_total_s);
    let nblk = (t_total_s / block).round() as usize;
    let mut n = 0usize;
    for _ in 0..nblk {
        let a = train(&mut rng, r1, block);
        let b = train(&mut rng, r2, block);
        n += a
            .iter()
            .filter(|&&t| t > tau_s && t < block - tau_s && any_in(&b, t - tau_s, t + tau_s))
            .count();
    }
    // edge cut removes a fraction 2 tau / block of the ch1 pulses
    n as f64 / (1.0 - 2.0 * tau_s / block)
}

/// Three-fold: triples (one pulse per channel) with all pairwise |dt| <= tau, counted once by
/// their earliest pulse.
fn mc_threefold(seed: u64, r: [f64; 3], tau_s: f64, t_total_s: f64) -> f64 {
    let mut rng = Rng::new(seed);
    let block = 1.0f64.min(t_total_s);
    let nblk = (t_total_s / block).round() as usize;
    let mut n = 0usize;
    for _ in 0..nblk {
        let tr: Vec<Vec<f64>> = r.iter().map(|&ri| train(&mut rng, ri, block)).collect();
        for k in 0..3 {
            let (o1, o2) = ((k + 1) % 3, (k + 2) % 3);
            n += tr[k]
                .iter()
                .filter(|&&t| {
                    t < block - tau_s
                        && any_in(&tr[o1], t, t + tau_s)
                        && any_in(&tr[o2], t, t + tau_s)
                })
                .count();
        }
    }
    n as f64 / (1.0 - tau_s / block)
}

#[test]
fn accidental_coincidences_match_poisson_mc() {
    let mut fails: Vec<&str> = Vec::new();
    let mut check = |name: &'static str, ok: bool, msg: String| {
        eprintln!(
            "benchmark m: {name} {} {msg}",
            if ok { "PASS" } else { "FAIL" }
        );
        if !ok {
            fails.push(name);
        }
    };

    // m1
    let (r1, r2, tau_ns, t) = (1.0e3, 5.0e3, 20.0, 2000.0);
    let n = mc_twofold(0x6d31, r1, r2, tau_ns * 1e-9, t);
    let expect = analytic_random_coincidence_hz(tau_ns, r1, r2) * t;
    check(
        "m1",
        (n - expect).abs() <= 3.0 * expect.sqrt(),
        format!("MC {n:.0} vs 2τR1R2·T {expect:.1} (σ {:.1})", expect.sqrt()),
    );

    // m2
    let (r, tau_ns, t) = (1.0e6, 25.0, 2.0);
    let n = mc_twofold(0x6d32, r, r, tau_ns * 1e-9, t);
    let approx = analytic_random_coincidence_hz(tau_ns, r, r) * t;
    let exact = r * (1.0 - (-2.0 * tau_ns * 1e-9 * r).exp()) * t;
    check(
        "m2",
        (n - exact).abs() <= 3.0 * exact.sqrt(),
        format!(
            "MC {n:.0} vs exact {exact:.0} (σ {:.0}); 2τR1R2 {approx:.0} is {:+.2} % off MC",
            exact.sqrt(),
            100.0 * (approx / n - 1.0)
        ),
    );

    // m3
    let (r, tau_ns, t) = (2.0e5, 20.0, 200.0);
    let n = mc_threefold(0x6d33, [r, r, r], tau_ns * 1e-9, t);
    let expect = analytic_triple_random_hz(tau_ns, r, r, r) * t;
    let knoll = 3.0 * (tau_ns * 1e-9).powi(2) * r * r * r * t;
    check(
        "m3",
        (n - expect).abs() <= 3.0 * n.max(1.0).sqrt(),
        format!(
            "MC {n:.0} vs engine {expect:.0} (ratio {:.3}); 3τ²R1R2R3·T {knoll:.0}",
            expect / n
        ),
    );

    // m4: engine accidental injection vs its own R_acc / R_true
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    let cat = Catalog::load_from_dir(&root.join("library")).unwrap();
    let mut cfg = CoincConfig::default_muon_hodoscope();
    cfg.events = 50_000;
    let rep = run_coincidence_sim(&cat, &cfg).unwrap();
    let ratio_mc = rep.accidental_coincidences as f64 / rep.true_coincidences.max(1) as f64;
    let ratio_rep = rep.geometry.r_acc_hz / rep.geometry.r_true_hz;
    // Poisson sigma of the expected accidental count ratio_rep * n_true
    let expected_acc = ratio_rep * rep.true_coincidences as f64;
    let sig = expected_acc.max(1.0).sqrt() / rep.true_coincidences.max(1) as f64;
    check(
        "m4",
        (ratio_mc - ratio_rep).abs() <= (3.0 * sig).max(0.1 * ratio_rep),
        format!(
            "acc/true MC {ratio_mc:.4} ({} / {}) vs R_acc/R_true {ratio_rep:.4} (R1 {:.1} Hz, R2 {:.1} Hz, R_true {:.3} Hz, R_acc {:.4} Hz)",
            rep.accidental_coincidences,
            rep.true_coincidences,
            rep.geometry.r1_singles_hz,
            rep.geometry.r2_singles_hz,
            rep.geometry.r_true_hz,
            rep.geometry.r_acc_hz
        ),
    );

    eprintln!("benchmark m: {} failure(s)", fails.len());
    assert!(fails.is_empty(), "benchmark m failures: {fails:?}");
}
