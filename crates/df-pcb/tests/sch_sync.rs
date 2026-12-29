//! Schematic connectivity, numbering and schematic <-> board synchronisation on synthetic circuits.

use df_pcb::{
    annotate_schematic, apply_sync, diff_schematic_pcb, export_doc_kicad_sch, import_kicad_sch,
    normalize_schematic, resolve_schematic_nets, sch_pin_position, symbol_pin_layout, DocSchLabel,
    DocSchPin, DocSchSymbol, DocSchWire, DocSchematic, DocTrack, KicadVersion, PcbDoc,
    SyncChangeKind, SyncDirection, SyncReport, SCH_LINK_KEY, SCH_POWER_KEY,
};
use serde_json::json;
use std::collections::BTreeMap;

const RC: &str = "* RC\nV1 vin 0 DC 5\nR1 vin vout 1k\nR2 vout 0 10k\nC1 vout 0 100p\n.end\n";
const R0603: &str = "R_0603_1608Metric";

fn rc_doc() -> PcbDoc {
    PcbDoc::from_netlist(RC, None, None).expect("synthetic netlist")
}

fn symbol(id: &str, refdes: &str, x: f64, y: f64, rot: f64) -> DocSchSymbol {
    let pins = symbol_pin_layout(2)
        .into_iter()
        .zip(["1", "2"])
        .map(|(at, num)| DocSchPin {
            num: num.into(),
            name: num.into(),
            x: at[0],
            y: at[1],
            net: String::new(),
            pin_type: None,
            extra: BTreeMap::new(),
        });
    DocSchSymbol {
        id: id.into(),
        refdes: refdes.into(),
        value: "1k".into(),
        kind: "Resistor".into(),
        footprint_ref: R0603.into(),
        x,
        y,
        rot,
        pins: pins.collect(),
        extra: BTreeMap::new(),
    }
}

fn wire(id: &str, a: [f64; 2], b: [f64; 2]) -> DocSchWire {
    DocSchWire {
        id: id.into(),
        net: String::new(),
        a,
        b,
        extra: BTreeMap::new(),
    }
}

fn label(id: &str, text: &str, at: [f64; 2]) -> DocSchLabel {
    DocSchLabel {
        id: id.into(),
        text: text.into(),
        x: at[0],
        y: at[1],
        rot: 0.0,
        extra: BTreeMap::new(),
    }
}

fn sheet(symbols: Vec<DocSchSymbol>, wires: Vec<DocSchWire>, labels: Vec<DocSchLabel>) -> PcbDoc {
    let mut doc = PcbDoc::new_empty("Sheet", 60.0, 40.0, 2).unwrap();
    doc.schematic = DocSchematic {
        symbols,
        wires,
        labels,
        extra: BTreeMap::new(),
    };
    doc
}

fn apply_all(doc: &PcbDoc, dir: SyncDirection) -> PcbDoc {
    let report = diff_schematic_pcb(doc, dir).unwrap();
    let ids: Vec<String> = report
        .changes
        .iter()
        .filter(|c| c.blocked.is_none())
        .map(|c| c.id.clone())
        .collect();
    apply_sync(doc, dir, &ids).unwrap()
}

fn kinds(r: &SyncReport) -> Vec<SyncChangeKind> {
    r.changes.iter().map(|c| c.kind).collect()
}

fn clean(doc: &PcbDoc) {
    for dir in [SyncDirection::ToPcb, SyncDirection::ToSch] {
        let r = diff_schematic_pcb(doc, dir).unwrap();
        assert!(r.changes.is_empty() && r.blockers.is_empty(), "{r:?}");
    }
}

#[test]
fn pins_turn_counter_clockwise_on_the_y_down_sheet() {
    // Pin 1 sits left of the origin; turned by 90 degrees counter-clockwise it is below (larger y)
    for (rot, want) in [
        (0.0, [4.92, 20.0]),
        (90.0, [10.0, 25.08]),
        (180.0, [15.08, 20.0]),
        (270.0, [10.0, 14.92]),
        (-90.0, [10.0, 14.92]),
    ] {
        let s = symbol("s", "R1", 10.0, 20.0, rot);
        let got = sch_pin_position(&s, &s.pins[0]);
        assert!(
            (got[0] - want[0]).hypot(got[1] - want[1]) < 1e-9,
            "{rot}: {got:?}"
        );
    }
}

#[test]
fn touching_connects_and_crossing_does_not() {
    // R1.2 = (15.24, 10.16), R2.1 = (35.56, 10.16); a branch meets that wire in its middle
    let doc = sheet(
        vec![
            symbol("a", "R1", 10.16, 10.16, 0.0),
            symbol("b", "R2", 40.64, 10.16, 0.0),
            symbol("c", "R3", 40.64, 30.48, 0.0),
        ],
        vec![
            wire("w1", [15.24, 10.16], [35.56, 10.16]),
            wire("w2", [25.4, 10.16], [25.4, 30.48]),
            wire("w3", [25.4, 30.48], [35.56, 30.48]),
            // Crosses w2 without an end on it
            wire("w4", [20.32, 20.32], [30.48, 20.32]),
        ],
        vec![label("l", "X", [30.48, 20.32])],
    );
    let nets = resolve_schematic_nets(&doc.schematic);
    let want = [["", "Net-(R1-2)"], ["Net-(R1-2)", ""], ["Net-(R1-2)", ""]];
    assert_eq!(nets.pins, want);
    assert_eq!(nets.wires[3], "X");
    assert!(nets.conflicts.is_empty());
}

#[test]
fn equal_labels_join_and_power_symbols_win_over_labels() {
    let mut gnd = label("p", "GND", [5.08, 10.16]);
    gnd.extra.insert(SCH_POWER_KEY.into(), json!("gnd"));
    let doc = sheet(
        vec![
            symbol("a", "R1", 10.16, 10.16, 0.0),
            symbol("b", "R2", 40.64, 10.16, 0.0),
        ],
        Vec::new(),
        vec![
            gnd,
            label("l1", "A_NET", [5.08, 10.16]),
            label("l2", "A_NET", [45.72, 10.16]),
        ],
    );
    let nets = resolve_schematic_nets(&doc.schematic);
    assert_eq!(nets.pins, [["GND", ""], ["", "GND"]]);
    assert_eq!(nets.conflicts, [["A_NET", "GND"]]);
    let r = diff_schematic_pcb(&doc, SyncDirection::ToPcb).unwrap();
    assert_eq!(r.warnings[0].code, "net_conflict");
}

#[test]
fn numbering_fills_gaps_and_keeps_existing_names() {
    let mut doc = sheet(
        vec![
            symbol("a", "R?", 60.0, 10.0, 0.0),
            symbol("b", "R2", 10.0, 10.0, 0.0),
            symbol("c", "R?", 10.0, 40.0, 0.0),
            symbol("d", "R2", 10.0, 70.0, 0.0),
        ],
        Vec::new(),
        Vec::new(),
    );
    let blocked = diff_schematic_pcb(&doc, SyncDirection::ToPcb).unwrap();
    let codes: Vec<&str> = blocked.blockers.iter().map(|b| b.code.as_str()).collect();
    assert_eq!(codes, ["unnumbered", "duplicate"]);
    assert!(blocked.changes.is_empty());

    let names = |d: &PcbDoc| -> Vec<String> {
        let syms = d.schematic.symbols.iter();
        syms.map(|s| s.refdes.clone()).collect()
    };
    assert_eq!(annotate_schematic(&mut doc, false).unwrap(), 3);
    assert_eq!(names(&doc), ["R1", "R2", "R3", "R4"]);
    assert_eq!(annotate_schematic(&mut doc, false).unwrap(), 0);
    annotate_schematic(&mut doc, true).unwrap();
    assert_eq!(names(&doc), ["R2", "R1", "R3", "R4"]);
}

#[test]
fn numbering_never_takes_the_name_of_an_unrelated_board_part() {
    let mut doc = rc_doc();
    // The board keeps R1, but its symbol is gone
    doc.schematic.symbols.retain(|s| s.refdes != "R1");
    doc.schematic
        .symbols
        .push(symbol("new", "R?", 200.0, 200.0, 0.0));
    annotate_schematic(&mut doc, false).unwrap();
    assert_eq!(doc.schematic.symbols.last().unwrap().refdes, "R3");
}

#[test]
fn a_converted_netlist_is_in_sync_and_its_drawing_gives_its_nets() {
    let mut doc = rc_doc();
    clean(&doc);
    let stored: Vec<Vec<String>> = doc
        .schematic
        .symbols
        .iter()
        .map(|s| s.pins.iter().map(|p| p.net.clone()).collect())
        .collect();
    assert_eq!(resolve_schematic_nets(&doc.schematic).pins, stored);
    assert!(!normalize_schematic(&mut doc).unwrap());
}

#[test]
fn stored_nets_of_an_old_drawing_are_kept_by_redrawing() {
    // Older converters joined pins by diagonal wires and put the labels next to the wires
    let mut doc = rc_doc();
    let want = doc.clone();
    doc.schematic.wires.clear();
    doc.schematic.labels.clear();
    doc.schematic.wires.push(wire("w", [0.0, 0.0], [5.0, 5.0]));
    assert!(normalize_schematic(&mut doc).unwrap());
    assert_eq!(
        resolve_schematic_nets(&doc.schematic).pins,
        resolve_schematic_nets(&want.schematic).pins
    );
    clean(&doc);
}

#[test]
fn schematic_builds_a_board_from_nothing() {
    let mut doc = rc_doc();
    doc.parts.clear();
    doc.nets.clear();
    doc.footprints.clear();
    for s in &mut doc.schematic.symbols {
        s.footprint_ref = R0603.into();
    }
    // Pin names must be pads of the package
    for s in &mut doc.schematic.symbols {
        for (p, n) in s.pins.iter_mut().zip(["1", "2"]) {
            p.num = n.into();
        }
    }
    let r = diff_schematic_pcb(&doc, SyncDirection::ToPcb).unwrap();
    assert_eq!(kinds(&r), [SyncChangeKind::Add; 4]);
    let out = apply_all(&doc, SyncDirection::ToPcb);
    assert_eq!(out.parts.len(), 4);
    clean(&out);
    let r1 = out.parts.iter().find(|p| p.refdes == "R1").unwrap();
    assert_eq!(r1.pad_nets["1"], "vin");
    assert_eq!(r1.pad_nets["2"], "vout");
    assert_eq!(r1.extra[SCH_LINK_KEY], json!("sym-2"));
    // New parts wait outside the board and do not overlap
    let edge = out.board.outline.iter().map(|s| s.a[0]).fold(0.0, f64::max);
    for (i, p) in out.parts.iter().enumerate() {
        assert!(p.x > edge);
        for q in &out.parts[i + 1..] {
            assert!((p.x - q.x).hypot(p.y - q.y) > 2.0);
        }
    }
}

#[test]
fn only_approved_changes_are_made() {
    let mut doc = rc_doc();
    for s in &mut doc.schematic.symbols {
        match s.refdes.as_str() {
            "R1" => s.value = "2k2".into(),
            "R2" => s.refdes = "R20".into(),
            _ => {}
        }
    }
    let r = diff_schematic_pcb(&doc, SyncDirection::ToPcb).unwrap();
    assert_eq!(kinds(&r), [SyncChangeKind::Refdes, SyncChangeKind::Value]);
    let value = &r.changes[1];
    assert_eq!((value.from.as_str(), value.to.as_str()), ("1k", "2k2"));

    let out = apply_sync(&doc, SyncDirection::ToPcb, std::slice::from_ref(&value.id)).unwrap();
    let refs: Vec<&str> = out.parts.iter().map(|p| p.refdes.as_str()).collect();
    assert!(refs.contains(&"R2") && !refs.contains(&"R20"));
    assert!(out.parts.iter().any(|p| p.value == "2k2"));
    let left = diff_schematic_pcb(&out, SyncDirection::ToPcb).unwrap();
    assert_eq!(kinds(&left), [SyncChangeKind::Refdes]);

    // An approval of a change that no longer exists is refused
    let err = apply_sync(&out, SyncDirection::ToPcb, std::slice::from_ref(&value.id));
    assert!(err.is_err());
}

#[test]
fn a_renamed_net_takes_its_copper_along() {
    let mut doc = rc_doc();
    doc.tracks.push(DocTrack {
        id: "trk-x".into(),
        net: "vout".into(),
        layer: "F.Cu".into(),
        width: 0.25,
        a: [5.0, 5.0],
        b: [9.0, 5.0],
        arc_mid: None,
        extra: BTreeMap::new(),
    });
    for l in &mut doc.schematic.labels {
        if l.text == "vout" {
            l.text = "FILTERED".into();
        }
    }
    for s in &mut doc.schematic.symbols {
        s.pins.iter_mut().for_each(|p| p.net.clear());
    }
    let r = diff_schematic_pcb(&doc, SyncDirection::ToPcb).unwrap();
    assert_eq!(kinds(&r), [SyncChangeKind::RenameNet]);
    let out = apply_all(&doc, SyncDirection::ToPcb);
    assert_eq!(out.tracks.last().unwrap().net, "FILTERED");
    assert!(out.nets.iter().all(|n| n.name != "vout"));
    clean(&out);
}

#[test]
fn board_changes_go_back_into_the_drawing() {
    let mut doc = rc_doc();
    for p in &mut doc.parts {
        match p.refdes.as_str() {
            "R1" => {
                p.refdes = "R7".into();
                p.value = "4k7".into();
            }
            // C1 moves from vout to vin
            "C1" => {
                for net in p.pad_nets.values_mut().filter(|n| *n == "vout") {
                    *net = "vin".into();
                }
            }
            _ => {}
        }
    }
    let r = diff_schematic_pcb(&doc, SyncDirection::ToSch).unwrap();
    let want = [
        SyncChangeKind::Refdes,
        SyncChangeKind::Value,
        SyncChangeKind::PinNet,
    ];
    assert_eq!(kinds(&r), want);
    let out = apply_all(&doc, SyncDirection::ToSch);
    assert_eq!(out.parts.len(), doc.parts.len());
    assert_eq!(out.tracks, doc.tracks);
    clean(&out);
    let c1 = |d: &PcbDoc| {
        let i = d.schematic.symbols.iter().position(|s| s.refdes == "C1");
        resolve_schematic_nets(&d.schematic).pins[i.unwrap()].clone()
    };
    assert!(c1(&out).contains(&"vin".to_string()));
}

#[test]
fn pulling_one_pin_off_a_shared_wire_keeps_the_others_connected() {
    let mut doc = sheet(
        vec![
            symbol("a", "R1", 10.16, 10.16, 0.0),
            symbol("b", "R2", 40.64, 10.16, 0.0),
            symbol("c", "R3", 40.64, 30.48, 0.0),
        ],
        vec![
            wire("w1", [15.24, 10.16], [35.56, 10.16]),
            wire("w2", [25.4, 10.16], [25.4, 30.48]),
            wire("w3", [25.4, 30.48], [35.56, 30.48]),
        ],
        vec![label("l", "BUS", [25.4, 10.16])],
    );
    doc = apply_all(&doc, SyncDirection::ToPcb);
    clean(&doc);
    let r2 = doc.parts.iter_mut().find(|p| p.refdes == "R2").unwrap();
    r2.pad_nets.remove("1");
    let out = apply_all(&doc, SyncDirection::ToSch);
    let nets = resolve_schematic_nets(&out.schematic);
    assert_eq!(nets.pins, [["", "BUS"], ["", ""], ["BUS", ""]]);
    clean(&out);
}

#[test]
fn a_board_without_schematic_gets_one() {
    let doc = PcbDoc::from_tia_carrier(2, true).unwrap();
    let r = diff_schematic_pcb(&doc, SyncDirection::ToPcb).unwrap();
    assert_eq!(
        r.blockers[0].code, "empty",
        "an empty sheet must not empty the board"
    );
    let out = apply_all(&doc, SyncDirection::ToSch);
    assert_eq!(out.schematic.symbols.len(), doc.parts.len());
    clean(&out);
    for (a, b) in doc.parts.iter().zip(&out.parts) {
        assert_eq!(
            (&a.refdes, &a.pad_nets, a.x, a.y),
            (&b.refdes, &b.pad_nets, b.x, b.y)
        );
    }
}

#[test]
fn removing_works_both_ways_and_locked_parts_stay() {
    let mut doc = rc_doc();
    doc.schematic.symbols.retain(|s| s.refdes != "C1");
    let part = doc.parts.iter_mut().find(|p| p.refdes == "C1").unwrap();
    part.locked = true;
    let r = diff_schematic_pcb(&doc, SyncDirection::ToPcb).unwrap();
    assert_eq!(r.changes[0].blocked.as_deref(), Some("locked"));
    assert!(apply_sync(&doc, SyncDirection::ToPcb, &[r.changes[0].id.clone()]).is_err());
    for p in &mut doc.parts {
        p.locked = false;
    }
    let out = apply_all(&doc, SyncDirection::ToPcb);
    assert_eq!(out.parts.len(), 3);

    let mut doc = rc_doc();
    doc.parts.retain(|p| p.refdes != "C1");
    let before = doc.schematic.wires.len();
    let out = apply_all(&doc, SyncDirection::ToSch);
    assert_eq!(out.schematic.symbols.len(), 3);
    assert_eq!(
        out.schematic.wires.len(),
        before - 2,
        "its two stubs go too"
    );
    clean(&out);
}

#[test]
fn a_symbol_without_package_is_reported_not_guessed() {
    let mut s = symbol("a", "R1", 10.0, 10.0, 0.0);
    s.footprint_ref.clear();
    let mut t = symbol("b", "R2", 40.0, 10.0, 0.0);
    t.footprint_ref = "NOT_A_PACKAGE".into();
    let doc = sheet(vec![s, t], Vec::new(), Vec::new());
    let r = diff_schematic_pcb(&doc, SyncDirection::ToPcb).unwrap();
    let why: Vec<_> = r.changes.iter().map(|c| c.blocked.as_deref()).collect();
    assert_eq!(why, [Some("no_footprint"), Some("unknown_footprint")]);
}

#[test]
fn kicad_round_trip_keeps_turned_symbols_branches_and_power_nets() {
    let mut gnd = label("p", "GND", [10.16, 25.4]);
    gnd.extra.insert(SCH_POWER_KEY.into(), json!("gnd"));
    let doc = sheet(
        vec![
            symbol("a", "R1", 10.16, 20.32, 90.0),
            symbol("b", "R2", 40.64, 15.24, 0.0),
            symbol("c", "R3", 40.64, 30.48, 0.0),
        ],
        vec![
            wire("w1", [10.16, 15.24], [35.56, 15.24]),
            wire("w2", [25.4, 15.24], [25.4, 30.48]),
            wire("w3", [25.4, 30.48], [35.56, 30.48]),
        ],
        vec![gnd],
    );
    let nets = resolve_schematic_nets(&doc.schematic);
    // Pin 1 of the turned R1 is at the bottom, on GND
    assert_eq!(nets.pins[0], ["GND", "Net-(R1-2)"]);
    for v in [KicadVersion::V7, KicadVersion::V8] {
        let text = export_doc_kicad_sch(&doc, v).unwrap();
        assert!(text.contains("(junction (at 25.4000 15.2400)"));
        let back = import_kicad_sch(&text).unwrap().value;
        assert_eq!(resolve_schematic_nets(&back).pins, nets.pins);
        assert_eq!(back.wires.len(), 4, "the branch splits the first wire");
    }
}

#[test]
fn kicad_power_symbols_name_their_net() {
    let src = r##"(kicad_sch (version 20231120) (generator "sentetik")
      (lib_symbols
        (symbol "power:GND" (power) (symbol "GND_1_1" (pin power_in line (at 0 0 270) (length 0) (name "GND" (effects)) (number "1" (effects)))))
        (symbol "power:PWR_FLAG" (power) (symbol "PWR_FLAG_1_1" (pin power_out line (at 0 0 90) (length 0) (name "pwr" (effects)) (number "1" (effects)))))
        (symbol "syn:R" (symbol "R_1_1"
          (pin passive line (at 0 3.81 270) (length 1.27) (name "~" (effects)) (number "1" (effects)))
          (pin input line (at 0 -3.81 90) (length 1.27) (name "~" (effects)) (number "2" (effects))))))
      (symbol (lib_id "syn:R") (at 50.8 50.8 90) (unit 1) (property "Reference" "R1" (at 0 0 0)) (property "Value" "1k" (at 0 0 0)))
      (symbol (lib_id "power:GND") (at 46.99 50.8 0) (unit 1) (property "Reference" "#PWR01" (at 0 0 0)) (property "Value" "GND" (at 0 0 0)))
      (symbol (lib_id "power:PWR_FLAG") (at 46.99 50.8 0) (unit 1) (property "Reference" "#FLG01" (at 0 0 0)) (property "Value" "PWR_FLAG" (at 0 0 0)))
    )"##;
    let got = import_kicad_sch(src).unwrap();
    assert_eq!(got.value.symbols.len(), 1);
    // R1 turned by 90 degrees counter-clockwise has pin 1 on the left
    assert_eq!(got.value.symbols[0].pins[0].net, "GND");
    assert_eq!(got.value.symbols[0].pins[1].net, "");
    assert!(got
        .unsupported
        .iter()
        .any(|u| format!("{u:?}").contains("power_flag")));
}
