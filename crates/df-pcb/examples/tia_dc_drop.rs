//! Runnable example: DC voltage drop on V_BIAS, VCC, and GND of the built-in SiPM + TIA carrier.
//!
//! The currents of this board's parts are not in the repository, so every load draws a unit
//! current of 1 mA. The model is linear: multiply the drop by the real current in mA. Temperature
//! (20 to 60 degC) and barrel plating (0.020 to 0.025 mm) are example inputs, not measurements.
//!
//! Run with (the optional argument is the grid pitch in mm):
//! `cargo run --release -p df-pcb --example tia_dc_drop -- [pitch]`

use df_pcb::sim::dc::{simulate_dc, DcConfig, DcLoad, DcSource, Range};
use df_pcb::PcbDoc;

const UNIT_CURRENT_A: f64 = 1e-3;

/// Net, source pad, load pad, sign of the load current. VCC has no supply connector on this board,
/// so its decoupling capacitor pad is taken as the entry point.
const CASES: [(&str, &str, &str, f64); 3] = [
    ("V_BIAS", "J_BIAS.+", "R_BIAS.1", 1.0),
    ("VCC", "C_DEC.1", "X_TIA.VCC", 1.0),
    ("GND", "J_BIAS.-", "X_TIA.VEE", -1.0),
];

fn main() {
    let pitch = std::env::args()
        .nth(1)
        .map(|a| a.parse().expect("pitch in mm"));
    let doc = PcbDoc::from_tia_carrier(2, true).expect("built-in carrier");
    println!("| net | source -> load | drop at 1 mA [uV] | resistance [mohm] | max J [A/mm^2] | copper heat [nW] | via current [mA] | grid change | current balance |");
    println!("|---|---|---|---|---|---|---|---|---|");
    for (net, source, load, sign) in CASES {
        let cfg = DcConfig {
            net: net.into(),
            sources: vec![DcSource {
                pad: source.into(),
                voltage_v: Some(0.0),
            }],
            loads: vec![DcLoad {
                pad: load.into(),
                current_a: Some(Range::Value(sign * UNIT_CURRENT_A)),
            }],
            temperature_c: Some(Range::Interval([20.0, 60.0])),
            via_plating_mm: Some(Range::Interval([0.020, 0.025])),
            grid_pitch_mm: pitch,
            map_cells: None,
        };
        let r = simulate_dc(&doc, &cfg).expect("DC solve");
        let mut uv = r.loads[0].drop_mv.map(|d| 1e3 * sign * d);
        uv.sort_by(f64::total_cmp);
        let worst = r.cases.last().expect("at least one case");
        let j = worst
            .layers
            .iter()
            .map(|l| l.max_density_a_mm2)
            .fold(0.0, f64::max);
        let vias: Vec<String> = worst
            .vias
            .iter()
            .map(|v| format!("{:.3}", 1e3 * v.current_a))
            .collect();
        println!(
            "| {net} | {source} -> {load} | {:.2} to {:.2} | {:.2} to {:.2} | {j:.3} | {:.2} to {:.2} | {} | {:.1e} | {:.1e} |",
            uv[0],
            uv[1],
            uv[0] * 1e-3 / UNIT_CURRENT_A,
            uv[1] * 1e-3 / UNIT_CURRENT_A,
            1e9 * r.copper_power_w[0],
            1e9 * r.copper_power_w[1],
            if vias.is_empty() { "-".into() } else { vias.join(", ") },
            r.mesh.coarse_grid_change_rel.unwrap_or(f64::NAN),
            worst.current_balance_rel,
        );
        println!(
            "<!-- {} nodes at {:.4} mm, {:.0} MB estimated -->",
            r.mesh.nodes, r.mesh.pitch_mm, r.mesh.memory_estimate_mb
        );
    }
}
