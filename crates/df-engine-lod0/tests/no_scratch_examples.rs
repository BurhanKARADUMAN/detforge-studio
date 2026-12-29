//! DZ.TM.5: examples/ altında geçici (tmp_/scratch_) betik kalmamalı.
//! TM.5'te bırakılan examples/tmp_golden.rs işlenmemiş unwrap() içeriyordu.

#[test]
fn examples_dir_has_no_scratch_scripts() {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("examples");
    let mut bad = Vec::new();
    for entry in std::fs::read_dir(&dir).expect("examples/ okunamadı") {
        let name = entry.expect("dizin girdisi").file_name();
        let name = name.to_string_lossy().to_lowercase();
        if name.starts_with("tmp") || name.starts_with("scratch") {
            bad.push(name);
        }
    }
    assert!(bad.is_empty(), "examples/ altında geçici betik: {bad:?}");
}
