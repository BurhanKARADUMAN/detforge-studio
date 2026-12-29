//! UR.2 end-to-end verification tests for the generic public-datasheet TLV3501 fast comparator
//! board (schematic, placement, routing, bottom GND pour, zero DRC/ERC errors, Gerber X2 +
//! split PTH/NPTH read-back, IPC-D-356A, BOM/CPL, and KiCad round-trip).

use df_pcb::{
    count_doc_drills, detect_easyeda_parts, diff_schematic_pcb, export_doc_bom_csv,
    export_doc_cpl_csv, export_doc_excellon_drill_split, export_doc_gerber_rs274x,
    export_doc_ipc356, export_doc_kicad_mod, export_doc_kicad_pcb, export_doc_kicad_sch,
    export_doc_kicad_sym, import_kicad_mod, import_kicad_pcb, import_kicad_sch, import_kicad_sym,
    normalize_schematic, parse_ipc356, preflight_fab_export, resolve_schematic_nets, run_doc_audit,
    verify_fab_readback, DrcConfig, KicadVersion, PcbDoc, SyncDirection,
};

#[test]
fn tlv3501_comparator_schematic_placement_routing_and_drc_erc_are_clean() {
    let mut doc = PcbDoc::from_fast_comparator(true).expect("build TLV3501 comparator");
    assert_eq!(doc.parts.len(), 10);
    assert_eq!(doc.schematic.symbols.len(), 10);
    assert_eq!(doc.nets.len(), 6);
    assert_eq!(doc.board.cutouts.len(), 4);
    assert_eq!(doc.zones.len(), 1);
    assert!(detect_easyeda_parts(&doc).is_empty());

    // Embedded schematic nets match the drawn wires/labels and agree 100% with the board
    assert!(!normalize_schematic(&mut doc).expect("normalize schematic"));
    let sch_nets = resolve_schematic_nets(&doc.schematic);
    assert!(
        sch_nets.conflicts.is_empty(),
        "schematic net conflicts: {:?}",
        sch_nets.conflicts
    );
    for dir in [SyncDirection::ToPcb, SyncDirection::ToSch] {
        let rep = diff_schematic_pcb(&doc, dir).expect("diff schematic/pcb");
        assert!(
            rep.blockers.is_empty() && rep.warnings.is_empty() && rep.changes.is_empty(),
            "expected zero sync diff in {dir:?}, got {rep:?}"
        );
    }

    // Full DRC + ERC must pass with 0 errors and 0 warnings
    let audit = run_doc_audit(&doc, &DrcConfig::default()).expect("run_doc_audit");
    assert_eq!(
        audit.drc.summary.error_count, 0,
        "DRC errors: {:?}",
        audit.drc.violations
    );
    assert_eq!(
        audit.drc.summary.warning_count, 0,
        "DRC warnings: {:?}",
        audit.drc.violations
    );
    assert_eq!(
        audit.erc.summary.error_count, 0,
        "ERC errors: {:?}",
        audit.erc.violations
    );
    assert_eq!(
        audit.erc.summary.warning_count, 0,
        "ERC warnings: {:?}",
        audit.erc.violations
    );
    assert!(audit.summary.passed);
}

#[test]
fn tlv3501_comparator_fab_package_readback_ipc356_bom_cpl_and_kicad_roundtrip() {
    let doc = PcbDoc::from_fast_comparator(true).expect("build TLV3501 comparator");

    // Preflight: zero DRC errors, zero unsupported fab items, zero EasyEDA exclusions
    let pre = preflight_fab_export(&doc, &DrcConfig::default()).expect("preflight");
    assert!(!pre.has_drc_errors);
    assert_eq!(pre.error_count, 0);
    assert_eq!(pre.warning_count, 0);
    assert!(pre.easyeda_excluded.is_empty());
    assert!(
        pre.fab_unsupported.is_empty(),
        "unexpected unsupported fab items: {:?}",
        pre.fab_unsupported
    );

    // Gerber X2 + split PTH/NPTH Excellon + independent read-back (area <= 0.5%, centroid, drills)
    let gbr = export_doc_gerber_rs274x(&doc).expect("export Gerber X2");
    let drills = export_doc_excellon_drill_split(&doc).expect("export split drills");
    let expected_drills = count_doc_drills(&doc);
    // 6 GND vias + 3 RV1 THT + 2 J2 THT + 2 J3 THT = 13 PTH; 4 M2.5 mounting holes = 4 NPTH
    assert_eq!(expected_drills.pth, 13);
    assert_eq!(expected_drills.npth, 4);
    let readback = verify_fab_readback(
        &doc,
        &gbr.gerber_layers,
        &drills.pth_drill,
        &drills.npth_drill,
    )
    .expect("fabrication read-back must pass");
    assert_eq!(readback.copper.len(), 2);
    assert_eq!((readback.pth_read, readback.npth_read), (13, 4));

    // IPC-D-356A netlist carries every electrical net
    let (ipc_txt, ipc_sum) = export_doc_ipc356(&doc).expect("export IPC-D-356");
    let parsed_ipc = parse_ipc356(&ipc_txt).expect("parse IPC-D-356");
    assert_eq!(parsed_ipc.records.len(), ipc_sum.total_records);
    for net in ["GND", "VCC_5V", "SIG_IN", "V_TH", "COMP_OUT", "OUT_CONN"] {
        assert!(
            parsed_ipc.records.iter().any(|r| r.net == net),
            "IPC-D-356 missing net {net}"
        );
    }

    // BOM and CPL contain all 10 components cleanly
    let bom = export_doc_bom_csv(&doc).expect("BOM");
    assert!(bom.contains("U1,1,TLV3501,SOIC-8_3.9x4.9mm_P1.27mm,TLV3501AID"));
    assert!(bom.contains("RV1,1,10k,Trimmer_3Pin_P2.54mm"));
    let cpl = export_doc_cpl_csv(&doc).expect("CPL");
    assert_eq!(cpl.lines().count(), 11, "header + 10 parts in CPL:\n{cpl}");

    // KiCad 8 & KiCad 7 round-trip across .kicad_pcb, .kicad_sch, .kicad_sym, .kicad_mod
    for ver in [KicadVersion::V8, KicadVersion::V7] {
        let kpcb = export_doc_kicad_pcb(&doc, ver).expect("export .kicad_pcb");
        let imp_pcb = import_kicad_pcb(&kpcb).expect("import .kicad_pcb");
        assert!(
            imp_pcb.unsupported.is_empty(),
            "unexpected unsupported items on .kicad_pcb ({ver:?}): {:?}",
            imp_pcb.unsupported
        );
        assert_eq!(imp_pcb.value.parts.len(), doc.parts.len());
        assert_eq!(imp_pcb.value.tracks.len(), doc.tracks.len());
        assert_eq!(imp_pcb.value.vias.len(), doc.vias.len());
        assert_eq!(imp_pcb.value.zones.len(), doc.zones.len());

        let ksch = export_doc_kicad_sch(&doc, ver).expect("export .kicad_sch");
        let imp_sch = import_kicad_sch(&ksch).expect("import .kicad_sch");
        assert!(
            imp_sch.unsupported.is_empty(),
            "unexpected unsupported items on .kicad_sch ({ver:?}): {:?}",
            imp_sch.unsupported
        );
        assert_eq!(
            resolve_schematic_nets(&imp_sch.value).pins,
            resolve_schematic_nets(&doc.schematic).pins
        );

        let ksym = export_doc_kicad_sym(&doc, ver).expect("export .kicad_sym");
        let imp_sym = import_kicad_sym(&ksym).expect("import .kicad_sym");
        assert!(imp_sym.unsupported.is_empty());

        for fp in doc.footprints.values() {
            let kmod = export_doc_kicad_mod(fp, ver).expect("export .kicad_mod");
            let imp_mod = import_kicad_mod(&kmod).expect("import .kicad_mod");
            assert!(imp_mod.unsupported.is_empty());
            assert_eq!(imp_mod.value.pads.len(), fp.pads.len());
        }
    }
}
