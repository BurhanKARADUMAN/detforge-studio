//! Benchmark q4/q5 (validation/benchmarks/q_tia_daq_bridge): oscilloscope CSV and STM32 /
//! live-serial parsers on SYNTHETIC recordings with known content (no real recording exists).

use super::*;

const DT_NS: f64 = 0.2;
const SIGMA_NS: f64 = 2.0;

struct Truth {
    ch1: Vec<(f64, f64)>,
    ch2: Vec<(f64, f64)>,
    dts: Vec<f64>,
}

/// 20 ch1 pulses every 400 ns; ch2: 12 coincident copies (same amplitude, dt 0.5 ... 2.7 ns) and 3
/// lone pulses 200 ns after ch1 pulses 13, 15, 17.
fn truth() -> Truth {
    let ch1: Vec<(f64, f64)> = (0..20)
        .map(|k| (200.0 + 400.0 * k as f64, 50.0 + 5.0 * k as f64))
        .collect();
    let mut ch2 = Vec::new();
    let mut dts = Vec::new();
    for (k, &(t, a)) in ch1.iter().enumerate().take(12) {
        let dt = 0.5 + 0.2 * k as f64;
        ch2.push((t + dt, a));
        dts.push(dt);
    }
    for k in [13usize, 15, 17] {
        ch2.push((ch1[k].0 + 200.0, 80.0));
    }
    Truth { ch1, ch2, dts }
}

fn trace(tr: &Truth) -> Vec<(f64, f64, f64)> {
    let n = (8200.0 / DT_NS) as usize;
    let v = |p: &[(f64, f64)], t: f64| -> f64 {
        p.iter()
            .filter(|(t0, _)| (t - t0).abs() < 8.0 * SIGMA_NS)
            .map(|(t0, a)| -a * (-0.5 * ((t - t0) / SIGMA_NS).powi(2)).exp())
            .sum()
    };
    (0..n)
        .map(|i| {
            let t = i as f64 * DT_NS;
            (t, v(&tr.ch1, t), v(&tr.ch2, t))
        })
        .collect()
}

fn req(csv: String) -> HardwareBridgeRequest {
    HardwareBridgeRequest {
        csv_text: csv,
        format: Some("auto".to_string()),
        polarity: Some("auto".to_string()),
        threshold_mv: 20.0,
        coincidence_window_ns: 5.0,
        holdoff_ns: 20.0,
        bins: 20,
        compare_target: None,
        sim_x: Vec::new(),
        sim_counts: Vec::new(),
        label: None,
    }
}

#[test]
fn tia_and_daq_bridge_match_references() {
    let tr = truth();
    let tv = trace(&tr);
    let true_mean_a1 = tr.ch1.iter().map(|p| p.1).sum::<f64>() / tr.ch1.len() as f64;
    let true_mean_dt = tr.dts.iter().sum::<f64>() / tr.dts.len() as f64;

    // q4 layouts
    let mut a = vec!["# t_ns, ch1_mV, ch2_mV".to_string()];
    a.extend(
        tv.iter()
            .map(|(t, v1, v2)| format!("{t:.2},{v1:.4},{v2:.4}")),
    );
    let mut b = vec!["X,CH1,CH2".to_string(), "Second,Volt,Volt".to_string()];
    b.extend(
        tv.iter()
            .map(|(t, v1, v2)| format!("{:.6e},{:.6e},{:.6e}", t * 1e-9, v1 * 1e-3, v2 * 1e-3)),
    );
    let pre = [
        ("Record Length", format!("{}", tv.len()), "Points"),
        ("Sample Interval", format!("{:e}", DT_NS * 1e-9), "s"),
        ("Trigger Point", "0".to_string(), "Samples"),
        ("Source", "CH1".to_string(), ""),
        ("Vertical Units", "V".to_string(), ""),
        ("Horizontal Units", "s".to_string(), ""),
    ];
    let c: Vec<String> = tv
        .iter()
        .enumerate()
        .map(|(i, (t, v1, v2))| {
            let (l, val, u) = pre
                .get(i)
                .map(|(l, v, u)| (l.to_string(), v.clone(), u.to_string()))
                .unwrap_or_default();
            format!(
                "{l},{val},{u},{:.6e},{:.6e},{:.6e}",
                t * 1e-9,
                v1 * 1e-3,
                v2 * 1e-3
            )
        })
        .collect();

    let mut fails: Vec<String> = Vec::new();
    for (name, lines) in [
        ("q4a native", a),
        ("q4b text header, s/V", b),
        ("q4c vendor preamble", c),
    ] {
        let r = analyze_hardware_csv(&req(lines.join("\n")));
        let (ok, msg) = match r {
            Err(e) => (false, format!("error: {e}")),
            Ok(r) => {
                let da = r.mean_ch1_mv / true_mean_a1 - 1.0;
                let ddt = r.mean_dt_ns.map(|d| d - true_mean_dt);
                let ok = r.channels == 2
                    && r.ch1_counts == 20
                    && r.ch2_counts == 15
                    && r.coincidence_counts == 12
                    && da.abs() <= 0.01
                    && ddt.is_some_and(|d| d.abs() <= 0.1);
                (
                    ok,
                    format!(
                        "format {}, channels {}, counts {}/{}/{} (true 20/15/12), mean ch1 {:.2} mV vs {true_mean_a1:.2} ({:+.3} %), mean dt {:?} vs {true_mean_dt:.3} ns",
                        r.detected_format,
                        r.channels,
                        r.ch1_counts,
                        r.ch2_counts,
                        r.coincidence_counts,
                        r.mean_ch1_mv,
                        100.0 * da,
                        r.mean_dt_ns
                    ),
                )
            }
        };
        eprintln!(
            "benchmark q: {name} {} {msg}",
            if ok { "PASS" } else { "FAIL" }
        );
        if !ok {
            fails.push(name.to_string());
        }
    }

    // q5a STM32 event log: 500 events, 1 us apart; every 5th has dt = 50 ns (outside the window)
    let mut lines = vec!["# event_id, t1_ns, v1_mv, t2_ns, v2_mv".to_string()];
    let mut n_coinc = 0;
    for i in 0..500 {
        let t = 1000.0 * i as f64 + 0.37 * (i % 7) as f64;
        let dt = if i % 5 == 0 {
            50.0
        } else {
            0.3 * ((i % 9) as f64 - 4.0)
        };
        if i % 5 != 0 {
            n_coinc += 1;
        }
        lines.push(format!(
            "{i},{t:.3},{:.2},{:.3},{:.2}",
            60.0 + (i % 11) as f64,
            t + dt,
            70.0
        ));
    }
    let r = analyze_hardware_csv(&req(lines.join("\n"))).unwrap();
    let t_min = 0.0;
    let t_max = 1000.0 * 499.0 + 0.37 * (499 % 7) as f64 + 0.3 * ((499 % 9) as f64 - 4.0);
    let lt_ms = (t_max - t_min) * 1e-6;
    let q5a = r.ch1_counts == 500
        && r.ch2_counts == 500
        && r.coincidence_counts == n_coinc
        && (r.ch1_rate_khz / (500.0 / lt_ms) - 1.0).abs() <= 1e-9
        && (r.coinc_rate_khz / (n_coinc as f64 / lt_ms) - 1.0).abs() <= 1e-9;
    eprintln!(
        "benchmark q: q5a {} format {}, counts {}/{}/{} (true 500/500/{n_coinc}), ch1 rate {:.6} kHz vs {:.6}",
        if q5a { "PASS" } else { "FAIL" },
        r.detected_format,
        r.ch1_counts,
        r.ch2_counts,
        r.coincidence_counts,
        r.ch1_rate_khz,
        500.0 / lt_ms
    );
    if !q5a {
        fails.push("q5a".into());
    }

    // q5b live serial stream: 10 packets JSONL then 10 CSV, 1 s apart
    let mut s = Vec::new();
    let (mut s1, mut s2, mut sc) = (0.0, 0.0, 0.0);
    for i in 0..20 {
        let (c1, c2, cc) = (
            120.0 + i as f64,
            95.0 + 0.5 * i as f64,
            3.0 + 0.1 * i as f64,
        );
        s1 += c1;
        s2 += c2;
        sc += cc;
        if i < 10 {
            s.push(format!(
                "{{\"t_s\": {i}, \"ch1_hz\": {c1}, \"ch2_hz\": {c2}, \"coinc_hz\": {cc}}}"
            ));
        } else {
            s.push(format!("{i},{c1},{c2},{cc}"));
        }
    }
    let tau_ns = 20.0;
    let lr = ingest_live_daq_stream(&LiveDaqIngestRequest {
        stream_text: s.join("\n"),
        coincidence_window_ns: tau_ns,
        label: None,
    })
    .unwrap();
    let (m1, m2, mc) = (s1 / 20.0, s2 / 20.0, sc / 20.0);
    let acc = 2.0 * tau_ns * 1e-9 * m1 * m2;
    let rel = |x: f64, y: f64| (x / y - 1.0).abs() <= 1e-9;
    let q5b = lr.packets_parsed == 20
        && rel(lr.mean_ch1_hz, m1)
        && rel(lr.mean_ch2_hz, m2)
        && rel(lr.mean_coinc_hz, mc)
        && rel(lr.estimated_accidental_hz, acc);
    eprintln!(
        "benchmark q: q5b {} packets {}, means {:.4}/{:.4}/{:.4} vs {m1:.4}/{m2:.4}/{mc:.4} Hz, R_acc {:.6e} vs {acc:.6e} Hz, live time {} s",
        if q5b { "PASS" } else { "FAIL" },
        lr.packets_parsed,
        lr.mean_ch1_hz,
        lr.mean_ch2_hz,
        lr.mean_coinc_hz,
        lr.estimated_accidental_hz,
        lr.live_time_s
    );
    if !q5b {
        fails.push("q5b".into());
    }

    eprintln!("benchmark q: {} failure(s)", fails.len());
    assert!(fails.is_empty(), "benchmark q failures: {fails:?}");
}
