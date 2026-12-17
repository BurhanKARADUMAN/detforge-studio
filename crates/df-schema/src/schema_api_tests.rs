//! tests for the small public helpers of `df-schema` and for the project-file round trip.

use crate::*;
use std::path::PathBuf;

fn repo() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")
}

#[test]
fn fidelity_level_parse_accepts_documented_spellings_only() {
    for (s, want) in [
        ("auto", FidelityLevel::Auto),
        (" AUTO ", FidelityLevel::Auto),
        ("0", FidelityLevel::Lod0),
        ("lod1", FidelityLevel::Lod1),
        ("LOD-2", FidelityLevel::Lod2),
        ("3", FidelityLevel::Lod3),
    ] {
        assert_eq!(FidelityLevel::parse(s).unwrap(), want, "{s}");
    }
    for bad in ["", "4", "lod", "-1", "lod 0"] {
        let e = FidelityLevel::parse(bad).unwrap_err();
        assert!(e.contains("Unknown fidelity level"), "{bad}: {e}");
    }
}

#[test]
fn enum_labels_match_their_serde_names() {
    for m in [
        DeadTimeModel::None,
        DeadTimeModel::NonParalyzable,
        DeadTimeModel::Paralyzable,
    ] {
        assert_eq!(
            serde_json::to_value(m).unwrap(),
            serde_json::json!(m.as_str())
        );
        assert_eq!(m.is_none(), m == DeadTimeModel::None);
    }
    for m in ShieldMaterial::ALL {
        assert_eq!(
            serde_json::to_value(m).unwrap(),
            serde_json::json!(m.label())
        );
        assert!(m.g4_material().starts_with("G4_"));
        assert!(m.density_g_cm3() > 0.5 && m.density_g_cm3() < 20.0);
    }
    assert!(serde_json::from_str::<ShieldMaterial>("\"pb\"").is_err());
}

#[test]
fn isotope_lookup_and_nuclide_keys() {
    assert!(lookup_isotope("").is_none());
    assert!(lookup_isotope("none").is_none());
    assert!(lookup_isotope("Custom").is_none());
    assert!(lookup_isotope("Xx-999").is_none());
    assert_eq!(lookup_isotope(" cs-137 ").unwrap().id, "Cs-137");
    for n in NUCLIDES {
        let id = nuclide_isotope_id(n).unwrap_or_else(|| panic!("{n} has no isotope"));
        assert!(lookup_isotope(id).is_some(), "{id}");
    }
    for bad in ["", "cs", "137", "xx99", "cs-137"] {
        assert!(nuclide_isotope_id(bad).is_none(), "{bad}");
    }
    assert!(!builtin_isotopes().is_empty());
}

#[test]
fn shield_layer_and_source_geometry_validation() {
    let ok = ShieldLayer {
        material: ShieldMaterial::Pb,
        thickness_mm: 5.0,
        aperture_mm: Some(2.0),
    };
    assert!(ok.validate().is_ok());
    for (t, a) in [
        (-1.0, None),
        (5001.0, None),
        (f64::NAN, None),
        (1.0, Some(-0.1)),
        (1.0, Some(f64::INFINITY)),
    ] {
        let l = ShieldLayer {
            thickness_mm: t,
            aperture_mm: a,
            ..ok.clone()
        };
        assert!(l.validate().is_err(), "{t} {a:?}");
    }
    let g: SourceGeometry =
        serde_json::from_str(r#"{"kind":"disk","radius_mm":3,"distance_mm":10}"#).unwrap();
    assert_eq!(
        g,
        SourceGeometry::Disk {
            radius_mm: 3.0,
            distance_mm: 10.0
        }
    );
    assert!(!g.is_pencil());
    assert!(SourceGeometry::default().is_pencil());
    // unknown fields and unknown kinds are rejected, not ignored
    assert!(
        serde_json::from_str::<SourceGeometry>(r#"{"kind":"point","distance_mm":1,"x":2}"#)
            .is_err()
    );
    assert!(serde_json::from_str::<SourceGeometry>(r#"{"kind":"line"}"#).is_err());
}

#[test]
fn example_projects_round_trip_and_validate() {
    let mut n = 0;
    for e in std::fs::read_dir(repo().join("examples")).unwrap() {
        let p = e.unwrap().path();
        if !p.to_string_lossy().ends_with(".dfproj.json") {
            continue;
        }
        n += 1;
        let text = std::fs::read_to_string(&p).unwrap();
        let a: ProjectFile = serde_json::from_str(&text).unwrap_or_else(|e| panic!("{p:?}: {e}"));
        a.validate().unwrap_or_else(|e| panic!("{p:?}: {e}"));
        let v1 = serde_json::to_value(&a).unwrap();
        let b: ProjectFile = serde_json::from_value(v1.clone()).unwrap();
        assert_eq!(serde_json::to_value(&b).unwrap(), v1, "{p:?}");
    }
    assert!(n >= 4, "{n} example projects");
}

#[test]
fn malformed_project_files_are_errors() {
    for bad in ["", "{", "[]", r#"{"schema_version":"1"}"#, "null"] {
        assert!(serde_json::from_str::<ProjectFile>(bad).is_err(), "{bad:?}");
    }
}
