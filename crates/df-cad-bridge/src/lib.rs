use df_core::sha256_bytes;
use serde::{Deserialize, Serialize};
use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub struct Triangle {
    pub v0: [f64; 3],
    pub v1: [f64; 3],
    pub v2: [f64; 3],
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CadMeshSummary {
    pub source_path: String,
    pub format: String,
    pub sha256: String,
    pub triangle_count: usize,
    pub degenerate_count: usize,
    pub min_mm: [f64; 3],
    pub max_mm: [f64; 3],
    pub size_mm: [f64; 3],
    pub volume_mm3: f64,
    pub area_mm2: f64,
}

#[derive(Debug, Clone)]
pub struct LoadedMesh {
    pub summary: CadMeshSummary,
    pub triangles: Vec<Triangle>,
}

pub fn unit_to_mm_scale(unit: &str) -> Result<f64, String> {
    match unit.trim().to_ascii_lowercase().as_str() {
        "" | "mm" => Ok(1.0),
        "cm" => Ok(10.0),
        "m" => Ok(1000.0),
        "um" | "µm" => Ok(1e-3),
        "in" | "inch" => Ok(25.4),
        other => Err(format!(
            "Unsupported CAD length unit '{other}' (use mm|cm|m|um|in)"
        )),
    }
}

fn read_f32_le(bytes: &[u8], offset: usize) -> f32 {
    f32::from_le_bytes([
        bytes[offset],
        bytes[offset + 1],
        bytes[offset + 2],
        bytes[offset + 3],
    ])
}

fn parse_binary_stl(bytes: &[u8], scale: f64) -> Result<Vec<Triangle>, String> {
    if bytes.len() < 84 {
        return Err("Binary STL too short (< 84 bytes)".to_string());
    }
    let tri_count = u32::from_le_bytes([bytes[80], bytes[81], bytes[82], bytes[83]]) as usize;
    let expected = 84usize
        .checked_add(tri_count.checked_mul(50).ok_or("STL size overflow")?)
        .ok_or("STL size overflow")?;
    if bytes.len() < expected {
        return Err(format!(
            "Binary STL truncated: expected {expected} bytes for {tri_count} triangles, got {}",
            bytes.len()
        ));
    }

    let mut tris = Vec::with_capacity(tri_count);
    for i in 0..tri_count {
        let base = 84 + i * 50;
        // Skip 12-byte facet normal at base..base+12
        let v0 = [
            f64::from(read_f32_le(bytes, base + 12)) * scale,
            f64::from(read_f32_le(bytes, base + 16)) * scale,
            f64::from(read_f32_le(bytes, base + 20)) * scale,
        ];
        let v1 = [
            f64::from(read_f32_le(bytes, base + 24)) * scale,
            f64::from(read_f32_le(bytes, base + 28)) * scale,
            f64::from(read_f32_le(bytes, base + 32)) * scale,
        ];
        let v2 = [
            f64::from(read_f32_le(bytes, base + 36)) * scale,
            f64::from(read_f32_le(bytes, base + 40)) * scale,
            f64::from(read_f32_le(bytes, base + 44)) * scale,
        ];
        tris.push(Triangle { v0, v1, v2 });
    }
    Ok(tris)
}

fn parse_ascii_stl(text: &str, scale: f64) -> Result<Vec<Triangle>, String> {
    let mut tris = Vec::new();
    let mut verts: Vec<[f64; 3]> = Vec::with_capacity(3);

    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.len() >= 6 && trimmed[..6].eq_ignore_ascii_case("vertex") {
            let parts: Vec<&str> = trimmed.split_whitespace().collect();
            if parts.len() >= 4 {
                let x = parts[1]
                    .parse::<f64>()
                    .map_err(|e| format!("Bad STL vertex X: {e}"))?
                    * scale;
                let y = parts[2]
                    .parse::<f64>()
                    .map_err(|e| format!("Bad STL vertex Y: {e}"))?
                    * scale;
                let z = parts[3]
                    .parse::<f64>()
                    .map_err(|e| format!("Bad STL vertex Z: {e}"))?
                    * scale;
                verts.push([x, y, z]);
                if verts.len() == 3 {
                    tris.push(Triangle {
                        v0: verts[0],
                        v1: verts[1],
                        v2: verts[2],
                    });
                    verts.clear();
                }
            }
        }
    }
    if tris.is_empty() {
        return Err("ASCII STL contains zero triangles".to_string());
    }
    Ok(tris)
}

fn sub3(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

fn cross3(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

fn dot3(a: [f64; 3], b: [f64; 3]) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

/// Parses an ASCII or Binary STL byte buffer and computes geometric invariants in millimeters.
pub fn parse_stl_bytes(bytes: &[u8], source_path: &str, unit: &str) -> Result<LoadedMesh, String> {
    let scale = unit_to_mm_scale(unit)?;
    let hash = sha256_bytes(bytes);

    let is_binary_match = if bytes.len() >= 84 {
        let count = u32::from_le_bytes([bytes[80], bytes[81], bytes[82], bytes[83]]) as usize;
        84usize.saturating_add(count.saturating_mul(50)) == bytes.len()
    } else {
        false
    };

    let (format, raw_tris) = if is_binary_match {
        ("stl-binary".to_string(), parse_binary_stl(bytes, scale)?)
    } else if let Ok(text) = std::str::from_utf8(bytes) {
        if text.to_ascii_lowercase().contains("facet normal") {
            ("stl-ascii".to_string(), parse_ascii_stl(text, scale)?)
        } else {
            ("stl-binary".to_string(), parse_binary_stl(bytes, scale)?)
        }
    } else {
        ("stl-binary".to_string(), parse_binary_stl(bytes, scale)?)
    };

    let mut min_mm = [f64::INFINITY; 3];
    let mut max_mm = [f64::NEG_INFINITY; 3];
    let mut signed_vol = 0.0_f64;
    let mut total_area = 0.0_f64;
    let mut degenerate_count = 0usize;
    let mut valid_tris = Vec::with_capacity(raw_tris.len());

    for t in raw_tris {
        let all_finite =
            t.v0.iter()
                .chain(t.v1.iter())
                .chain(t.v2.iter())
                .all(|v| v.is_finite());
        if !all_finite {
            return Err("STL mesh contains NaN or Inf vertex coordinates".to_string());
        }
        let e1 = sub3(t.v1, t.v0);
        let e2 = sub3(t.v2, t.v0);
        let c = cross3(e1, e2);
        let area = 0.5 * (c[0] * c[0] + c[1] * c[1] + c[2] * c[2]).sqrt();
        if area < 1e-12 {
            degenerate_count += 1;
            continue;
        }
        total_area += area;
        signed_vol += dot3(t.v0, cross3(t.v1, t.v2)) / 6.0;

        for v in [t.v0, t.v1, t.v2] {
            for k in 0..3 {
                if v[k] < min_mm[k] {
                    min_mm[k] = v[k];
                }
                if v[k] > max_mm[k] {
                    max_mm[k] = v[k];
                }
            }
        }
        valid_tris.push(t);
    }

    if valid_tris.is_empty() {
        return Err("STL mesh has zero non-degenerate triangles".to_string());
    }

    let size_mm = [
        max_mm[0] - min_mm[0],
        max_mm[1] - min_mm[1],
        max_mm[2] - min_mm[2],
    ];

    Ok(LoadedMesh {
        summary: CadMeshSummary {
            source_path: source_path.to_string(),
            format,
            sha256: hash,
            triangle_count: valid_tris.len(),
            degenerate_count,
            min_mm,
            max_mm,
            size_mm,
            volume_mm3: signed_vol.abs(),
            area_mm2: total_area,
        },
        triangles: valid_tris,
    })
}

pub fn load_stl(path: &Path, unit: &str) -> Result<LoadedMesh, String> {
    let bytes =
        fs::read(path).map_err(|e| format!("Cannot read STL file '{}': {e}", path.display()))?;
    parse_stl_bytes(&bytes, &path.display().to_string(), unit)
}

/// Generates a closed regular N-sided prism binary STL centered at the origin.
pub fn generate_prism_binary_stl(sides: usize, radius_mm: f64, length_mm: f64) -> Vec<u8> {
    let n = sides.max(3);
    let hz = 0.5 * length_mm;
    let mut tris: Vec<Triangle> = Vec::with_capacity(4 * n);
    let ring = |z: f64| -> Vec<[f64; 3]> {
        (0..n)
            .map(|i| {
                let theta = std::f64::consts::TAU * (i as f64) / (n as f64);
                [radius_mm * theta.cos(), radius_mm * theta.sin(), z]
            })
            .collect()
    };
    let bot = ring(-hz);
    let top = ring(hz);
    let c_bot = [0.0, 0.0, -hz];
    let c_top = [0.0, 0.0, hz];

    for i in 0..n {
        let j = (i + 1) % n;
        // Bottom cap (outward normal -Z)
        tris.push(Triangle {
            v0: c_bot,
            v1: bot[j],
            v2: bot[i],
        });
        // Top cap (outward normal +Z)
        tris.push(Triangle {
            v0: c_top,
            v1: top[i],
            v2: top[j],
        });
        // Side wall (2 triangles, outward normal radial)
        tris.push(Triangle {
            v0: bot[i],
            v1: bot[j],
            v2: top[j],
        });
        tris.push(Triangle {
            v0: bot[i],
            v1: top[j],
            v2: top[i],
        });
    }

    let mut out = Vec::with_capacity(84 + tris.len() * 50);
    let mut header = [0u8; 80];
    let tag = b"DetForge Studio Parametric Binary STL";
    header[..tag.len()].copy_from_slice(tag);
    out.extend_from_slice(&header);
    out.extend_from_slice(&(tris.len() as u32).to_le_bytes());

    for t in &tris {
        let c = cross3(sub3(t.v1, t.v0), sub3(t.v2, t.v0));
        let norm = (c[0] * c[0] + c[1] * c[1] + c[2] * c[2]).sqrt().max(1e-30);
        for val in [c[0] / norm, c[1] / norm, c[2] / norm] {
            out.extend_from_slice(&(val as f32).to_le_bytes());
        }
        for v in [t.v0, t.v1, t.v2] {
            for coord in v {
                out.extend_from_slice(&(coord as f32).to_le_bytes());
            }
        }
        out.extend_from_slice(&0u16.to_le_bytes());
    }
    out
}

fn find_freecad_cmd() -> Option<PathBuf> {
    if let Some(path_var) = env::var_os("PATH") {
        for dir in env::split_paths(&path_var) {
            for name in ["FreeCADCmd.exe", "freecadcmd", "FreeCADCmd"] {
                let p = dir.join(name);
                if p.is_file() {
                    return Some(p);
                }
            }
        }
    }
    for cand in [
        r"C:\Program Files\FreeCAD 1.0\bin\FreeCADCmd.exe",
        r"C:\Program Files\FreeCAD 0.21\bin\FreeCADCmd.exe",
    ] {
        let p = PathBuf::from(cand);
        if p.is_file() {
            return Some(p);
        }
    }
    None
}

/// Converts a `.step`/`.stp` CAD file to `.stl` using local FreeCADCmd if installed.
pub fn convert_step_to_stl(step_path: &Path, out_stl: &Path) -> Result<PathBuf, String> {
    let Some(fc) = find_freecad_cmd() else {
        return Err(format!(
            "STEP file '{}' requires FreeCADCmd (or export as .stl from SolidWorks/FreeCAD/COMSOL/KiCad).",
            step_path.display()
        ));
    };
    let script_path = out_stl.with_extension("fc_convert.py");
    let py = format!(
        "import Part, Mesh\nshape = Part.Shape()\nshape.read(r'{}')\nMesh.export([shape], r'{}')\n",
        step_path.display(),
        out_stl.display()
    );
    fs::write(&script_path, py).map_err(|e| format!("Cannot write FreeCAD script: {e}"))?;
    let output = Command::new(&fc)
        .arg(&script_path)
        .output()
        .map_err(|e| format!("Failed launching FreeCADCmd: {e}"))?;
    let _ = fs::remove_file(&script_path);
    if !output.status.success() || !out_stl.is_file() {
        return Err(format!(
            "FreeCAD STEP->STL conversion failed: {}",
            String::from_utf8_lossy(&output.stderr)
        ));
    }
    Ok(out_stl.to_path_buf())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hex_prism_binary_stl_matches_exact_volume_and_area() {
        let r = 2.0_f64;
        let h = 20.0_f64;
        let bytes = generate_prism_binary_stl(6, r, h);
        let mesh = parse_stl_bytes(&bytes, "hex.stl", "mm").unwrap();
        assert_eq!(mesh.summary.format, "stl-binary");
        assert_eq!(mesh.summary.triangle_count, 24);
        assert_eq!(mesh.summary.degenerate_count, 0);

        let exact_base_area = 1.5 * 3.0_f64.sqrt() * r * r;
        let exact_vol = exact_base_area * h;
        let exact_area = 2.0 * exact_base_area + 6.0 * r * h;
        assert!(
            (mesh.summary.volume_mm3 - exact_vol).abs() / exact_vol < 1e-4,
            "volume {} vs {}",
            mesh.summary.volume_mm3,
            exact_vol
        );
        assert!(
            (mesh.summary.area_mm2 - exact_area).abs() / exact_area < 1e-4,
            "area {} vs {}",
            mesh.summary.area_mm2,
            exact_area
        );
    }

    #[test]
    fn parses_ascii_stl_with_cm_unit_scaling() {
        let ascii = "\
solid tetra
  facet normal 0 0 -1
    outer loop
      vertex 0 0 0
      vertex 0 1 0
      vertex 1 0 0
    endloop
  endfacet
  facet normal 0 -1 0
    outer loop
      vertex 0 0 0
      vertex 1 0 0
      vertex 0 0 1
    endloop
  endfacet
  facet normal -1 0 0
    outer loop
      vertex 0 0 0
      vertex 0 0 1
      vertex 0 1 0
    endloop
  endfacet
  facet normal 1 1 1
    outer loop
      vertex 1 0 0
      vertex 0 1 0
      vertex 0 0 1
    endloop
  endfacet
endsolid tetra
";
        let mesh = parse_stl_bytes(ascii.as_bytes(), "tetra.stl", "cm").unwrap();
        assert_eq!(mesh.summary.format, "stl-ascii");
        assert_eq!(mesh.summary.triangle_count, 4);
        // Tetrahedron with legs 10 mm has volume 10^3 / 6 = 166.6667 mm^3
        assert!((mesh.summary.volume_mm3 - 1000.0 / 6.0).abs() < 1e-4);
    }
}
