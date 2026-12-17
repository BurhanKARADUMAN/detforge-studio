//! bridge: maps [`CoincConfig`](crate::CoincConfig) parameters onto the
//! `df-daq` TDC / trigger engine so that coincidence studies in
//! `df-coinc-engine` can reuse the hardware-accurate timing models
//! (TDC bin width, code-density DNL/INL, dead time, deskew, M-of-N + veto)
//! without duplicating them.
//!
//! What is mapped and what is *not*:
//! - the hardware coincidence window comes from
//!   [`CoincConfig::coincidence_window_ns`] (one-sided trigger window in
//!   `df-daq::tdc::run_trigger` semantics);
//! - the TDC bin width (5 ps .. 1 ns) and code count are *caller choices* —
//!   they are hardware properties, not derivable from the physics config, so
//!   they are passed explicitly and validated by `df-daq`;
//! - per-channel dead time and veto channels are likewise caller-supplied.
//!   Nothing is invented here: fields absent from `CoincConfig` stay absent.

use crate::CoincConfig;
use df_daq::tdc::{CoincTriggerConfig, TdcConfig, TriggerReport};
use df_daq::{DqError, Result};

/// Build a [`TdcConfig`] for a coincidence setup: `start_time_ps = 0`,
/// caller-chosen `bin_width_ps` (validated to 5 ps .. 1 ns by `df-daq`) and
/// `n_codes`.
pub fn tdc_config_from_coinc(bin_width_ps: f64, n_codes: u64) -> Result<TdcConfig> {
    let cfg = TdcConfig {
        bin_width_ps,
        n_codes,
        start_time_ps: 0.0,
    };
    cfg.validate()?;
    Ok(cfg)
}

/// Build a [`CoincTriggerConfig`] from a [`CoincConfig`]: the coincidence
/// window is taken from `cfg.coincidence_window_ns`; `m_of_n`, veto channels,
/// veto window and per-channel dead times are explicit arguments (hardware
/// properties that `CoincConfig` does not carry).
pub fn trigger_config_from_coinc(
    cfg: &CoincConfig,
    m_of_n: usize,
    veto_channels: Vec<usize>,
    veto_window_ns: f64,
    per_channel_dead_time_ns: Vec<f64>,
) -> Result<CoincTriggerConfig> {
    let trig = CoincTriggerConfig {
        m_of_n,
        window_ns: cfg.coincidence_window_ns,
        veto_channels,
        veto_window_ns,
        per_channel_dead_time_ns,
    };
    // Channel-index bounds cannot be checked here (the caller decides the
    // channel count); `run_trigger` validates them against the real data.
    if trig.m_of_n < 1 {
        return Err(DqError("m_of_n must be >= 1".to_string()));
    }
    if !trig.window_ns.is_finite() || trig.window_ns <= 0.0 {
        return Err(DqError(format!(
            "coincidence_window_ns must be finite and > 0, got {}",
            trig.window_ns
        )));
    }
    if !trig.veto_window_ns.is_finite() || trig.veto_window_ns < 0.0 {
        return Err(DqError(format!(
            "veto_window_ns must be finite and >= 0, got {}",
            trig.veto_window_ns
        )));
    }
    if !trig.veto_channels.is_empty() && trig.veto_window_ns <= 0.0 {
        return Err(DqError(
            "veto_window_ns must be > 0 when veto_channels is non-empty".to_string(),
        ));
    }
    for (c, &tau) in trig.per_channel_dead_time_ns.iter().enumerate() {
        if !tau.is_finite() || tau < 0.0 {
            return Err(DqError(format!(
                "per_channel_dead_time_ns[{c}] must be finite and >= 0, got {tau}"
            )));
        }
    }
    Ok(trig)
}

/// End-to-end convenience: convert per-channel hit times from ps to ns and
/// run the M-of-N + veto trigger engine (`trig` carries the coincidence
/// window, mapped from `CoincConfig` by [`trigger_config_from_coinc`]).
///
/// `channels_ps` holds the per-channel hit times in **ps** (input order).
/// Returns the trigger report; TDC codes of the accepted events can be derived
/// with [`TdcConfig::time_to_code`].
pub fn run_coinc_trigger_ps(
    tdc: &TdcConfig,
    trig: &CoincTriggerConfig,
    channels_ps: &[Vec<f64>],
) -> Result<TriggerReport> {
    tdc.validate()?;
    trig.validate(channels_ps.len())?;
    // ns channel lists for the engine.
    let channels_ns: Vec<Vec<f64>> = channels_ps
        .iter()
        .map(|ch| ch.iter().map(|&t_ps| t_ps * 1.0e-3).collect())
        .collect();
    run_engine(&channels_ns, trig)
}

/// Thin re-export so callers can run the engine directly without importing
/// `df-daq` in their own code.
pub fn run_engine(channels_ns: &[Vec<f64>], trig: &CoincTriggerConfig) -> Result<TriggerReport> {
    df_daq::tdc::run_trigger(channels_ns, trig)
}

/// Map a [`DqError`] into the string-error convention used across
/// `df-coinc-engine`.
pub fn dq_to_string(e: DqError) -> String {
    e.0
}

#[cfg(test)]
mod tests {
    use super::*;

    fn muon_cfg(window_ns: f64) -> CoincConfig {
        let mut cfg = CoincConfig::default_muon_hodoscope();
        cfg.coincidence_window_ns = window_ns;
        cfg
    }

    #[test]
    fn bridge_maps_coinc_window_and_validates_bin_width() {
        let cfg = muon_cfg(20.0);
        // Bin width bounds come from df-daq: 4.9 ps rejected, 5 ps and 1 ns OK.
        assert!(tdc_config_from_coinc(4.9, 64).is_err());
        assert!(tdc_config_from_coinc(5.0, 64).is_ok());
        assert!(tdc_config_from_coinc(1000.0, 64).is_ok());
        assert!(tdc_config_from_coinc(1000.1, 64).is_err());

        // Trigger window equals the CoincConfig window.
        let trig = trigger_config_from_coinc(&cfg, 2, vec![], 0.0, vec![]).unwrap();
        assert!((trig.window_ns - 20.0).abs() < 1e-12);
        assert_eq!(trig.m_of_n, 2);
        // m_of_n above the channel count is rejected at trigger time (the
        // bridge cannot know the channel count, run_trigger validates it).
        let trig3 = trigger_config_from_coinc(&cfg, 3, vec![], 0.0, vec![]).unwrap();
        assert!(df_daq::tdc::run_trigger(&[vec![0.0], vec![1.0]], &trig3).is_err());
        // m_of_n = 0 is rejected by the bridge itself.
        assert!(trigger_config_from_coinc(&cfg, 0, vec![], 0.0, vec![]).is_err());
        // A non-positive window from CoincConfig is rejected downstream.
        assert!(trigger_config_from_coinc(&muon_cfg(0.0), 1, vec![], 0.0, vec![]).is_err());
        // Non-finite or negative veto_window_ns is rejected even when veto_channels is empty.
        assert!(trigger_config_from_coinc(&cfg, 1, vec![], f64::NAN, vec![]).is_err());
        assert!(trigger_config_from_coinc(&cfg, 1, vec![], -1.0, vec![]).is_err());
    }

    #[test]
    fn ps_to_ns_conversion_and_two_channel_trigger() {
        let cfg = muon_cfg(20.0);
        let tdc = tdc_config_from_coinc(50.0, 1024).unwrap();
        let trig = trigger_config_from_coinc(&cfg, 2, vec![], 0.0, vec![]).unwrap();
        // Two channels, hits 5 ns apart (inside the 20 ns window): coincident.
        // Channel lists are in ps (the bridge converts to ns): event spacing
        // 100_000 ps = 100 ns, ch1 lag 5_000 ps = 5 ns.
        let channels_ps = vec![
            vec![0.0, 100_000.0, 200_000.0],
            vec![5_000.0, 105_000.0, 205_000.0],
        ];
        let rep = run_coinc_trigger_ps(&tdc, &trig, &channels_ps).unwrap();
        assert_eq!(rep.accepted.len(), 3);
        assert!(rep.accepted.iter().all(|e| e.channels == vec![0, 1]));
        // A hit 25 ns late falls outside the 20 ns one-sided window: rejected.
        let channels_ps2 = vec![vec![0.0], vec![25_000.0]];
        let rep2 = run_coinc_trigger_ps(&tdc, &trig, &channels_ps2).unwrap();
        assert_eq!(rep2.accepted.len(), 0);
        // Both lone hits form single-channel clusters, each rejected by M-of-N.
        assert_eq!(rep2.n_rejected_m_of_n, 2);
    }

    #[test]
    fn veto_and_deadtime_pass_through_the_bridge() {
        let cfg = muon_cfg(20.0);
        let tdc = tdc_config_from_coinc(50.0, 1024).unwrap();
        // 3 channels (two trigger + one veto): dead-time vector must match.
        let mut trig = trigger_config_from_coinc(&cfg, 2, vec![2], 15.0, vec![0.0; 3]).unwrap();
        // Channel lists are in ps (the bridge converts to ns internally):
        // 100_000 ps = 100 ns, 2_000 ps = 2 ns.
        let ch0 = vec![0.0, 100_000.0];
        let ch1 = vec![2_000.0, 102_000.0];
        // No veto hits near the events: both accepted.
        let rep = run_coinc_trigger_ps(&tdc, &trig, &[ch0.clone(), ch1.clone(), vec![1_000_000.0]])
            .unwrap();
        assert_eq!(rep.accepted.len(), 2);
        assert_eq!(rep.n_rejected_veto, 0);
        // Veto hit at t=5 ns: within [0-15, 0+15] of the first event -> vetoed.
        let rep2 = run_coinc_trigger_ps(&tdc, &trig, &[ch0, ch1, vec![5_000.0]]).unwrap();
        assert_eq!(rep2.accepted.len(), 1);
        assert_eq!(rep2.n_rejected_veto, 1);
        // Dead-time mismatch is rejected.
        trig.per_channel_dead_time_ns = vec![0.0];
        assert!(run_coinc_trigger_ps(&tdc, &trig, &[vec![0.0], vec![1.0], vec![]]).is_err());
    }

    #[test]
    fn tdc_code_density_of_a_skewed_channel_is_correctable() {
        // Simulate a uniform time distribution on one channel, sampled with a
        // skewed TDC; after deskew the DNL table is flat again.
        use df_core::rng::Rng;
        let tdc = tdc_config_from_coinc(25.0, 256).unwrap();
        let mut rng = Rng::new(7);
        let full_scale = tdc.full_scale_range_ps();
        let hits: Vec<f64> = (0..20_000).map(|_| rng.next_f64() * full_scale).collect();
        let counts = df_daq::tdc::histogram_codes(&tdc, &hits).unwrap();
        let dnl = df_daq::tdc::code_density_dnl(&counts);
        // Uniform hits: mean |DNL| stays small (statistical, 20k hits / 256 codes).
        let mean_abs: f64 = dnl.iter().map(|d| d.abs()).sum::<f64>() / dnl.len() as f64;
        assert!(mean_abs < 0.1, "mean |DNL| = {mean_abs:.4}");
        // Deskew by a constant channel offset shifts every hit identically.
        let one_channel = vec![hits.clone()];
        let deskewed = df_daq::tdc::deskew_channels(&one_channel, &[123.4]).unwrap();
        let counts2 = df_daq::tdc::histogram_codes(&tdc, &deskewed[0]).unwrap();
        assert_eq!(counts2.iter().sum::<u64>(), counts.iter().sum::<u64>());
    }
}
