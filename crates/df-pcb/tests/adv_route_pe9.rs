//! PE.9 verification & property tests for advanced PCB routing:
//! - Differential pair recognition, coupled gap, skew indicator, and via-pair transitions
//! - Push-and-shove routing with automatic fallback to walk-around
//! - Clearance-aware serpentine length tuning
//! - Property-based tests over seeded random 2-layer and 4-layer boards verifying:
//!   1. Zero new DRC clearance or short-circuit violations after every operation
//!   2. Valid `detforge.pcb/v2` schema & geometry after every operation
//!   3. Exact bit-for-bit Undo (`doc_undone == doc_before`) and Redo (`doc_redone == doc_after`)

use df_pcb::{
    apply_diff_pair_route, apply_length_tuning, apply_push_and_shove, detect_diff_pair_mate,
    diff_pair_skew, list_diff_pairs, net_total_length_mm, plan_diff_pair_vias, BoardSide,
    DiffPairRouteConfig, DocFootprint, DocNet, DocNetClass, DocPad, DocPart, DocTrack,
    DocUndoStack, DrcCategory, DrcConfig, DrcViolationKind, LengthTuneConfig, PadKind, PadShape,
    PcbDoc, PushShoveConfig, RouteCornerMode, RouteResolutionKind, ShoveMode,
};
use std::collections::BTreeMap;

/// Deterministic SplitMix64 PRNG for reproducible property tests (zero external crate deps).
struct Rng(u64);

impl Rng {
    fn new(seed: u64) -> Self {
        Self(seed)
    }

    fn next_u64(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    fn unit(&mut self) -> f64 {
        ((self.next_u64() >> 11) as f64) / ((1u64 << 53) as f64)
    }

    fn range(&mut self, lo: f64, hi: f64) -> f64 {
        lo + (hi - lo) * self.unit()
    }

    fn usize_range(&mut self, lo: usize, hi_excl: usize) -> usize {
        if hi_excl <= lo {
            return lo;
        }
        lo + (self.next_u64() as usize) % (hi_excl - lo)
    }
}

fn clearance_and_short_count(doc: &PcbDoc) -> (usize, usize) {
    let cfg = DrcConfig {
        check_placement: false,
        check_floating_copper: false,
        ..DrcConfig::default()
    };
    let report = doc.run_drc(&cfg).expect("DRC must run on valid PcbDoc");
    let clr = report
        .violations
        .iter()
        .filter(|v| v.category == DrcCategory::Clearance)
        .count();
    let shorts = report
        .violations
        .iter()
        .filter(|v| v.kind == DrcViolationKind::ShortCircuit)
        .count();
    (clr, shorts)
}

fn open_net_count(doc: &PcbDoc) -> usize {
    let cfg = DrcConfig {
        check_placement: false,
        check_floating_copper: false,
        ..DrcConfig::default()
    };
    let report = doc.run_drc(&cfg).expect("DRC must run on valid PcbDoc");
    report.summary.open_nets + report.summary.unconnected_nets
}

fn smd_pad_footprint(name: &str, size_mm: f64) -> DocFootprint {
    DocFootprint {
        name: name.to_string(),
        description: "Test SMD pad".to_string(),
        tags: Vec::new(),
        pads: vec![DocPad {
            num: "1".to_string(),
            kind: PadKind::Smd,
            shape: PadShape::Circle,
            x: 0.0,
            y: 0.0,
            rot: 0.0,
            w: size_mm,
            h: size_mm,
            drill: None,
            roundrect_ratio: None,
            layers: vec![
                "F.Cu".to_string(),
                "F.Mask".to_string(),
                "F.Paste".to_string(),
            ],
            extra: BTreeMap::new(),
        }],
        courtyard: None,
        graphics: Vec::new(),
        extra: BTreeMap::new(),
    }
}

fn add_part(doc: &mut PcbDoc, id: &str, refdes: &str, fp_ref: &str, x: f64, y: f64, net: &str) {
    let mut pad_nets = BTreeMap::new();
    if !net.is_empty() {
        pad_nets.insert("1".to_string(), net.to_string());
    }
    doc.parts.push(DocPart {
        id: id.to_string(),
        refdes: refdes.to_string(),
        value: String::new(),
        mpn: String::new(),
        footprint_ref: fp_ref.to_string(),
        x,
        y,
        rot: 0.0,
        side: BoardSide::Top,
        locked: false,
        model3d: None,
        datasheet: None,
        pad_nets,
        pin_types: BTreeMap::new(),
        extra: BTreeMap::new(),
    });
}

fn add_net(doc: &mut PcbDoc, id: &str, name: &str, class: &str) {
    doc.nets.push(DocNet {
        id: id.to_string(),
        name: name.to_string(),
        class: class.to_string(),
        extra: BTreeMap::new(),
    });
}

fn add_track(
    doc: &mut PcbDoc,
    id: &str,
    net: &str,
    layer: &str,
    width: f64,
    a: [f64; 2],
    b: [f64; 2],
) {
    doc.tracks.push(DocTrack {
        id: id.to_string(),
        net: net.to_string(),
        layer: layer.to_string(),
        width,
        a,
        b,
        arc_mid: None,
        extra: BTreeMap::new(),
    });
}

#[test]
fn push_and_shove_displaces_movable_track_and_falls_back_to_walk_around_on_fixed_pad() {
    let mut doc = PcbDoc::new_empty("PE9 Shove & Fallback", 50.0, 35.0, 2).unwrap();
    doc.footprints
        .insert("PAD1".to_string(), smd_pad_footprint("PAD1", 1.0));
    doc.footprints
        .insert("OBS2".to_string(), smd_pad_footprint("OBS2", 2.0));
    add_net(&mut doc, "net-a", "SIG_A", "default");
    add_net(&mut doc, "net-b", "SIG_B", "default");
    add_net(&mut doc, "net-obs", "OBS", "default");

    // SIG_A horizontal route from (6, 15) to (34, 15)
    add_part(&mut doc, "p-a1", "A1", "PAD1", 6.0, 15.0, "SIG_A");
    add_part(&mut doc, "p-a2", "A2", "PAD1", 34.0, 15.0, "SIG_A");

    // Movable foreign track SIG_B with offset pads and a middle horizontal segment along y = 15.0
    add_part(&mut doc, "p-b1", "B1", "PAD1", 14.0, 22.0, "SIG_B");
    add_part(&mut doc, "p-b2", "B2", "PAD1", 24.0, 22.0, "SIG_B");
    add_track(
        &mut doc,
        "trk-b1",
        "SIG_B",
        "F.Cu",
        0.25,
        [14.0, 22.0],
        [14.0, 15.0],
    );
    add_track(
        &mut doc,
        "trk-b2",
        "SIG_B",
        "F.Cu",
        0.25,
        [14.0, 15.0],
        [24.0, 15.0],
    );
    add_track(
        &mut doc,
        "trk-b3",
        "SIG_B",
        "F.Cu",
        0.25,
        [24.0, 15.0],
        [24.0, 22.0],
    );

    doc.validate().unwrap();
    let (clr0, sh0) = clearance_and_short_count(&doc);
    assert_eq!((clr0, sh0), (0, 0), "baseline board must be DRC-clean");

    let mut undo = DocUndoStack::new(doc.clone());
    let cfg = PushShoveConfig::new("SIG_A", "F.Cu");
    let (after_shove, res) =
        apply_push_and_shove(undo.current(), [6.0, 15.0], [34.0, 15.0], &cfg).unwrap();
    assert_eq!(
        res.resolution,
        RouteResolutionKind::Shoved,
        "movable blocking track trk-b2 should be shoved: {res:?}"
    );
    assert!(
        res.shoved_track_ids.iter().any(|id| id == "trk-b2"),
        "expected trk-b2 in shoved_track_ids: {:?}",
        res.shoved_track_ids
    );
    undo.commit("push-and-shove", after_shove.clone());
    assert_eq!(
        clearance_and_short_count(undo.current()),
        (0, 0),
        "zero clearance/short violations allowed after push-and-shove"
    );
    assert_eq!(
        open_net_count(undo.current()),
        0,
        "shoving must preserve SIG_B connectivity while completing SIG_A"
    );

    // Exact Undo & Redo
    assert!(undo.undo());
    assert_eq!(undo.current(), &doc, "undo must restore exact original doc");
    assert!(undo.redo());
    assert_eq!(
        undo.current(),
        &after_shove,
        "redo must restore exact shoved doc"
    );

    // Now test fallback to walk-around when a FIXED pad blocks the path
    let mut fixed_doc = PcbDoc::new_empty("PE9 Walk-Around Fallback", 50.0, 35.0, 2).unwrap();
    fixed_doc
        .footprints
        .insert("PAD1".to_string(), smd_pad_footprint("PAD1", 1.0));
    fixed_doc
        .footprints
        .insert("OBS2".to_string(), smd_pad_footprint("OBS2", 2.0));
    add_net(&mut fixed_doc, "net-a", "SIG_A", "default");
    add_net(&mut fixed_doc, "net-obs", "OBS", "default");
    add_part(&mut fixed_doc, "p-a1", "A1", "PAD1", 6.0, 15.0, "SIG_A");
    add_part(&mut fixed_doc, "p-a2", "A2", "PAD1", 30.0, 15.0, "SIG_A");
    add_part(&mut fixed_doc, "p-obs", "POBS", "OBS2", 18.0, 15.0, "OBS");

    let (after_walk, w_res) =
        apply_push_and_shove(&fixed_doc, [6.0, 15.0], [30.0, 15.0], &cfg).unwrap();
    assert_eq!(
        w_res.resolution,
        RouteResolutionKind::WalkAround,
        "fixed pad obstacle must force fallback to walk-around: {w_res:?}"
    );
    assert!(w_res.shoved_track_ids.is_empty());
    assert_eq!(
        clearance_and_short_count(&after_walk),
        (0, 0),
        "walk-around fallback must produce zero clearance/short violations"
    );
}

#[test]
fn diff_pair_detection_coupled_routing_skew_indicator_and_length_tuning() {
    let mut doc = PcbDoc::new_empty("PE9 DiffPair & Tune", 60.0, 40.0, 2).unwrap();
    doc.rules.net_classes.insert(
        "diff_100".to_string(),
        DocNetClass {
            description: "100 Ohm differential".to_string(),
            trace_width_mm: Some(0.20),
            clearance_mm: Some(0.18),
            via_drill_mm: Some(0.30),
            via_dia_mm: Some(0.60),
            diff_pair_gap_mm: Some(0.22),
            max_voltage_v: None,
            extra: BTreeMap::new(),
        },
    );
    doc.footprints
        .insert("PAD1".to_string(), smd_pad_footprint("PAD1", 0.9));
    add_net(&mut doc, "net-p", "CLK_P", "diff_100");
    add_net(&mut doc, "net-n", "CLK_N", "diff_100");
    add_net(&mut doc, "net-dp", "USB_DP", "default");
    add_net(&mut doc, "net-dn", "USB_DN", "default");
    add_net(&mut doc, "net-plus", "IN+", "default");
    add_net(&mut doc, "net-minus", "IN-", "default");

    let mate = detect_diff_pair_mate(&doc, "CLK_P").expect("CLK_P must match CLK_N");
    assert_eq!(mate.net_p, "CLK_P");
    assert_eq!(mate.net_n, "CLK_N");
    assert!((mate.gap_mm - 0.22).abs() < 1e-6);
    assert!((mate.width_mm - 0.20).abs() < 1e-6);
    assert_eq!(list_diff_pairs(&doc).len(), 3);

    // Place start and end pads for CLK_P / CLK_N with a 90-deg turn so inner/outer skew occurs
    add_part(&mut doc, "p-sp", "SP", "PAD1", 8.0, 12.0, "CLK_P");
    add_part(&mut doc, "p-sn", "SN", "PAD1", 8.0, 10.0, "CLK_N");
    add_part(&mut doc, "p-ep", "EP", "PAD1", 40.0, 24.0, "CLK_P");
    add_part(&mut doc, "p-en", "EN", "PAD1", 40.0, 22.0, "CLK_N");
    doc.validate().unwrap();

    let mut undo = DocUndoStack::new(doc.clone());
    let dp_cfg = DiffPairRouteConfig::new("CLK_P", "CLK_N", "F.Cu");
    let (after_dp, dp_res) = apply_diff_pair_route(
        undo.current(),
        [8.0, 12.0],
        [8.0, 10.0],
        [40.0, 24.0],
        [40.0, 22.0],
        &dp_cfg,
    )
    .unwrap();
    assert_ne!(dp_res.resolution, RouteResolutionKind::Blocked);
    assert!(!dp_res.tracks_p.is_empty() && !dp_res.tracks_n.is_empty());
    assert!(
        dp_res.achieved_min_gap_mm >= 0.18 - 1e-3,
        "diff pair gap violated min clearance: {}",
        dp_res.achieved_min_gap_mm
    );
    assert_eq!(clearance_and_short_count(&after_dp), (0, 0));
    undo.commit("diff-pair", after_dp.clone());

    // Via-pair transition plan must respect via-to-via clearance
    let via_plan = plan_diff_pair_vias(
        undo.current(),
        [25.0, 30.21],
        [25.0, 29.79],
        [1.0, 0.0],
        "CLK_P",
        "CLK_N",
        "F.Cu",
        "B.Cu",
    )
    .expect("diff pair via plan must succeed in open board region");
    assert!(via_plan.center_spacing_mm >= 0.60 + 0.18);

    // Length tune the shorter leg (or add +3.5 mm to CLK_N) to verify accurate meander & 0 violations
    let skew_before = diff_pair_skew(undo.current(), "CLK_P", "CLK_N", 0.10);
    let target_len = skew_before.length_p_mm.max(skew_before.length_n_mm) + 3.0;
    let longest_n = undo
        .current()
        .tracks
        .iter()
        .filter(|t| t.net == "CLK_N" && t.arc_mid.is_none())
        .max_by(|a, b| {
            let la = (a.b[0] - a.a[0]).hypot(a.b[1] - a.a[1]);
            let lb = (b.b[0] - b.a[0]).hypot(b.b[1] - b.a[1]);
            la.total_cmp(&lb)
        })
        .expect("CLK_N must have a straight segment")
        .id
        .clone();

    let tune_cfg = LengthTuneConfig::target(target_len);
    let (after_tune, tune_res) =
        apply_length_tuning(undo.current(), &longest_n, &tune_cfg).unwrap();
    assert!(
        tune_res.applied,
        "length tuning must apply on open straight track"
    );
    assert!(tune_res.bump_count >= 1);
    assert!(
        (net_total_length_mm(&after_tune, "CLK_N") - target_len).abs() < 0.25,
        "tuned length {} should approach target {}",
        tune_res.achieved_net_length_mm,
        target_len
    );
    assert_eq!(clearance_and_short_count(&after_tune), (0, 0));
    assert_eq!(open_net_count(&after_tune), 0);

    undo.commit("length-tune", after_tune.clone());
    assert!(undo.undo());
    assert_eq!(undo.current(), &after_dp);
    assert!(undo.undo());
    assert_eq!(undo.current(), &doc);
    assert!(undo.redo());
    assert!(undo.redo());
    assert_eq!(undo.current(), &after_tune);
}

/// Fully connected `TREE` net: a trunk between two pad legs plus a pad branch that tees into the
/// trunk's interior. Moving or replacing the trunk must never detach the branch.
fn build_tee_board(x_tee: f64, y_trunk: f64) -> PcbDoc {
    let mut doc = PcbDoc::new_empty("PE9 Tee", 50.0, 40.0, 2).unwrap();
    doc.footprints
        .insert("PAD1".to_string(), smd_pad_footprint("PAD1", 0.9));
    add_net(&mut doc, "net-sig", "SIG", "default");
    add_net(&mut doc, "net-dp", "PAIR_P", "default");
    add_net(&mut doc, "net-dn", "PAIR_N", "default");
    add_net(&mut doc, "net-tree", "TREE", "default");
    let (y_top, y_bot) = (y_trunk + 13.0, y_trunk - 9.0);
    add_part(&mut doc, "p-t1", "T1", "PAD1", 10.0, y_top, "TREE");
    add_part(&mut doc, "p-t2", "T2", "PAD1", 40.0, y_top, "TREE");
    add_part(&mut doc, "p-t3", "T3", "PAD1", x_tee, y_bot, "TREE");
    let mut seg = |id: &str, a: [f64; 2], b: [f64; 2]| {
        add_track(&mut doc, id, "TREE", "F.Cu", 0.25, a, b);
    };
    seg("trk-l", [10.0, y_top], [10.0, y_trunk]);
    seg("trk-trunk", [10.0, y_trunk], [40.0, y_trunk]);
    seg("trk-r", [40.0, y_trunk], [40.0, y_top]);
    seg("trk-tee", [x_tee, y_trunk], [x_tee, y_bot]);
    doc.validate().unwrap();
    assert_eq!(clearance_and_short_count(&doc), (0, 0));
    assert_eq!(open_net_count(&doc), 0, "tee board must start connected");
    doc
}

#[test]
fn shoving_never_detaches_branches_teed_into_the_shoved_track() {
    let doc = build_tee_board(14.0, 16.0);
    let cfg = PushShoveConfig::new("SIG", "F.Cu");
    let (after, res) = apply_push_and_shove(&doc, [25.0, 12.0], [25.0, 20.0], &cfg).unwrap();
    assert_eq!(clearance_and_short_count(&after), (0, 0), "{res:?}");
    assert_eq!(open_net_count(&after), 0, "tee branch detached: {res:?}");
}

#[test]
fn property_random_tee_boards_keep_connectivity_and_clearance() {
    let mut rng = Rng::new(0xDE7F_096E_0009_0004);
    let mut changed = [0usize; 3];
    for idx in 0..24 {
        let x_tee = rng.range(13.0, 37.0);
        let y = rng.range(14.0, 20.0);
        let doc = build_tee_board(x_tee, y);
        let x = rng.range(13.0, 37.0);
        let (dy0, dy1) = (rng.range(1.5, 6.0), rng.range(1.5, 6.0));

        let cfg = PushShoveConfig::new("SIG", "F.Cu");
        // Even boards cross the trunk (a shove would have to clear a whole pad leg); odd boards run
        // alongside it, so the trunk can slide along the tee and stay connected.
        let crossing = idx % 2 == 0;
        let (s, e) = if crossing {
            ([x, y - dy0], [x, y + dy1])
        } else {
            ([12.5, y + 0.2], [37.5, y + 0.2])
        };
        let off = if crossing { [0.5, 0.0] } else { [0.0, 0.5] };
        let mate = |p: [f64; 2]| [p[0] + off[0], p[1] + off[1]];
        let (shoved, _) = apply_push_and_shove(&doc, s, e, &cfg).unwrap();

        let dp = DiffPairRouteConfig::new("PAIR_P", "PAIR_N", "F.Cu");
        let (paired, _) = apply_diff_pair_route(&doc, s, mate(s), e, mate(e), &dp).unwrap();

        let tune = LengthTuneConfig {
            max_amplitude_mm: rng.range(1.0, 3.0),
            ..LengthTuneConfig::target(net_total_length_mm(&doc, "TREE") + rng.range(20.0, 60.0))
        };
        let (tuned, _) = apply_length_tuning(&doc, "trk-trunk", &tune).unwrap();

        for (k, (op, after)) in [("shove", shoved), ("pair", paired), ("tune", tuned)]
            .into_iter()
            .enumerate()
        {
            changed[k] += usize::from(after != doc);
            assert_eq!(
                clearance_and_short_count(&after),
                (0, 0),
                "board {idx}: {op}"
            );
            assert_eq!(open_net_count(&after), 0, "board {idx}: {op} cut a net");
        }
    }
    println!("tee boards changed by [shove, pair, tune]: {changed:?} of 24");
    assert!(
        changed[0] >= 12 && changed[1] >= 12,
        "trunk must still slide"
    );
    assert_eq!(changed[2], 24, "tuning must still find room beside the tee");
}

/// Builds a randomized, DRC-clean 2- or 4-layer board with random foreign obstacle pads and
/// movable foreign tracks for property-based verification.
fn build_random_board(rng: &mut Rng, idx: usize) -> PcbDoc {
    let w = rng.range(48.0, 76.0).round();
    let h = rng.range(36.0, 56.0).round();
    let layers = if idx.is_multiple_of(3) { 4 } else { 2 };
    let mut doc = PcbDoc::new_empty(format!("RandBoard-{idx}"), w, h, layers).unwrap();
    doc.footprints
        .insert("PAD1".to_string(), smd_pad_footprint("PAD1", 0.9));
    doc.footprints
        .insert("OBS".to_string(), smd_pad_footprint("OBS", 1.4));

    let gap = (rng.range(0.18, 0.32) * 100.0).round() / 100.0;
    doc.rules.net_classes.insert(
        "diff".to_string(),
        DocNetClass {
            description: "Randomized diff pair".to_string(),
            trace_width_mm: Some(0.20),
            clearance_mm: Some(0.16),
            via_drill_mm: None,
            via_dia_mm: None,
            diff_pair_gap_mm: Some(gap),
            max_voltage_v: None,
            extra: BTreeMap::new(),
        },
    );

    add_net(&mut doc, "net-sig", "SIG", "default");
    add_net(&mut doc, "net-dp", "PAIR_P", "diff");
    add_net(&mut doc, "net-dn", "PAIR_N", "diff");

    // Scatter random obstacle pads in the interior (keeping >= 4 mm spacing from each other)
    let n_obs_pads = rng.usize_range(3, 8);
    let mut placed_pts: Vec<[f64; 2]> = Vec::new();
    for k in 0..n_obs_pads {
        let net_name = format!("OBS_{k}");
        add_net(&mut doc, &format!("net-o-{k}"), &net_name, "default");
        for _ in 0..30 {
            let x = (rng.range(12.0, w - 12.0) * 4.0).round() / 4.0;
            let y = (rng.range(8.0, h - 8.0) * 4.0).round() / 4.0;
            if placed_pts.iter().all(|p| (p[0] - x).hypot(p[1] - y) >= 4.2) {
                placed_pts.push([x, y]);
                add_part(
                    &mut doc,
                    &format!("p-obs-{k}"),
                    &format!("O{k}"),
                    "OBS",
                    x,
                    y,
                    &net_name,
                );
                break;
            }
        }
    }

    // Add 2-4 random existing movable foreign tracks that are DRC-clean against the obstacle pads
    let n_trks = rng.usize_range(2, 5);
    for k in 0..n_trks {
        let net_name = format!("EX_{k}");
        add_net(&mut doc, &format!("net-ex-{k}"), &net_name, "default");
        let layer = if layers == 4 && k % 2 == 1 {
            "B.Cu"
        } else {
            "F.Cu"
        };
        let y = (rng.range(7.0, h - 7.0) * 4.0).round() / 4.0;
        let x0 = (rng.range(10.0, w * 0.45) * 4.0).round() / 4.0;
        let x1 = (rng.range(w * 0.55, w - 10.0) * 4.0).round() / 4.0;
        let mut trial = doc.clone();
        add_track(
            &mut trial,
            &format!("trk-ex-{k}"),
            &net_name,
            layer,
            0.25,
            [x0, y],
            [x1, y],
        );
        if trial.validate().is_ok() && clearance_and_short_count(&trial) == (0, 0) {
            doc = trial;
        }
    }

    doc.validate().unwrap();
    assert_eq!(clearance_and_short_count(&doc), (0, 0));
    doc
}

#[test]
fn property_random_boards_push_shove_zero_new_clearance_violations_and_exact_undo() {
    let mut rng = Rng::new(0xDE7F_096E_0009_0001);
    let mut shoved_hits = 0usize;
    let mut walked_hits = 0usize;
    let mut direct_hits = 0usize;

    for idx in 0..24 {
        let board = build_random_board(&mut rng, idx);
        let json_before = board.to_json().unwrap();
        let (clr_before, sh_before) = clearance_and_short_count(&board);
        let mut undo = DocUndoStack::new(board.clone());

        // Pick a route path crossing the middle of the board (often colliding with EX_* tracks or OBS pads)
        let summary = board.summary();
        let y_a = (rng.range(6.0, summary.height_mm - 6.0) * 4.0).round() / 4.0;
        let y_b = (rng.range(6.0, summary.height_mm - 6.0) * 4.0).round() / 4.0;
        let start = [4.0, y_a];
        let end = [summary.width_mm - 4.0, y_b];

        let cfg = PushShoveConfig {
            net: "SIG".to_string(),
            layer: "F.Cu".to_string(),
            width_mm: Some(0.25),
            posture: (idx % 2) as u8,
            corner_mode: if idx % 4 == 0 {
                RouteCornerMode::Arc
            } else {
                RouteCornerMode::Miter45
            },
            mode: ShoveMode::PushAndShove,
            max_cascade_depth: 3,
        };

        let (after, res) = apply_push_and_shove(undo.current(), start, end, &cfg)
            .expect("push-and-shove must never produce an invalid PcbDoc");
        match res.resolution {
            RouteResolutionKind::Direct => direct_hits += 1,
            RouteResolutionKind::Shoved => shoved_hits += 1,
            RouteResolutionKind::WalkAround => walked_hits += 1,
            RouteResolutionKind::Blocked => {}
        }

        let (clr_after, sh_after) = clearance_and_short_count(&after);
        assert_eq!(
            clr_after, clr_before,
            "board {idx} ({:?}): new clearance violations introduced ({clr_before} -> {clr_after})",
            res.resolution
        );
        assert_eq!(
            sh_after, sh_before,
            "board {idx} ({:?}): new short circuits introduced ({sh_before} -> {sh_after})",
            res.resolution
        );

        undo.commit("route", after.clone());
        if after != board {
            assert!(undo.undo());
            assert_eq!(undo.current(), &board, "board {idx}: undo PcbDoc mismatch");
            assert_eq!(
                undo.current().to_json().unwrap(),
                json_before,
                "board {idx}: undo JSON mismatch"
            );
            assert!(undo.redo());
            assert_eq!(undo.current(), &after, "board {idx}: redo PcbDoc mismatch");
        }
    }

    assert!(
        direct_hits + shoved_hits + walked_hits >= 16,
        "expected most random boards to route cleanly (direct={direct_hits}, shoved={shoved_hits}, walked={walked_hits})"
    );
}

#[test]
fn property_random_boards_diff_pair_zero_new_clearance_violations_and_exact_undo() {
    let mut rng = Rng::new(0xDE7F_096E_0009_0002);
    let mut routed_count = 0usize;

    for idx in 0..20 {
        let board = build_random_board(&mut rng, idx + 100);
        let json_before = board.to_json().unwrap();
        let (clr_before, sh_before) = clearance_and_short_count(&board);
        let mut undo = DocUndoStack::new(board.clone());

        let summary = board.summary();
        let y0 = (rng.range(7.0, summary.height_mm - 9.0) * 4.0).round() / 4.0;
        let y1 = (rng.range(7.0, summary.height_mm - 9.0) * 4.0).round() / 4.0;
        let start_p = [4.0, y0 + 1.0];
        let start_n = [4.0, y0];
        let end_p = [summary.width_mm - 4.0, y1 + 1.0];
        let end_n = [summary.width_mm - 4.0, y1];

        let cfg = DiffPairRouteConfig {
            net_p: "PAIR_P".to_string(),
            net_n: "PAIR_N".to_string(),
            layer: "F.Cu".to_string(),
            width_mm: None,
            gap_mm: None,
            posture: (idx % 2) as u8,
            corner_mode: RouteCornerMode::Miter45,
            mode: ShoveMode::PushAndShove,
            skew_tolerance_mm: 0.15,
        };

        let (after, res) =
            apply_diff_pair_route(undo.current(), start_p, start_n, end_p, end_n, &cfg)
                .expect("diff pair routing must always produce a valid PcbDoc");
        if res.resolution != RouteResolutionKind::Blocked {
            routed_count += 1;
            assert!(
                res.achieved_min_gap_mm >= 0.16 - 1e-3,
                "board {idx}: diff pair gap {} < min clearance",
                res.achieved_min_gap_mm
            );
            assert!(
                (res.skew.delta_mm - (res.skew.length_p_mm - res.skew.length_n_mm)).abs() < 1e-4
            );
        }

        let (clr_after, sh_after) = clearance_and_short_count(&after);
        assert_eq!(
            clr_after, clr_before,
            "board {idx}: diff pair introduced clearance violation ({clr_before} -> {clr_after})"
        );
        assert_eq!(
            sh_after, sh_before,
            "board {idx}: diff pair introduced short circuit ({sh_before} -> {sh_after})"
        );

        undo.commit("diff-pair", after.clone());
        if after != board {
            assert!(undo.undo());
            assert_eq!(undo.current(), &board);
            assert_eq!(undo.current().to_json().unwrap(), json_before);
            assert!(undo.redo());
            assert_eq!(undo.current(), &after);
        }
    }

    assert!(
        routed_count >= 12,
        "expected majority of random boards to route diff pair cleanly, got {routed_count}/20"
    );
}

#[test]
fn property_random_boards_length_tuning_zero_new_clearance_violations_and_exact_undo() {
    let mut rng = Rng::new(0xDE7F_096E_0009_0003);
    let mut tuned_count = 0usize;

    for idx in 0..24 {
        let mut board = build_random_board(&mut rng, idx + 200);
        // Add a clean straight SIG track to tune (retry y positions until DRC-clean)
        let summary = board.summary();
        let mut track_added = false;
        for _ in 0..20 {
            let y = (rng.range(6.0, summary.height_mm - 6.0) * 4.0).round() / 4.0;
            let mut trial = board.clone();
            add_track(
                &mut trial,
                "trk-tune-target",
                "SIG",
                "F.Cu",
                0.25,
                [5.0, y],
                [summary.width_mm - 5.0, y],
            );
            if trial.validate().is_ok() && clearance_and_short_count(&trial) == (0, 0) {
                board = trial;
                track_added = true;
                break;
            }
        }
        if !track_added {
            continue;
        }

        let json_before = board.to_json().unwrap();
        let (clr_before, sh_before) = clearance_and_short_count(&board);
        let orig_len = net_total_length_mm(&board, "SIG");
        let extra = rng.range(1.2, 6.0);
        let cfg = LengthTuneConfig {
            target_length_mm: orig_len + extra,
            max_amplitude_mm: rng.range(1.5, 3.5),
            pitch_mm: rng.range(0.7, 1.2),
            corner_mode: if idx % 3 == 0 {
                RouteCornerMode::Arc
            } else {
                RouteCornerMode::Miter45
            },
            preferred_side: match idx % 3 {
                0 => 0,
                1 => 1,
                _ => -1,
            },
        };

        let mut undo = DocUndoStack::new(board.clone());
        let (after, res) = apply_length_tuning(undo.current(), "trk-tune-target", &cfg)
            .expect("length tuning must always produce a valid PcbDoc");
        if res.applied {
            tuned_count += 1;
            assert!(
                res.added_length_mm > 0.0,
                "board {idx}: applied tune must increase length"
            );
            assert!(
                net_total_length_mm(&after, "SIG") <= cfg.target_length_mm + 0.15,
                "board {idx}: tuned length must not overshoot target significantly"
            );
        }

        let (clr_after, sh_after) = clearance_and_short_count(&after);
        assert_eq!(
            clr_after, clr_before,
            "board {idx}: length tuning introduced clearance violation ({clr_before} -> {clr_after})"
        );
        assert_eq!(
            sh_after, sh_before,
            "board {idx}: length tuning introduced short circuit ({sh_before} -> {sh_after})"
        );

        undo.commit("tune", after.clone());
        if after != board {
            assert!(undo.undo());
            assert_eq!(undo.current(), &board);
            assert_eq!(undo.current().to_json().unwrap(), json_before);
            assert!(undo.redo());
            assert_eq!(undo.current(), &after);
        }
    }

    assert!(
        tuned_count >= 15,
        "expected most random boards to apply length tuning cleanly, got {tuned_count}"
    );
}
