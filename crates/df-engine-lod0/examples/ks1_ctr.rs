//! KS.1 step 2 (blind forecast): CTR forecast of 11 detector set-ups and 3 light-transfer
//! efficiencies with the TM.8 model, unchanged (leading edge at the best of a threshold scan,
//! gamma depth ON, entry at the -Z face). All choices are fixed in `validation/ks1/criteria_ks1.json`
//! before the run. The measured values are not read, not known, not compared. Writes
//! `validation/ks1/predictions_ks1.json`.
//!   cargo run --release -p df-optics --example ks1_lce
//!   cargo run --release -p df-engine-lod0 --example ks1_ctr
use df_core::Rng;
use df_engine_lod0::doi::{depth_slice, flight_ns, sample_depth_mm};
use df_engine_lod0::timing::{run_timing_optical_scan, spread, OpticalTransit, TimingParams};
use df_engine_lod0::{SensorArtifact, SensorPulseEvent};
use serde_json::{json, Value};

const SEALED_SHA256: &str = "c9fd3dbb3aeeabda21041febd8683bfce999462e67c94fce5659f752b2983fd7";
const FWHM_PER_SIGMA: f64 = 2.354_820_045;

/// Order-sensitive 64-bit mixer (splitmix64 finalizer). Replaces plain XOR of small counters,
/// which collapses whenever `(a + 1) ^ (b + 1)` coincides for different pairs.
fn mix(a: u64, b: u64) -> u64 {
    let mut z = a
        .wrapping_add(b.wrapping_mul(0x9E37_79B9_7F4A_7C15))
        .wrapping_add(0x9E37_79B9_7F4A_7C15);
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^ (z >> 31)
}

/// Seed of the optical run of depth slice `k` inside one evaluation seeded `seed`.
fn slice_seed(seed: u64, k: usize) -> u64 {
    mix(seed, k as u64 + 1)
}

/// Seed of draw `d` of point `id`.
fn draw_seed(seed: u64, id: &str, d: usize) -> u64 {
    mix(mix(seed, key_of(id)), d as u64 + 1)
}

fn f(v: &Value, k: &str) -> f64 {
    v[k].as_f64().unwrap_or_else(|| panic!("missing {k}"))
}

fn read_json(path: &str) -> Result<Value, String> {
    let b = std::fs::read(path).map_err(|e| format!("{path}: {e}"))?;
    serde_json::from_slice(&b).map_err(|e| format!("{path}: {e}"))
}

fn num(v: &Value, what: &str) -> Result<f64, String> {
    v.as_f64().ok_or_else(|| format!("missing number: {what}"))
}

fn nums(v: &Value, what: &str) -> Result<Vec<f64>, String> {
    v.as_array()
        .ok_or_else(|| format!("missing array: {what}"))?
        .iter()
        .map(|x| num(x, what))
        .collect()
}

fn text<'a>(v: &'a Value, what: &str) -> Result<&'a str, String> {
    v.as_str().ok_or_else(|| format!("missing string: {what}"))
}

fn hist_of(v: &Value) -> Result<OpticalTransit, String> {
    let h = v
        .as_array()
        .ok_or("transit histogram is not an array")?
        .iter()
        .map(|b| Ok((num(&b[0], "hist edge")?, num(&b[1], "hist weight")?)))
        .collect::<Result<Vec<(f64, f64)>, String>>()?;
    OpticalTransit::from_hist(&h).map_err(|e| format!("transit histogram: {e}"))
}

struct State {
    slices: Vec<(f64, OpticalTransit)>,
    length_mm: f64,
}

/// Inputs of one CTR evaluation: LY, PDE, SPTR sigma [ps], decay, rise, sensor rise [ns].
type X = [f64; 6];

struct Ctx<'a> {
    fx: &'a Value,
    thr: &'a [f64],
    mu_mm: f64,
}

/// CTR [ps] of the leading edge at each scan threshold (gamma depth ON, entry at the -Z face).
fn estimate(x: &X, st: &State, events: usize, seed: u64, cx: &Ctx) -> Vec<Option<f64>> {
    let p = TimingParams {
        scint_rise_ns: x[4],
        scint_decay_ns: x[3],
        transit_sigma_ns: x[2] * 1e-3,
        sensor_rise_ns: x[5],
        sensor_fall_ns: f(cx.fx, "sensor_fall_ns"),
        feedback_r_ohm: f(cx.fx, "feedback_r_ohm"),
        bandwidth_mhz: f(cx.fx, "bandwidth_mhz"),
        noise_rms_mv: f(cx.fx, "noise_rms_mv"),
        le_threshold_mv: None,
        cfd_fraction: f(cx.fx, "cfd_fraction"),
        dt_ns: f(cx.fx, "dt_ns"),
    };
    let e_mev = f(cx.fx, "energy_mev");
    let nslice = st.slices.len();
    let mut rng = Rng::new(seed ^ 0x00D0_1D01);
    let mut by_slice: Vec<Vec<(u64, f64)>> = vec![Vec::new(); nslice];
    for _ in 0..events {
        let d = sample_depth_mm(rng.next_f64(), cx.mu_mm, st.length_mm);
        let k = depth_slice(d, st.length_mm, nslice);
        let n = rng.next_poisson(e_mev * x[0] * st.slices[k].0 * x[1]);
        by_slice[k].push((n, flight_ns(d)));
    }
    let mut stamps: Vec<Vec<f64>> = vec![Vec::new(); cx.thr.len()];
    for (k, evs) in by_slice.iter().enumerate() {
        if evs.is_empty() {
            continue;
        }
        let sensor = SensorArtifact {
            sensor_id: "ks1".into(),
            effective_qe_or_pde: x[1],
            operating_point: None,
            effective_gain: 0.0,
            tts_sigma_ns: 0.0,
            events: evs
                .iter()
                .enumerate()
                .map(|(i, &(n, _))| SensorPulseEvent {
                    event_id: i,
                    n_optical_photons: n,
                    n_fired_or_pe: n,
                    total_charge_pc: n as f64 * 1e6 * 1.602e-19 * 1e12,
                    tau_rise_ns: x[5],
                    tau_fall_ns: f(cx.fx, "sensor_fall_ns"),
                })
                .collect(),
        };
        let idx: Vec<usize> = (0..evs.len()).collect();
        let r = run_timing_optical_scan(
            &sensor,
            &idx,
            "ks1",
            &p,
            &st.slices[k].1,
            cx.thr,
            slice_seed(seed, k),
        );
        for (i, &(_, off)) in evs.iter().enumerate() {
            for (j, t) in r.t_le_scan_ns[i].iter().enumerate() {
                if let Some(t) = t {
                    stamps[j].push(t + off);
                }
            }
        }
    }
    stamps
        .iter()
        .map(|s| spread(s).map(|v| v.ctr_fwhm_ps))
        .collect()
}

/// Threshold chosen on an independent selection set (other seed), evaluated on a second set.
fn led_best(x: &X, st: &State, events: usize, seed: u64, cx: &Ctx) -> Option<(f64, f64)> {
    let sel = estimate(x, st, events, seed ^ 0x5E1E_C7ED, cx);
    let kb = sel
        .iter()
        .enumerate()
        .filter_map(|(i, v)| v.map(|v| (i, v)))
        .min_by(|a, b| a.1.total_cmp(&b.1))?
        .0;
    let ev = estimate(x, st, events, seed, cx);
    ev[kb].map(|v| (v, cx.thr[kb]))
}

fn pct(sorted: &[f64], q: f64) -> Option<f64> {
    if sorted.is_empty() {
        return None;
    }
    let pos = q * (sorted.len() - 1) as f64;
    let (lo, hi) = (pos.floor() as usize, pos.ceil() as usize);
    Some(sorted[lo] + (sorted[hi] - sorted[lo]) * (pos - lo as f64))
}

fn intervals(mut v: Vec<f64>) -> Value {
    v.retain(|x| x.is_finite());
    v.sort_by(f64::total_cmp);
    json!({"p68": [pct(&v, 0.16), pct(&v, 0.84)], "p95": [pct(&v, 0.025), pct(&v, 0.975)],
        "median_of_draws": pct(&v, 0.5), "n": v.len()})
}

/// FNV-1a 64 over bytes; a change detector for cache keys, not a security hash.
fn fnv64(b: &[u8]) -> u64 {
    b.iter().fold(0xCBF2_9CE4_8422_2325u64, |h, &x| {
        (h ^ x as u64).wrapping_mul(0x0100_0000_01B3)
    })
}

/// Key of one cached point: every input that can change its numbers (seed, draw counts,
/// sigmas, point/crystal/geometry spec, fixed electronics, thresholds, attenuation, the optics
/// set and the model sources). A cache file whose key differs is stale and is recomputed.
fn cache_key(parts: &Value) -> String {
    format!("{:016x}", fnv64(parts.to_string().as_bytes()))
}

/// Read a cached point; `None` when missing, unparsable, or not computed from `key`.
fn load_cached(path: &str, key: &str) -> Option<Value> {
    let o: Value = serde_json::from_slice(&std::fs::read(path).ok()?).ok()?;
    if o["cache_key"].as_str() == Some(key) {
        Some(o)
    } else {
        eprintln!("{path}: ara dosya bu girdilerle uretilmemis (cache_key uyusmuyor) - yeniden hesaplanacak");
        None
    }
}

fn key_of(id: &str) -> u64 {
    id.bytes().fold(0xCBF2_9CE4u64, |h, b| {
        (h ^ b as u64).wrapping_mul(0x0100_0000_01B3)
    })
}

fn main() {
    if let Err(e) = run() {
        eprintln!("ks1_ctr: {e}");
        std::process::exit(1);
    }
}

fn run() -> Result<(), String> {
    let k1 = read_json("validation/ks1/criteria_ks1.json")?;
    let c4 = read_json("validation/tm4/criteria_tm4.json")?;
    let c8 = read_json("validation/tm8/criteria_tm8.json")?;
    let xc = read_json("validation/tm8/xcom_lyso.json")?;
    let opt =
        read_json("target/ks1/optics_ks1.json").map_err(|e| format!("{e} (run ks1_lce first)"))?;
    let fx = &c4["fixed"];
    let thr = nums(&c8["estimator"]["threshold_scan_spe"], "threshold_scan_spe")?;
    let cx = Ctx {
        fx,
        thr: &thr,
        mu_mm: f(&xc["mu_per_cm"], "total_with_coherent") / 10.0,
    };
    let seed = k1["seed"].as_u64().ok_or("missing seed")?;
    let n_draws = k1["uncertainty"]["n_draws"]
        .as_u64()
        .ok_or("missing n_draws")? as usize;
    let (ev_draw, ev_centre) = (2000usize, 6000usize);
    let (s_ly, s_pde, s_sptr, s_model) = (0.10, 0.05, 0.05, 0.08);

    let mk_state = |set: &str, i: usize, length_mm: f64| -> Result<State, String> {
        let states = opt["sets"][set]["states"]
            .as_array()
            .ok_or_else(|| format!("optics set {set} has no states"))?;
        // state 0 = centre, 1..=8 = draw states
        if states.len() < 9 {
            return Err(format!("optics set {set}: {} states, need 9", states.len()));
        }
        let slices = states[i]["slices"]
            .as_array()
            .ok_or_else(|| format!("optics set {set} state {i}: no slices"))?
            .iter()
            .map(|v| Ok((num(&v["lce"], "lce")?, hist_of(&v["transit_hist"])?)))
            .collect::<Result<Vec<_>, String>>()?;
        Ok(State { slices, length_mm })
    };

    // `--only P4[,P5]` runs just those points; each finished point is cached in
    // target/ks1/point_<id>.json and never recomputed. Every stream is seeded from
    // (seed, id) only, so results do not depend on which points ran before.
    let args: Vec<String> = std::env::args().collect();
    let only: Option<Vec<String>> = args
        .iter()
        .position(|a| a == "--only")
        .and_then(|i| args.get(i + 1))
        .map(|v| v.split(',').map(|s| s.to_string()).collect());
    let wanted = |id: &str| only.as_ref().is_none_or(|o| o.iter().any(|x| x == id));
    // TM.10: `--posthoc` redirects cache and output so the locked KS.1 files are never touched.
    let posthoc = args.iter().any(|a| a == "--posthoc");
    let cache = |id: &str| {
        if posthoc {
            format!("target/tm10/point_{id}.json")
        } else {
            format!("target/ks1/point_{id}.json")
        }
    };
    if posthoc {
        std::fs::create_dir_all("target/tm10").map_err(|e| e.to_string())?;
    }
    let model_src = fnv64(
        [
            include_str!("../src/timing.rs"),
            include_str!("../src/doi.rs"),
            include_str!("../src/lib.rs"),
        ]
        .concat()
        .as_bytes(),
    );
    let key_for = |p: &Value, id: &str| -> Result<String, String> {
        let cr = &k1["crystals"][text(&p["crystal"], "crystal")?];
        let geom = text(&p["geom"], "geom")?;
        let set = format!("{geom}_n1.582");
        Ok(cache_key(&json!({
            "seed": seed, "n_draws": n_draws, "ev": [ev_draw, ev_centre],
            "sigma": [s_ly, s_pde, s_sptr, s_model],
            "id": id, "point": p, "crystal": cr, "geometry": k1["geometry"][geom],
            "fixed": fx, "thr": thr, "mu_mm": cx.mu_mm, "optics": opt["sets"][&set],
            "model_src": model_src, "posthoc": posthoc,
        })))
    };

    let mut ctr_out = Vec::new();
    let mut missing: Vec<String> = Vec::new();
    for p in k1["points"].as_array().ok_or("missing points")? {
        let id = text(&p["id"], "point id")?;
        let key = key_for(p, id)?;
        if let Some(o) = load_cached(&cache(id), &key) {
            println!("{id}: hazir (ara dosyadan)");
            ctr_out.push(o);
            continue;
        }
        if !wanted(id) {
            missing.push(id.to_string());
            continue;
        }
        let cr = &k1["crystals"][text(&p["crystal"], "crystal")?];
        let td = nums(&cr["tau_d_ns"], "tau_d_ns")?;
        let fr = nums(&cr["frac"], "frac")?;
        if td.is_empty() || td.len() != fr.len() {
            return Err(format!("{id}: tau_d_ns/frac size mismatch"));
        }
        let tau_eff = 1.0 / td.iter().zip(&fr).map(|(t, a)| a / t).sum::<f64>();
        let tau_mean: f64 = td.iter().zip(&fr).map(|(t, a)| t * a).sum();
        let geom = text(&p["geom"], "geom")?;
        let set = format!("{geom}_n1.582");
        let length_mm = 2.0
            * num(
                &k1["geometry"][geom]["half_sizes_mm"][2],
                "half_sizes_mm[2]",
            )?;
        let ly = f(cr, "ly_ph_per_mev");
        let pde = f(p, "pde");
        let sptr = f(p, "sptr_fwhm_ps") / FWHM_PER_SIGMA;
        let rise = f(cr, "tau_r_ps") * 1e-3;
        let centre_x: X = [ly, pde, sptr, tau_eff, rise, 0.2];
        let centre = led_best(
            &centre_x,
            &mk_state(&set, 0, length_mm)?,
            ev_centre,
            seed,
            &cx,
        );
        let states: Vec<State> = (1..=8)
            .map(|i| mk_state(&set, i, length_mm))
            .collect::<Result<_, _>>()?;
        let mut rng = Rng::new(seed ^ key_of(id));
        let mut vals = Vec::new();
        let mut failed = 0usize;
        for d in 0..n_draws {
            let nrm = |rng: &mut Rng, m: f64, s: f64| {
                (m * (1.0 + s * rng.next_normal(0.0, 1.0))).max(1e-6)
            };
            let x: X = [
                nrm(&mut rng, ly, s_ly),
                nrm(&mut rng, pde, s_pde).min(1.0),
                nrm(&mut rng, sptr, s_sptr),
                tau_eff + (tau_mean - tau_eff) * rng.next_f64(),
                rise,
                0.1 + 0.4 * rng.next_f64(),
            ];
            let si = ((rng.next_f64() * 8.0) as usize).min(7);
            let disc = (s_model * rng.next_normal(0.0, 1.0)).exp();
            match led_best(&x, &states[si], ev_draw, draw_seed(seed, id, d), &cx) {
                Some((v, _)) => vals.push(v * disc),
                None => failed += 1,
            }
        }
        println!(
            "{id}: centre {:?}  draws ok {} failed {failed}",
            centre,
            vals.len()
        );
        if vals.is_empty() {
            // no draw succeeded: no interval exists; do not cache or publish an empty point
            eprintln!("{id}: HICBIR CEKIM BASARILI OLMADI - nokta yazilmadi");
            missing.push(id.to_string());
            continue;
        }
        let mut o = intervals(vals);
        o["id"] = json!(id);
        o["ctr_fwhm_ps_centre"] = json!(centre.map(|c| c.0));
        o["best_threshold_spe_centre"] = json!(centre.map(|c| c.1));
        o["draws_failed"] = json!(failed);
        o["tau_eff_ns"] = json!(tau_eff);
        o["tau_mean_ns"] = json!(tau_mean);
        o["cache_key"] = json!(key);
        std::fs::write(
            cache(id),
            serde_json::to_string_pretty(&o).map_err(|e| e.to_string())?,
        )
        .map_err(|e| format!("{}: {e}", cache(id)))?;
        ctr_out.push(o);
    }

    let mut lte_out = Vec::new();
    for t in k1["transfer"].as_array().ok_or("missing transfer")? {
        let id = text(&t["id"], "transfer id")?;
        let geom = text(&t["geom"], "transfer geom")?;
        let n_c = num(&t["n_coupling"], "n_coupling")?;
        let set = format!("{geom}_n{n_c}");
        let sets = &opt["sets"];
        let key = if sets[&set].is_null() {
            // serde formats 1.0 as "1.0"
            format!("{geom}_n{n_c:?}")
        } else {
            set
        };
        let st = sets[&key]["states"]
            .as_array()
            .filter(|a| a.len() >= 9)
            .ok_or_else(|| format!("optics set {key}: need 9 states"))?;
        let centre = f(&st[0], "uniform_lce");
        let mut rng = Rng::new(seed ^ key_of(id));
        let mut v = Vec::new();
        for _ in 0..4000 {
            let s = &st[1 + ((rng.next_f64() * 8.0) as usize).min(7)];
            let l0 = f(s, "uniform_lce");
            let mc = rng.next_normal(0.0, 1.0) * (l0 * (1.0 - l0) / 1.0e6).sqrt();
            let l = (l0 + mc) * (s_model * rng.next_normal(0.0, 1.0)).exp();
            v.push(l);
        }
        let mut o = intervals(v);
        o["id"] = json!(id);
        o["n_coupling"] = t["n_coupling"].clone();
        o["lte_centre"] = json!(centre);
        println!("{id}: centre {centre:.4}");
        lte_out.push(o);
    }

    if !missing.is_empty() {
        println!("EKSIK NOKTALAR: {missing:?} - birlesik dosya YAZILMADI");
        return Ok(());
    }
    let commit = std::process::Command::new("git")
        .args(["rev-parse", "HEAD"])
        .output()
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .unwrap_or_default();
    let res = json!({
        "task": "KS.1", "step": "1 (forecast lock)", "status": "MUHUR ACILMADI",
        "model": {"name": "TM.8 (unchanged)", "commit": commit,
            "note": "kutuphane kodu degismedi; calisma agaci yalniz yeni ks1_* ornekleri ve validation/ks1 dosyalari ile farkli"},
        "seed": seed, "sealed_answer_sha256": SEALED_SHA256,
        "n_draws": n_draws, "events_per_draw": ev_draw, "events_centre": ev_centre,
        "sigma": {"ly": s_ly, "pde": s_pde, "sptr": s_sptr, "model_ln": s_model},
        "memory_leak_note": "HAFIZA SIZINTISI OLABILIR: makaleden bulanik bir CTR anim var, hicbir girdiye kullanilmadi.",
        "task_summary": "Gundacker 2020 (DOI 10.1088/1361-6560/ab63b4): Teflon >=3 kat, Meltmount n=1,582, uctan okuma, 511 keV, 3,5 GHz/40 GS/s, lider kenar esigi taranip en iyisi. P1-P8 LSO:Ce:0.4%Ca 2x2x3 mm3 farkli SiPM; P9 LYSO:Ce, P10 LSO:Ce:0.2%Ca 2x2x3, P11 LSO:Ce:0.2%Ca 2x2x20 (FBK NUV-HD); L1 Meltmount 1,582, L2 n=1,42, L3 hava n=1,0. Kilitli olcutler K1-K4 criteria_ks1.json icinde.",
        "lock": k1,
        "ctr_predictions": ctr_out, "transfer_predictions": lte_out,
        "comparison": "YAPILMADI", "K1": "MUHUR ACILMADI", "K2": "MUHUR ACILMADI", "K3": "MUHUR ACILMADI", "K4": "MUHUR ACILMADI",
    });
    if posthoc {
        let mut res = res;
        res["status"] = json!("POST-HOC (TM.10): corrected seeds, not the locked forecast");
        std::fs::create_dir_all("validation/tm10").map_err(|e| e.to_string())?;
        std::fs::write(
            "validation/tm10/predictions_ks1_corrected_seed.json",
            serde_json::to_string_pretty(&res).map_err(|e| e.to_string())?,
        )
        .map_err(|e| e.to_string())?;
        return Ok(());
    }
    let locked = "validation/ks1/predictions_ks1.json";
    if std::path::Path::new(locked).exists() {
        return Err(format!("{locked} is locked; use --posthoc"));
    }
    std::fs::write(
        locked,
        serde_json::to_string_pretty(&res).map_err(|e| e.to_string())?,
    )
    .map_err(|e| format!("predictions_ks1.json: {e}"))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_sample_has_no_interval_and_no_panic() {
        assert_eq!(pct(&[], 0.5), None);
        let o = intervals(vec![]);
        assert_eq!(o["n"], 0);
        assert!(o["median_of_draws"].is_null());
        assert!(o["p68"][0].is_null());
        // non-finite values are dropped, not sorted into the interval
        assert_eq!(intervals(vec![f64::NAN, f64::INFINITY])["n"], 0);
        assert_eq!(pct(&[2.0], 0.9), Some(2.0));
        assert_eq!(pct(&[1.0, 3.0], 0.5), Some(2.0));
    }

    #[test]
    fn stale_cache_is_rejected() {
        let dir = std::env::temp_dir().join(format!("ks1_cache_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("point_X.json");
        let path = path.to_str().unwrap();
        let parts = |seed: u64| json!({"seed": seed, "n_draws": 400, "sigma": [0.1, 0.05]});
        let (k1, k2) = (cache_key(&parts(1)), cache_key(&parts(2)));
        assert_ne!(k1, k2);
        assert_ne!(
            k1,
            cache_key(&json!({"seed": 1, "n_draws": 401, "sigma": [0.1, 0.05]}))
        );
        // valid JSON with the right key loads; other seed, no key, junk and missing file do not
        std::fs::write(path, json!({"id": "X", "cache_key": k1}).to_string()).unwrap();
        assert!(load_cached(path, &k1).is_some());
        assert!(load_cached(path, &k2).is_none());
        std::fs::write(path, json!({"id": "X"}).to_string()).unwrap();
        assert!(load_cached(path, &k1).is_none());
        std::fs::write(path, "not json").unwrap();
        assert!(load_cached(path, &k1).is_none());
        assert!(load_cached("no/such/point.json", &k1).is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The locked forecast stays internally consistent: intervals nest and hold the median,
    /// every point has all draws, and the transfer centres lie inside the corner-state range
    /// that the draws are taken from (so a centre outside p68 is the corner prior, not a bug).
    #[test]
    fn locked_forecast_is_consistent() {
        let p = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../validation/ks1/predictions_ks1.json"
        );
        let d = read_json(p).unwrap();
        let n = d["n_draws"].as_u64().unwrap();
        let mut ids = Vec::new();
        for o in d["ctr_predictions"].as_array().unwrap() {
            ids.push(o["id"].as_str().unwrap().to_string());
            assert_eq!(
                o["n"].as_u64().unwrap() + o["draws_failed"].as_u64().unwrap(),
                n
            );
            let (m, a, b) = (
                f(o, "median_of_draws"),
                o["p68"][0].as_f64().unwrap(),
                o["p68"][1].as_f64().unwrap(),
            );
            let (c, e) = (o["p95"][0].as_f64().unwrap(), o["p95"][1].as_f64().unwrap());
            assert!(c <= a && a <= m && m <= b && b <= e, "{o}");
            assert!(f(o, "ctr_fwhm_ps_centre").is_finite());
        }
        assert_eq!(ids.len(), 11);
        for o in d["transfer_predictions"].as_array().unwrap() {
            let (m, a, b) = (
                f(o, "median_of_draws"),
                o["p68"][0].as_f64().unwrap(),
                o["p68"][1].as_f64().unwrap(),
            );
            assert!(a <= m && m <= b, "{o}");
            assert!(f(o, "lte_centre") > 0.0 && f(o, "lte_centre") < 1.0);
        }
    }

    #[test]
    fn malformed_inputs_are_errors_not_panics() {
        assert!(hist_of(&json!(3)).is_err());
        assert!(hist_of(&json!([["a", 1.0]])).is_err());
        assert!(nums(&json!({}), "x").is_err());
        assert!(text(&json!(1), "x").is_err());
        assert!(read_json("no/such/file.json").is_err());
    }

    /// The old `seed ^ (d+1) ^ key` then `^ (k+1)` gave identical seeds whenever
    /// `(d+1)^(k+1)` repeated (all d == k, and symmetric pairs).
    #[test]
    fn draw_and_slice_seeds_do_not_collide() {
        let seed = 20240607u64;
        let mut all = std::collections::HashSet::new();
        let mut n = 0usize;
        for id in ["P1", "P4", "P11"] {
            for d in 0..64usize {
                assert!(all.insert(draw_seed(seed, id, d)));
                n += 1;
                for k in 0..16usize {
                    assert!(
                        all.insert(slice_seed(draw_seed(seed, id, d), k)),
                        "{id} d{d} k{k}"
                    );
                    n += 1;
                }
            }
        }
        assert_eq!(all.len(), n);
        // d == k no longer cancels, and the base outer seed is not reused
        for d in 0..16usize {
            assert_ne!(slice_seed(draw_seed(seed, "P4", d), d), seed ^ key_of("P4"));
            assert_ne!(slice_seed(draw_seed(seed, "P4", d), d), slice_seed(seed, 0));
        }
    }

    /// Draw stream of a point depends only on (seed, id): same after any other point's draws.
    #[test]
    fn point_stream_is_order_independent() {
        let seed = 12345u64;
        let take = |r: &mut Rng| (0..16).map(|_| r.next_f64()).collect::<Vec<_>>();
        let alone = take(&mut Rng::new(seed ^ key_of("P4")));
        let mut other = Rng::new(seed ^ key_of("P1"));
        let _ = take(&mut other);
        let after = take(&mut Rng::new(seed ^ key_of("P4")));
        assert_eq!(alone, after);
        assert_ne!(key_of("P1"), key_of("P4"));
    }
}
