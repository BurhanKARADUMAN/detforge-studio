use df_catalog::Catalog;
use df_pcb::{
    export_kicad_pcb, export_tia_carrier_fab_bundle, parse_netlist, render_schematic_svg,
    route_board, sipm_tia_carrier_board, sipm_tia_carrier_placement_template,
    standard_4layer_fr4_stackup, Board, RouterConfig, PCB_GERBER_SCHEMA_VERSION,
};
use df_spice_bridge::{build_spice_deck, generate_pwl_pulse, SpiceSimParams};
use std::path::PathBuf;

#[test]
fn tia_carrier_schematic_to_gerber_excellon_and_svg_pipeline_is_clean() {
    let bundle = export_tia_carrier_fab_bundle().expect("TIA carrier fab bundle");

    // 1. Routing and DRC are clean before fabrication export.
    assert_eq!(bundle.routed.report.unrouted_nets, 0);
    assert!(
        bundle.drc.passed(),
        "DRC must pass cleanly before Gerber export: {:?}",
        bundle.drc.violations
    );

    // 2. Gerber RS-274X grammar checks on all 4 layers.
    assert_eq!(bundle.gerber.schema_version, PCB_GERBER_SCHEMA_VERSION);
    assert_eq!(bundle.gerber.bundle_sha256.len(), 64);
    for layer_name in ["F_Cu.gtl", "B_Cu.gbl", "Edge_Cuts.gm1", "F_SilkS.gto"] {
        let gbr = bundle
            .gerber
            .gerber_layers
            .get(layer_name)
            .unwrap_or_else(|| panic!("missing Gerber layer {layer_name}"));
        assert!(gbr.contains("%FSLAX46Y46*%"), "{layer_name}: format spec");
        assert!(gbr.contains("%MOMM*%"), "{layer_name}: metric units");
        assert!(gbr.contains("%LPD*%"), "{layer_name}: dark polarity");
        assert!(gbr.contains("%ADD10C,"), "{layer_name}: aperture table");
        assert!(
            gbr.contains("D01*") || gbr.contains("D03*"),
            "{layer_name}: draw/flash ops"
        );
        assert!(gbr.trim_end().ends_with("M02*"), "{layer_name}: EOF M02*");
    }

    // 3. Excellon NC drill grammar and exact hit count (vias + circular board holes).
    let drl = &bundle.gerber.excellon_drill;
    assert!(drl.starts_with("M48\n"));
    assert!(drl.contains("METRIC,TZ"));
    assert!(drl.contains("T1C"));
    assert!(drl.contains("\n%\n"));
    assert!(drl.trim_end().ends_with("M30"));
    assert!(bundle.gerber.drill_hit_count >= bundle.routed.vias.len());
    let xy_lines = drl
        .lines()
        .filter(|l| l.starts_with('X') && l.contains('Y'))
        .count();
    assert_eq!(xy_lines, bundle.gerber.drill_hit_count);

    // 4. SVG board preview is well-formed and includes every component refdes and copper groups.
    assert!(bundle.board_svg.starts_with("<svg "));
    assert!(bundle.board_svg.trim_end().ends_with("</svg>"));
    assert!(bundle.board_svg.contains("id=\"F_Cu\""));
    assert!(bundle.board_svg.contains("id=\"B_Cu\""));
    // every copper segment carries its net so a viewer can highlight one net
    assert!(bundle.board_svg.contains("data-net=\"det_in\""));
    for comp in &bundle.placement.components {
        assert!(
            bundle.board_svg.contains(&comp.refdes),
            "board SVG missing refdes {}",
            comp.refdes
        );
    }

    // 5. JSON round-trip of GerberPackage.
    let json = serde_json::to_string(&bundle.gerber).unwrap();
    let back: df_pcb::GerberPackage = serde_json::from_str(&json).unwrap();
    assert_eq!(back, bundle.gerber);
}

#[test]
fn schematic_svg_renders_catalog_tia_circuit_with_all_components() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    let cat = Catalog::load_from_dir(&root.join("library")).expect("load catalog");
    let circuit = cat
        .get("circuit.tia_fast_ideal")
        .expect("circuit.tia_fast_ideal");
    let pwl = generate_pwl_pulse(10e-12, 1.5e-9, 40e-9);
    let params = SpiceSimParams {
        feedback_r_ohm: 1000.0,
        bandwidth_mhz: 150.0,
        temperature_k: 298.15,
        rail_v: 3.3,
        anchor_count: 1,
        seed: 1,
    };
    let deck = build_spice_deck(circuit, &pwl, &params, true, "out.dat").unwrap();
    let sch = parse_netlist(&deck).unwrap();
    let svg = render_schematic_svg(&sch);

    assert!(svg.starts_with("<svg "));
    assert!(svg.trim_end().ends_with("</svg>"));
    for comp in &sch.components {
        assert!(svg.contains(&comp.refdes), "missing {}", comp.refdes);
    }
}

fn assert_balanced_sexpr(text: &str) {
    let mut depth: i32 = 0;
    let mut in_str = false;
    let mut esc = false;
    for ch in text.chars() {
        if in_str {
            if esc {
                esc = false;
            } else if ch == '\\' {
                esc = true;
            } else if ch == '"' {
                in_str = false;
            }
            continue;
        }
        match ch {
            '"' => in_str = true,
            '(' => depth += 1,
            ')' => {
                depth -= 1;
                assert!(depth >= 0, "unbalanced closing parenthesis in KiCad S-expr");
            }
            _ => {}
        }
    }
    assert!(!in_str, "unterminated string literal in KiCad S-expr");
    assert_eq!(depth, 0, "unclosed parentheses in KiCad S-expr");
}

#[test]
fn kicad_pcb_export_is_valid_sexpr_for_2layer_and_4layer_boards() {
    let bundle = export_tia_carrier_fab_bundle().expect("2L bundle");
    let kicad_2l = export_kicad_pcb(&bundle.board, &bundle.placement, &bundle.routed);
    assert_balanced_sexpr(&kicad_2l);
    assert!(kicad_2l.starts_with("(kicad_pcb (version 20221018) (generator \"detforge_studio\")"));
    assert!(kicad_2l.contains("(0 \"F.Cu\" signal)"));
    assert!(kicad_2l.contains("(31 \"B.Cu\" signal)"));
    assert!(!kicad_2l.contains("\"In1.Cu\""));
    assert!(kicad_2l.contains("(layer \"Edge.Cuts\")"));
    assert!(kicad_2l.contains("(segment "));
    assert!(kicad_2l.contains("(via "));
    assert!(kicad_2l.contains("\"det_in\""));
    for comp in &bundle.placement.components {
        assert!(
            kicad_2l.contains(&format!("(fp_text reference \"{}\"", comp.refdes)),
            "KiCad export missing component {}",
            comp.refdes
        );
    }

    // 4-layer carrier must declare In1.Cu and In2.Cu power planes
    let base = sipm_tia_carrier_board().unwrap();
    let mut cfg4 = base.config().clone();
    cfg4.stackup = standard_4layer_fr4_stackup();
    let board4 = Board::new(cfg4).unwrap();
    let placement = sipm_tia_carrier_placement_template().unwrap();
    let mut rcfg = RouterConfig::astar();
    rcfg.routable_layers = vec![0, 3];
    let routed4 = route_board(&board4, &placement, &rcfg).unwrap();
    let kicad_4l = export_kicad_pcb(&board4, &placement, &routed4);
    assert_balanced_sexpr(&kicad_4l);
    assert!(kicad_4l.contains("(1 \"In1.Cu\" power)"));
    assert!(kicad_4l.contains("(2 \"In2.Cu\" power)"));
    assert!(kicad_4l.contains("(layer \"B.Cu\")"));
}
