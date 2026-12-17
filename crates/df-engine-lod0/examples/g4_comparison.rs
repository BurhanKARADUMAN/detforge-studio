//! LOD-0 transport vs the Geant4 reference and holdout points in `validation/`.
//!
//! Writes one CSV row per point (set, E, L, Geant4 and LOD-0 interaction / full-energy
//! percentages, differences in percentage points, LOD-0 wall time). Used by `paper/make_figures`.
//! The holdout set is only evaluated here, never used to tune anything.
//!
//! cargo run -p df-engine-lod0 --example g4_comparison -- <out.csv> [events]

use df_engine_lod0::run_lod0_transport;
use std::fmt::Write as _;
use std::path::Path;
use std::time::Instant;

fn read_points(path: &Path, int_col: &str, full_col: &str) -> Vec<(f64, f64, f64, f64)> {
    let text = std::fs::read_to_string(path)
        .unwrap_or_else(|e| panic!("{}: {e}", path.display()))
        .replace('\u{feff}', "");
    let mut lines = text.lines();
    let header: Vec<&str> = lines.next().unwrap().split(',').collect();
    let col = |name: &str| header.iter().position(|h| h.trim() == name).unwrap();
    let (ie, il, ii, ifull) = (col("E_keV"), col("L_mm"), col(int_col), col(full_col));
    lines
        .filter(|l| !l.trim().is_empty())
        .map(|l| {
            let f: Vec<f64> = l.split(',').map(|x| x.trim().parse().unwrap()).collect();
            (f[ie], f[il], f[ii], f[ifull])
        })
        .collect()
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let out = args
        .get(1)
        .expect("usage: g4_comparison <out.csv> [events]");
    let n: usize = args.get(2).map(|s| s.parse().unwrap()).unwrap_or(200_000);
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let cat = df_catalog::Catalog::load_from_dir(&root.join("library")).unwrap();
    let scint = cat.get("scint.lyso_ce").unwrap();
    let sets = [
        (
            "reference",
            read_points(
                &root.join("validation/g4_lyso_3x3_reference.csv"),
                "g4_deposit_pct",
                "g4_full_pct",
            ),
        ),
        (
            "holdout",
            read_points(
                &root.join("validation/g4_lyso_holdout.csv"),
                "g4_deposit_pct",
                "g4_full_pct",
            ),
        ),
    ];
    let mut csv = String::from(
        "set,E_keV,L_mm,g4_interaction_pct,lod0_interaction_pct,g4_full_pct,lod0_full_pct,\
         d_interaction_pp,d_full_pp,lod0_events,lod0_ms\n",
    );
    for (set, points) in &sets {
        for &(e, l, g4_int, g4_full) in points {
            let t0 = Instant::now();
            // same seed as the validation tests in df-engine-lod0
            let t = run_lod0_transport(e, n, l, scint, 7);
            let ms = t0.elapsed().as_secs_f64() * 1e3;
            let int_pct = 100.0 * t.interacting_events as f64 / n as f64;
            let full = t.events.iter().filter(|ev| ev.edep_kev >= e - 3.0).count();
            let full_pct = 100.0 * full as f64 / n as f64;
            writeln!(
                csv,
                "{set},{e},{l},{g4_int},{int_pct:.3},{g4_full},{full_pct:.3},{:.3},{:.3},{n},{ms:.1}",
                int_pct - g4_int,
                full_pct - g4_full
            )
            .unwrap();
        }
    }
    std::fs::write(out, csv).unwrap();
    println!("wrote {out}");
}
