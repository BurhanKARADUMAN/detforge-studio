//! Nötron-gamma karışık alan ayırıcı (PSD).
//!
//! Each source has a prototype pulse shape (EJ-309 = neutron, CLYC = gamma).
//! Events are classified by the L1 distance in the feature space
//! (tail ratio, zero crossing time) to the two prototypes.

use crate::psd;

/// Source of a pulse in the mixed field.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FieldSource {
    Neutron,
    Gamma,
}

/// One classified pulse event.
#[derive(Debug, Clone, PartialEq)]
pub struct FieldEvent {
    pub source: FieldSource,
    pub metrics: psd::PulseShapeMetrics,
}

/// Feature vector of a pulse: (tail ratio, zero crossing time).
pub fn feature(m: &psd::PulseShapeMetrics) -> (f64, f64) {
    (m.tail_ratio(), m.zero_crossing_time)
}

/// Prototype parameters for a source.
pub fn source_params_for(source: FieldSource) -> &'static psd::PulseShapeParams {
    match source {
        FieldSource::Neutron => &psd::EJ309_PARAMS,
        FieldSource::Gamma => &psd::CLYC_PARAMS,
    }
}

/// Metrics of the prototype trace of a source.
pub fn source_metrics(source: FieldSource) -> psd::PulseShapeMetrics {
    let p = source_params_for(source);
    let n = psd::trace_len(p);
    let trace = psd::synthetic_trace(p, n);
    psd::analyze_pulse(&trace, p)
}

/// Classify each event by L1 distance to the prototype features; ties go
/// to the neutron prototype.
pub fn separate(events: &[FieldEvent]) -> Vec<FieldSource> {
    let neutron = source_metrics(FieldSource::Neutron);
    let gamma = source_metrics(FieldSource::Gamma);
    let (n_ratio, n_zc) = feature(&neutron);
    let (g_ratio, g_zc) = feature(&gamma);
    events
        .iter()
        .map(|e| {
            let (ratio, zc) = feature(&e.metrics);
            let d_neutron = (ratio - n_ratio).abs() + (zc - n_zc).abs();
            let d_gamma = (ratio - g_ratio).abs() + (zc - g_zc).abs();
            if d_gamma < d_neutron {
                FieldSource::Gamma
            } else {
                FieldSource::Neutron
            }
        })
        .collect()
}
