//! End-to-end example: LYSO SiPM + Fast TIA carrier board from placement and A* routing
//! through DRC, parasitic extraction, RS-274X Gerber, Excellon drill, and SVG preview.
//!
//! Run with:
//! `cargo run -p df-pcb --example tia_to_gerber`

use df_pcb::export_tia_carrier_fab_bundle;

fn main() {
    let bundle = export_tia_carrier_fab_bundle().expect("TIA carrier fab bundle failed");
    println!(
        "Board: {}\nRouted nets: {} (unrouted: {})\nDRC passed: {} (errors: {}, warnings: {})\nGerber layers: {:?}\nExcellon drill hits: {}\nBundle SHA-256: {}\nBoard SVG bytes: {}",
        bundle.gerber.board_name,
        bundle.routed.report.routed_nets,
        bundle.routed.report.unrouted_nets,
        bundle.drc.passed(),
        bundle.drc.summary.error_count,
        bundle.drc.summary.warning_count,
        bundle.gerber.gerber_layers.keys().collect::<Vec<_>>(),
        bundle.gerber.drill_hit_count,
        bundle.gerber.bundle_sha256,
        bundle.board_svg.len()
    );
}
