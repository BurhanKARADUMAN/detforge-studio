//! Authentic Geant4 RealSurface 2.2 DAVIS Look-Up-Table (LUT) reader and directional sampler.
//!
//! Reads the official zlib-compressed `<Surface>_LUTR.z` (90-bin angular reflectivity) and
//! `<Surface>_LUT.z` (`91 * 20000 * 2` reflection `(azimuth, elevation)` directional pairs) files
//! distributed in Geant4 `RealSurface2.2`, reproducing `G4OpticalSurface::ReadLUTDAVISFile()`,
//! `G4OpticalSurface::ReadReflectivityLUTFile()`, and `G4OpBoundaryProcess::DielectricLUTDAVIS()`
//! (Geant4 v11.2.2).
//!
//! Scope: Geant4 RealSurface 2.2 DAVIS LUTs were measured/computed for LSO/LYSO crystals
//! (`n = 1.82`; Roncali & Cherry 2013, Stockhoff et al. 2017). Calling code should warn when
//! applying them to other scintillators.

use crate::surface::SurfaceInteraction;
use df_core::Rng;
use flate2::read::ZlibDecoder;
use std::collections::HashMap;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};

/// Number of incident-angle reflectivity bins in Geant4 `G4OpticalSurface::RefMax`.
pub const REALSURFACE_REF_MAX: usize = 90;
/// Number of Monte Carlo angular pairs per incident-angle bin (`G4OpticalSurface::LUTbins`).
pub const REALSURFACE_LUT_BINS: usize = 20_000;
/// Total reflection-block floats (`91 * 20_000 * 2 = 3_640_000`; transmission follows at offset 3_640_000).
pub const REALSURFACE_REFL_FLOATS: usize = 91 * REALSURFACE_LUT_BINS * 2;

/// Supported Geant4 RealSurface 2.2 DAVIS surface prefixes.
pub const REALSURFACE_SURFACES: [&str; 8] = [
    "PolishedESR",
    "PolishedESRGrease",
    "PolishedTeflon",
    "Polished",
    "RoughESR",
    "RoughESRGrease",
    "RoughTeflon",
    "Rough",
];

/// Map canonical or snake_case user surface names onto Geant4 RealSurface 2.2 file prefixes.
pub fn canonical_realsurface_name(name: &str) -> Result<&'static str, String> {
    let norm: String = name
        .trim()
        .to_ascii_lowercase()
        .chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .collect();
    match norm.as_str() {
        "polishedesr" | "polishedesrlut" | "davispolishedesr" => Ok("PolishedESR"),
        "polishedesrgrease" | "polishedesrgreaselut" => Ok("PolishedESRGrease"),
        "polishedteflon" | "polishedteflonlut" => Ok("PolishedTeflon"),
        "polished" | "polishedlut" | "polishedair" => Ok("Polished"),
        "roughesr" | "roughesrlut" => Ok("RoughESR"),
        "roughesrgrease" | "roughesrgreaselut" => Ok("RoughESRGrease"),
        "roughteflon" | "roughteflonlut" | "davisroughteflon" => Ok("RoughTeflon"),
        "rough" | "roughlut" | "roughair" => Ok("Rough"),
        _ => Err(format!(
            "unsupported RealSurface 2.2 DAVIS surface '{name}' (supported: {REALSURFACE_SURFACES:?})"
        )),
    }
}

/// Locate the Geant4 RealSurface 2.2 data directory without falling back to analytic tables.
/// When a non-empty `explicit` directory is provided, only that directory is accepted.
pub fn resolve_realsurface_dir(explicit: Option<&Path>) -> Option<PathBuf> {
    if let Some(p) = explicit.filter(|p| !p.as_os_str().is_empty()) {
        let has_lutr = p.join("PolishedESR_LUTR.z").is_file();
        let has_lut = p.join("PolishedESR_LUT.z").is_file();
        return (has_lutr && has_lut).then(|| p.to_path_buf());
    }
    let mut candidates: Vec<PathBuf> = Vec::new();
    for env_key in ["DF_REALSURFACE_DIR", "G4REALSURFACEDATA"] {
        if let Ok(val) = std::env::var(env_key) {
            let trimmed = val.trim();
            if !trimmed.is_empty() {
                candidates.push(PathBuf::from(trimmed));
            }
        }
    }
    candidates.push(PathBuf::from("data/RealSurface2.2"));
    candidates.push(PathBuf::from("../../data/RealSurface2.2"));
    candidates.push(PathBuf::from("/usr/local/share/Geant4/data/RealSurface2.2"));

    candidates.into_iter().find(|dir| {
        dir.join("PolishedESR_LUTR.z").is_file() && dir.join("PolishedESR_LUT.z").is_file()
    })
}

/// Loaded Geant4 RealSurface 2.2 DAVIS LUT for one crystal surface finish.
#[derive(Debug)]
pub struct RealSurfaceDavisLut {
    pub surface_name: String,
    pub data_dir: PathBuf,
    /// Reflectivity probability `R[angle_deg]` for `angle_deg in 0..90`.
    pub reflectivity: Vec<f32>,
    /// Reflection directional samples `(azimuth, elevation)` [rad] stored flat:
    /// index `((angle_deg - 1) * REALSURFACE_LUT_BINS + k) * 2 + {0: az, 1: el}`.
    pub refl_angles: Vec<f32>,
}

fn decompress_z_file(path: &Path) -> Result<Vec<u8>, String> {
    let bytes =
        std::fs::read(path).map_err(|e| format!("cannot read '{}': {e}", path.display()))?;
    let mut decoder = ZlibDecoder::new(&bytes[..]);
    let mut out = Vec::with_capacity(bytes.len().saturating_mul(4));
    decoder
        .read_to_end(&mut out)
        .map_err(|e| format!("zlib decompression failed for '{}': {e}", path.display()))?;
    Ok(out)
}

/// Fast whitespace-delimited float parser reading up to `limit` values from ASCII bytes.
fn parse_ascii_f32s(buf: &[u8], limit: usize) -> Result<Vec<f32>, String> {
    let text = std::str::from_utf8(buf).map_err(|e| format!("non-UTF8 LUT payload: {e}"))?;
    let mut vals = Vec::with_capacity(limit);
    for tok in text.split_ascii_whitespace() {
        let v: f32 = tok
            .parse()
            .map_err(|e| format!("invalid float '{tok}' in RealSurface LUT: {e}"))?;
        vals.push(v);
        if vals.len() >= limit {
            break;
        }
    }
    Ok(vals)
}

impl RealSurfaceDavisLut {
    /// Load (or retrieve from process cache) a real Geant4 RealSurface 2.2 DAVIS LUT.
    /// Returns an explicit error if the dataset is not installed locally.
    pub fn load(surface_name: &str, explicit_dir: Option<&Path>) -> Result<Arc<Self>, String> {
        let canon = canonical_realsurface_name(surface_name)?;
        let dir = match explicit_dir.filter(|p| !p.as_os_str().is_empty()) {
            Some(p) => {
                let has_lutr = p.join(format!("{canon}_LUTR.z")).is_file();
                let has_lut = p.join(format!("{canon}_LUT.z")).is_file();
                if !(has_lutr && has_lut) {
                    return Err(format!(
                        "Geant4 RealSurface 2.2 DAVIS LUT data not found for '{canon}' in '{}'. \
                         Analytic tables are NOT used as a silent fallback.",
                        p.display()
                    ));
                }
                p.to_path_buf()
            }
            None => resolve_realsurface_dir(None).ok_or_else(|| {
                format!(
                    "Geant4 RealSurface 2.2 DAVIS LUT data not found for '{canon}'. \
                     Download the dataset with `python scripts/fetch_realsurface.py` or set \
                     G4REALSURFACEDATA / DF_REALSURFACE_DIR. Analytic tables are NOT used as a silent fallback."
                )
            })?,
        };

        let cache_key = format!("{}::{}", dir.display(), canon);
        static CACHE: OnceLock<Mutex<HashMap<String, Arc<RealSurfaceDavisLut>>>> = OnceLock::new();
        let map = CACHE.get_or_init(|| Mutex::new(HashMap::new()));
        if let Ok(guard) = map.lock() {
            if let Some(hit) = guard.get(&cache_key) {
                return Ok(Arc::clone(hit));
            }
        }

        let lutr_path = dir.join(format!("{canon}_LUTR.z"));
        let lut_path = dir.join(format!("{canon}_LUT.z"));
        let lutr_bytes = decompress_z_file(&lutr_path)?;
        let reflectivity = parse_ascii_f32s(&lutr_bytes, REALSURFACE_REF_MAX)?;
        if reflectivity.len() < REALSURFACE_REF_MAX {
            return Err(format!(
                "expected at least {REALSURFACE_REF_MAX} reflectivity entries in '{}', got {}",
                lutr_path.display(),
                reflectivity.len()
            ));
        }

        let lut_bytes = decompress_z_file(&lut_path)?;
        let refl_angles = parse_ascii_f32s(&lut_bytes, REALSURFACE_REFL_FLOATS)?;
        if refl_angles.len() < 89 * REALSURFACE_LUT_BINS * 2 {
            return Err(format!(
                "unexpectedly short reflection LUT '{}' ({} floats)",
                lut_path.display(),
                refl_angles.len()
            ));
        }

        let loaded = Arc::new(Self {
            surface_name: canon.to_string(),
            data_dir: dir,
            reflectivity,
            refl_angles,
        });
        if let Ok(mut guard) = map.lock() {
            guard.insert(cache_key, Arc::clone(&loaded));
        }
        Ok(loaded)
    }

    /// Reflectivity probability `R(theta_i)` from `*_LUTR.z` using Geant4's `floor(deg).min(89)`.
    #[inline]
    pub fn reflectivity_at_deg(&self, theta_deg: f64) -> f64 {
        let idx =
            (theta_deg.floor() as isize).clamp(0, (REALSURFACE_REF_MAX - 1) as isize) as usize;
        (self.reflectivity[idx] as f64).clamp(0.0, 1.0)
    }

    /// Sample boundary interaction matching `G4OpBoundaryProcess::DielectricLUTDAVIS()` (Geant4 v11.2.2).
    ///
    /// `inc` is the unit incoming direction (traveling toward the boundary, `dot(inc, n_in) < 0`)
    /// and `n_in` is the unit inward surface normal pointing back into the crystal.
    pub fn sample_interaction(
        &self,
        inc: [f64; 3],
        n_in: [f64; 3],
        rng: &mut Rng,
    ) -> (SurfaceInteraction, [f64; 3]) {
        let cos_i = (-(inc[0] * n_in[0] + inc[1] * n_in[1] + inc[2] * n_in[2])).clamp(0.0, 1.0);
        let theta_deg = cos_i.acos().to_degrees();
        let angle_idx = (theta_deg.floor() as usize).min(89);
        let refl = (self.reflectivity[angle_idx] as f64).clamp(0.0, 1.0);

        if rng.next_f64() > refl {
            // In Geant4 DielectricLUTDAVIS with fEfficiency == 0, non-reflected photons transmit
            // out of the crystal surface into the surrounding world volume (escaped).
            return (
                SurfaceInteraction::Refract {
                    transmitted_direction: inc,
                },
                inc,
            );
        }

        if angle_idx == 0 {
            let r = [-inc[0], -inc[1], -inc[2]];
            return (
                SurfaceInteraction::Reflect {
                    reflected_direction: r,
                },
                r,
            );
        }

        // Cross product vNorm = normalize(n_in x inc)
        let cx = n_in[1] * inc[2] - n_in[2] * inc[1];
        let cy = n_in[2] * inc[0] - n_in[0] * inc[2];
        let cz = n_in[0] * inc[1] - n_in[1] * inc[0];
        let cmag = (cx * cx + cy * cy + cz * cz).sqrt();
        if cmag < 1e-12 {
            let r = [-inc[0], -inc[1], -inc[2]];
            return (
                SurfaceInteraction::Reflect {
                    reflected_direction: r,
                },
                r,
            );
        }
        let v_norm = [cx / cmag, cy / cmag, cz / cmag];
        // u_axis = vNorm x n_in (matches Geant4 line 980: vNorm.cross(fGlobalNormal))
        let u_axis = [
            v_norm[1] * n_in[2] - v_norm[2] * n_in[1],
            v_norm[2] * n_in[0] - v_norm[0] * n_in[2],
            v_norm[0] * n_in[1] - v_norm[1] * n_in[0],
        ];

        let base_off = (angle_idx - 1) * REALSURFACE_LUT_BINS * 2;
        for _attempt in 0..64 {
            let k = ((rng.next_f64() * (REALSURFACE_LUT_BINS as f64)) as usize)
                .min(REALSURFACE_LUT_BINS - 1);
            let az = self.refl_angles[base_off + 2 * k] as f64;
            let el = self.refl_angles[base_off + 2 * k + 1] as f64;
            if az == 0.0 && el == 0.0 {
                continue;
            }
            let sin_el = el.sin();
            let cos_el = el.cos();
            let (sin_az, cos_az) = az.sin_cos();
            let cu = sin_el * cos_az;
            let cv = sin_el * sin_az;
            let cand = [
                u_axis[0] * cu + v_norm[0] * cv + n_in[0] * cos_el,
                u_axis[1] * cu + v_norm[1] * cv + n_in[1] * cos_el,
                u_axis[2] * cu + v_norm[2] * cv + n_in[2] * cos_el,
            ];
            let dot_n = cand[0] * n_in[0] + cand[1] * n_in[1] + cand[2] * n_in[2];
            if dot_n > 1e-9 {
                let m = (cand[0] * cand[0] + cand[1] * cand[1] + cand[2] * cand[2]).sqrt();
                if m > 1e-12 {
                    let r = [cand[0] / m, cand[1] / m, cand[2] / m];
                    return (
                        SurfaceInteraction::Reflect {
                            reflected_direction: r,
                        },
                        r,
                    );
                }
            }
        }

        // Fallback specular reflection only if 64 LUT draws all pointed outward (should never happen)
        let dot = inc[0] * n_in[0] + inc[1] * n_in[1] + inc[2] * n_in[2];
        let r = [
            inc[0] - 2.0 * dot * n_in[0],
            inc[1] - 2.0 * dot * n_in[1],
            inc[2] - 2.0 * dot * n_in[2],
        ];
        (
            SurfaceInteraction::Reflect {
                reflected_direction: r,
            },
            r,
        )
    }
}
