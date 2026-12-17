//! Supported file types (V12): one table feeds `GET /api/file-types`, the UI table, the
//! unsupported-upload error and the tests. `docs/manual/dosya-turleri.md` mirrors it; the test
//! `manual_lists_every_type` keeps the two in step.
use serde::Serialize;
use std::path::Path;

#[derive(Serialize, Clone, Copy)]
pub struct FileType {
    pub id: &'static str,
    pub label: &'static str,
    /// Lower-case suffixes including the dot (`.dfproj.json` is matched before `.json`).
    pub extensions: &'static [&'static str],
    /// `supported` or `unsupported`.
    pub status: &'static str,
    /// Where the file is used (UI tab / API).
    pub used_in: &'static str,
    /// Repo-relative example file (for unsupported types: a sample that is rejected).
    pub example: &'static str,
    pub note: &'static str,
}

pub const FILE_TYPES: &[FileType] = &[
    FileType {
        id: "dfproj",
        label: "DetForge projesi",
        extensions: &[".dfproj.json"],
        status: "supported",
        used_in: "Dosyalar düğümü / proje seçici (POST /api/upload-file)",
        example: "examples/lyso_sipm_tia.dfproj.json",
        note: "Şemaya uymayan JSON proje sayılmaz.",
    },
    FileType {
        id: "csv-spectrum",
        label: "Spektrum CSV",
        extensions: &[".csv", ".tsv", ".txt", ".dat"],
        status: "supported",
        used_in: "Kullanıcı ölçümü karşılaştırma (POST /api/user-compare)",
        example: "examples/user_measurement/synthetic_cs137.csv",
        note: "İlk sütun enerji veya kanal, ikinci sütun sayım; başlık satırı gerekir.",
    },
    FileType {
        id: "npes",
        label: "NPES JSON (v2)",
        extensions: &[".json"],
        status: "supported",
        used_in: "Kullanıcı ölçümü karşılaştırma, NPES içe aktarma (POST /api/import-npes)",
        example: "examples/file_types/npes_minimal.json",
        note: "Yalnız NPESv2; ilk enerji spektrumu okunur.",
    },
    FileType {
        id: "mca",
        label: "Amptek PMCA .mca",
        extensions: &[".mca"],
        status: "supported",
        used_in: "Kullanıcı ölçümü karşılaştırma (POST /api/user-compare)",
        example: "examples/user_measurement/synthetic_cs137.mca",
        note: "<<PMCA SPECTRUM>> ... <<DATA>> ... <<END>> metin biçimi.",
    },
    FileType {
        id: "xlsx",
        label: "Excel çalışma kitabı",
        extensions: &[".xlsx"],
        status: "supported",
        used_in: "Kalibrasyon içe aktarma (df-calib import_file; ilk sayfa, ilk satır başlık)",
        example: "examples/file_types/spectrum.xlsx",
        note: "Eski .xls desteklenmez; .xlsx olarak kaydedin. Makro/şifreli dosya okunmaz.",
    },
    FileType {
        id: "scope-csv",
        label: "Osiloskop / DAQ CSV",
        extensions: &[".csv"],
        status: "supported",
        used_in: "Donanım köprüsü (POST /api/hardware-bridge)",
        example: "examples/file_types/scope_waveform.csv",
        note: "t_ns, ch1_mv[, ch2_mv]; en az 4 sayısal satır. Saniye girişi ns'ye çevrilir.",
    },
    FileType {
        id: "spice",
        label: "SPICE deck / alt devre",
        extensions: &[".lib", ".cir", ".sub", ".mod", ".sp"],
        status: "supported",
        used_in: "Elektronik düğümü (POST /api/upload-file, /api/import-spice)",
        example: "library/circuits/tia_fast_ideal/spice/tia_fast.cir",
        note: "En az bir .subckt tanımı gerekir.",
    },
    FileType {
        id: "stl",
        label: "STL (CAD ağı)",
        extensions: &[".stl"],
        status: "supported",
        used_in: "Geometri düğümü, 3B sekmesi (POST /api/upload-file)",
        example: "examples/cad/hex_lyso_prism.stl",
        note: "ASCII veya ikili STL; birim mm varsayılır.",
    },
    FileType {
        id: "comsol-field",
        label: "COMSOL alan tablosu",
        extensions: &[".txt", ".csv"],
        status: "supported",
        used_in: "Alan sekmesi (POST /api/upload-file)",
        example: "examples/fields/si_pin_300um_comsol.txt",
        note: "x, y, potansiyel sütunlu ızgara.",
    },
    FileType {
        id: "kicad-mod",
        label: "KiCad ayak izi (.kicad_mod)",
        extensions: &[".kicad_mod"],
        status: "unsupported",
        used_in: "—",
        example: "examples/file_types/unsupported/example.kicad_mod",
        note: "Desteklenmiyor: PCB ayak izi okunmaz. Boyutları geometri düğümüne elle girin.",
    },
    FileType {
        id: "gdml",
        label: "GDML geometri",
        extensions: &[".gdml"],
        status: "unsupported",
        used_in: "—",
        example: "examples/file_types/unsupported/example.gdml",
        note: "Desteklenmiyor: geometriyi STL olarak dışa aktarıp yükleyin.",
    },
];

/// Extra extensions that are refused with the same message (CAD interchange / executables).
const REFUSED_EXTRA: &[&str] = &[
    ".step", ".stp", ".iges", ".igs", ".dwg", ".dxf", ".exe", ".dll", ".bat", ".cmd", ".ps1",
    ".msi", ".xls",
];

pub fn lower_name(name: &str) -> String {
    Path::new(name)
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or(name)
        .to_ascii_lowercase()
}

/// `Some(type)` when the file name ends with an extension of a type marked unsupported.
pub fn unsupported_match(name: &str) -> Option<String> {
    let low = lower_name(name);
    for t in FILE_TYPES.iter().filter(|t| t.status == "unsupported") {
        if t.extensions.iter().any(|e| low.ends_with(e)) {
            return Some(t.label.to_string());
        }
    }
    REFUSED_EXTRA
        .iter()
        .find(|e| low.ends_with(*e))
        .map(|e| format!("'{e}' dosyası"))
}

/// One-line list of what can be loaded, for error messages.
pub fn supported_summary() -> String {
    FILE_TYPES
        .iter()
        .filter(|t| t.status == "supported")
        .map(|t| format!("{} ({})", t.label, t.extensions.join(" ")))
        .collect::<Vec<_>>()
        .join("; ")
}

/// Error text for a refused upload: which file, why, and what is supported.
pub fn unsupported_error(name: &str, what: &str) -> String {
    let note = FILE_TYPES
        .iter()
        .filter(|t| t.status == "unsupported")
        .find(|t| t.extensions.iter().any(|e| lower_name(name).ends_with(e)))
        .map(|t| format!(" {}", t.note))
        .unwrap_or_default();
    format!(
        "Desteklenmeyen dosya türü: '{name}' ({what}).{note} Desteklenenler: {}.",
        supported_summary()
    )
}

pub fn file_types_json() -> serde_json::Value {
    serde_json::json!({ "schema": 1, "types": FILE_TYPES })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn root() -> PathBuf {
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")
    }

    #[test]
    fn every_type_has_an_existing_example() {
        for t in FILE_TYPES {
            assert!(root().join(t.example).is_file(), "{}: {}", t.id, t.example);
        }
    }

    #[test]
    fn manual_lists_every_type() {
        let md = std::fs::read_to_string(root().join("docs/manual/dosya-turleri.md")).unwrap();
        for t in FILE_TYPES {
            assert!(md.contains(t.example), "manual lacks example of {}", t.id);
            assert!(md.contains(t.label), "manual lacks label of {}", t.id);
        }
    }

    #[test]
    fn unsupported_files_are_refused_with_the_supported_list() {
        for t in FILE_TYPES.iter().filter(|t| t.status == "unsupported") {
            let what = unsupported_match(t.example).expect(t.id);
            let msg = unsupported_error(t.example, &what);
            assert!(msg.contains("Desteklenmeyen"), "{msg}");
            assert!(
                msg.contains(".dfproj.json") && msg.contains(".mca"),
                "{msg}"
            );
        }
        assert!(unsupported_match("model.STEP").is_some());
        assert!(unsupported_match("data.csv").is_none());
        assert!(unsupported_match("lyso.dfproj.json").is_none());
    }
}
