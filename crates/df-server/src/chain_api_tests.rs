use super::*;
use crate::workbench_route;
use std::path::PathBuf;

const AFBR: &str = "broadcom.afbr_s4n44p014m";
const S14160: &str = "hamamatsu.s14160_3050hs";

fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn body(sensor: &str, bias_v: f64) -> Value {
    json!({
        "crystal": { "component_id": "scint.lyso_ce", "size_mm": [2.0, 2.0, 3.0] },
        "sensor": { "component_id": sensor, "bias_v": bias_v, "temperature_k": 293.15 },
        "coupling": { "optical_collection_eff": 0.45 },
        "preamp": { "rf_ohm": 50.0, "bw_mhz": 300.0, "vcc_v": 5.0 },
        "source": { "energy_kev": 511.0, "events": 3000, "seed": 2026 }
    })
}

fn request(sensor: &str, bias_v: f64) -> ChainRequest {
    serde_json::from_value(body(sensor, bias_v)).unwrap()
}

fn post(body: &Value) -> (u16, Value) {
    let r = workbench_route(
        "POST",
        "/api/chain/v1",
        &serde_json::to_vec(body).unwrap(),
        &root(),
    )
    .unwrap();
    (r.code, serde_json::from_slice(&r.body).unwrap())
}

fn chain_config(charge_pc: f64, noise_rms_mv: f64) -> ChainConfig {
    ChainConfig {
        engine: "behavioral".to_string(),
        charge_ch1_pc: charge_pc,
        charge_ch2_pc: charge_pc,
        tau_rise_ns: 1.0,
        tau_decay_ns: 40.0,
        rf_ohm: 50.0,
        bw_mhz: 300.0,
        vcc_v: 5.0,
        noise_rms_mv,
        ..ChainConfig::default()
    }
}

/// Without a board the endpoint returns, bit for bit, what `/api/run` and `/api/spice-chain`
/// compute. The reference study is the shipped example, not the project built by the endpoint.
#[test]
fn without_board_equals_the_existing_engines_exactly() {
    let text =
        std::fs::read_to_string(root().join("examples/lyso_2x2x3_afbr_ctr.dfproj.json")).unwrap();
    let mut example: Value = serde_json::from_str(&text).unwrap();
    example["parameters"]["BW_tia"]["expr"] = json!("300.0");
    example["source"]["events"] = json!(3000);
    example["study"] = json!({ "fidelity": "lod0" });
    let run = crate::handle_run(
        &root(),
        &serde_json::to_vec(&json!({
            "project": example, "lod": "lod0", "spice": "behavioral"
        }))
        .unwrap(),
    )
    .unwrap()
    .report;
    let timing = run.timing.unwrap();

    let (code, v) = post(&body(AFBR, 39.0));
    assert_eq!(code, 200, "{v}");
    let r = &v["result"];
    assert_eq!(
        r["noise_rms"]["value"].as_f64().unwrap(),
        run.analysis.baseline_noise_rms_mv
    );
    assert_eq!(
        r["timing"]["ctr_leading_edge_fwhm"]["value"]
            .as_f64()
            .unwrap(),
        timing.leading_edge.unwrap().ctr_fwhm_ps
    );
    assert_eq!(
        r["timing"]["ctr_cfd_fwhm"]["value"].as_f64().unwrap(),
        timing.cfd.unwrap().ctr_fwhm_ps
    );

    let charge = r["single_cell_charge"]["value"].as_f64().unwrap();
    let gain = run.sensor_operating_point.unwrap().gain;
    assert!((charge / (gain * 1.602_176_634e-7) - 1.0).abs() < 1e-12);
    let chain = run_spice_chain(
        &root(),
        &chain_config(charge, run.analysis.baseline_noise_rms_mv),
    )
    .unwrap();
    assert_eq!(r["single_cell_v"]["value"], json!(chain.v_amp1_mv));
    assert_eq!(r["single_cell_t"]["value"], json!(chain.t_ns));
    assert_eq!(
        r["single_cell_peak"]["value"].as_f64().unwrap(),
        chain.ch1.peak_mv
    );
    assert!(v["board"].is_null() && v["without_board"].is_null());
}

#[test]
fn zero_parasitics_reproduce_the_result_without_board() {
    for (sensor, bias) in [(AFBR, 39.0), (S14160, 40.7)] {
        let req = request(sensor, bias);
        let none = evaluate(&root(), &req, None).unwrap().result;
        let zero = evaluate(&root(), &req, Some(InputParasitics::default())).unwrap();
        // only the provenance texts name the board; every number is the same
        let numbers = |r: &ResultBlock| {
            (
                r.single_cell_t.value.clone(),
                r.single_cell_v.value.clone(),
                [
                    r.single_cell_charge.value,
                    r.single_cell_peak.value,
                    r.rise_time_10_90.value,
                    r.board_delay.value,
                    r.noise_rms.value,
                ],
                r.timing.ctr_leading_edge_fwhm.value,
                r.timing.ctr_cfd_fwhm.value,
                r.timing.leading_edge_threshold.value,
            )
        };
        assert_eq!(numbers(&none), numbers(&zero.result), "{sensor}");
        assert_eq!(Some(none), zero.without_board, "{sensor}");
    }
}

/// `(tau_rise_ns, tau_decay_ns, sensor C in pF)` of the inductance scans.
const SCAN_CASES: [(f64, f64, f64); 3] =
    [(1.0, 40.0, 650.0), (1.5, 45.0, 500.0), (1.0, 15.0, 530.0)];

fn scan_config(tau_rise_ns: f64, tau_decay_ns: f64) -> ChainConfig {
    ChainConfig {
        tau_rise_ns,
        tau_decay_ns,
        ..chain_config(0.4, 0.01)
    }
}

/// Decision K12. The first form of this criterion, "the rise time never falls when L grows" from
/// L = 0 on, contradicts the circuit: the impulse response of `1/(1 + RCs + LCs^2)` has the variance
/// `(RC)^2 - 2LC`, so a small L makes the edge faster. The criterion now holds from the first L
/// that brings the rise time above the value without a board; that L is computed here, as the first
/// upward crossing. L = 0 itself does not count: there the trace resistance alone (RC, no
/// inductance) already puts the rise time a little above that value, before ringing lowers it. The
/// range below it is checked in `small_inductance_steepens_the_edge_as_the_closed_form_says`.
#[test]
fn rise_time_does_not_fall_when_inductance_grows() {
    let (carrier, _, _) = board_parasitics(&PcbSel {
        doc: serde_json::to_value(PcbDoc::from_tia_carrier(2, true).unwrap()).unwrap(),
        input_net: "det_in".to_string(),
    })
    .unwrap();
    for (tau_r, tau_d, c_pf) in SCAN_CASES {
        let base = preamp_pulse(&root(), &scan_config(tau_r, tau_d)).unwrap();
        let rise = |l_nh: f64| {
            let par = InputParasitics {
                r_ohm: 0.05,
                l_nh,
                c_net_pf: 2.0,
            };
            with_board(&base, &par, c_pf).unwrap().rise_ns
        };
        let scan: Vec<(f64, f64)> = (0..=200)
            .map(|k| 0.25 * f64::from(k))
            .map(|l| (l, rise(l)))
            .collect();
        let first = 1 + scan
            .windows(2)
            .position(|w| w[0].1 <= base.rise_ns && w[1].1 > base.rise_ns)
            .expect("the rise time must cross the value without a board");
        let threshold = scan[first].0;
        eprintln!(
            "C {c_pf} pF: threshold {threshold} nH, carrier {} nH",
            carrier.l_nh
        );
        assert!(
            threshold < carrier.l_nh && carrier.l_nh < scan[scan.len() - 1].0,
            "C {c_pf} pF: the built-in board ({} nH) must lie above {threshold} nH",
            carrier.l_nh
        );
        for w in scan[first..].windows(2) {
            assert!(
                w[1].1 >= w[0].1,
                "C {c_pf} pF: L {} -> {} nH, rise {} -> {} ns",
                w[0].0,
                w[1].0,
                w[0].1,
                w[1].1
            );
        }
        assert!(
            scan[scan.len() - 1].1 > 1.5 * base.rise_ns,
            "50 nH must be clearly visible"
        );
    }
}

/// Closed-form board response (underdamped) to the two exponentials of the preamplifier pulse,
/// scaled to the peak of `base`; the pulse starts at t = 0.
fn exact_board_pulse(
    cfg: &ChainConfig,
    base: &Pulse,
    r_ohm: f64,
    l_nh: f64,
    c_pf: f64,
) -> impl Fn(f64) -> f64 {
    let tau_decay = cfg.tau_decay_ns;
    let tau_bw = 1e3 / (2.0 * std::f64::consts::PI * cfg.bw_mhz);
    let tau_rise = cfg.tau_rise_ns.hypot(tau_bw);
    let input = |t: f64| (-t / tau_decay).exp() - (-t / tau_rise).exp();
    let t_peak = (tau_decay / tau_rise).ln() * tau_decay * tau_rise / (tau_decay - tau_rise);
    let scale = base.peak_mv / input(t_peak);
    let (lc, rc) = (l_nh * c_pf * 1e-3, r_ohm * c_pf * 1e-3);
    let (a, w2) = (0.5 * rc / lc, 1.0 / lc);
    let wd = (w2 - a * a).sqrt();
    let one = move |t: f64, tau: f64| {
        let g = 1.0 / (1.0 - rc / tau + lc / (tau * tau));
        let (e0, de0) = (-g, g / tau);
        g * (-t / tau).exp()
            + (-a * t).exp() * (e0 * (wd * t).cos() + (de0 + a * e0) / wd * (wd * t).sin())
    };
    move |t: f64| {
        if t <= 0.0 {
            0.0
        } else {
            scale * (one(t, tau_decay) - one(t, tau_rise))
        }
    }
}

/// Peak and 10-90 % rise time of `f`, sampled every picosecond.
fn exact_shape(f: impl Fn(f64) -> f64) -> (f64, f64) {
    let t: Vec<f64> = (0..=125_000).map(|i| f64::from(i) * 1e-3).collect();
    let v: Vec<f64> = t.iter().map(|&t| f(t)).collect();
    let (peak, rise, _) = shape(&t, &v);
    (peak, rise)
}

/// 0.25-3 nH, where ringing can shorten the rise time: the drop is that of the closed form.
#[test]
fn small_inductance_steepens_the_edge_as_the_closed_form_says() {
    for (tau_r, tau_d, c_pf) in SCAN_CASES {
        let cfg = scan_config(tau_r, tau_d);
        let base = preamp_pulse(&root(), &cfg).unwrap();
        let mut shortened = 0;
        let mut worst = 0.0_f64;
        for k in 1..=12 {
            let l_nh = 0.25 * f64::from(k);
            let par = InputParasitics {
                r_ohm: 0.05,
                l_nh,
                c_net_pf: 0.0,
            };
            let got = with_board(&base, &par, c_pf).unwrap().rise_ns;
            let (_, exact) = exact_shape(exact_board_pulse(&cfg, &base, par.r_ohm, l_nh, c_pf));
            worst = worst.max((got / exact - 1.0).abs());
            assert!(
                (got / exact - 1.0).abs() < 0.01,
                "C {c_pf} pF, L {l_nh} nH: rise {got} vs closed form {exact} ns"
            );
            shortened += i32::from(got < base.rise_ns && exact < base.rise_ns);
        }
        eprintln!(
            "C {c_pf} pF: worst {:.3} %, shortened {shortened}/12",
            100.0 * worst
        );
        assert!(shortened > 0, "C {c_pf} pF: no drop in 0.25-3 nH");
    }
}

/// The response says when ringing makes the edge steeper, and does not sell it as a timing gain.
#[test]
fn ringing_note_appears_only_where_the_board_shortens_the_rise_time() {
    let req = request(AFBR, 39.0);
    for (l_nh, shorter) in [(0.25, true), (14.0, false)] {
        let par = InputParasitics {
            r_ohm: 0.05,
            l_nh,
            c_net_pf: 2.0,
        };
        let v = evaluate(&root(), &req, Some(par)).unwrap();
        let bare = v.without_board.unwrap();
        assert_eq!(
            v.result.rise_time_10_90.value < bare.rise_time_10_90.value,
            shorter,
            "L {l_nh} nH"
        );
        let noted = v.notes.iter().any(|n| {
            n.tr.contains("Çınlama kenarı dikleştiriyor")
                && n.en.contains("Ringing makes the edge steeper")
        });
        assert_eq!(noted, shorter, "L {l_nh} nH");
        if shorter {
            assert_eq!(
                v.result.timing.ctr_leading_edge_fwhm.value,
                bare.timing.ctr_leading_edge_fwhm.value
            );
        }
    }
}

/// Step response of a series RLC circuit, textbook form for each damping regime.
#[test]
fn rlc_step_response_matches_the_closed_form_within_one_percent() {
    let (l_nh, c_pf) = (10.0, 500.0);
    let w0 = 1.0 / (l_nh * c_pf * 1e-3_f64).sqrt();
    let r_critical = 2.0 * (l_nh / (c_pf * 1e-3_f64)).sqrt();
    for zeta in [0.01, 0.3, 1.0, 3.0] {
        let mut t = vec![0.0, 1e-9];
        t.extend((1..=400).map(|i| 0.2 * f64::from(i)));
        let mut x = vec![1.0; t.len()];
        x[0] = 0.0;
        let y = rlc_response(&t, &x, zeta * r_critical, l_nh, c_pf);
        for (t, y) in t.iter().zip(&y) {
            let exact = if zeta < 1.0 {
                let wd = w0 * (1.0_f64 - zeta * zeta).sqrt();
                1.0 - (-zeta * w0 * t).exp() * ((wd * t).cos() + zeta * w0 / wd * (wd * t).sin())
            } else if zeta == 1.0 {
                1.0 - (1.0 + w0 * t) * (-w0 * t).exp()
            } else {
                let q = w0 * (zeta * zeta - 1.0).sqrt();
                let (s1, s2) = (-zeta * w0 + q, -zeta * w0 - q);
                1.0 + (s2 * (s1 * t).exp() - s1 * (s2 * t).exp()) / (s1 - s2)
            };
            assert!(
                (y - exact).abs() < 1e-2,
                "zeta {zeta} t {t}: {y} vs {exact}"
            );
        }
    }
}

/// The whole pulse with a board against the closed-form response to the two exponentials of the
/// preamplifier pulse: waveform, peak and rise time within 1 %.
#[test]
fn board_pulse_matches_the_analytic_rlc_solution_within_one_percent() {
    let cfg = chain_config(0.64, 0.01);
    let base = preamp_pulse(&root(), &cfg).unwrap();
    let c_pf = 650.0;
    for (r_ohm, l_nh) in [(0.05, 2.0), (0.05, 10.0), (0.05, 30.0), (4.0, 10.0)] {
        let par = InputParasitics {
            r_ohm,
            l_nh,
            c_net_pf: 0.0,
        };
        let got = with_board(&base, &par, c_pf).unwrap();
        let exact = exact_board_pulse(&cfg, &base, r_ohm, l_nh, c_pf);
        let (peak, rise) = exact_shape(&exact);

        let worst = got
            .t_ns
            .iter()
            .zip(&got.v_mv)
            .map(|(&t, &v)| (v - exact(t - 15.0)).abs())
            .fold(0.0, f64::max);
        eprintln!(
            "R {r_ohm} L {l_nh}: worst {:.3} %, peak {:.3} %, rise {:.3} %",
            100.0 * worst / peak,
            100.0 * (got.peak_mv / peak - 1.0),
            100.0 * (got.rise_ns / rise - 1.0)
        );
        assert!(worst < 0.01 * peak, "R {r_ohm} L {l_nh}: waveform");
        assert!((got.peak_mv / peak - 1.0).abs() < 0.01, "L {l_nh}: peak");
        assert!((got.rise_ns / rise - 1.0).abs() < 0.01, "L {l_nh}: rise");
    }
}

#[test]
fn board_document_feeds_the_chain_and_every_result_names_unit_source_and_engine() {
    let mut b = body(AFBR, 39.0);
    let doc = PcbDoc::from_tia_carrier(2, true).unwrap();
    b["pcb"] = json!({ "doc": doc, "input_net": "det_in" });
    let (code, v) = post(&b);
    assert_eq!(code, 200, "{v}");
    assert_eq!(v["schema"], CHAIN_SCHEMA);

    // the net values are those of a full extraction of the same board
    let (board, placement, routed) = doc.to_legacy_pipeline().unwrap();
    let full =
        extract_parasitics(&board, &placement, &routed, &ParasiticConfig::default()).unwrap();
    let net = full.net("det_in").unwrap();
    assert!(net.total_l_nh > 0.0);
    assert_eq!(
        v["board"]["inductance"]["value"].as_f64().unwrap(),
        net.total_l_nh
    );
    assert_eq!(
        v["board"]["capacitance"]["value"].as_f64().unwrap(),
        net.total_c_pf
    );
    assert!(
        v["result"]["rise_time_10_90"]["value"].as_f64().unwrap()
            > v["without_board"]["rise_time_10_90"]["value"]
                .as_f64()
                .unwrap()
    );

    let is_quantity = |q: &Value| {
        q.get("value").is_some()
            && ["unit", "engine"]
                .iter()
                .all(|k| q[k].as_str().is_some_and(|s| !s.is_empty()))
            && ["tr", "en"]
                .iter()
                .all(|k| q["source"][k].as_str().is_some_and(|s| !s.is_empty()))
    };
    for part in ["result", "without_board"] {
        for (k, q) in v[part].as_object().unwrap() {
            assert!(k == "timing" || is_quantity(q), "{part}.{k}: {q}");
        }
        for (k, q) in v[part]["timing"].as_object().unwrap() {
            assert!(k == "warning" || is_quantity(q), "{part}.timing.{k}: {q}");
        }
    }
    for (k, q) in v["board"].as_object().unwrap() {
        assert!(
            k == "board_name" || k == "input_net" || is_quantity(q),
            "board.{k}: {q}"
        );
    }
}

#[test]
fn blind_test_warning_is_always_there_and_cannot_be_switched_off() {
    let (code, v) = post(&body(S14160, 40.7));
    assert_eq!(code, 200, "{v}");
    let w = &v["result"]["timing"]["warning"];
    assert_eq!(w["can_be_disabled"], false);
    assert_eq!(w["small_crystal_bias"], "mostly_optimistic");
    for (i, id) in ["KS.1", "KS.4", "KS.6", "KS.9"].iter().enumerate() {
        assert_eq!(w["blind_tests"][i]["id"], *id);
        assert_eq!(w["blind_tests"][i]["status"], "FAIL");
        for lang in ["tr", "en"] {
            let m = w["message"][lang].as_str().unwrap();
            assert!(m.contains(&format!("{id}: FAIL")), "{m}");
        }
    }
    for key in ["warnings", "suppress_warnings", "timing", "warning"] {
        let mut b = body(S14160, 40.7);
        b[key] = json!(false);
        assert_eq!(post(&b).0, 400, "{key} must be rejected");
    }
}

/// The KS.6 entry repeats the recorded comparison (seal opened in KS.7), not numbers of its own.
#[test]
fn ks6_numbers_in_the_warning_match_the_validation_record() {
    let raw = std::fs::read_to_string(root().join("validation/ks6/comparison_ks6.json")).unwrap();
    let v: serde_json::Value = serde_json::from_str(&raw).unwrap();
    let w = blind_test_warning();
    let t = w.blind_tests.iter().find(|t| t.id == "KS.6").unwrap();
    assert_eq!(v["overall"].as_str(), Some(t.status));
    let dev: Vec<f64> = v["points"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|p| p["geom"] == "G2x2x3")
        .map(|p| 100.0 * p["rel_dev"].as_f64().unwrap())
        .collect();
    assert_eq!(dev.len(), t.n_points_2x2x3);
    let lo = dev.iter().copied().fold(f64::INFINITY, f64::min);
    let hi = dev.iter().copied().fold(f64::NEG_INFINITY, f64::max);
    assert!((lo - t.deviation_2x2x3_pct[0]).abs() < 0.06, "{lo}");
    assert!((hi - t.deviation_2x2x3_pct[1]).abs() < 0.06, "{hi}");
}

/// Same for the fourth blind test (locked in KS.9, opened in KS.10); the secondary point is left out.
#[test]
fn ks9_numbers_in_the_warning_match_the_validation_record() {
    let raw = std::fs::read_to_string(root().join("validation/ks9/comparison_ks9.json")).unwrap();
    let v: serde_json::Value = serde_json::from_str(&raw).unwrap();
    let w = blind_test_warning();
    let t = w.blind_tests.iter().find(|t| t.id == "KS.9").unwrap();
    assert_eq!(v["overall"].as_str(), Some(t.status));
    let dev = |long: bool| -> Vec<f64> {
        v["points"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|p| p["in_criteria"] == true && (p["length_group"] == "20mm") == long)
            .map(|p| 100.0 * p["rel_dev"].as_f64().unwrap())
            .collect()
    };
    let range = |d: &[f64]| {
        [
            d.iter().copied().fold(f64::INFINITY, f64::min),
            d.iter().copied().fold(f64::NEG_INFINITY, f64::max),
        ]
    };
    let (short, long) = (dev(false), dev(true));
    assert_eq!((short.len(), long.len()), (t.n_points_2x2x3, 4));
    for (a, b) in range(&short).iter().zip(t.deviation_2x2x3_pct) {
        assert!((a - b).abs() < 0.06, "{a} {b}");
    }
    let r = range(&long).map(f64::round);
    assert_eq!(r, [11.0, 28.0]);
    assert!(w.message.en.contains("11-28 % too high"));
}

/// The warning repeats the recorded KS.1 comparison, not numbers of its own.
#[test]
fn ks1_numbers_in_the_warning_match_the_validation_record() {
    let text = std::fs::read_to_string(root().join("validation/MEASURED_R3.md")).unwrap();
    assert!(text.contains("## KS.3 — KS.1 mührü açıldı (kör sınama adım 2): **FAIL**"));
    let line = text
        .lines()
        .find(|l| l.starts_with("Noktalar (öngörü merkezi / ölçüm, ps; sapma): P1 "))
        .unwrap();
    // P1..P10 are the 2x2x3 mm crystals, P11 is 20 mm long
    let dev: Vec<f64> = line
        .split("(−%")
        .skip(1)
        .take(10)
        .map(|s| {
            let n = s.split(')').next().unwrap().replace(',', ".");
            -n.parse::<f64>().unwrap()
        })
        .collect();
    let ks1 = &blind_test_warning().blind_tests[0];
    assert_eq!(dev.len(), ks1.n_points_2x2x3);
    let lo = dev.iter().copied().fold(f64::INFINITY, f64::min);
    let hi = dev.iter().copied().fold(f64::NEG_INFINITY, f64::max);
    assert_eq!([lo, hi], ks1.deviation_2x2x3_pct);
}

#[test]
fn bad_requests_are_refused_with_the_field_name() {
    let doc = PcbDoc::from_tia_carrier(2, true).unwrap();
    let unrouted = PcbDoc::from_tia_carrier(2, false).unwrap();
    type Edit = Box<dyn Fn(&mut Value)>;
    let cases: Vec<(&str, u16, Edit)> = vec![
        (
            "size_mm",
            400,
            Box::new(|b| b["crystal"]["size_mm"][2] = json!(-1.0)),
        ),
        (
            "bw_mhz",
            400,
            Box::new(|b| b["preamp"]["bw_mhz"] = json!(0.0)),
        ),
        (
            "events",
            400,
            Box::new(|b| b["source"]["events"] = json!(10_000_000)),
        ),
        (
            "coupling",
            400,
            Box::new(|b| {
                b.as_object_mut().unwrap().remove("coupling");
            }),
        ),
        (
            "crystal.component_id",
            422,
            Box::new(|b| {
                b["crystal"]["component_id"] = json!(AFBR);
            }),
        ),
        (
            "sensor.component_id",
            422,
            Box::new(|b| {
                b["sensor"]["component_id"] = json!("hamamatsu.r9880u_110");
            }),
        ),
        (
            "sensor.bias_v",
            422,
            Box::new(|b| b["sensor"]["bias_v"] = json!(20.0)),
        ),
        (
            "pcb.input_net",
            422,
            Box::new(move |b| {
                b["pcb"] = json!({ "doc": doc, "input_net": "no_such_net" });
            }),
        ),
        (
            "pcb.input_net",
            422,
            Box::new(move |b| {
                b["pcb"] = json!({ "doc": unrouted, "input_net": "det_in" });
            }),
        ),
    ];
    for (field, code, edit) in cases {
        let mut b = body(AFBR, 39.0);
        edit(&mut b);
        let (got, v) = post(&b);
        assert_eq!(got, code, "{field}: {v}");
        assert!(v.to_string().contains(field), "{field}: {v}");
    }
}

#[test]
fn with_board_handles_zero_amplitude_waveform_without_nan_or_inf() {
    let p = Pulse {
        t_ns: vec![0.0, 1.0, 2.0, 3.0],
        v_mv: vec![0.0; 4],
        peak_mv: 0.0,
        rise_ns: 0.0,
        t50_ns: 0.0,
    };
    let par = InputParasitics {
        r_ohm: 0.5,
        l_nh: 10.0,
        c_net_pf: 2.0,
    };
    let out = with_board(&p, &par, 500.0).unwrap();
    assert_eq!(out.peak_mv, 0.0);
    assert!(out.peak_mv.is_finite());
    assert!(out.rise_ns.is_finite());
    assert!(out.t50_ns.is_finite());
    assert!(out.v_mv.iter().all(|&v| v == 0.0));
}

#[test]
fn with_board_rejects_non_finite_inputs_and_overflowing_peak() {
    let valid_p = Pulse {
        t_ns: vec![0.0, 1.0, 2.0, 3.0],
        v_mv: vec![0.0, 1.0, 2.0, 1.0],
        peak_mv: 2.0,
        rise_ns: 1.0,
        t50_ns: 1.0,
    };
    let valid_par = InputParasitics {
        r_ohm: 0.5,
        l_nh: 10.0,
        c_net_pf: 2.0,
    };

    let mut nan_peak = valid_p.clone();
    nan_peak.peak_mv = f64::NAN;
    assert_eq!(with_board(&nan_peak, &valid_par, 500.0).unwrap_err().0, 422);

    let mut inf_peak = valid_p.clone();
    inf_peak.peak_mv = f64::INFINITY;
    assert_eq!(with_board(&inf_peak, &valid_par, 500.0).unwrap_err().0, 422);

    let mut nan_wave = valid_p.clone();
    nan_wave.v_mv[1] = f64::NAN;
    assert_eq!(with_board(&nan_wave, &valid_par, 500.0).unwrap_err().0, 422);

    let nan_par = InputParasitics {
        l_nh: f64::NAN,
        ..valid_par
    };
    assert_eq!(with_board(&valid_p, &nan_par, 500.0).unwrap_err().0, 422);
    let inf_c = with_board(&valid_p, &valid_par, f64::INFINITY).unwrap_err();
    assert_eq!(inf_c.0, 422);

    let neg_par = InputParasitics {
        r_ohm: -1.0,
        ..valid_par
    };
    assert_eq!(with_board(&valid_p, &neg_par, 500.0).unwrap_err().0, 422);

    // Underdamped step overshoot gives peak_out > peak_in, overflowing f64::MAX * ratio.
    let t_ns: Vec<f64> = (0..=40).map(f64::from).collect();
    let mut v_mv = vec![1.0; t_ns.len()];
    v_mv[0] = 0.0;
    let huge = Pulse {
        t_ns,
        v_mv,
        peak_mv: f64::MAX,
        rise_ns: 1.0,
        t50_ns: 0.5,
    };
    let underdamped = InputParasitics {
        r_ohm: 0.05,
        l_nh: 10.0,
        c_net_pf: 0.0,
    };
    assert_eq!(with_board(&huge, &underdamped, 500.0).unwrap_err().0, 422);
}

#[test]
fn equivalent_tau_rise_rejects_non_positive_or_non_finite_tau_rise() {
    for bad_tau in [0.0, -1.0, f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
        let mut cfg = scan_config(1.0, 40.0);
        cfg.tau_rise_ns = bad_tau;
        let (code, errs) = equivalent_tau_rise(&root(), &cfg, 5.0).unwrap_err();
        assert_eq!(code, 422, "tau_rise_ns={bad_tau}");
        assert!(
            errs.iter().any(|e| e.to_string().contains("tau_rise_ns")),
            "tau_rise_ns={bad_tau}: {errs:?}"
        );
    }
}

#[test]
fn equivalent_tau_rise_rejects_non_finite_or_shorter_target_instead_of_clamping() {
    let cfg = scan_config(1.0, 40.0);
    let base = preamp_pulse(&root(), &cfg).unwrap();
    for bad_target in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY, 0.0, -0.5] {
        let (code, _) = equivalent_tau_rise(&root(), &cfg, bad_target).unwrap_err();
        assert_eq!(code, 422, "target_ns={bad_target}");
    }
    let shorter = equivalent_tau_rise(&root(), &cfg, base.rise_ns * 0.5).unwrap_err();
    assert_eq!(shorter.0, 422);

    let exact = equivalent_tau_rise(&root(), &cfg, base.rise_ns).unwrap();
    assert_eq!(exact, cfg.tau_rise_ns);

    let target = base.rise_ns * 1.5;
    let tau = equivalent_tau_rise(&root(), &cfg, target).unwrap();
    assert!(tau > cfg.tau_rise_ns);
    let check_cfg = ChainConfig {
        tau_rise_ns: tau,
        ..cfg
    };
    let got = preamp_pulse(&root(), &check_cfg).unwrap().rise_ns;
    assert!((got - target).abs() < 1e-3, "got {got} vs target {target}");
}

#[test]
fn equivalent_tau_rise_rejects_non_finite_rise_evaluation() {
    let nan_lo = equivalent_tau_rise_with(1.0, 5.0, |_| Ok(f64::NAN)).unwrap_err();
    assert_eq!(nan_lo.0, 422);

    let inf_lo = equivalent_tau_rise_with(1.0, 5.0, |_| Ok(f64::INFINITY)).unwrap_err();
    assert_eq!(inf_lo.0, 422);

    let nan_hi = |tau: f64| -> Result<f64, ApiError> {
        if tau > 1.5 {
            return Ok(f64::NAN);
        }
        Ok(tau)
    };
    assert_eq!(
        equivalent_tau_rise_with(1.0, 5.0, nan_hi).unwrap_err().0,
        422
    );

    let nan_mid = |tau: f64| -> Result<f64, ApiError> {
        if (tau - 3.0).abs() < 0.1 {
            return Ok(f64::NAN);
        }
        Ok(tau)
    };
    assert_eq!(
        equivalent_tau_rise_with(1.0, 3.0, nan_mid).unwrap_err().0,
        422
    );

    let solved = equivalent_tau_rise_with(1.0, 5.0, |tau| Ok(2.0 * tau)).unwrap();
    assert!((solved - 2.5).abs() < 1e-9, "solved={solved}");
}

#[test]
fn timing_stat_uncertainty_and_widening_input_trace_direction_hold() {
    let mut base_req = body(AFBR, 39.0);
    let doc_narrow = PcbDoc::from_tia_carrier(2, true).unwrap();
    let mut doc_wide = doc_narrow.clone();
    let mut widened = 0usize;
    for trk in &mut doc_wide.tracks {
        if trk.net.eq_ignore_ascii_case("det_in") {
            trk.width = 2.0;
            widened += 1;
        }
    }
    assert!(widened > 0, "TIA carrier must have routed det_in tracks");

    base_req["pcb"] = json!({ "doc": doc_narrow, "input_net": "det_in" });
    let (code_n, vn) = post(&base_req);
    assert_eq!(code_n, 200, "{vn}");

    base_req["pcb"] = json!({ "doc": doc_wide, "input_net": "det_in" });
    let (code_w, vw) = post(&base_req);
    assert_eq!(code_w, 200, "{vw}");

    for resp in [&vn, &vw] {
        for part in ["result", "without_board"] {
            for k in ["ctr_leading_edge_stat_sigma", "ctr_cfd_stat_sigma"] {
                let q = &resp[part]["timing"][k];
                let val = q["value"].as_f64().expect("stat sigma must be present");
                assert!(val.is_finite() && val > 0.0, "{part}.{k}={val}");
                assert_eq!(q["unit"], "ps");
                let tr_src = q["source"]["tr"].as_str().unwrap();
                let en_src = q["source"]["en"].as_str().unwrap();
                assert!(
                    tr_src.contains("n=") && tr_src.contains("jackknife"),
                    "{tr_src}"
                );
                assert!(
                    en_src.contains("n=") && en_src.contains("jackknife"),
                    "{en_src}"
                );
            }
            for k in ["ctr_leading_edge_fwhm", "ctr_cfd_fwhm"] {
                let q = &resp[part]["timing"][k];
                let tr_src = q["source"]["tr"].as_str().unwrap();
                let en_src = q["source"]["en"].as_str().unwrap();
                assert!(
                    tr_src.contains("5σ") && tr_src.contains("2,3548"),
                    "{tr_src}"
                );
                assert!(
                    en_src.contains("5σ") && en_src.contains("2.3548"),
                    "{en_src}"
                );
            }
        }
    }

    // Widening the det_in trace reduces its series inductance and resistance and increases its
    // capacitance; above the K12 ringing threshold this shortens the rise time and board delay.
    assert!(
        vw["board"]["inductance"]["value"].as_f64().unwrap()
            < vn["board"]["inductance"]["value"].as_f64().unwrap()
    );
    assert!(
        vw["board"]["resistance"]["value"].as_f64().unwrap()
            < vn["board"]["resistance"]["value"].as_f64().unwrap()
    );
    assert!(
        vw["board"]["capacitance"]["value"].as_f64().unwrap()
            > vn["board"]["capacitance"]["value"].as_f64().unwrap()
    );
    assert!(
        vw["result"]["rise_time_10_90"]["value"].as_f64().unwrap()
            < vn["result"]["rise_time_10_90"]["value"].as_f64().unwrap()
    );
    assert!(
        vw["result"]["board_delay"]["value"].as_f64().unwrap()
            < vn["result"]["board_delay"]["value"].as_f64().unwrap()
    );
}

#[test]
fn ctr_jackknife_stat_sigma_matches_gaussian_and_captures_non_gaussian_tails() {
    // Deterministic Gaussian sample: jackknife matches the Gaussian formula CTR / sqrt(2(n-1)).
    let mut rng = df_core::Rng::new(2026_0401);
    let gauss: Vec<f64> = (0..4000).map(|_| rng.next_normal(1.0, 0.05)).collect();
    let g_sel = clipped_timestamps(&gauss).unwrap();
    let g_n = g_sel.len();
    let g_mean = g_sel.iter().sum::<f64>() / g_n as f64;
    let g_var = g_sel.iter().map(|&t| (t - g_mean).powi(2)).sum::<f64>() / (g_n - 1) as f64;
    let g_ctr = std::f64::consts::SQRT_2 * 2.3548 * g_var.sqrt() * 1e3;
    let g_naive = g_ctr / (2.0 * (g_n - 1) as f64).sqrt();
    let g_jack = ctr_jackknife_stat_sigma_ps(&gauss).unwrap();
    assert!(
        (g_jack / g_naive - 1.0).abs() < 0.06,
        "Gaussian sample: jackknife {g_jack} ps vs Gaussian formula {g_naive} ps"
    );

    // Heavy-tailed symmetric Laplace sample (excess kurtosis = 3 => true SD uncertainty is
    // ~sqrt(2.5) = 1.58x larger than the Gaussian formula CTR / sqrt(2(n-1))).
    let laplace_sample = |seed: u64, n: usize| -> Vec<f64> {
        let mut r = df_core::Rng::new(seed);
        (0..n)
            .map(|_| {
                let u = r.next_f64() - 0.5;
                let sgn = if u < 0.0 { -1.0 } else { 1.0 };
                let mag = (1.0 - 2.0 * u.abs()).max(1e-15).ln();
                1.0 - 0.05 * sgn * mag
            })
            .collect()
    };
    let tailed = laplace_sample(2026_0402, 4000);
    let t_sel = clipped_timestamps(&tailed).unwrap();
    let t_n = t_sel.len();
    let t_mean = t_sel.iter().sum::<f64>() / t_n as f64;
    let t_var = t_sel.iter().map(|&t| (t - t_mean).powi(2)).sum::<f64>() / (t_n - 1) as f64;
    let t_ctr = std::f64::consts::SQRT_2 * 2.3548 * t_var.sqrt() * 1e3;
    let t_naive = t_ctr / (2.0 * (t_n - 1) as f64).sqrt();
    let t_jack = ctr_jackknife_stat_sigma_ps(&tailed).unwrap();
    assert!(
        t_jack > 1.25 * t_naive,
        "tailed sample: jackknife {t_jack} ps must exceed Gaussian formula {t_naive} ps"
    );

    // Compare against the empirical replicate SD of the 5-sigma-clipped CTR across 120 draws.
    let rep_ctrs: Vec<f64> = (0..120)
        .map(|k| {
            let s = clipped_timestamps(&laplace_sample(30_000 + k, 4000)).unwrap();
            let m = s.iter().sum::<f64>() / s.len() as f64;
            let v = s.iter().map(|&t| (t - m).powi(2)).sum::<f64>() / (s.len() - 1) as f64;
            std::f64::consts::SQRT_2 * 2.3548 * v.sqrt() * 1e3
        })
        .collect();
    let rep_mean = rep_ctrs.iter().sum::<f64>() / rep_ctrs.len() as f64;
    let emp_ss: f64 = rep_ctrs.iter().map(|&v| (v - rep_mean).powi(2)).sum();
    let emp_se = (emp_ss / (rep_ctrs.len() - 1) as f64).sqrt();
    assert!(
        (t_jack / emp_se - 1.0).abs() < 0.25 && (t_jack - emp_se).abs() < (t_naive - emp_se).abs(),
        "tailed sample: jackknife {t_jack} ps vs empirical SE {emp_se} ps (naive {t_naive} ps)"
    );

    // Edge cases: fewer than 10 stamps, non-finite timestamp, zero spread.
    assert!(ctr_jackknife_stat_sigma_ps(&[1.0; 9]).is_none());
    let mut with_nan = vec![1.0; 12];
    with_nan[3] = f64::NAN;
    assert!(ctr_jackknife_stat_sigma_ps(&with_nan).is_none());
    assert_eq!(ctr_jackknife_stat_sigma_ps(&[2.5; 20]), Some(0.0));
}
