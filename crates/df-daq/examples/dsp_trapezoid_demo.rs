//! example: FPGA-style digital trigger and pulse-shaping chain on a
//! synthetic SiPM-like pulse train — trapezoidal filter (float + bit-exact
//! fixed point), dCFD vs leading-edge time walk, CR-RC^n shaper, moving
//! average, baseline restorer (BLR), pile-up rejection (PUR), energy/PSD.
//!
//! Run with: `cargo run -p df-daq --example dsp_trapezoid_demo`

use df_daq::dsp::{
    baseline_restore, cr_rc_n, dcfd_triggers, leading_edge_trigger, moving_average, pileup_reject,
    psd_fast_slow, trapezoid_filter_f64, trapezoid_filter_fixed, trapezoid_flat_top,
    trapezoid_flat_top_fixed, DcfdConfig, TrapezoidConfig,
};
use df_daq::DqError;

/// Self-similar pulse: quadratic rise over `n_rise` samples, exponential
/// decay with time constant `tau` samples, peak amplitude `amp`.
fn pulse(n: usize, amp: f64, n_rise: usize, tau: f64) -> Vec<f64> {
    (0..n)
        .map(|k| {
            let kf = k as f64;
            let nr = n_rise.max(1) as f64;
            let rise = (kf / nr).min(1.0);
            amp * rise * rise * (-((kf - nr).max(0.0)) / tau).exp()
        })
        .collect()
}

fn main() -> Result<(), DqError> {
    let f_s = 100.0e6; // 100 MSPS
    println!(
        "=== df-daq DSP Trigger/Filter Demo, f_s = {} MSPS ===\n",
        f_s * 1.0e-6
    );

    // 1. Trapezoidal filter: floating point vs bit-exact fixed point.
    let cfg = TrapezoidConfig::new(10, 20, 10); // R=10, TF=20, D=10 samples
    let x = pulse(512, 1.0, 12, 60.0);
    let y_f = trapezoid_filter_f64(&x, &cfg)?;
    let xi: Vec<i32> = x.iter().map(|&v| (v * 1.0e6).round() as i32).collect();
    let y_x = trapezoid_filter_fixed(&xi, &cfg, 24)?;
    let scale = (1i64 << 24) as f64;
    // Fixed-point input is the float trace scaled by 1e6, so compare in the
    // same Q units: float * 1e6 * 2^frac_bits vs the i64 accumulator.
    let max_dev = y_f
        .iter()
        .zip(y_x.iter())
        .map(|(&a, &b)| (a * 1.0e6 * scale - b as f64).abs())
        .fold(0.0f64, f64::max);
    println!(
        "1) Trapezoid R={} TF={} D={}:",
        cfg.rise_samples, cfg.flat_top_samples, cfg.fall_samples
    );
    println!(
        "   float flat-top = {:.6}, fixed flat-top = {:.1} Q24 units (max dev {:.2e})",
        trapezoid_flat_top(&y_f, &cfg),
        trapezoid_flat_top_fixed(&y_x, &cfg) as f64 / scale,
        max_dev
    );
    println!("   fixed-point runs are bit-exact (integer Q-format weights, saturating i64)");

    // 2. Trigger comparison: dCFD is time-walk-free, leading edge walks.
    println!("\n2) Trigger timing vs pulse amplitude (threshold = 0.4 for leading edge):");
    println!("   amp | dCFD trigger (samples) | leading-edge trigger (samples)");
    let dcfd_cfg = DcfdConfig {
        fraction: 0.5,
        threshold: 0.0,
    };
    for amp in [0.5f64, 1.0, 2.0, 4.0, 8.0] {
        let xa: Vec<f64> = x.iter().map(|&v| v * amp).collect();
        let t_cfd = dcfd_triggers(&xa, &dcfd_cfg)?
            .first()
            .copied()
            .unwrap_or(f64::NAN);
        let t_led = leading_edge_trigger(&xa, 0.4, 0.0)?
            .first()
            .copied()
            .unwrap_or(usize::MAX);
        println!("  {:4.1} | {:22.4} | {}", amp, t_cfd, t_led);
    }

    // 3. CR-RC^n shaper: CR stage blocks DC, so the step response decays to 0.
    println!("\n3) CR-RC^n step response (tau = 100 ns @ 100 MSPS, DC blocked):");
    let tau = 100e-9;
    let step = vec![1.0f64; 1024];
    for n in [1usize, 2, 4] {
        let y = cr_rc_n(&step, n, tau, f_s)?;
        let settled = y.last().copied().unwrap_or(f64::NAN);
        println!(
            "   n = {}: final value = {:.2e} (DC blocked -> 0)",
            n, settled
        );
    }

    // 4. Moving average + BLR on a drifting baseline.
    println!("\n4) Baseline restorer removes drift, moving average smooths:");
    let mut drift = Vec::new();
    for k in 0..1000 {
        drift.push(0.002 * k as f64); // 0 -> 2 V ramp
    }
    let blr = baseline_restore(&drift, 1.0e-6, f_s)?;
    let ma = moving_average(&drift, 32)?;
    println!(
        "   ramp 0..2 V: BLR residual mean = {:.2e}, MA(32) end = {:.4}",
        mean_of(&blr[200..]),
        ma.last().copied().unwrap_or(f64::NAN)
    );

    // 5. Pile-up rejection on a deterministic event list.
    println!("\n5) PUR (min gap 20 samples) on events [0,5,50,55,60,100,120,200,201]:");
    let events = vec![0usize, 5, 50, 55, 60, 100, 120, 200, 201];
    println!(
        "   accepted: {:?} ({} / {} rejected)",
        pileup_reject(&events, 20),
        events.len() - pileup_reject(&events, 20).len(),
        events.len()
    );

    // 6. Energy / PSD proxy: fast/slow trapezoid amplitude ratio vs decay.
    println!("\n6) PSD proxy (fast R=4 vs slow R=64 trapezoid) vs pulse decay tau:");
    let fast = TrapezoidConfig::new(4, 4, 4);
    let slow = TrapezoidConfig::new(64, 64, 64);
    for tau_s in [5.0f64, 10.0, 20.0, 80.0] {
        let xp = pulse(1024, 1.0, 1, tau_s);
        let r = psd_fast_slow(&xp, &fast, &slow)?;
        println!("   tau = {:5.1} samples -> fast/slow = {:.4}", tau_s, r);
    }

    Ok(())
}

fn mean_of(v: &[f64]) -> f64 {
    if v.is_empty() {
        return 0.0;
    }
    v.iter().sum::<f64>() / v.len() as f64
}
