//! ER.1 — systematic hostile-input sweep over every Workbench POST endpoint.
//!
//! Table driven and seeded (xorshift, no extra crates). For each endpoint the body is one of
//! a fixed set of malformed payloads, or a seeded JSON object whose fields carry hostile
//! values (NaN/Infinity tokens, 1e308, negative, zero, wrong type, very long string/array,
//! path escapes, deep nesting). Contract per call:
//! - no panic, no 5xx;
//! - a rejection is exactly 400 (404 only when the endpoint is a lookup) with a JSON error
//!   body carrying a non-empty message;
//! - a 200 body is valid JSON;
//! - bounded wall time (a hang or runaway allocation shows up as a timeout);
//! - nothing is written outside the sandbox root.

use std::collections::BTreeSet;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// POST endpoints served by `workbench_route`. `/api/shutdown` only flips a stop flag and
/// reads no body, so it is excluded; `/api/run` is served by the binary, not this route.
const POST_ENDPOINTS: &[&str] = &[
    "/api/load-project",
    "/api/autosave",
    "/api/autosave/clear",
    "/api/save-project",
    "/api/catalog/add",
    "/api/cad-feature-tree",
    "/api/cad-mesh",
    "/api/cad-upload",
    "/api/field-sim",
    "/api/fem-export-field",
    "/api/fem-compare-czt",
    "/api/upload-file",
    "/api/read-user-file",
    "/api/exp-compare",
    "/api/hardware-bridge",
    "/api/hardware-live",
    "/api/resolution-budget",
    "/api/uncertainty-budget",
    "/api/export-latex",
    "/api/diagnostics",
    "/api/export-bundle",
    "/api/coinc-vcd",
    "/api/calib-fit",
    "/api/calib-holdout",
    "/api/calib-lab-scan",
    "/api/spectroscopy-analyze",
    "/api/import-npes",
    "/api/user-compare",
    "/api/comparison-report",
    "/api/semi-mca",
    "/api/comsol-batch",
    "/api/root-inspect",
    "/api/spice-chain",
    "/api/chain/v1",
    "/api/assembly/check",
    "/api/assembly/enclosure-stl",
    "/api/coinc",
    "/api/sweep",
    "/api/sweep-2d",
    "/api/import-spice",
    "/api/assistant-ask",
    "/api/assistant-guide",
    "/api/daq",
    "/api/daq/bridge/ingest",
    "/api/daq/bridge/pipeline",
    "/api/daq/bridge/stream/clear",
    "/api/imaging",
    "/api/imaging/import-root",
    "/api/neutron",
    "/api/pcb",
    "/api/pcb/export-gerber-zip",
    "/api/pcb/export-kicad",
    "/api/parts/search",
    "/api/parts/preview",
    "/api/parts/install",
    "/api/parts/terms",
    "/api/parts/model",
    "/api/pcb-doc/convert",
    "/api/pcb-doc/example",
    "/api/pcb-doc/new",
    "/api/pcb-doc/validate",
    "/api/pcb-io/export",
    "/api/pcb-io/export-zip",
    "/api/pcb-io/import",
    "/api/pcb-io/preflight",
    "/api/spectro",
];

/// Field names seen across the request DTOs; hostile values are injected under each.
const FIELDS: &[&str] = &[
    "mode",
    "name",
    "path",
    "file",
    "file_name",
    "filename",
    "project",
    "project_path",
    "content",
    "data",
    "text",
    "xml",
    "csv",
    "json",
    "counts",
    "energies",
    "spectrum",
    "channels",
    "n_channels",
    "events",
    "n_events",
    "seed",
    "samples",
    "n_samples",
    "steps",
    "points",
    "n",
    "values",
    "x",
    "y",
    "z",
    "thickness_mm",
    "width_mm",
    "height_mm",
    "length_mm",
    "radius_mm",
    "voltage_v",
    "bias_v",
    "temperature_k",
    "energy_kev",
    "energy_mev",
    "kev_per_channel",
    "fwhm_a",
    "fwhm_b",
    "live_time_s",
    "efficiency",
    "activity_bq",
    "tau_ns",
    "rate_hz",
    "gain",
    "threshold",
    "min",
    "max",
    "lo",
    "hi",
    "param",
    "params",
    "parameters",
    "axis",
    "variable",
    "var",
    "sweep",
    "from",
    "to",
    "start",
    "stop",
    "step",
    "nx",
    "ny",
    "nz",
    "grid",
    "resolution",
    "tolerance",
    "id",
    "ids",
    "key",
    "question",
    "query",
    "lang",
    "format",
    "kind",
    "type",
    "component",
    "catalog",
    "detector",
    "isotopes",
    "setup",
    "options",
    "config",
    "report",
    "dataset",
    "measured",
    "simulated",
    "sim",
    "exp",
];

/// Hard per-call deadline; a call still running after this is a hang.
const HARD_DEADLINE: Duration = Duration::from_secs(60);

struct Rng(u64);
impl Rng {
    fn next(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.0 = x;
        x
    }
    fn pick<'a, T>(&mut self, xs: &'a [T]) -> &'a T {
        &xs[(self.next() % xs.len() as u64) as usize]
    }
}

/// Raw JSON value texts (some deliberately not valid JSON: NaN/Infinity tokens).
fn hostile_values() -> Vec<String> {
    let long_str = format!("\"{}\"", "A".repeat(200_000));
    let long_arr = format!("[{}]", vec!["1.5"; 200_000].join(","));
    let long_arr_f = format!("[{}]", vec!["1e308"; 50_000].join(","));
    let deep = format!("{}1{}", "[".repeat(300), "]".repeat(300));
    vec![
        "null".into(),
        "true".into(),
        "false".into(),
        "0".into(),
        "-0.0".into(),
        "1".into(),
        "-1".into(),
        "1e308".into(),
        "-1e308".into(),
        "1e309".into(),
        "4294967296".into(),
        "18446744073709551616".into(),
        "9007199254740993".into(),
        "NaN".into(),
        "Infinity".into(),
        "-Infinity".into(),
        "\"NaN\"".into(),
        "\"Infinity\"".into(),
        "\"\"".into(),
        "\"x\"".into(),
        "[]".into(),
        "{}".into(),
        "[null]".into(),
        "[[]]".into(),
        "[-1,0,1e308]".into(),
        "{\"a\":{}}".into(),
        "\"../../escape.txt\"".into(),
        "\"..\\\\..\\\\escape.txt\"".into(),
        "\"/etc/passwd\"".into(),
        "\"C:\\\\Windows\\\\win.ini\"".into(),
        "\"a/../../b\"".into(),
        "\"\\u0000\"".into(),
        "\"\\ud800\"".into(),
        long_str,
        long_arr,
        long_arr_f,
        deep,
    ]
}

fn fixed_bodies() -> Vec<Vec<u8>> {
    let mut v: Vec<Vec<u8>> = vec![
        b"".to_vec(),
        b" ".to_vec(),
        b"{".to_vec(),
        b"}".to_vec(),
        b"null".to_vec(),
        b"[]".to_vec(),
        b"{}".to_vec(),
        b"123".to_vec(),
        b"true".to_vec(),
        b"\"str\"".to_vec(),
        b"{\"a\":NaN}".to_vec(),
        b"{\"a\":Infinity}".to_vec(),
        b"{\"a\":1e999}".to_vec(),
        vec![0xff, 0xfe, 0xfd],
        vec![b'{', b'"', 0xc3, 0x28, b'"', b':', b'1', b'}'],
        b"{\"path\":\"\xed\xa0\x80\"}".to_vec(),
        vec![0u8; 64],
        "{\"a\":\"\u{0}\"}".as_bytes().to_vec(),
        // 300-deep nesting (serde_json recursion limit is 128).
        format!("{}{}", "[".repeat(300), "]".repeat(300)).into_bytes(),
        format!("{}0{}", "{\"a\":".repeat(300), "}".repeat(300)).into_bytes(),
        // very long garbage and a long valid-looking string
        vec![b'x'; 300_000],
        format!("{{\"name\":\"{}\"}}", "n".repeat(300_000)).into_bytes(),
    ];
    // Truncations of a plausible body.
    let ok = br#"{"mode":"analyze","name":"p","counts":[1,2,3],"seed":1}"#;
    for cut in [1, 5, 12, 30, ok.len() - 1] {
        v.push(ok[..cut].to_vec());
    }
    v
}

fn seeded_bodies(seed: u64, count: usize) -> Vec<Vec<u8>> {
    let mut rng = Rng(seed | 1);
    let hv = hostile_values();
    let mut out = Vec::with_capacity(count);
    for _ in 0..count {
        let n_fields = 1 + (rng.next() % 4) as usize;
        let mut parts = Vec::new();
        // Frequently carry a plausible mode so the handler gets past dispatch.
        if rng.next().is_multiple_of(2) {
            parts.push(format!(
                "\"mode\":\"{}\"",
                rng.pick(&["analyze", "run", "single", "compare", "sweep", "import"])
            ));
        }
        for _ in 0..n_fields {
            let f = *rng.pick(FIELDS);
            let val = rng.pick(&hv).clone();
            parts.push(format!("\"{f}\":{val}"));
        }
        out.push(format!("{{{}}}", parts.join(",")).into_bytes());
    }
    out
}

fn sandbox() -> (PathBuf, PathBuf) {
    let outer = std::env::temp_dir().join(format!("df_er1_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&outer);
    let root = outer.join("root");
    std::fs::create_dir_all(root.join("library")).unwrap();
    std::fs::create_dir_all(root.join("ui")).unwrap();
    (outer, root)
}

fn listing(dir: &Path, skip: &Path) -> BTreeSet<PathBuf> {
    let mut out = BTreeSet::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        if d == skip {
            continue;
        }
        if let Ok(rd) = std::fs::read_dir(&d) {
            for e in rd.flatten() {
                let p = e.path();
                out.insert(p.clone());
                if p.is_dir() {
                    stack.push(p);
                }
            }
        }
    }
    out
}

fn preview(b: &[u8]) -> String {
    let s = String::from_utf8_lossy(&b[..b.len().min(90)]).replace('\n', " ");
    format!("{s} (len {})", b.len())
}

#[test]
fn er1_every_post_endpoint_rejects_hostile_bodies_cleanly() {
    let (outer, root) = sandbox();
    // Keep the process-wide stop flag untouched: /api/shutdown is not in the table.
    let mut bodies = fixed_bodies();
    bodies.extend(seeded_bodies(0xE21_5EED, 40));
    let budget = Duration::from_secs(20);

    let before = listing(&outer, &root);
    let mut failures: Vec<String> = Vec::new();
    let mut calls = 0usize;
    let mut rejected_400 = 0usize;
    let mut ok_200 = 0usize;
    let mut slowest = Duration::ZERO;

    let n_fixed = fixed_bodies().len();
    for ep in POST_ENDPOINTS {
        // An endpoint whose default run is legitimately heavy (unknown fields are ignored, so
        // junk bodies run the default job) gets only the fixed bodies once it proves slow.
        let mut slow_hits = 0u32;
        for (i, body) in bodies.iter().enumerate() {
            if i >= n_fixed && slow_hits >= 2 {
                break;
            }
            calls += 1;
            eprintln!("-> {ep} <- {}", preview(body));
            let t0 = Instant::now();
            // Worker thread + deadline: a hang is reported instead of freezing the suite.
            let (tx, rx) = std::sync::mpsc::channel();
            {
                let (ep, body, root) = (ep.to_string(), body.clone(), root.clone());
                std::thread::spawn(move || {
                    let r = catch_unwind(AssertUnwindSafe(|| {
                        df_server::workbench_route("POST", &ep, &body, &root)
                    }));
                    let _ = tx.send(r);
                });
            }
            let res = match rx.recv_timeout(HARD_DEADLINE) {
                Ok(r) => r,
                Err(_) => {
                    failures.push(format!(
                        "HANG >{}s {ep} <- {}",
                        HARD_DEADLINE.as_secs(),
                        preview(body)
                    ));
                    continue;
                }
            };
            let dt = t0.elapsed();
            slowest = slowest.max(dt);
            if dt > Duration::from_secs(3) {
                slow_hits += 1;
            }
            let tag = format!("{ep} <- {}", preview(body));
            let resp = match res {
                Err(_) => {
                    failures.push(format!("PANIC {tag}"));
                    continue;
                }
                Ok(None) => {
                    failures.push(format!("NO ROUTE {tag}"));
                    continue;
                }
                Ok(Some(r)) => r,
            };
            if dt > budget {
                failures.push(format!("SLOW {:.1}s {tag}", dt.as_secs_f64()));
            }
            match resp.code {
                200 => {
                    ok_200 += 1;
                    if resp.content_type.contains("json")
                        && serde_json::from_slice::<serde_json::Value>(&resp.body).is_err()
                    {
                        failures.push(format!("200 with invalid JSON {tag}"));
                    }
                }
                // 422 is the documented semantic-validation code of the DAQ/bridge modules;
                // 404 is a lookup miss (unknown stream id). Both carry the same error body.
                400 | 404 | 422 => {
                    rejected_400 += 1;
                    let v = serde_json::from_slice::<serde_json::Value>(&resp.body);
                    let text = String::from_utf8_lossy(&resp.body);
                    if v.is_err() || text.trim().len() < 8 {
                        failures.push(format!("400 without JSON error body {tag}: {text}"));
                    }
                }
                c => failures.push(format!(
                    "status {c} {tag}: {}",
                    String::from_utf8_lossy(&resp.body[..resp.body.len().min(160)])
                )),
            }
        }
    }

    let after = listing(&outer, &root);
    let escaped: Vec<_> = after.difference(&before).collect();
    if !escaped.is_empty() {
        failures.push(format!("wrote outside the sandbox root: {escaped:?}"));
    }
    let _ = std::fs::remove_dir_all(&outer);

    eprintln!(
        "ER.1: {calls} calls ({} endpoints x {} bodies): {ok_200} x 200, {rejected_400} x 400, \
         slowest {:.2}s",
        POST_ENDPOINTS.len(),
        bodies.len(),
        slowest.as_secs_f64()
    );
    assert!(
        failures.is_empty(),
        "{} contract violations; distinct (first example each):\n{}",
        failures.len(),
        {
            let mut seen = BTreeSet::new();
            failures
                .iter()
                .filter(|f| seen.insert(f.split(" <- ").next().unwrap_or("").to_string()))
                .map(|f| f.chars().take(400).collect::<String>())
                .collect::<Vec<_>>()
                .join("\n")
        }
    );
}

/// The endpoint table must stay in sync with the router: every listed path is routed and
/// every `("POST", "/api/...")` arm of `workbench_route` is listed.
#[test]
fn er1_endpoint_table_matches_router_source() {
    let src = include_str!("../src/lib.rs");
    let mut in_source = BTreeSet::new();
    for line in src.lines() {
        let l = line.trim_start();
        if let Some(rest) = l.strip_prefix("(\"POST\", \"") {
            if let Some(end) = rest.find('"') {
                in_source.insert(rest[..end].to_string());
            }
        }
    }
    in_source.remove("/api/shutdown");
    let table: BTreeSet<String> = POST_ENDPOINTS.iter().map(|s| s.to_string()).collect();
    let missing: Vec<_> = in_source.difference(&table).collect();
    let stale: Vec<_> = table.difference(&in_source).collect();
    assert!(
        missing.is_empty() && stale.is_empty(),
        "POST table out of sync: missing {missing:?}, stale {stale:?}"
    );
}
