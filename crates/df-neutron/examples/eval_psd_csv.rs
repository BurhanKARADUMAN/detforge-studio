//! Evaluates real digitizer/oscilloscope waveforms (one comma-separated pulse per line)
//! using `df_neutron::psd::{baseline_subtract, charge_comparison_window, separation_fom}`
//! and emits JSON with per-pulse ratios summary, Otsu threshold, and separation FoM.

use df_neutron::psd::{baseline_subtract, charge_comparison_window, separation_fom};
use std::env;
use std::fs::File;
use std::io::{BufRead, BufReader};

fn otsu_threshold(values: &[f64], bins: usize) -> f64 {
    let lo = values.iter().copied().fold(f64::INFINITY, f64::min);
    let hi = values.iter().copied().fold(f64::NEG_INFINITY, f64::max);
    if !lo.is_finite() || !hi.is_finite() || hi - lo < 1e-12 {
        return 0.5 * (lo + hi);
    }
    let mut hist = vec![0u64; bins];
    for &v in values {
        let idx = (((v - lo) / (hi - lo)) * (bins as f64)).floor() as i64;
        let idx = idx.clamp(0, (bins - 1) as i64) as usize;
        hist[idx] += 1;
    }
    let total = values.len() as f64;
    let bin_w = (hi - lo) / bins as f64;
    let sum_all: f64 = hist
        .iter()
        .enumerate()
        .map(|(i, &c)| (lo + (i as f64 + 0.5) * bin_w) * c as f64)
        .sum();
    let (mut wb, mut sumb, mut best_var, mut best_thr) = (0.0, 0.0, -1.0, 0.5 * (lo + hi));
    for (i, &c) in hist.iter().enumerate().take(bins - 1) {
        wb += c as f64;
        if wb <= 0.0 {
            continue;
        }
        let wf = total - wb;
        if wf <= 0.0 {
            break;
        }
        sumb += (lo + (i as f64 + 0.5) * bin_w) * c as f64;
        let mb = sumb / wb;
        let mf = (sum_all - sumb) / wf;
        let var = wb * wf * (mb - mf) * (mb - mf);
        if var > best_var {
            best_var = var;
            best_thr = lo + (i as f64 + 1.0) * bin_w;
        }
    }
    best_thr
}

fn main() {
    let args: Vec<String> = env::args().collect();
    if args.len() < 6 {
        eprintln!(
            "Usage: eval_psd_csv <csv_path> <pre_peak> <tail_start> <tail_end> <baseline_samples> [out_ratios_path]"
        );
        std::process::exit(2);
    }
    let path = &args[1];
    let pre_peak: usize = args[2].parse().expect("pre_peak");
    let tail_start: usize = args[3].parse().expect("tail_start");
    let tail_end: usize = args[4].parse().expect("tail_end");
    let bl_samples: usize = args[5].parse().expect("baseline_samples");
    let out_ratios = args.get(6);

    let file = File::open(path).expect("open waveform csv");
    let reader = BufReader::new(file);
    let mut ratios = Vec::with_capacity(16_384);
    for line in reader.lines() {
        let line = line.expect("read line");
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let samples: Vec<f64> = trimmed
            .split(',')
            .filter_map(|t| t.trim().parse::<f64>().ok())
            .collect();
        if samples.len() < 16 {
            continue;
        }
        let trace = if bl_samples > 0 {
            baseline_subtract(&samples, bl_samples)
        } else {
            samples
        };
        if let Some(load) = charge_comparison_window(&trace, pre_peak, tail_start, tail_end) {
            let r = load.ratio();
            if r.is_finite() {
                ratios.push(r);
            }
        }
    }

    let thr = otsu_threshold(&ratios, 150);
    let gamma: Vec<f64> = ratios.iter().copied().filter(|&r| r < thr).collect();
    let neutron: Vec<f64> = ratios.iter().copied().filter(|&r| r >= thr).collect();
    let fom = separation_fom(&neutron, &gamma).unwrap_or(f64::NAN);

    if let Some(out_p) = out_ratios {
        use std::io::Write;
        let mut f = File::create(out_p).expect("create ratios output");
        for &r in &ratios {
            writeln!(f, "{r:.10}").expect("write ratio");
        }
    }

    println!(
        "{{\"n_pulses\":{},\"pre_peak\":{},\"tail_start\":{},\"tail_end\":{},\"baseline_samples\":{},\"otsu_threshold\":{:.8},\"n_gamma\":{},\"n_neutron\":{},\"fom_separation\":{:.8}}}",
        ratios.len(),
        pre_peak,
        tail_start,
        tail_end,
        bl_samples,
        thr,
        gamma.len(),
        neutron.len(),
        fom
    );
}
