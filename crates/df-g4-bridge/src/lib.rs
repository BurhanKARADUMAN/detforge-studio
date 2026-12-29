use df_engine_lod0::{lookup_isotope, stack_transmission, TransportArtifact, TransportEvent};
use df_schema::ShieldLayer;
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::thread;
use std::time::Duration;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct G4RunRequest {
    pub particle: String,
    pub energy_kev: f64,
    pub events: usize,
    pub seed: u64,
    pub material: String,
    pub shape: String,
    pub x_mm: f64,
    pub y_mm: f64,
    pub z_mm: f64,
    pub r_mm: f64,
    #[serde(default)]
    pub optical_mode: bool,
    #[serde(default = "default_optical_yield_scale")]
    pub optical_yield_scale: f64,
    #[serde(default)]
    pub isotope: Option<String>,
    #[serde(default)]
    pub isotope_mix: Vec<df_schema::IsotopeMixEntry>,
    #[serde(default)]
    pub shielding_layers: Vec<ShieldLayer>,
    /// Extra `run_config.txt` lines of the primary source (empty: pencil beam at `energy_kev`).
    #[serde(default)]
    pub source_config: String,
    /// Fraction of 4π the source emits into (isotropic sources forced into the crystal cone).
    #[serde(default = "default_geometric_efficiency")]
    pub geometric_efficiency: f64,
}

fn default_geometric_efficiency() -> f64 {
    1.0
}

fn default_optical_yield_scale() -> f64 {
    0.02
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OpticalSummary {
    pub optical_mode: bool,
    pub yield_scale: f64,
    pub total_created: u64,
    pub total_detected: u64,
    pub measured_lce: f64,
    pub mean_arrival_ns: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct G4ShieldingSummary {
    pub physical_shielding: bool,
    pub n_primaries: u64,
    pub n_events_entering_crystal: u64,
    pub n_uncollided_entering_crystal: u64,
    pub n_scattered_entering_crystal: u64,
    pub n_fluorescence_entering_crystal: u64,
    pub n_fluorescence_created_in_shield: u64,
    pub observed_g4_transmission: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct G4RunSummary {
    pub root_file_path: String,
    pub tracks_json_path: String,
    pub events_csv_path: String,
    #[serde(default)]
    pub optical_summary: Option<OpticalSummary>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shielding_summary: Option<G4ShieldingSummary>,
}

#[derive(Debug, Clone)]
pub struct G4RunOutput {
    pub transport: TransportArtifact,
    pub summary: G4RunSummary,
}

pub use df_core::wsl::{strip_win_unc, win_path_to_wsl};

/// Locates compiled `runners/g4-runner/build/df-g4-runner` binary relative to project root.
pub fn detect_g4_runner(project_root: &Path) -> Option<PathBuf> {
    let candidate = project_root
        .join("runners")
        .join("g4-runner")
        .join("build")
        .join("df-g4-runner");
    if candidate.is_file() {
        Some(strip_win_unc(&candidate))
    } else {
        None
    }
}

pub fn parse_g4_events_csv(text: &str) -> Result<Vec<TransportEvent>, String> {
    let mut events = Vec::new();
    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') || trimmed.starts_with("event_id") {
            continue;
        }
        let parts: Vec<&str> = trimmed.split(',').collect();
        if parts.len() < 3 {
            continue;
        }
        let event_id = parts[0]
            .trim()
            .parse::<usize>()
            .map_err(|e| format!("Bad event_id in Geant4 CSV: {e}"))?;
        let edep_kev = parts[1]
            .trim()
            .parse::<f64>()
            .map_err(|e| format!("Bad edep_kev in Geant4 CSV: {e}"))?;
        let interaction = parts[2].trim().to_string();
        if edep_kev.is_finite() && edep_kev > 0.0 {
            events.push(TransportEvent {
                event_id,
                edep_kev,
                interaction,
            });
        }
    }
    Ok(events)
}

/// Progress reported by the Geant4 runner while it is running.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct G4Progress {
    pub events_done: u64,
    pub events_total: u64,
}

/// Parses the runner's `progress.txt` (`events_done=N` and `events_total=M`).
pub fn parse_progress(text: &str) -> Option<G4Progress> {
    let mut done = None;
    let mut total = None;
    for line in text.lines() {
        if let Some((k, v)) = line.trim().split_once('=') {
            match k {
                "events_done" => done = v.trim().parse().ok(),
                "events_total" => total = v.trim().parse().ok(),
                _ => {}
            }
        }
    }
    Some(G4Progress {
        events_done: done?,
        events_total: total?,
    })
}

const POLL_INTERVAL: Duration = Duration::from_millis(100);

/// Stops the runner. On Windows the Linux process inside WSL is killed by PID (killing
/// `wsl.exe` alone can leave it running); the launcher process is then reaped.
fn kill_runner(child: &mut Child, pid_file: &Path) {
    if cfg!(windows) {
        // The PID file is written a moment after launch; give it up to ~1 s.
        for _ in 0..10 {
            let pid = fs::read_to_string(pid_file)
                .ok()
                .and_then(|s| s.trim().parse::<u32>().ok());
            if let Some(pid) = pid {
                let pid_s = pid.to_string();
                let _ = Command::new("wsl")
                    .args(["-e", "kill", "-KILL", pid_s.as_str()])
                    .output();
                break;
            }
            thread::sleep(Duration::from_millis(100));
        }
    }
    let _ = child.kill();
    let _ = child.wait();
}

fn g4_face_area_mm2(req: &G4RunRequest) -> f64 {
    if req.shape.eq_ignore_ascii_case("cylinder") {
        std::f64::consts::PI * req.r_mm.max(0.1) * req.r_mm.max(0.1)
    } else {
        req.x_mm.max(0.1) * req.y_mm.max(0.1)
    }
}

/// Checks whether the compiled `df-g4-runner` binary supports native 3D CSG shielding
/// (`--physical-shielding` CLI flag and `shielding_layers` config).
pub fn runner_supports_physical_shielding(runner_bin: &Path) -> bool {
    let Ok(bytes) = fs::read(runner_bin) else {
        return false;
    };
    const MARKER: &[u8] = b"--physical-shielding";
    bytes.windows(MARKER.len()).any(|w| w == MARKER)
}

/// Formats `ShieldLayer` entries into the `MAT:THICK_MM:APERTURE_MM;...` specification
/// consumed by `df-g4-runner`.
pub fn format_shielding_layers_config(layers: &[ShieldLayer]) -> String {
    layers
        .iter()
        .filter(|l| l.thickness_mm > 0.0)
        .map(|l| {
            let aper = l.aperture_mm.unwrap_or(0.0).max(0.0);
            format!(
                "{}:{:.6}:{:.6}",
                l.material.g4_material(),
                l.thickness_mm,
                aper
            )
        })
        .collect::<Vec<_>>()
        .join(";")
}

/// Computes primary event count to launch in Geant4 for a given emission line.
/// When `runner_has_physical_shielding` is `true`, full `events` are launched without
/// analytical Beer-Lambert pre-attenuation (avoiding double counting). When `false`,
/// falls back to narrow-beam analytical pre-attenuation.
pub fn plan_shielded_primaries(
    events: usize,
    layers: &[ShieldLayer],
    particle: &str,
    is_muon: bool,
    energy_kev: f64,
    face_area_mm2: f64,
    runner_has_physical_shielding: bool,
) -> usize {
    if layers.is_empty() || runner_has_physical_shielding {
        return events;
    }
    if df_engine_lod0::shielding::is_photon(particle) && !is_muon {
        let t = stack_transmission(layers, energy_kev, face_area_mm2);
        ((events as f64) * t).round() as usize
    } else {
        events
    }
}

/// Builds `run_config.txt` contents for `df-g4-runner`.
pub fn build_run_config_text(
    req: &G4RunRequest,
    wsl_out_dir: &str,
    use_physical_shielding: bool,
) -> String {
    let mut cfg_text = format!(
        "particle={}\nenergy_kev={:.6}\nevents={}\nseed={}\nmaterial={}\nshape={}\nx_mm={:.6}\ny_mm={:.6}\nz_mm={:.6}\nr_mm={:.6}\nout_dir={}\noptical_mode={}\noptical_yield_scale={:.6}\n",
        req.particle,
        req.energy_kev,
        req.events,
        req.seed,
        req.material,
        req.shape,
        req.x_mm,
        req.y_mm,
        req.z_mm,
        req.r_mm,
        wsl_out_dir,
        if req.optical_mode { 1 } else { 0 },
        req.optical_yield_scale
    );
    cfg_text.push_str(&req.source_config);
    if use_physical_shielding {
        let layers_spec = format_shielding_layers_config(&req.shielding_layers);
        if !layers_spec.is_empty() {
            cfg_text.push_str(&format!(
                "physical_shielding=1\nshielding_layers={layers_spec}\n"
            ));
        }
    }
    cfg_text
}

fn write_g4_shielding_macro(work_dir: &Path, req: &G4RunRequest, physical_3d: bool) {
    if req.shielding_layers.is_empty() {
        return;
    }
    let _ = fs::create_dir_all(work_dir);
    let mode_line = if physical_3d {
        "# Mode: 3D Physical Geant4 CSG Volumes (G4Box / G4SubtractionSolid + G4Tubs, Fluo ON)\n"
    } else {
        "# Mode: Narrow-beam Beer-Lambert fallback (pre-attenuated per emission line)\n"
    };
    let mut mac =
        format!("# Auto-generated DetForge Studio Geant4 shielding stack macro\n{mode_line}");
    let mut z_cursor = -0.5 * req.z_mm - 2.0;
    for (i, layer) in req.shielding_layers.iter().rev().enumerate() {
        let z_center = z_cursor - 0.5 * layer.thickness_mm;
        mac.push_str(&format!(
            "# Layer {}: material={} density={:.3} g/cm3 thickness={:.2} mm z_center={:.2} mm aperture={}\n",
            req.shielding_layers.len() - i,
            layer.material.g4_material(),
            layer.material.density_g_cm3(),
            layer.thickness_mm,
            z_center,
            layer
                .aperture_mm
                .map(|a| format!("{a:.2} mm"))
                .unwrap_or_else(|| "none".to_string())
        ));
        z_cursor -= layer.thickness_mm + 0.5;
    }
    let _ = fs::write(work_dir.join("shielding_geometry.mac"), mac);
}

/// Runs the Geant4 runner without progress reporting or cancellation.
pub fn run_geant4_transport(
    runner_bin: &Path,
    work_dir: &Path,
    req: &G4RunRequest,
) -> Result<G4RunOutput, String> {
    run_geant4_transport_with(runner_bin, work_dir, req, &mut |_| true)
}

/// Runs the compiled WSL2/Linux Geant4 runner and returns parsed hits + ROOT/track paths.
/// `on_progress` is called about every 100 ms with the latest progress; returning `false`
/// kills the runner and returns `Err("cancelled")`.
pub fn run_geant4_transport_with(
    runner_bin: &Path,
    work_dir: &Path,
    req: &G4RunRequest,
    on_progress: &mut dyn FnMut(G4Progress) -> bool,
) -> Result<G4RunOutput, String> {
    let has_phys_shield =
        !req.shielding_layers.is_empty() && runner_supports_physical_shielding(runner_bin);
    write_g4_shielding_macro(work_dir, req, has_phys_shield);

    let active_mix: Vec<(&df_schema::IsotopeSpec, f64)> = req
        .isotope_mix
        .iter()
        .filter(|e| e.weight.is_finite() && e.weight > 0.0)
        .filter_map(|e| lookup_isotope(&e.isotope).map(|s| (s, e.weight)))
        .collect();
    if !active_mix.is_empty() {
        let total_w: f64 = active_mix.iter().map(|(_, w)| *w).sum();
        let mut merged = Vec::new();
        let mut allocated = 0usize;
        let mut max_primary_kev = 0.0_f64;
        let mut labels = Vec::with_capacity(active_mix.len());
        let mut last_summary: Option<G4RunSummary> = None;
        let mut agg_shield = G4ShieldingSummary {
            physical_shielding: true,
            n_primaries: 0,
            n_events_entering_crystal: 0,
            n_uncollided_entering_crystal: 0,
            n_scattered_entering_crystal: 0,
            n_fluorescence_entering_crystal: 0,
            n_fluorescence_created_in_shield: 0,
            observed_g4_transmission: 0.0,
        };
        let mut saw_shield = false;

        for (idx, &(spec, w)) in active_mix.iter().enumerate() {
            labels.push(spec.id);
            max_primary_kev = max_primary_kev.max(spec.primary_energy_kev);
            let n_comp = if idx + 1 == active_mix.len() {
                req.events.saturating_sub(allocated)
            } else {
                ((req.events as f64) * (w / total_w)).round() as usize
            };
            allocated += n_comp;
            if n_comp == 0 {
                continue;
            }
            let mut sub_req = req.clone();
            sub_req.particle = spec.particle.to_string();
            sub_req.energy_kev = spec.primary_energy_kev;
            sub_req.events = n_comp;
            sub_req.seed = req.seed.wrapping_add((idx as u64 + 1) * 10_4729);
            sub_req.isotope = Some(spec.id.to_string());
            sub_req.isotope_mix.clear();
            let sub_dir = work_dir.join(format!("mix_{idx}_{}", spec.id));
            let done_base = (allocated - n_comp) as u64;
            let total_ev = req.events as u64;
            let out = run_geant4_transport_with(runner_bin, &sub_dir, &sub_req, &mut |p| {
                on_progress(G4Progress {
                    events_done: done_base + p.events_done,
                    events_total: total_ev,
                })
            })?;
            for mut ev in out.transport.events {
                ev.event_id = merged.len();
                merged.push(ev);
            }
            if let Some(ss) = &out.summary.shielding_summary {
                saw_shield = true;
                agg_shield.n_primaries += ss.n_primaries;
                agg_shield.n_events_entering_crystal += ss.n_events_entering_crystal;
                agg_shield.n_uncollided_entering_crystal += ss.n_uncollided_entering_crystal;
                agg_shield.n_scattered_entering_crystal += ss.n_scattered_entering_crystal;
                agg_shield.n_fluorescence_entering_crystal += ss.n_fluorescence_entering_crystal;
                agg_shield.n_fluorescence_created_in_shield += ss.n_fluorescence_created_in_shield;
            }
            last_summary = Some(out.summary);
        }
        if let Some(mut summary) = last_summary {
            if saw_shield && agg_shield.n_primaries > 0 {
                agg_shield.observed_g4_transmission =
                    agg_shield.n_events_entering_crystal as f64 / agg_shield.n_primaries as f64;
                summary.shielding_summary = Some(agg_shield);
            }
            return Ok(G4RunOutput {
                transport: TransportArtifact {
                    engine: if req.optical_mode {
                        "geant4-11.2-wsl2-optical".to_string()
                    } else {
                        "geant4-11.2-wsl2".to_string()
                    },
                    source_energy_kev: max_primary_kev.max(1.0),
                    crystal_thickness_mm: req.z_mm,
                    interacting_events: merged.len(),
                    total_primaries: req.events,
                    geometric_efficiency: req.geometric_efficiency,
                    isotope: Some(labels.join("+")),
                    events: merged,
                },
                summary,
            });
        }
    }

    if let Some(iso_id) = req.isotope.as_deref() {
        if let Some(spec) = lookup_isotope(iso_id) {
            if spec.lines.len() > 1 {
                let is_muon = spec.id.eq_ignore_ascii_case("Cosmic-Muon");
                let total_w: f64 = spec.lines.iter().map(|l| l.intensity).sum();
                let mut merged = Vec::new();
                let mut allocated = 0usize;
                let mut last_summary: Option<G4RunSummary> = None;
                let mut agg_shield = G4ShieldingSummary {
                    physical_shielding: true,
                    n_primaries: 0,
                    n_events_entering_crystal: 0,
                    n_uncollided_entering_crystal: 0,
                    n_scattered_entering_crystal: 0,
                    n_fluorescence_entering_crystal: 0,
                    n_fluorescence_created_in_shield: 0,
                    observed_g4_transmission: 0.0,
                };
                let mut saw_shield_summary = false;

                for (idx, line) in spec.lines.iter().enumerate() {
                    let count = if idx + 1 == spec.lines.len() {
                        req.events.saturating_sub(allocated)
                    } else {
                        ((req.events as f64) * (line.intensity / total_w)).round() as usize
                    };
                    allocated += count;
                    let tx_count = plan_shielded_primaries(
                        count,
                        &req.shielding_layers,
                        spec.particle,
                        is_muon,
                        line.energy_kev,
                        g4_face_area_mm2(req),
                        has_phys_shield,
                    );
                    if tx_count == 0 {
                        continue;
                    }
                    let mut sub_req = req.clone();
                    sub_req.particle = spec.particle.to_string();
                    sub_req.energy_kev = line.energy_kev;
                    sub_req.events = tx_count;
                    sub_req.seed = req.seed.wrapping_add((idx as u64 + 1) * 7919);
                    sub_req.isotope = None;
                    let sub_dir = work_dir.join(format!("line_{idx}"));
                    let done_base = (allocated - count) as u64;
                    let total_ev = req.events as u64;
                    let out = run_geant4_transport_single(
                        runner_bin,
                        &sub_dir,
                        &sub_req,
                        has_phys_shield,
                        &mut |p| {
                            on_progress(G4Progress {
                                events_done: done_base + p.events_done,
                                events_total: total_ev,
                            })
                        },
                    )?;
                    for mut ev in out.transport.events {
                        ev.event_id = merged.len();
                        merged.push(ev);
                    }
                    if let Some(ss) = &out.summary.shielding_summary {
                        saw_shield_summary = true;
                        agg_shield.n_primaries += ss.n_primaries;
                        agg_shield.n_events_entering_crystal += ss.n_events_entering_crystal;
                        agg_shield.n_uncollided_entering_crystal +=
                            ss.n_uncollided_entering_crystal;
                        agg_shield.n_scattered_entering_crystal += ss.n_scattered_entering_crystal;
                        agg_shield.n_fluorescence_entering_crystal +=
                            ss.n_fluorescence_entering_crystal;
                        agg_shield.n_fluorescence_created_in_shield +=
                            ss.n_fluorescence_created_in_shield;
                    }
                    last_summary = Some(out.summary);
                }
                if let Some(mut summary) = last_summary {
                    if saw_shield_summary && agg_shield.n_primaries > 0 {
                        agg_shield.observed_g4_transmission = agg_shield.n_events_entering_crystal
                            as f64
                            / agg_shield.n_primaries as f64;
                        summary.shielding_summary = Some(agg_shield);
                    }
                    return Ok(G4RunOutput {
                        transport: TransportArtifact {
                            engine: if req.optical_mode {
                                "geant4-11.2-wsl2-optical".to_string()
                            } else {
                                "geant4-11.2-wsl2".to_string()
                            },
                            source_energy_kev: spec.primary_energy_kev,
                            crystal_thickness_mm: req.z_mm,
                            interacting_events: merged.len(),
                            total_primaries: req.events,
                            geometric_efficiency: req.geometric_efficiency,
                            isotope: Some(spec.id.to_string()),
                            events: merged,
                        },
                        summary,
                    });
                }
            }
        }
    }

    if !req.shielding_layers.is_empty() && !has_phys_shield {
        let is_muon = req
            .isotope
            .as_deref()
            .is_some_and(|s| s.eq_ignore_ascii_case("Cosmic-Muon"));
        let tx = plan_shielded_primaries(
            req.events,
            &req.shielding_layers,
            &req.particle,
            is_muon,
            req.energy_kev,
            g4_face_area_mm2(req),
            false,
        );
        if tx == 0 {
            let empty_summary = G4RunSummary {
                root_file_path: String::new(),
                tracks_json_path: String::new(),
                events_csv_path: String::new(),
                optical_summary: None,
                shielding_summary: None,
            };
            return Ok(G4RunOutput {
                transport: TransportArtifact {
                    engine: "geant4-11.2-wsl2".to_string(),
                    source_energy_kev: req.energy_kev,
                    crystal_thickness_mm: req.z_mm,
                    interacting_events: 0,
                    total_primaries: req.events,
                    geometric_efficiency: req.geometric_efficiency,
                    isotope: req.isotope.clone(),
                    events: Vec::new(),
                },
                summary: empty_summary,
            });
        }
        if tx != req.events {
            let mut att_req = req.clone();
            att_req.events = tx;
            let mut out =
                run_geant4_transport_single(runner_bin, work_dir, &att_req, false, on_progress)?;
            out.transport.total_primaries = req.events;
            return Ok(out);
        }
    }

    run_geant4_transport_single(runner_bin, work_dir, req, has_phys_shield, on_progress)
}

fn run_geant4_transport_single(
    runner_bin: &Path,
    work_dir: &Path,
    req: &G4RunRequest,
    use_physical_shielding: bool,
    on_progress: &mut dyn FnMut(G4Progress) -> bool,
) -> Result<G4RunOutput, String> {
    fs::create_dir_all(work_dir).map_err(|e| {
        format!(
            "Cannot create Geant4 work dir '{}': {e}",
            work_dir.display()
        )
    })?;

    let csv_path = strip_win_unc(&work_dir.join("events.csv"));
    let root_path = strip_win_unc(&work_dir.join("step2_hits.root"));
    let tracks_path = strip_win_unc(&work_dir.join("tracks_sample.json"));
    let progress_path = strip_win_unc(&work_dir.join("progress.txt"));
    let shield_sum_path = strip_win_unc(&work_dir.join("shielding_summary.json"));
    let pid_path = strip_win_unc(&work_dir.join("g4.pid"));
    // Leftovers from an aborted run must not be mistaken for this run's output.
    for p in [&csv_path, &progress_path, &pid_path, &shield_sum_path] {
        let _ = fs::remove_file(p);
    }

    let wsl_out_dir = win_path_to_wsl(work_dir)?;
    let cfg_path = strip_win_unc(&work_dir.join("run_config.txt"));
    let active_phys_shield =
        use_physical_shielding && !format_shielding_layers_config(&req.shielding_layers).is_empty();
    let cfg_text = build_run_config_text(req, &wsl_out_dir, active_phys_shield);
    fs::write(&cfg_path, cfg_text)
        .map_err(|e| format!("Cannot write Geant4 config '{}': {e}", cfg_path.display()))?;

    // Output goes to files, not pipes, so a chatty runner can never block on a full pipe.
    let stdout_log = strip_win_unc(&work_dir.join("runner_stdout.log"));
    let stderr_log = strip_win_unc(&work_dir.join("runner_stderr.log"));
    let out_file = fs::File::create(&stdout_log)
        .map_err(|e| format!("Cannot create '{}': {e}", stdout_log.display()))?;
    let err_file = fs::File::create(&stderr_log)
        .map_err(|e| format!("Cannot create '{}': {e}", stderr_log.display()))?;

    let mut cmd = if cfg!(windows) {
        let wsl_bin = win_path_to_wsl(runner_bin)?;
        let wsl_cfg = win_path_to_wsl(&cfg_path)?;
        let wsl_pid = win_path_to_wsl(&pid_path)?;
        let extra_flag = if active_phys_shield {
            " '--physical-shielding'"
        } else {
            ""
        };
        // `exec` makes the recorded PID the runner's own PID.
        let bash_cmd = format!(
            "[ -f /usr/local/bin/geant4.sh ] && source /usr/local/bin/geant4.sh; echo $$ > '{wsl_pid}'; exec '{wsl_bin}' '{wsl_cfg}'{extra_flag}"
        );
        let mut c = Command::new("wsl");
        c.args(["-e", "bash", "-lc", &bash_cmd]);
        c
    } else {
        let mut c = Command::new(runner_bin);
        c.arg(&cfg_path);
        if active_phys_shield {
            c.arg("--physical-shielding");
        }
        c
    };
    cmd.stdin(Stdio::null())
        .stdout(Stdio::from(out_file))
        .stderr(Stdio::from(err_file));
    let mut child = cmd
        .spawn()
        .map_err(|e| format!("Failed launching Geant4 runner: {e}"))?;

    let mut current = G4Progress {
        events_done: 0,
        events_total: req.events as u64,
    };
    let status = loop {
        match child.try_wait() {
            Ok(Some(s)) => break s,
            Ok(None) => {}
            Err(e) => {
                kill_runner(&mut child, &pid_path);
                return Err(format!("Cannot poll Geant4 runner: {e}"));
            }
        }
        if let Some(p) = fs::read_to_string(&progress_path)
            .ok()
            .and_then(|t| parse_progress(&t))
        {
            current = p;
        }
        if !on_progress(current) {
            kill_runner(&mut child, &pid_path);
            return Err("cancelled".to_string());
        }
        thread::sleep(POLL_INTERVAL);
    };
    let _ = fs::remove_file(&pid_path);

    if !status.success() || !csv_path.is_file() {
        let stderr = fs::read_to_string(&stderr_log).unwrap_or_default();
        let stdout = fs::read_to_string(&stdout_log).unwrap_or_default();
        return Err(format!(
            "Geant4 runner failed (status {:?}).\nSTDERR: {}\nSTDOUT: {}",
            status.code(),
            stderr.trim(),
            stdout.trim()
        ));
    }

    let csv_txt = fs::read_to_string(&csv_path).map_err(|e| {
        format!(
            "Cannot read Geant4 events CSV '{}': {e}",
            csv_path.display()
        )
    })?;
    let events = parse_g4_events_csv(&csv_txt)?;

    let transport = TransportArtifact {
        engine: if req.optical_mode {
            "geant4-11.2-wsl2-optical".to_string()
        } else {
            "geant4-11.2-wsl2".to_string()
        },
        source_energy_kev: req.energy_kev,
        crystal_thickness_mm: req.z_mm,
        interacting_events: events.len(),
        total_primaries: req.events,
        isotope: req.isotope.clone(),
        events,
        geometric_efficiency: req.geometric_efficiency,
    };

    let opt_path = strip_win_unc(&work_dir.join("optical_summary.json"));
    let optical_summary = fs::read_to_string(&opt_path)
        .ok()
        .and_then(|txt| serde_json::from_str::<OpticalSummary>(&txt).ok());
    let shielding_summary = fs::read_to_string(&shield_sum_path)
        .ok()
        .and_then(|txt| serde_json::from_str::<G4ShieldingSummary>(&txt).ok());
    let summary = G4RunSummary {
        root_file_path: root_path.display().to_string(),
        tracks_json_path: tracks_path.display().to_string(),
        events_csv_path: csv_path.display().to_string(),
        optical_summary,
        shielding_summary,
    };

    Ok(G4RunOutput { transport, summary })
}
#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU32, Ordering};

    /// Temporary directory unique to this process and call, removed on drop (also when a test fails).
    struct TestDir(PathBuf);

    impl TestDir {
        fn new(tag: &str) -> Self {
            static N: AtomicU32 = AtomicU32::new(0);
            let n = N.fetch_add(1, Ordering::Relaxed);
            let d = std::env::temp_dir().join(format!("df_g4_{tag}_{}_{n}", std::process::id()));
            // a killed process may have left a directory under a recycled process id
            let _ = std::fs::remove_dir_all(&d);
            std::fs::create_dir_all(&d).unwrap();
            Self(d)
        }
    }

    impl std::ops::Deref for TestDir {
        type Target = Path;
        fn deref(&self) -> &Path {
            &self.0
        }
    }

    impl Drop for TestDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn parses_progress_file_and_rejects_partial() {
        let p = parse_progress("events_done=8000\nevents_total=400000\n").unwrap();
        assert_eq!(p.events_done, 8000);
        assert_eq!(p.events_total, 400_000);
        assert!(parse_progress("events_done=8000\n").is_none());
        assert!(parse_progress("").is_none());
        assert!(parse_progress("events_done=abc\nevents_total=5\n").is_none());
    }

    #[test]
    #[cfg_attr(
        not(feature = "geant4-tests"),
        ignore = "requires built Geant4 df-g4-runner; enable with --features df-g4-bridge/geant4-tests"
    )]
    fn real_runner_reports_progress_and_cancel_kills_process() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let Some(bin) = detect_g4_runner(&root) else {
            eprintln!("runner not built; skipping");
            return;
        };
        let dir = TestDir::new("cancel_test");
        let req = G4RunRequest {
            particle: "gamma".into(),
            energy_kev: 511.0,
            events: 3_000_000,
            seed: 1,
            material: "LYSO".into(),
            shape: "box".into(),
            x_mm: 3.0,
            y_mm: 3.0,
            z_mm: 20.0,
            r_mm: 10.0,
            optical_mode: false,
            optical_yield_scale: 0.02,
            source_config: String::new(),
            geometric_efficiency: 1.0,
            isotope: None,
            isotope_mix: Vec::new(),
            shielding_layers: Vec::new(),
        };
        let t0 = std::time::Instant::now();
        let mut saw = 0u64;
        // keep running until the first real progress report, then cancel
        let r = run_geant4_transport_with(&bin, &dir, &req, &mut |p| {
            saw = saw.max(p.events_done);
            p.events_done == 0
        });
        assert_eq!(r.err().as_deref(), Some("cancelled"));
        assert!(saw > 0, "never saw progress");
        assert!(
            t0.elapsed() < Duration::from_secs(30),
            "took {:?}",
            t0.elapsed()
        );
        thread::sleep(Duration::from_millis(500));
        let probe = if cfg!(windows) {
            Command::new("wsl")
                .args(["-e", "pgrep", "-f", "df-g4-runner"])
                .output()
        } else {
            Command::new("pgrep").args(["-f", "df-g4-runner"]).output()
        };
        let alive = probe.map(|o| o.status.success()).unwrap_or(false);
        assert!(!alive, "df-g4-runner still running after cancel");
    }

    #[test]
    fn parses_geant4_events_csv_cleanly() {
        let sample =
            "event_id,edep_kev,interaction\n0,511.0000,photoelectric\n4,284.1250,compton\n";
        let evs = parse_g4_events_csv(sample).unwrap();
        assert_eq!(evs.len(), 2);
        assert_eq!(evs[0].event_id, 0);
        assert!((evs[0].edep_kev - 511.0).abs() < 1e-6);
        assert_eq!(evs[1].interaction, "compton");
    }

    #[test]
    fn translates_windows_path_to_wsl() {
        let p = Path::new(r"C:\Users\example\detforge-studio\cache");
        assert_eq!(
            win_path_to_wsl(p).unwrap(),
            "/mnt/c/Users/example/detforge-studio/cache"
        );
    }

    #[test]
    fn serializes_all_eight_nist_shielding_materials_and_collimator_bore() {
        use df_schema::ShieldMaterial;

        let layers: Vec<ShieldLayer> = ShieldMaterial::ALL
            .iter()
            .enumerate()
            .map(|(i, &m)| ShieldLayer {
                material: m,
                thickness_mm: (i as f64 + 1.0) * 2.5,
                aperture_mm: if i == 1 { Some(2.0) } else { None },
            })
            .collect();
        let spec = format_shielding_layers_config(&layers);
        for expected in [
            "G4_Pb:2.500000:0.000000",
            "G4_W:5.000000:2.000000",
            "G4_Cu:7.500000:0.000000",
            "G4_Al:10.000000:0.000000",
            "G4_Fe:12.500000:0.000000",
            "G4_POLYETHYLENE:15.000000:0.000000",
            "G4_WATER:17.500000:0.000000",
            "G4_CONCRETE:20.000000:0.000000",
        ] {
            assert!(spec.contains(expected), "missing '{expected}' in '{spec}'");
        }

        let req = G4RunRequest {
            particle: "gamma".into(),
            energy_kev: 661.66,
            events: 5000,
            seed: 42,
            material: "LYSO".into(),
            shape: "box".into(),
            x_mm: 10.0,
            y_mm: 10.0,
            z_mm: 20.0,
            r_mm: 10.0,
            optical_mode: false,
            optical_yield_scale: 0.02,
            isotope: None,
            isotope_mix: Vec::new(),
            shielding_layers: vec![layers[0].clone(), layers[1].clone()],
            source_config: String::new(),
            geometric_efficiency: 1.0,
        };
        let cfg_phys = build_run_config_text(&req, "/tmp/g4_test", true);
        assert!(cfg_phys.contains("physical_shielding=1\n"));
        assert!(
            cfg_phys.contains("shielding_layers=G4_Pb:2.500000:0.000000;G4_W:5.000000:2.000000\n")
        );

        let cfg_legacy = build_run_config_text(&req, "/tmp/g4_test", false);
        assert!(!cfg_legacy.contains("physical_shielding="));
        assert!(!cfg_legacy.contains("shielding_layers="));
    }

    #[test]
    fn physical_shielding_runner_skips_pre_attenuation_while_legacy_falls_back() {
        use df_schema::ShieldMaterial;

        let pb_5mm = vec![ShieldLayer {
            material: ShieldMaterial::Pb,
            thickness_mm: 5.0,
            aperture_mm: None,
        }];
        let n_phys = plan_shielded_primaries(10_000, &pb_5mm, "gamma", false, 661.66, 100.0, true);
        assert_eq!(
            n_phys, 10_000,
            "physical 3D runner must receive all primaries without Beer-Lambert pre-attenuation"
        );

        let n_legacy =
            plan_shielded_primaries(10_000, &pb_5mm, "gamma", false, 661.66, 100.0, false);
        assert!(
            (5_000..6_000).contains(&n_legacy),
            "legacy fallback must pre-attenuate 662 keV through 5 mm Pb (~53.5%), got {n_legacy}"
        );

        // Capability probe distinguishes marker-bearing runner from legacy binary
        let tmp = TestDir::new("cap_probe_test");
        let new_bin = tmp.join("mock_new_runner");
        let old_bin = tmp.join("mock_old_runner");
        fs::write(&new_bin, b"ELF...\0--physical-shielding\0").unwrap();
        fs::write(&old_bin, b"ELF...\0run_config.txt\0").unwrap();
        assert!(runner_supports_physical_shielding(&new_bin));
        assert!(!runner_supports_physical_shielding(&old_bin));
    }

    #[test]
    #[cfg_attr(
        not(feature = "geant4-tests"),
        ignore = "requires built Geant4 df-g4-runner; enable with --features df-g4-bridge/geant4-tests"
    )]
    fn real_runner_5mm_pb_attenuates_662kev_with_buildup_and_fluorescence() {
        use df_schema::ShieldMaterial;

        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let Some(bin) = detect_g4_runner(&root) else {
            eprintln!("runner not built; skipping");
            return;
        };
        assert!(
            runner_supports_physical_shielding(&bin),
            "rebuilt df-g4-runner must support --physical-shielding"
        );

        let base_dir = TestDir::new("pb5mm_verify");

        let unshielded_req = G4RunRequest {
            particle: "gamma".into(),
            energy_kev: 661.66,
            events: 8_000,
            seed: 2026,
            material: "LYSO".into(),
            shape: "box".into(),
            x_mm: 15.0,
            y_mm: 15.0,
            z_mm: 20.0,
            r_mm: 10.0,
            optical_mode: false,
            optical_yield_scale: 0.02,
            isotope: None,
            isotope_mix: Vec::new(),
            shielding_layers: Vec::new(),
            source_config: String::new(),
            geometric_efficiency: 1.0,
        };
        let out_bare = run_geant4_transport(&bin, &base_dir.join("bare"), &unshielded_req).unwrap();

        let pb_layer = ShieldLayer {
            material: ShieldMaterial::Pb,
            thickness_mm: 5.0,
            aperture_mm: None,
        };
        let mut shielded_req = unshielded_req.clone();
        shielded_req.shielding_layers = vec![pb_layer.clone()];
        let out_pb = run_geant4_transport(&bin, &base_dir.join("pb5mm"), &shielded_req).unwrap();

        assert_eq!(out_pb.transport.total_primaries, 8_000);
        assert!(
            out_pb.transport.interacting_events < out_bare.transport.interacting_events,
            "5 mm Pb must attenuate 662 keV crystal hits: bare={} vs pb={}",
            out_bare.transport.interacting_events,
            out_pb.transport.interacting_events
        );

        let ss = out_pb
            .summary
            .shielding_summary
            .as_ref()
            .expect("physical Geant4 run must emit shielding_summary.json");
        assert!(ss.physical_shielding);
        assert_eq!(ss.n_primaries, 8_000);

        let t_narrow = stack_transmission(&[pb_layer], 661.66, 225.0);
        let build_up = ss.observed_g4_transmission / t_narrow;
        // Binomial counting error of the observed fraction (benchmark h, metric h4).
        let p = ss.observed_g4_transmission;
        let build_up_sigma = (p * (1.0 - p) / ss.n_primaries as f64).sqrt() / t_narrow;
        eprintln!(
            "benchmark h4: G4={p:.4} narrow={t_narrow:.4} B={build_up:.4} sigma={build_up_sigma:.4}"
        );
        assert!(
            (0.45..0.85).contains(&ss.observed_g4_transmission),
            "unexpected Geant4 transmission through 5 mm Pb: {:.4}",
            ss.observed_g4_transmission
        );
        assert!(
            build_up > 1.005,
            "broad-beam build-up factor B = {:.4} (G4={:.4}, Beer-Lambert={:.4}) must exceed 1.0",
            build_up,
            ss.observed_g4_transmission,
            t_narrow
        );
        assert!(
            ss.n_scattered_entering_crystal > 0,
            "expected Compton in-scatter / secondary tracks entering crystal"
        );
        assert!(
            ss.n_fluorescence_created_in_shield > 0,
            "expected Pb K-shell fluorescence X-rays (73-88 keV) created in 5 mm Pb"
        );
        let fluo_hits = out_pb
            .transport
            .events
            .iter()
            .filter(|e| (70.0..=90.0).contains(&e.edep_kev) || e.interaction == "fluorescence")
            .count();
        assert!(
            ss.n_fluorescence_entering_crystal > 0 || fluo_hits > 0,
            "expected Pb K-edge fluorescence X-rays reaching crystal"
        );

        let tracks_raw = fs::read_to_string(&out_pb.summary.tracks_json_path).unwrap();
        let tracks_json: serde_json::Value = serde_json::from_str(&tracks_raw).unwrap();
        assert!(
            tracks_json.as_array().is_some_and(|a| !a.is_empty()),
            "tracks_sample.json must contain 3D particle tracks"
        );

        // Also verify G4SubtractionSolid + G4Tubs cylindrical collimator bore
        let mut col_req = unshielded_req.clone();
        col_req.events = 2_000;
        col_req.shielding_layers = vec![ShieldLayer {
            material: ShieldMaterial::W,
            thickness_mm: 15.0,
            aperture_mm: Some(4.0),
        }];
        let out_col = run_geant4_transport(&bin, &base_dir.join("w_col"), &col_req).unwrap();
        let col_ss = out_col.summary.shielding_summary.unwrap();
        assert!(col_ss.n_events_entering_crystal > 50);
        assert!(col_ss.observed_g4_transmission < 0.50);
    }
}
