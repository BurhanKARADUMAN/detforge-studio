use df_catalog::Catalog;
use df_pcb::{parse_netlist, write_netlist, ComponentKind, Schematic};
use df_spice_bridge::{build_spice_deck, generate_pwl_pulse, SpiceSimParams};
use std::path::PathBuf;

fn deck(for_ngspice: bool) -> String {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    let cat = Catalog::load_from_dir(&root.join("library")).expect("catalog");
    let circuit = cat
        .get("circuit.tia_fast_ideal")
        .expect("circuit.tia_fast_ideal");
    let pwl = generate_pwl_pulse(1e-12, 2e-9, 20e-9);
    let params = SpiceSimParams {
        feedback_r_ohm: 1000.0,
        bandwidth_mhz: 200.0,
        temperature_k: 293.15,
        rail_v: 3.3,
        anchor_count: 1,
        seed: 1,
    };
    build_spice_deck(circuit, &pwl, &params, for_ngspice, "out.dat").expect("deck")
}

fn json_roundtrip(s: &Schematic) -> Schematic {
    serde_json::from_str(&serde_json::to_string(s).unwrap()).unwrap()
}

#[test]
fn build_spice_deck_roundtrip_both_flavours() {
    for ng in [true, false] {
        let s1 = parse_netlist(&deck(ng)).expect("parse deck");
        let t2 = write_netlist(&s1);
        let s2 = parse_netlist(&t2).expect("parse written");
        assert_eq!(s1, s2, "structure must survive write/parse (ngspice={ng})");
        assert_eq!(t2, write_netlist(&s2), "writer must be idempotent");
        assert_eq!(s1, json_roundtrip(&s1));
    }
}

#[test]
fn deck_connectivity_is_preserved() {
    let s = parse_netlist(&deck(true)).unwrap();
    assert_eq!(s.components.len(), 4);
    let x = s.component("Xamp").unwrap();
    assert_eq!(x.kind, ComponentKind::Subcircuit);
    assert_eq!(x.subckt.as_deref(), Some("DF_TIA_FAST"));
    let nets: Vec<_> = x.pins.iter().map(|p| p.net.as_str()).collect();
    assert_eq!(nets, ["det_in", "v_out", "0"]);
    assert_eq!(x.pins[0].name, "det_in");
    assert!(x.value.contains("RF=") && x.value.contains("CF=") && x.value.contains("VRAIL="));
    let det_in = s.nets().into_iter().find(|n| n.name == "det_in").unwrap();
    let refs: Vec<_> = det_in.pins.iter().map(|p| p.0.as_str()).collect();
    assert_eq!(refs, ["Vsense", "Xamp"]);
    let sub = s.subckt("DF_TIA_FAST").unwrap();
    assert_eq!(sub.ports, ["det_in", "v_out", "gnd"]);
    assert_eq!(sub.params.len(), 3);
    assert_eq!(sub.components.len(), 11);
    assert_eq!(sub.models.len(), 1);
    // PWL continuation lines were joined into one source spec.
    assert!(s.component("Idet").unwrap().value.starts_with("PWL("));
    assert!(s.directives.iter().any(|d| d.starts_with(".control")));
    assert!(s.validate().is_empty(), "{:?}", s.validate());
}

#[test]
fn errors_are_reported_not_panicked() {
    assert!(parse_netlist("t\nZ1 a b 1\n")
        .unwrap_err()
        .contains("unsupported"));
    assert!(parse_netlist("t\nR1 a\n").unwrap_err().contains("needs 2"));
    assert!(parse_netlist("t\n.subckt A x\nR1 x 0 1\n")
        .unwrap_err()
        .contains("no .ends"));
    assert!(parse_netlist("t\n.ends\n").is_err());
    assert!(parse_netlist("t\n.control\nrun\n").is_err());
    assert!(parse_netlist("").is_ok());
}

#[test]
fn validate_flags_problems() {
    let s = parse_netlist("t\nR1 a b 1k\nR1 b c 1k\nX1 a b nosuch\n").unwrap();
    let v = s.validate().join("|");
    assert!(v.contains("duplicate refdes"));
    assert!(v.contains("no ground"));
    assert!(v.contains("single pin"));
    assert!(v.contains("undefined subckt"));
}
