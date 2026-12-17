//! Speed–accuracy benchmark (EV.2 b): the same project at LOD-0 (analytic transport), LOD-1
//! (Geant4) and LOD-2 (Geant4 + optical photons), each with an empty cache, behavioral
//! electronics and the timing stage off; LOD-0/1 wall times are the median of 5 runs. Writes `summary.csv` (one row per LOD: wall time,
//! transport time, per-event cost, interaction / full-energy fractions, photopeak) and
//! `events_lod<N>.csv` (deposit and pulse height per event) into `<out_dir>`.
//!
//! Run from the repository root (needs `env_profile.json` and the WSL runner for LOD-1/2):
//! cargo run --release -p df-orchestrator --example speed_accuracy -- <out_dir> [events] [lods] [lod2_events]

use df_catalog::Catalog;
use df_orchestrator::{HardwareSummary, Orchestrator, RunOptions};
use df_schema::{FidelityLevel, ProjectFile};
use std::fmt::Write as _;
use std::path::PathBuf;
use std::time::Instant;

/// Timed repetitions for LOD-0/1 (median reported); LOD-2 runs once.
const REPEATS: usize = 5;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let out = PathBuf::from(
        args.first()
            .expect("usage: speed_accuracy <out_dir> [events] [lods] [lod2_events]"),
    );
    let events: usize = args.get(1).map_or(100_000, |s| s.parse().unwrap());
    let lods: Vec<u8> = args
        .get(2)
        .map_or("0,1,2", String::as_str)
        .split(',')
        .map(|s| s.parse().unwrap())
        .collect();
    let lod2_events: usize = args.get(3).map_or(events, |s| s.parse().unwrap());
    std::fs::create_dir_all(&out).unwrap();
    let root = std::env::current_dir().unwrap();
    let catalog = Catalog::load_from_dir(&root.join("library")).unwrap();
    let text = std::fs::read_to_string(root.join("examples/lyso_sipm_tia.dfproj.json")).unwrap();
    let base: ProjectFile = serde_json::from_str(&text).unwrap();
    let hw = HardwareSummary::load_or_default(&root.join("env_profile.json"));

    let mut summary = String::from(
        "lod,backend,events,wall_s,transport_s,us_per_event,transport_us_per_event,interaction_pct,full_energy_pct,mean_edep_kev,photopeak_mv,fwhm_mv,resolution_pct\n",
    );
    for lod in lods {
        let level = match lod {
            0 => FidelityLevel::Lod0,
            1 => FidelityLevel::Lod1,
            2 => FidelityLevel::Lod2,
            _ => panic!("lod must be 0, 1 or 2"),
        };
        let mut p = base.clone();
        p.source.events = if lod == 2 { lod2_events } else { events };
        p.study.timing.enabled = false;
        // the orchestrator finds the repo root (runner, library) as the cache directory's parent
        let cache = root.join(format!("cache_bench_{}_{lod}", std::process::id()));
        let _ = std::fs::remove_dir_all(&cache);
        let orch = Orchestrator::new(cache.clone(), hw.clone());
        let opts = RunOptions {
            lod_override: Some(level),
            spice_preference: Some("behavioral".into()),
        };
        // Median of `reps` runs, each with an empty cache: the first Geant4 run after the machine
        // was idle pays a WSL cold start of several seconds (see the devlog).
        let reps = if lod == 2 { 1 } else { REPEATS };
        let mut walls = Vec::new();
        let mut transports = Vec::new();
        let mut first = None;
        for _ in 0..reps {
            let _ = std::fs::remove_dir_all(&cache);
            let t0 = Instant::now();
            let (report, data) = orch
                .run_detailed(&p, &catalog, &opts, &mut ())
                .unwrap_or_else(|e| panic!("LOD-{lod}: {e}"));
            walls.push(t0.elapsed().as_secs_f64());
            let _ = std::fs::remove_dir_all(&cache);
            if report.resolved_lod != level {
                panic!(
                    "LOD-{lod} requested but {:?} ran ({:?})",
                    report.resolved_lod, report.advisories
                );
            }
            transports.push(
                report
                    .stages
                    .iter()
                    .find(|s| s.stage == "2_transport")
                    .map_or(f64::NAN, |s| s.elapsed_ms / 1e3),
            );
            first.get_or_insert((report, data));
        }
        let median = |v: &mut Vec<f64>| {
            v.sort_by(f64::total_cmp);
            v[v.len() / 2]
        };
        let wall = median(&mut walls);
        let transport_s = median(&mut transports);
        let (report, data) = first.unwrap();
        for s in &report.stages {
            eprintln!("  stage {}: {:.1} ms", s.stage, s.elapsed_ms);
        }
        let tr = &data.transport;
        let n = tr.total_primaries.max(1) as f64;
        let e0 = tr.source_energy_kev;
        let inter = tr.interacting_events as f64;
        let full = tr.events.iter().filter(|e| e.edep_kev >= e0 - 3.0).count() as f64;
        let mean_edep =
            tr.events.iter().map(|e| e.edep_kev).sum::<f64>() / tr.events.len().max(1) as f64;
        let fit = report.analysis.mca.fit.as_ref();
        let _ = writeln!(
            summary,
            "{lod},{},{},{wall:.3},{transport_s:.3},{:.3},{:.3},{:.4},{:.4},{mean_edep:.3},{},{},{}",
            report.transport_backend,
            p.source.events,
            wall * 1e6 / n,
            transport_s * 1e6 / n,
            100.0 * inter / n,
            100.0 * full / n,
            fit.map_or(f64::NAN, |f| f.mean_mv),
            fit.map_or(f64::NAN, |f| f.fwhm_mv),
            fit.map_or(f64::NAN, |f| f.resolution_pct),
        );
        let mut ev = String::from("edep_kev,peak_mv\n");
        for (t, v) in tr.events.iter().zip(&data.electronics.peak_voltages_mv) {
            let _ = writeln!(ev, "{},{v}", t.edep_kev);
        }
        std::fs::write(out.join(format!("events_lod{lod}.csv")), ev).unwrap();
        eprintln!(
            "LOD-{lod}: {} events, {wall:.1} s (transport {transport_s:.1} s)",
            p.source.events
        );
    }
    std::fs::write(out.join("summary.csv"), summary).unwrap();
}
