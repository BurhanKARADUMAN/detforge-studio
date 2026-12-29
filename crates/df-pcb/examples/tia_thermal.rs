//! Runnable example: coupled DC + steady-state thermal simulation of the built-in SiPM + TIA
//! carrier board.
//!
//! All inputs here are illustrative, not measurements, except the convection interval: it is the
//! free-convection range returned by `convection_reference_intervals`, with its source.
//!
//! Run with:
//! `cargo run --release -p df-pcb --example tia_thermal`

use df_pcb::sim::dc::{DcLoad, DcSource, Range};
use df_pcb::sim::thermal::{
    convection_reference_intervals, simulate_thermal, ThermalConfig, ThermalDcNet, ThermalPart,
};
use df_pcb::PcbDoc;

fn main() {
    let doc = PcbDoc::from_tia_carrier(2, true).expect("built-in TIA carrier");
    let h = Range::Interval(convection_reference_intervals()[0].h_w_m2k);
    let cfg = ThermalConfig {
        ambient_c: Some(Range::Interval([22.0, 26.0])),
        convection_top_w_m2k: Some(h),
        convection_bottom_w_m2k: Some(h),
        emissivity_top: Some(Range::Interval([0.80, 0.90])),
        emissivity_bottom: Some(Range::Interval([0.80, 0.90])),
        copper_k_w_mk: Some(Range::Value(385.0)),
        dielectric_k_in_plane_w_mk: Some(Range::Value(0.8)),
        dielectric_k_through_w_mk: Some(Range::Value(0.3)),
        via_plating_mm: Some(Range::Interval([0.020, 0.025])),
        parts: vec![ThermalPart {
            refdes: "X_TIA".into(),
            power_w: Some(Range::Interval([0.15, 0.25])),
            theta_jb_k_w: Some(Range::Value(35.0)),
        }],
        dc_nets: vec![
            ThermalDcNet {
                net: "VCC".into(),
                sources: vec![DcSource {
                    pad: "C_DEC.1".into(),
                    voltage_v: Some(5.0),
                }],
                loads: vec![DcLoad {
                    pad: "X_TIA.VCC".into(),
                    current_a: Some(Range::Interval([0.03, 0.05])),
                }],
                grid_pitch_mm: None,
            },
            ThermalDcNet {
                net: "GND".into(),
                sources: vec![DcSource {
                    pad: "J_BIAS.-".into(),
                    voltage_v: Some(0.0),
                }],
                loads: vec![DcLoad {
                    pad: "X_TIA.VEE".into(),
                    current_a: Some(Range::Interval([-0.05, -0.03])),
                }],
                grid_pitch_mm: None,
            },
        ],
        probe_pads: vec!["D_SIPM.K".into(), "D_SIPM.A".into()],
        ..ThermalConfig::default()
    };
    let r = simulate_thermal(&doc, &cfg).expect("thermal solve");
    println!(
        "Board max T: {:.2} .. {:.2} degC | copper heat: {:.3} .. {:.3} mW | mesh: {}x{}x{} ({:.1} MB)",
        r.max_temp_c[0],
        r.max_temp_c[1],
        1e3 * r.copper_power_w[0],
        1e3 * r.copper_power_w[1],
        r.mesh.nx,
        r.mesh.ny,
        r.mesh.layers,
        r.mesh.memory_estimate_mb,
    );
    for p in &r.parts {
        if p.refdes == "X_TIA" || p.refdes == "D_SIPM" {
            println!(
                "  {:8} board T: {:.2} .. {:.2} degC | max: {:.2} .. {:.2} degC | Tj: {:?}",
                p.refdes,
                p.board_temp_c[0],
                p.board_temp_c[1],
                p.max_temp_c[0],
                p.max_temp_c[1],
                p.junction_temp_c,
            );
        }
    }
    for pr in &r.probes {
        println!(
            "  probe {:10} ({}) T: {:.2} .. {:.2} degC",
            pr.pad, pr.layer, pr.temp_c[0], pr.temp_c[1]
        );
    }
}
