//! Windows ↔ WSL helpers shared by every bridge that launches Linux tools through `wsl.exe`.

use std::path::{Path, PathBuf};

/// Removes the `\\?\` verbatim prefix that `canonicalize` adds on Windows.
pub fn strip_win_unc(path: &Path) -> PathBuf {
    let s = path.to_string_lossy();
    match s.strip_prefix(r"\\?\") {
        Some(stripped) => PathBuf::from(stripped),
        None => path.to_path_buf(),
    }
}

/// `C:\a\b` → `/mnt/c/a/b`. Paths without a drive letter (already Unix-style, or relative)
/// are returned with `/` separators.
pub fn win_path_to_wsl(path: &Path) -> Result<String, String> {
    let clean = strip_win_unc(path);
    let s = clean.to_string_lossy().replace('\\', "/");
    let bytes = s.as_bytes();
    if bytes.len() >= 2 && bytes[1] == b':' && bytes[0].is_ascii_alphabetic() {
        let drive = (bytes[0] as char).to_ascii_lowercase();
        Ok(format!("/mnt/{drive}{}", &s[2..]))
    } else {
        Ok(s)
    }
}

/// Single-quotes `s` for a POSIX shell (`'` becomes `'\''`).
pub fn sh_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', r"'\''"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn translates_paths() {
        assert_eq!(
            win_path_to_wsl(Path::new(r"C:\Users\x\cache")).unwrap(),
            "/mnt/c/Users/x/cache"
        );
        assert_eq!(
            win_path_to_wsl(Path::new(r"\\?\D:\data")).unwrap(),
            "/mnt/d/data"
        );
        assert_eq!(win_path_to_wsl(Path::new("/tmp/a")).unwrap(), "/tmp/a");
    }

    #[test]
    fn quotes_for_shell() {
        assert_eq!(sh_quote("a b"), "'a b'");
        assert_eq!(sh_quote("it's"), r"'it'\''s'");
    }
}
