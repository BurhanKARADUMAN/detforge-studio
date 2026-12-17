//! example: 3-plane muon telescope readout with the `df-daq::tdc`
//! timing core — TDC bin width (LSB), code-density DNL table, inter-channel
//! deskew, multi-hit dead time, and the hardware M-of-N + veto trigger engine.
//!
//! Run with: `cargo run -p df-daq --example tdc_muon_demo`

use df_core::rng::Rng;
use df_daq::tdc::{
    apply_deadtime_nonparalyzable, code_density_dnl, deskew_channels, histogram_codes,
    nonparalyzable_observed_rate_hz, paralyzable_observed_rate_hz, run_trigger, CoincTriggerConfig,
    TdcConfig,
};
use df_daq::DqError;

fn main() -> Result<(), DqError> {
    println!("=== df-daq TDC / muon-telescope trigger demo ===\n");

    // 1. TDC configuration: 25 ps LSB, 512-code ring (12.8 ns full scale).
    let tdc = TdcConfig {
        bin_width_ps: 25.0,
        n_codes: 512,
        start_time_ps: 0.0,
    };
    tdc.validate()?;
    println!(
        "1) TDC: bin = {:.0} ps, {} codes, full scale = {:.1} ns",
        tdc.bin_width_ps,
        tdc.n_codes,
        tdc.full_scale_range_ps() * 1.0e-3
    );

    // 2. Simulate 5000 through-going muons on 3 telescope planes plus a
    //    4th veto plane with occasional background hits. Per-muon time walk
    //    is Gaussian (0.5 ns RMS) and each channel has a cable skew.
    //    Hit times are kept in ps (the TDC's native unit); the trigger
    //    engine consumes ns.
    let mut rng = Rng::new(0xE5301);
    let n_muons = 5000usize;
    let skew_ps = [0.0, 800.0, -400.0, 0.0]; // measured cable delays per channel
    let mut planes: Vec<Vec<f64>> = vec![Vec::new(), Vec::new(), Vec::new()];
    let mut veto_hits: Vec<f64> = Vec::new();
    for k in 0..n_muons {
        let t0_ps = (k as f64) * 20.0; // dense 20 ps spacing (50 GHz burst) to exercise clustering inside 5 ns window
        for (c, ch) in planes.iter_mut().enumerate() {
            let walk_ps = rng.next_normal(0.0, 500.0); // time walk, ps
            ch.push(t0_ps + skew_ps[c] + walk_ps);
        }
        // Veto background only in the first 20 ns of the run, so the demo
        // shows both accepted events (late anchors) and vetoed ones (early).
        if rng.next_f64() < 0.05 && t0_ps < 2.0e4 {
            veto_hits.push(t0_ps + rng.next_normal(0.0, 1000.0));
        }
    }
    println!(
        "2) Simulated {} muons on 3 planes + veto plane (5% background): {} veto hits",
        n_muons,
        veto_hits.len()
    );

    // 3. Code-density DNL of plane 0 (raw, then deskewed): the TDC transfer
    //    should be flat for a uniform time distribution.
    let raw = histogram_codes(&tdc, &planes[0])?;
    // Deskew offsets are in ps (same unit as the hit times). Only the three
    // telescope planes are deskewed; the veto plane is not time-aligned.
    let deskewed = deskew_channels(&planes, &skew_ps[..3])?;
    let mean_abs_dnl = |counts: &[u64]| -> f64 {
        let d = code_density_dnl(counts);
        if d.is_empty() {
            0.0
        } else {
            d.iter().map(|v| v.abs()).sum::<f64>() / d.len() as f64
        }
    };
    println!(
        "3) Code-density mean |DNL|: raw plane0 = {:.4}, deskewed plane0 = {:.4} (Poisson floor for ~10 hits/code)",
        mean_abs_dnl(&raw),
        mean_abs_dnl(&histogram_codes(&tdc, &deskewed[0])?)
    );

    // 4. Dead time: a 10 ns burst on plane 1 through a 50 ns dead time.
    let burst: Vec<f64> = (0..50).map(|k| 1.0e6 + k as f64 * 1.0e4).collect(); // ps
    let kept = apply_deadtime_nonparalyzable(&burst, 5.0e4); // tau = 50 ns
    println!(
        "4) Dead time on a 50-hit/10 ns burst (tau = 50 ns): {}/{} hits kept",
        kept.len(),
        burst.len()
    );

    // 5. M-of-3 trigger with veto on plane 3: muons that fire the veto plane
    //    within +/-20 ns are rejected; single-plane background is rejected by
    //    M-of-N.
    let mut trig = CoincTriggerConfig::new(3, 5.0); // 5 ns coincidence window
    trig.veto_channels = vec![3];
    trig.veto_window_ns = 20.0;
    trig.per_channel_dead_time_ns = vec![0.0; 4];
    // The trigger engine works in ns: convert the deskewed ps hit lists.
    let all: Vec<Vec<f64>> = deskewed
        .iter()
        .map(|ch| ch.iter().map(|&t_ps| t_ps * 1.0e-3).collect())
        .chain(std::iter::once(
            veto_hits.iter().map(|&t_ps| t_ps * 1.0e-3).collect(),
        ))
        .collect();
    let rep = run_trigger(&all, &trig)?;
    println!(
        "5) Trigger M-of-3 + veto: {} accepted time clusters (each bundles the 20 ps-spaced muons inside one 5 ns window), {} rejected by veto, {} by M-of-N",
        rep.accepted.len(),
        rep.n_rejected_veto,
        rep.n_rejected_m_of_n
    );
    println!(
        "   input hits {}, after dead time {}, per-channel counts {:?}",
        rep.n_input_hits, rep.n_after_deadtime, rep.per_channel_counts
    );

    // 6. Analytic dead-time rates vs a measured Poisson stream (100 kHz, 1 us).
    let r = 1.0e5;
    let tau = 1.0e-6;
    let mut t_ps = 0.0;
    let mut times: Vec<f64> = Vec::with_capacity((r * 2.0) as usize);
    while t_ps < 2.0e12 {
        t_ps += -rng.next_f64().ln() / r * 1.0e12;
        times.push(t_ps);
    }
    let measured = apply_deadtime_nonparalyzable(&times, tau * 1.0e12).len() as f64 / 2.0;
    println!(
        "6) Dead-time rates at R = {} Hz, tau = {} us: analytic non-paralyzable = {:.1} Hz, measured = {:.1} Hz; paralyzable = {:.1} Hz",
        r,
        tau * 1.0e6,
        nonparalyzable_observed_rate_hz(r, tau),
        measured,
        paralyzable_observed_rate_hz(r, tau)
    );

    println!("\nDone. All entry points are panic-free; invalid configs return DqError.");
    Ok(())
}
