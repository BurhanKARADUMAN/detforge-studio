use crate::{generate_latex_report, LatexReportRequest};
use df_core::sha256_bytes;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Deserialize)]
pub struct BundleExportRequest {
    pub project_name: String,
    pub project_json: String,
    #[serde(default)]
    pub latex_request: Option<LatexReportRequest>,
    #[serde(default)]
    pub hardware_summary: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ManifestEntry {
    pub path: String,
    pub bytes: usize,
    pub sha256: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct BundleManifest {
    pub bundle_format: String,
    pub studio_version: String,
    pub project_name: String,
    pub evidence_policy: String,
    pub files: Vec<ManifestEntry>,
}

/// Standard IEEE 802.3 CRC-32 (PKZIP APPNOTE).
pub fn crc32(data: &[u8]) -> u32 {
    let mut crc = 0xFFFF_FFFFu32;
    for &b in data {
        crc ^= u32::from(b);
        for _ in 0..8 {
            let mask = (crc & 1).wrapping_neg();
            crc = (crc >> 1) ^ (0xEDB8_8320 & mask);
        }
    }
    !crc
}

/// Builds a deterministic, standard PKZIP (STORE, method 0, UTF-8 names) archive in memory.
pub fn build_zip_archive(entries: &[(&str, &[u8])]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut central = Vec::new();
    // Deterministic DOS timestamp: 2026-12-06 00:00:00
    let dos_time: u16 = 0x0000;
    let dos_date: u16 = ((2026 - 1980) << 9) | (12 << 5) | 6;

    for &(name, data) in entries {
        let name_bytes = name.as_bytes();
        let crc = crc32(data);
        let size = data.len() as u32;
        let local_offset = out.len() as u32;

        // Local file header (30 bytes + filename + payload)
        out.extend_from_slice(&0x0403_4b50u32.to_le_bytes());
        out.extend_from_slice(&20u16.to_le_bytes()); // version needed: 2.0
        out.extend_from_slice(&0x0800u16.to_le_bytes()); // UTF-8 filename flag
        out.extend_from_slice(&0u16.to_le_bytes()); // compression: STORE
        out.extend_from_slice(&dos_time.to_le_bytes());
        out.extend_from_slice(&dos_date.to_le_bytes());
        out.extend_from_slice(&crc.to_le_bytes());
        out.extend_from_slice(&size.to_le_bytes());
        out.extend_from_slice(&size.to_le_bytes());
        out.extend_from_slice(&(name_bytes.len() as u16).to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes()); // extra len
        out.extend_from_slice(name_bytes);
        out.extend_from_slice(data);

        // Central directory file header (46 bytes + filename)
        central.extend_from_slice(&0x0201_4b50u32.to_le_bytes());
        central.extend_from_slice(&20u16.to_le_bytes()); // version made by
        central.extend_from_slice(&20u16.to_le_bytes()); // version needed
        central.extend_from_slice(&0x0800u16.to_le_bytes()); // UTF-8 flag
        central.extend_from_slice(&0u16.to_le_bytes()); // method: STORE
        central.extend_from_slice(&dos_time.to_le_bytes());
        central.extend_from_slice(&dos_date.to_le_bytes());
        central.extend_from_slice(&crc.to_le_bytes());
        central.extend_from_slice(&size.to_le_bytes());
        central.extend_from_slice(&size.to_le_bytes());
        central.extend_from_slice(&(name_bytes.len() as u16).to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes()); // extra len
        central.extend_from_slice(&0u16.to_le_bytes()); // comment len
        central.extend_from_slice(&0u16.to_le_bytes()); // disk start
        central.extend_from_slice(&0u16.to_le_bytes()); // internal attrs
        central.extend_from_slice(&0u32.to_le_bytes()); // external attrs
        central.extend_from_slice(&local_offset.to_le_bytes());
        central.extend_from_slice(name_bytes);
    }

    let cd_offset = out.len() as u32;
    let cd_size = central.len() as u32;
    let count = entries.len() as u16;
    out.extend_from_slice(&central);

    // End of central directory record (22 bytes)
    out.extend_from_slice(&0x0605_4b50u32.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes()); // disk number
    out.extend_from_slice(&0u16.to_le_bytes()); // start disk
    out.extend_from_slice(&count.to_le_bytes());
    out.extend_from_slice(&count.to_le_bytes());
    out.extend_from_slice(&cd_size.to_le_bytes());
    out.extend_from_slice(&cd_offset.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes()); // comment len
    out
}

pub fn build_reproducible_bundle(
    req: &BundleExportRequest,
    calibration_report_json: &str,
    citation_cff: &str,
) -> Result<(String, Vec<u8>), String> {
    let slug: String = req
        .project_name
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() {
                c.to_ascii_lowercase()
            } else {
                '_'
            }
        })
        .collect();
    let clean_slug = slug.trim_matches('_');
    let filename = format!(
        "{}.dfbundle.zip",
        if clean_slug.is_empty() {
            "detforge_experiment"
        } else {
            clean_slug
        }
    );

    let tex_content = if let Some(lreq) = &req.latex_request {
        generate_latex_report(lreq).tex_content
    } else {
        format!(
            "% DetForge Studio v{} Reproducible Experiment Report\n\\documentclass{{article}}\n\\begin{{document}}\n\\section*{{{}}}\nProject exported prior to study execution. Run `df-studio run project.dfproj.json` to reproduce full simulation results.\n\\end{{document}}\n",
            env!("CARGO_PKG_VERSION"),
            req.project_name.replace('_', "\\_")
        )
    };

    let hw_note = req
        .hardware_summary
        .as_deref()
        .map(|s| format!("\n## Hardware Bridge Summary\n- {s}\n"))
        .unwrap_or_default();
    let readme = format!(
        "# DetForge Studio Reproducible Experiment Bundle\n\n\
         - **Project:** {}\n\
         - **DetForge Studio:** v{}\n\
         - **Evidence Policy:** Only real laboratory measurements (EC) are included in `calibration_report.json`; external MC/SPICE outputs (EV) are strictly excluded from calibration fits.\n\n\
         ## Contents\n\
         - `project.dfproj.json` — Complete parametric detector model & EC calibration overrides\n\
         - `calibration_report.json` — Verified EC calibration provenance (DOIs, licenses, SHA-256)\n\
         - `report.tex` — Publication-ready LaTeX summary & PGFPlots spectrum\n\
         - `CITATION.cff` — Software citation metadata\n\
         - `MANIFEST.sha256` & `SHA256SUMS.json` — Cryptographic integrity manifest\n\n\
         ## Reproduce\n\
         ```bash\n\
         sha256sum -c MANIFEST.sha256\n\
         df-studio run project.dfproj.json --lod 0 --spice behavioral\n\
         ```\n{}",
        req.project_name,
        env!("CARGO_PKG_VERSION"),
        hw_note
    );

    let core_files: Vec<(&str, Vec<u8>)> = vec![
        ("project.dfproj.json", req.project_json.as_bytes().to_vec()),
        (
            "calibration_report.json",
            calibration_report_json.as_bytes().to_vec(),
        ),
        ("report.tex", tex_content.as_bytes().to_vec()),
        ("CITATION.cff", citation_cff.as_bytes().to_vec()),
        ("README_REPRODUCE.md", readme.as_bytes().to_vec()),
    ];

    let mut manifest_entries = Vec::with_capacity(core_files.len());
    let mut sha_lines = Vec::with_capacity(core_files.len());
    for (path, bytes) in &core_files {
        let digest = sha256_bytes(bytes);
        sha_lines.push(format!("{digest}  {path}"));
        manifest_entries.push(ManifestEntry {
            path: (*path).to_string(),
            bytes: bytes.len(),
            sha256: digest,
        });
    }
    let manifest_txt = format!("{}\n", sha_lines.join("\n"));
    let manifest_obj = BundleManifest {
        bundle_format: "detforge.studio.bundle/v1".to_string(),
        studio_version: env!("CARGO_PKG_VERSION").to_string(),
        project_name: req.project_name.clone(),
        evidence_policy:
            "EC-only calibration; EV (MC/SPICE) strictly separated from calibration fits."
                .to_string(),
        files: manifest_entries,
    };
    let manifest_json = format!(
        "{}\n",
        serde_json::to_string_pretty(&manifest_obj)
            .map_err(|e| format!("Failed to serialize SHA256SUMS.json: {e}"))?
    );

    let mut all_refs: Vec<(&str, &[u8])> =
        core_files.iter().map(|(p, b)| (*p, b.as_slice())).collect();
    all_refs.push(("MANIFEST.sha256", manifest_txt.as_bytes()));
    all_refs.push(("SHA256SUMS.json", manifest_json.as_bytes()));

    let zip_bytes = build_zip_archive(&all_refs);
    Ok((filename, zip_bytes))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn crc32_matches_ieee_standard_vector() {
        assert_eq!(crc32(b"123456789"), 0xCBF4_3926);
    }

    #[test]
    fn builds_valid_dfbundle_zip_with_sha256_manifest() {
        let req = BundleExportRequest {
            project_name: "LYSO Benchmark".to_string(),
            project_json: r#"{"schema_version":"detforge.studio.project/v1","name":"LYSO"}"#
                .to_string(),
            latex_request: None,
            hardware_summary: Some("Ch1=42, Coinc=34, chi2/dof=1.08".to_string()),
        };
        let (name, zip) = build_reproducible_bundle(
            &req,
            r#"{"policy":"EC only","results":[]}"#,
            "cff-version: 1.2.0\ntitle: DetForge Studio\n",
        )
        .unwrap();
        assert_eq!(name, "lyso_benchmark.dfbundle.zip");
        // Verify PKZIP local header and EOCD magic signatures
        assert_eq!(&zip[0..4], b"PK\x03\x04");
        assert_eq!(&zip[zip.len() - 22..zip.len() - 18], b"PK\x05\x06");
        let entry_count = u16::from_le_bytes([zip[zip.len() - 12], zip[zip.len() - 11]]);
        assert_eq!(entry_count, 7);
        let text = String::from_utf8_lossy(&zip);
        assert!(text.contains("project.dfproj.json"));
        assert!(text.contains("calibration_report.json"));
        assert!(text.contains("report.tex"));
        assert!(text.contains("CITATION.cff"));
        assert!(text.contains("MANIFEST.sha256"));
        assert!(text.contains("SHA256SUMS.json"));
    }
}
