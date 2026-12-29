//! Generic high-speed comparator end-to-end PCB example (UR.2).
//!
//! Generic single-supply use of the Texas Instruments TLV3501 (public datasheet SBOS321, SOIC-8
//! `D` package `TLV3501AID`). The passive values are common textbook choices, not figures quoted
//! from the datasheet:
//! - SMA coaxial input (`J1`) with 49.9 Ohm termination (`R1`); the short 0.35 mm input track is
//!   not impedance-controlled on this 1.6 mm two-layer board
//! - TLV3501 high-speed rail-to-rail comparator (`U1`, SOIC-8: `1=NC`, `2=IN-`, `3=IN+`,
//!   `4=V-`, `5=NC`, `6=OUT`, `7=V+`, `8=SHDN` tied to `GND` for normal operation)
//! - Resistive threshold divider trimmer (`RV1`, 10 kOhm) with reference bypass (`C3`, 100 nF)
//! - Bulk (`C1`, 10 uF) and local high-frequency (`C2`, 100 nF) +5 V supply decoupling (`J2`)
//! - Series output damping resistor (`R2`, 49.9 Ohm) to a 2-pin output header (`J3`)
//! - 50 x 30 mm 2-layer FR-4 board with 4 corner M2.5 NPTH mounting holes, stitching vias,
//!   and a solid bottom-layer `GND` copper pour (`B.Cu`).

use crate::board::standard_2layer_fr4_stackup;
use crate::doc::{
    rect_outline_segments, DocBoard, DocCutout, DocNet, DocNetClass, DocPart, DocRules,
    DocSchLabel, DocSchPin, DocSchSymbol, DocSchWire, DocSchematic, DocStackup, DocThermal,
    DocTrack, DocVia, DocZone, PcbDoc, PCB_DOC_SCHEMA,
};
use crate::doc_library::builtin_doc_footprints;
use crate::erc::ErcPinType;
use crate::placement::BoardSide;
use crate::sch_sync::{write_schematic_nets, SCH_LINK_KEY, SCH_POWER_KEY};
use crate::zone::ZoneFillConfig;
use df_core::DfError;
use serde_json::json;
use std::collections::BTreeMap;

struct PartSpec<'a> {
    id: &'a str,
    sch_id: &'a str,
    refdes: &'a str,
    value: &'a str,
    mpn: &'a str,
    footprint_ref: &'a str,
    pos: [f64; 2],
    rot: f64,
    pad_nets: &'a [(&'a str, &'a str)],
    pin_types: &'a [(&'a str, ErcPinType)],
}

fn make_part(spec: PartSpec<'_>) -> DocPart {
    DocPart {
        id: spec.id.to_string(),
        refdes: spec.refdes.to_string(),
        value: spec.value.to_string(),
        mpn: spec.mpn.to_string(),
        footprint_ref: spec.footprint_ref.to_string(),
        x: spec.pos[0],
        y: spec.pos[1],
        rot: spec.rot,
        side: BoardSide::Top,
        locked: false,
        model3d: None,
        datasheet: None,
        pad_nets: spec
            .pad_nets
            .iter()
            .map(|(k, v)| ((*k).to_string(), (*v).to_string()))
            .collect(),
        pin_types: spec
            .pin_types
            .iter()
            .map(|(k, v)| ((*k).to_string(), *v))
            .collect(),
        extra: BTreeMap::from([(SCH_LINK_KEY.to_string(), json!(spec.sch_id))]),
    }
}

fn sch_pin(num: &str, name: &str, pos: [f64; 2], pin_type: Option<ErcPinType>) -> DocSchPin {
    DocSchPin {
        num: num.to_string(),
        name: name.to_string(),
        x: pos[0],
        y: pos[1],
        net: String::new(),
        pin_type,
        extra: BTreeMap::new(),
    }
}

struct TwoPinSym<'a> {
    id: &'a str,
    refdes: &'a str,
    value: &'a str,
    kind: &'a str,
    fp: &'a str,
    pos: [f64; 2],
    rot: f64,
    pins: (&'a str, &'a str),
}

fn two_pin_symbol(spec: TwoPinSym<'_>) -> DocSchSymbol {
    DocSchSymbol {
        id: spec.id.to_string(),
        refdes: spec.refdes.to_string(),
        value: spec.value.to_string(),
        kind: spec.kind.to_string(),
        footprint_ref: spec.fp.to_string(),
        x: spec.pos[0],
        y: spec.pos[1],
        rot: spec.rot,
        pins: vec![
            sch_pin(spec.pins.0, spec.pins.0, [-5.08, 0.0], None),
            sch_pin(spec.pins.1, spec.pins.1, [5.08, 0.0], None),
        ],
        extra: BTreeMap::new(),
    }
}

fn sch_wire(id: &str, a: [f64; 2], b: [f64; 2]) -> DocSchWire {
    DocSchWire {
        id: id.to_string(),
        net: String::new(),
        a,
        b,
        extra: BTreeMap::new(),
    }
}

fn make_label(id: &str, text: &str, pos: [f64; 2], power: Option<&str>) -> DocSchLabel {
    let mut extra = BTreeMap::new();
    if let Some(style) = power {
        extra.insert(SCH_POWER_KEY.to_string(), json!(style));
    }
    DocSchLabel {
        id: id.to_string(),
        text: text.to_string(),
        x: pos[0],
        y: pos[1],
        rot: 0.0,
        extra,
    }
}

fn net_lbl(id: &str, text: &str, pos: [f64; 2]) -> DocSchLabel {
    make_label(id, text, pos, None)
}

fn pwr_gnd(id: &str, pos: [f64; 2]) -> DocSchLabel {
    make_label(id, "GND", pos, Some("gnd"))
}

fn pwr_vcc(id: &str, pos: [f64; 2]) -> DocSchLabel {
    make_label(id, "VCC_5V", pos, Some("supply"))
}

fn build_schematic() -> DocSchematic {
    let u1_sym = DocSchSymbol {
        id: "sym-u1".to_string(),
        refdes: "U1".to_string(),
        value: "TLV3501".to_string(),
        kind: "SOIC-8_3.9x4.9mm_P1.27mm".to_string(),
        footprint_ref: "SOIC-8_3.9x4.9mm_P1.27mm".to_string(),
        x: 53.34,
        y: 50.80,
        rot: 0.0,
        pins: vec![
            sch_pin("1", "NC", [-5.08, -3.81], Some(ErcPinType::NoConnect)),
            sch_pin("2", "IN-", [-5.08, -1.27], Some(ErcPinType::Input)),
            sch_pin("3", "IN+", [-5.08, 1.27], Some(ErcPinType::Input)),
            sch_pin("4", "V-", [-5.08, 3.81], Some(ErcPinType::PowerIn)),
            sch_pin("5", "NC", [5.08, 3.81], Some(ErcPinType::NoConnect)),
            sch_pin("6", "OUT", [5.08, 1.27], Some(ErcPinType::Output)),
            sch_pin("7", "V+", [5.08, -1.27], Some(ErcPinType::PowerIn)),
            sch_pin("8", "SHDN", [5.08, -3.81], Some(ErcPinType::Input)),
        ],
        extra: BTreeMap::from([("mpn".to_string(), json!("TLV3501AID"))]),
    };

    let rv1_sym = DocSchSymbol {
        id: "sym-rv1".to_string(),
        refdes: "RV1".to_string(),
        value: "10k".to_string(),
        kind: "Trimmer_3Pin_P2.54mm".to_string(),
        footprint_ref: "Trimmer_3Pin_P2.54mm".to_string(),
        x: 20.32,
        y: 25.40,
        rot: 0.0,
        pins: vec![
            sch_pin("1", "1", [-5.08, -2.54], None),
            sch_pin("2", "WIPER", [5.08, 0.0], None),
            sch_pin("3", "3", [-5.08, 2.54], None),
        ],
        extra: BTreeMap::new(),
    };

    let symbols = vec![
        two_pin_symbol(TwoPinSym {
            id: "sym-j1",
            refdes: "J1",
            value: "SMA_IN",
            kind: "SMA_EdgeLaunch_50Ohm",
            fp: "SMA_EdgeLaunch_50Ohm",
            pos: [20.32, 52.07],
            rot: 0.0,
            pins: ("GND", "SIG"),
        }),
        two_pin_symbol(TwoPinSym {
            id: "sym-r1",
            refdes: "R1",
            value: "49.9R",
            kind: "Resistor",
            fp: "R_0603_1608Metric",
            pos: [35.56, 62.23],
            rot: 270.0,
            pins: ("1", "2"),
        }),
        u1_sym,
        rv1_sym,
        two_pin_symbol(TwoPinSym {
            id: "sym-c3",
            refdes: "C3",
            value: "100nF",
            kind: "Capacitor",
            fp: "R_0603_1608Metric",
            pos: [35.56, 35.56],
            rot: 270.0,
            pins: ("1", "2"),
        }),
        two_pin_symbol(TwoPinSym {
            id: "sym-c1",
            refdes: "C1",
            value: "10uF",
            kind: "Capacitor",
            fp: "R_0805_2012Metric",
            pos: [83.82, 27.94],
            rot: 270.0,
            pins: ("1", "2"),
        }),
        two_pin_symbol(TwoPinSym {
            id: "sym-c2",
            refdes: "C2",
            value: "100nF",
            kind: "Capacitor",
            fp: "R_0603_1608Metric",
            pos: [93.98, 27.94],
            rot: 270.0,
            pins: ("1", "2"),
        }),
        two_pin_symbol(TwoPinSym {
            id: "sym-r2",
            refdes: "R2",
            value: "49.9R",
            kind: "Resistor",
            fp: "R_0603_1608Metric",
            pos: [73.66, 52.07],
            rot: 0.0,
            pins: ("1", "2"),
        }),
        two_pin_symbol(TwoPinSym {
            id: "sym-j2",
            refdes: "J2",
            value: "PWR_5V",
            kind: "PinHeader_1x02_P2.54mm",
            fp: "PinHeader_1x02_P2.54mm",
            pos: [68.58, 25.40],
            rot: 0.0,
            pins: ("1", "2"),
        }),
        two_pin_symbol(TwoPinSym {
            id: "sym-j3",
            refdes: "J3",
            value: "OUT",
            kind: "PinHeader_1x02_P2.54mm",
            fp: "PinHeader_1x02_P2.54mm",
            pos: [93.98, 52.07],
            rot: 0.0,
            pins: ("1", "2"),
        }),
    ];

    let wires = vec![
        // SIG_IN: J1.SIG -> U1.3, branch down to R1.1
        sch_wire("wire-1", [25.40, 52.07], [48.26, 52.07]),
        sch_wire("wire-2", [35.56, 52.07], [35.56, 57.15]),
        // V_TH: RV1.2 -> U1.2, branch down to C3.1
        sch_wire("wire-3", [25.40, 25.40], [43.18, 25.40]),
        sch_wire("wire-4", [43.18, 25.40], [43.18, 49.53]),
        sch_wire("wire-5", [43.18, 49.53], [48.26, 49.53]),
        sch_wire("wire-6", [35.56, 25.40], [35.56, 30.48]),
        // short RV1 supply trace keeps the symbol clear of the designator
        sch_wire("wire-14", [15.24, 22.86], [10.16, 22.86]),
        // U1 power & shutdown leads
        sch_wire("wire-7", [48.26, 54.61], [45.72, 54.61]),
        sch_wire("wire-8", [58.42, 49.53], [66.04, 49.53]),
        sch_wire("wire-9", [58.42, 46.99], [60.96, 46.99]),
        sch_wire("wire-12", [60.96, 46.99], [60.96, 40.64]),
        sch_wire("wire-13", [60.96, 40.64], [71.12, 40.64]),
        // COMP_OUT: U1.6 -> R2.1, OUT_CONN: R2.2 -> J3.1
        sch_wire("wire-10", [58.42, 52.07], [68.58, 52.07]),
        sch_wire("wire-11", [78.74, 52.07], [88.90, 52.07]),
    ];

    let labels = vec![
        net_lbl("lbl-sig", "SIG_IN", [30.48, 52.07]),
        net_lbl("lbl-vth", "V_TH", [30.48, 25.40]),
        net_lbl("lbl-out", "COMP_OUT", [60.96, 52.07]),
        net_lbl("lbl-oconn", "OUT_CONN", [80.01, 52.07]),
        // Power symbols: +5V supply & GND
        pwr_gnd("lbl-gnd-j1", [15.24, 52.07]),
        pwr_gnd("lbl-gnd-r1", [35.56, 67.31]),
        pwr_gnd("lbl-gnd-u1v", [45.72, 54.61]),
        pwr_gnd("lbl-gnd-u1s", [71.12, 40.64]),
        pwr_vcc("lbl-vcc-u1", [66.04, 49.53]),
        pwr_vcc("lbl-vcc-rv1", [10.16, 22.86]),
        pwr_gnd("lbl-gnd-rv1", [15.24, 27.94]),
        pwr_gnd("lbl-gnd-c3", [35.56, 40.64]),
        pwr_vcc("lbl-vcc-j2", [63.50, 25.40]),
        pwr_gnd("lbl-gnd-j2", [73.66, 25.40]),
        pwr_vcc("lbl-vcc-c1", [83.82, 22.86]),
        pwr_gnd("lbl-gnd-c1", [83.82, 33.02]),
        pwr_vcc("lbl-vcc-c2", [93.98, 22.86]),
        pwr_gnd("lbl-gnd-c2", [93.98, 33.02]),
        pwr_gnd("lbl-gnd-j3", [99.06, 52.07]),
    ];

    let mut sch = DocSchematic {
        symbols,
        wires,
        labels,
        extra: BTreeMap::new(),
    };
    write_schematic_nets(&mut sch);
    sch
}

const F_CU_TRACKS: &[(&str, f64, [f64; 2], [f64; 2])] = &[
    // SIG_IN (input class, 0.35 mm): J1.SIG -> R1.1 -> U1.3
    ("SIG_IN", 0.35, [6.50, 15.00], [11.365, 15.00]),
    ("SIG_IN", 0.35, [11.365, 15.00], [12.00, 14.365]),
    ("SIG_IN", 0.35, [12.00, 14.365], [22.525, 14.365]),
    // V_TH (0.25 mm): RV1.2 -> C3.1 -> U1.2
    ("V_TH", 0.25, [15.00, 23.00], [15.00, 17.175]),
    ("V_TH", 0.25, [15.00, 17.175], [17.00, 17.175]),
    ("V_TH", 0.25, [17.00, 17.175], [18.54, 15.635]),
    ("V_TH", 0.25, [18.54, 15.635], [22.525, 15.635]),
    // COMP_OUT (0.25 mm): U1.6 -> R2.1
    ("COMP_OUT", 0.25, [27.475, 14.365], [31.31, 14.365]),
    ("COMP_OUT", 0.25, [31.31, 14.365], [33.175, 12.50]),
    // OUT_CONN (0.25 mm): R2.2 -> J3.1
    ("OUT_CONN", 0.25, [34.825, 12.50], [38.00, 12.50]),
    ("OUT_CONN", 0.25, [38.00, 12.50], [39.27, 11.23]),
    ("OUT_CONN", 0.25, [39.27, 11.23], [42.00, 11.23]),
    // VCC_5V (power class, 0.50 mm): J2.1 <-> C1.1 <-> C2.1 <-> U1.7 & RV1.1
    ("VCC_5V", 0.50, [27.475, 15.635], [31.46, 15.635]),
    ("VCC_5V", 0.50, [31.46, 15.635], [33.00, 17.175]),
    ("VCC_5V", 0.50, [33.00, 17.175], [36.50, 17.175]),
    ("VCC_5V", 0.50, [36.50, 17.175], [36.50, 23.00]),
    ("VCC_5V", 0.50, [36.50, 23.00], [39.73, 23.00]),
    ("VCC_5V", 0.50, [36.50, 23.00], [33.95, 23.00]),
    ("VCC_5V", 0.50, [36.50, 23.00], [36.50, 26.50]),
    ("VCC_5V", 0.50, [36.50, 26.50], [12.46, 26.50]),
    ("VCC_5V", 0.50, [12.46, 26.50], [12.46, 23.00]),
    // Short GND F.Cu traces to bottom-plane stitching vias (0.50 mm)
    ("GND", 0.50, [2.50, 15.00], [2.50, 11.50]),
    ("GND", 0.50, [12.00, 12.715], [12.00, 10.50]),
    ("GND", 0.50, [22.525, 13.095], [20.00, 13.095]),
    ("GND", 0.50, [20.00, 13.095], [20.00, 11.00]),
    ("GND", 0.50, [27.475, 16.905], [29.80, 16.905]),
    ("GND", 0.50, [29.80, 16.905], [29.80, 19.20]),
    ("GND", 0.50, [17.00, 18.825], [19.50, 18.825]),
    ("GND", 0.50, [33.00, 18.825], [32.05, 19.775]),
    ("GND", 0.50, [32.05, 19.775], [32.05, 23.00]),
    ("GND", 0.50, [32.05, 23.00], [30.00, 23.00]),
];

fn gnd_via(id: &str, pos: [f64; 2]) -> DocVia {
    DocVia {
        id: id.to_string(),
        net: "GND".to_string(),
        x: pos[0],
        y: pos[1],
        drill: 0.35,
        dia: 0.70,
        from: "F.Cu".to_string(),
        to: "B.Cu".to_string(),
        extra: BTreeMap::new(),
    }
}

/// Builds the validated TLV3501 generic fast comparator `PcbDoc` (`50 x 30 mm`, 2-layer FR-4).
pub fn build_fast_comparator(routed: bool) -> Result<PcbDoc, Vec<DfError>> {
    let stackup_cfg = standard_2layer_fr4_stackup();
    let lib = builtin_doc_footprints();
    let needed = [
        "SMA_EdgeLaunch_50Ohm",
        "R_0603_1608Metric",
        "R_0805_2012Metric",
        "SOIC-8_3.9x4.9mm_P1.27mm",
        "Trimmer_3Pin_P2.54mm",
        "PinHeader_1x02_P2.54mm",
    ];
    let mut footprints = BTreeMap::new();
    for key in needed {
        if let Some(fp) = lib.get(key) {
            footprints.insert(key.to_string(), fp.clone());
        }
    }

    let mut rules = DocRules::default();
    rules.net_classes.insert(
        "power".to_string(),
        DocNetClass {
            description: "5 V supply and ground return".to_string(),
            trace_width_mm: Some(0.50),
            clearance_mm: Some(0.20),
            via_drill_mm: Some(0.35),
            via_dia_mm: Some(0.70),
            diff_pair_gap_mm: None,
            max_voltage_v: None,
            extra: BTreeMap::new(),
        },
    );
    rules.net_classes.insert(
        "input".to_string(),
        DocNetClass {
            description: "SMA input path (not impedance-controlled)".to_string(),
            trace_width_mm: Some(0.35),
            clearance_mm: Some(0.20),
            via_drill_mm: None,
            via_dia_mm: None,
            diff_pair_gap_mm: None,
            max_voltage_v: None,
            extra: BTreeMap::new(),
        },
    );

    let nets = vec![
        DocNet {
            id: "net-1".to_string(),
            name: "GND".to_string(),
            class: "power".to_string(),
            extra: BTreeMap::new(),
        },
        DocNet {
            id: "net-2".to_string(),
            name: "VCC_5V".to_string(),
            class: "power".to_string(),
            extra: BTreeMap::new(),
        },
        DocNet {
            id: "net-3".to_string(),
            name: "SIG_IN".to_string(),
            class: "input".to_string(),
            extra: BTreeMap::new(),
        },
        DocNet {
            id: "net-4".to_string(),
            name: "V_TH".to_string(),
            class: "default".to_string(),
            extra: BTreeMap::new(),
        },
        DocNet {
            id: "net-5".to_string(),
            name: "COMP_OUT".to_string(),
            class: "default".to_string(),
            extra: BTreeMap::new(),
        },
        DocNet {
            id: "net-6".to_string(),
            name: "OUT_CONN".to_string(),
            class: "default".to_string(),
            extra: BTreeMap::new(),
        },
    ];

    let parts = vec![
        make_part(PartSpec {
            id: "part-j1",
            sch_id: "sym-j1",
            refdes: "J1",
            value: "SMA_IN",
            mpn: "",
            footprint_ref: "SMA_EdgeLaunch_50Ohm",
            pos: [4.50, 15.00],
            rot: 180.0,
            pad_nets: &[("SIG", "SIG_IN"), ("GND", "GND")],
            pin_types: &[],
        }),
        make_part(PartSpec {
            id: "part-r1",
            sch_id: "sym-r1",
            refdes: "R1",
            value: "49.9R",
            mpn: "",
            footprint_ref: "R_0603_1608Metric",
            pos: [12.00, 13.54],
            rot: 270.0,
            pad_nets: &[("1", "SIG_IN"), ("2", "GND")],
            pin_types: &[],
        }),
        make_part(PartSpec {
            id: "part-u1",
            sch_id: "sym-u1",
            refdes: "U1",
            value: "TLV3501",
            mpn: "TLV3501AID",
            footprint_ref: "SOIC-8_3.9x4.9mm_P1.27mm",
            pos: [25.00, 15.00],
            rot: 0.0,
            pad_nets: &[
                ("2", "V_TH"),
                ("3", "SIG_IN"),
                ("4", "GND"),
                ("6", "COMP_OUT"),
                ("7", "VCC_5V"),
                ("8", "GND"),
            ],
            pin_types: &[
                ("1", ErcPinType::NoConnect),
                ("2", ErcPinType::Input),
                ("3", ErcPinType::Input),
                ("4", ErcPinType::PowerIn),
                ("5", ErcPinType::NoConnect),
                ("6", ErcPinType::Output),
                ("7", ErcPinType::PowerIn),
                ("8", ErcPinType::Input),
            ],
        }),
        make_part(PartSpec {
            id: "part-rv1",
            sch_id: "sym-rv1",
            refdes: "RV1",
            value: "10k",
            mpn: "",
            footprint_ref: "Trimmer_3Pin_P2.54mm",
            pos: [15.00, 23.00],
            rot: 0.0,
            pad_nets: &[("1", "VCC_5V"), ("2", "V_TH"), ("3", "GND")],
            pin_types: &[],
        }),
        make_part(PartSpec {
            id: "part-c3",
            sch_id: "sym-c3",
            refdes: "C3",
            value: "100nF",
            mpn: "",
            footprint_ref: "R_0603_1608Metric",
            pos: [17.00, 18.00],
            rot: 90.0,
            pad_nets: &[("1", "V_TH"), ("2", "GND")],
            pin_types: &[],
        }),
        make_part(PartSpec {
            id: "part-c1",
            sch_id: "sym-c1",
            refdes: "C1",
            value: "10uF",
            mpn: "",
            footprint_ref: "R_0805_2012Metric",
            pos: [33.00, 23.00],
            rot: 180.0,
            pad_nets: &[("1", "VCC_5V"), ("2", "GND")],
            pin_types: &[],
        }),
        make_part(PartSpec {
            id: "part-c2",
            sch_id: "sym-c2",
            refdes: "C2",
            value: "100nF",
            mpn: "",
            footprint_ref: "R_0603_1608Metric",
            pos: [33.00, 18.00],
            rot: 90.0,
            pad_nets: &[("1", "VCC_5V"), ("2", "GND")],
            pin_types: &[],
        }),
        make_part(PartSpec {
            id: "part-r2",
            sch_id: "sym-r2",
            refdes: "R2",
            value: "49.9R",
            mpn: "",
            footprint_ref: "R_0603_1608Metric",
            pos: [34.00, 12.50],
            rot: 0.0,
            pad_nets: &[("1", "COMP_OUT"), ("2", "OUT_CONN")],
            pin_types: &[],
        }),
        make_part(PartSpec {
            id: "part-j2",
            sch_id: "sym-j2",
            refdes: "J2",
            value: "PWR_5V",
            mpn: "",
            footprint_ref: "PinHeader_1x02_P2.54mm",
            pos: [41.00, 23.00],
            rot: 0.0,
            pad_nets: &[("1", "VCC_5V"), ("2", "GND")],
            pin_types: &[],
        }),
        make_part(PartSpec {
            id: "part-j3",
            sch_id: "sym-j3",
            refdes: "J3",
            value: "OUT",
            mpn: "",
            footprint_ref: "PinHeader_1x02_P2.54mm",
            pos: [42.00, 12.50],
            rot: 90.0,
            pad_nets: &[("1", "OUT_CONN"), ("2", "GND")],
            pin_types: &[],
        }),
    ];

    let (tracks, vias, zones) = if routed {
        let tracks = F_CU_TRACKS
            .iter()
            .enumerate()
            .map(|(i, &(net, width, a, b))| DocTrack {
                id: format!("trk-{}", i + 1),
                net: net.to_string(),
                layer: "F.Cu".to_string(),
                width,
                a,
                b,
                arc_mid: None,
                extra: BTreeMap::new(),
            })
            .collect();
        let vias = vec![
            gnd_via("via-gnd-j1", [2.50, 11.50]),
            gnd_via("via-gnd-r1", [12.00, 10.50]),
            gnd_via("via-gnd-u1a", [20.00, 11.00]),
            gnd_via("via-gnd-u1b", [29.80, 19.20]),
            gnd_via("via-gnd-c3", [19.50, 18.825]),
            gnd_via("via-gnd-c1", [30.00, 23.00]),
        ];
        let zones = vec![DocZone {
            id: "zone-gnd-bot".to_string(),
            net: "GND".to_string(),
            layer: "B.Cu".to_string(),
            // Chamfered corners stay 0.82 mm from the 4 mounting holes (KiCad's default edge
            // clearance is 0.50 mm) and leave no thin copper slivers
            poly: vec![
                [8.00, 1.00],
                [42.00, 1.00],
                [49.00, 8.00],
                [49.00, 22.00],
                [42.00, 29.00],
                [8.00, 29.00],
                [1.00, 22.00],
                [1.00, 8.00],
            ],
            clearance: 0.30,
            min_width: 0.25,
            thermal: DocThermal {
                gap: 0.25,
                spoke: 0.35,
                extra: BTreeMap::new(),
            },
            priority: 0,
            fill: None,
            extra: BTreeMap::new(),
        }];
        (tracks, vias, zones)
    } else {
        (Vec::new(), Vec::new(), Vec::new())
    };

    let mut doc = PcbDoc {
        schema: PCB_DOC_SCHEMA.to_string(),
        name: "TLV3501 Fast Comparator".to_string(),
        board: DocBoard {
            outline: rect_outline_segments([0.0, 0.0], 50.0, 30.0, 0.0),
            cutouts: vec![
                DocCutout::hole("mh-bl", [3.0, 3.0], 2.6, false),
                DocCutout::hole("mh-br", [47.0, 3.0], 2.6, false),
                DocCutout::hole("mh-tr", [47.0, 27.0], 2.6, false),
                DocCutout::hole("mh-tl", [3.0, 27.0], 2.6, false),
            ],
            thickness_mm: stackup_cfg.total_thickness_mm(),
            stackup: DocStackup::from_stackup_config(&stackup_cfg),
            extra: BTreeMap::new(),
        },
        rules,
        nets,
        parts,
        footprints,
        tracks,
        vias,
        zones,
        texts: Vec::new(),
        dims: Vec::new(),
        schematic: build_schematic(),
        drc_waivers: Vec::new(),
        extra: BTreeMap::new(),
    };

    if routed {
        doc.fill_zones(&ZoneFillConfig::default())?;
    }
    doc.validate()?;
    Ok(doc)
}
