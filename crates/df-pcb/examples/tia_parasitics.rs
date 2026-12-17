//! Runnable example: PCB parasitic extraction (trace/via R/L/C) on the LYSO SiPM + Fast TIA
//! carrier board (2-layer vs. 4-layer FR-4), SPICE deck back-annotation, and TIA pulse-shape impact
//! report.
//!
//! Run with:
//! `cargo run -p df-pcb --example tia_parasitics`

use df_catalog::Catalog;
use df_pcb::{
    back_annotate_spice_deck, sipm_tia_parasitic_benchmark, BackAnnotationOptions, LumpedModelKind,
    ParasiticConfig, TiaPulseParams,
};
use df_spice_bridge::{build_spice_deck, generate_pwl_pulse, SpiceSimParams};
use std::path::PathBuf;

fn main() {
    let cfg = ParasiticConfig::default();
    let tia = TiaPulseParams {
        charge_pc: 10.0,
        tau_rise_ns: 1.5,
        tau_fall_ns: 40.0,
        feedback_r_ohm: 1000.0,
        bandwidth_mhz: 150.0,
        sensor_c_pf: 45.0,
        amp_gbw_mhz: Some(1000.0),
        ..TiaPulseParams::default()
    };

    let bench = sipm_tia_parasitic_benchmark(&cfg, &tia)
        .expect("SiPM+TIA 2-layer vs 4-layer parasitic benchmark failed");

    println!("=== 2-Layer FR-4 Carrier ===");
    println!(
        "{}",
        bench.impact_2layer.to_markdown_tr(&bench.extraction_2layer)
    );

    println!("=== 4-Layer FR-4 Carrier ===");
    println!(
        "{}",
        bench.impact_4layer.to_markdown_tr(&bench.extraction_4layer)
    );

    // Back-annotate the extracted 2-layer parasitics into the catalog TIA SPICE deck.
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    let cat = Catalog::load_from_dir(&root.join("library")).expect("load catalog");
    let circuit = cat
        .get("circuit.tia_fast_ideal")
        .expect("circuit.tia_fast_ideal");
    let pwl = generate_pwl_pulse(10e-12, 1.5e-9, 40e-9);
    let spice_params = SpiceSimParams {
        feedback_r_ohm: tia.feedback_r_ohm,
        bandwidth_mhz: tia.bandwidth_mhz,
        temperature_k: 298.15,
        rail_v: tia.rail_v,
        anchor_count: 1,
        seed: 42,
    };
    let base_deck = build_spice_deck(circuit, &pwl, &spice_params, true, "tia_out.dat")
        .expect("build SPICE deck");
    let opts = BackAnnotationOptions {
        lumped_model: LumpedModelKind::Pi,
        include_coupling: true,
        source_shunt_c_pf: tia.sensor_c_pf,
        ..BackAnnotationOptions::default()
    };
    let annotated = back_annotate_spice_deck(&base_deck, &bench.extraction_2layer, &opts)
        .expect("back-annotate SPICE deck");

    println!(
        "=== SPICE Back-Annotation Summary ===\nMatched nets: {:?}\nInjected elements: {}\nDeck SHA-256: {}",
        annotated.matched_nets,
        annotated.injected_elements.len(),
        annotated.deck_sha256
    );
}
