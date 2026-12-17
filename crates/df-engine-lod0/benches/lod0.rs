//! LOD-0 stage benchmarks: `cargo bench -p df-engine-lod0`.
//! Each benchmark runs with the global rayon pool and with a single-thread pool.

use criterion::{criterion_group, criterion_main, Criterion};
use df_engine_lod0::timing::{run_timing, TimingParams};
use df_engine_lod0::{run_lod0_transport, run_sensor_response};
use std::hint::black_box;

fn pool(threads: usize) -> rayon::ThreadPool {
    rayon::ThreadPoolBuilder::new()
        .num_threads(threads)
        .build()
        .unwrap()
}

fn benches(c: &mut Criterion) {
    let cat = df_catalog::Catalog::load_from_dir(std::path::Path::new(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../library"
    )))
    .unwrap();
    let scint = cat.get("scint.lyso_ce").unwrap().clone();
    let sipm = cat.get("hamamatsu.s14160_3050hs").unwrap().clone();
    let tr = run_lod0_transport(511.0, 100_000, 20.0, &scint, 2026);
    let se = run_sensor_response(
        &tr,
        &scint,
        &sipm,
        0.9,
        40.7,
        300.0,
        Default::default(),
        2026,
    );
    let idx: Vec<usize> = (0..2000).collect();
    let p = TimingParams {
        scint_rise_ns: 0.0,
        scint_decay_ns: 40.0,
        transit_sigma_ns: 0.0,
        sensor_rise_ns: 2.0,
        sensor_fall_ns: 35.0,
        feedback_r_ohm: 50.0,
        bandwidth_mhz: 150.0,
        noise_rms_mv: 0.15,
        le_threshold_mv: None,
        cfd_fraction: 0.2,
        dt_ns: 0.01,
    };
    let mut g = c.benchmark_group("lod0");
    g.sample_size(10);
    for threads in [1usize, 0] {
        let label = if threads == 1 { "1thread" } else { "all" };
        let pl = if threads == 1 { pool(1) } else { pool(0) };
        g.bench_function(format!("transport_100k_{label}"), |b| {
            b.iter(|| {
                pl.install(|| black_box(run_lod0_transport(511.0, 100_000, 20.0, &scint, 2026)))
            })
        });
        g.bench_function(format!("sensor_100k_{label}"), |b| {
            b.iter(|| {
                pl.install(|| {
                    black_box(run_sensor_response(
                        &tr,
                        &scint,
                        &sipm,
                        0.9,
                        40.7,
                        300.0,
                        Default::default(),
                        2026,
                    ))
                })
            })
        });
        g.bench_function(format!("timing_2000_{label}"), |b| {
            b.iter(|| pl.install(|| black_box(run_timing(&se, &idx, "bench", &p, 2026))))
        });
    }
    g.finish();
}

criterion_group!(lod0, benches);
criterion_main!(lod0);
