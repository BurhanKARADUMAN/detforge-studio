//! EasyEDA/LCSC terms notice and consent record.
//!
//! The easyeda provider is an unofficial interface. Its terms limit downloads to personal,
//! non-commercial use and forbid redistribution, so it is OFF by default for every user and
//! only a user's explicit acceptance turns it on. The record lives in the user profile
//! (never in the repository): `DETFORGE_PARTS_SETTINGS` (full file path), else
//! `%APPDATA%/DetForge/parts_settings.json`, else `$XDG_CONFIG_HOME` / `$HOME/.config`.
//! Other entries of the file (the optional `api_keys`, see `keyed`) are kept as they are.

use crate::error::{PartsError, Result};
use crate::local::now_iso;
use serde::Serialize;
use serde_json::{json, Value};
use std::path::{Path, PathBuf};

/// Bump when [`TERMS_TR`] / [`TERMS_EN`] change: an old acceptance then no longer counts.
pub const TERMS_VERSION: &str = "easyeda-2026-12-24";
pub const SETTINGS_ENV: &str = "DETFORGE_PARTS_SETTINGS";
pub const REQUIRED_PREFIX: &str = "easyeda_onay_gerekli";

pub const TERMS_TR: &str = "EasyEDA/LCSC parça verisi resmî olmayan bir arayüzden indirilir. EasyEDA koşulları indirmeyi kişisel ve ticari olmayan kullanımla sınırlar ve yeniden dağıtımı yasaklar. İndirilen dosyalar yalnız bu bilgisayardaki yerel kütüphanede (library/user_parts/) tutulur; depoya, örneklere, testlere veya paylaşım paketine konmaz. Onaylıyorsanız kullanımınızın kişisel ve ticari olmadığını kabul etmiş olursunuz. Onay bu bilgisayarda kullanıcı profilindeki ayar dosyasına yazılır; istediğiniz zaman geri alabilirsiniz.";
pub const TERMS_EN: &str = "EasyEDA/LCSC part data is downloaded from an unofficial interface. The EasyEDA terms limit downloads to personal, non-commercial use and forbid redistribution. Downloaded files stay only in the local library on this computer (library/user_parts/) and are never put into the repository, examples, tests or share packages. By accepting you confirm your use is personal and non-commercial. The acceptance is written to the settings file in your user profile and can be revoked at any time.";

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct ConsentStatus {
    /// Accepted for the current terms version.
    pub accepted: bool,
    pub accepted_at: Option<String>,
    pub terms_version: &'static str,
    /// Version recorded in the file (older ones do not count).
    pub recorded_version: Option<String>,
    pub terms_tr: &'static str,
    pub terms_en: &'static str,
}

#[derive(Debug, Clone)]
pub struct ConsentStore {
    path: PathBuf,
}

/// Where the settings file lives; `None` when no user profile location can be found.
pub fn default_settings_path() -> Option<PathBuf> {
    let env = |k: &str| std::env::var_os(k).filter(|v| !v.is_empty());
    if let Some(p) = env(SETTINGS_ENV) {
        return Some(PathBuf::from(p));
    }
    if let Some(a) = env("APPDATA") {
        return Some(
            PathBuf::from(a)
                .join("DetForge")
                .join("parts_settings.json"),
        );
    }
    if let Some(x) = env("XDG_CONFIG_HOME") {
        return Some(
            PathBuf::from(x)
                .join("detforge")
                .join("parts_settings.json"),
        );
    }
    env("HOME").map(|h| {
        PathBuf::from(h)
            .join(".config")
            .join("detforge")
            .join("parts_settings.json")
    })
}

impl ConsentStore {
    pub fn new(path: impl Into<PathBuf>) -> Self {
        Self { path: path.into() }
    }

    /// Store at the user-profile location. With no location the store is "unavailable":
    /// consent can never be recorded, so the provider stays off.
    pub fn from_env() -> Option<Self> {
        default_settings_path().map(Self::new)
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    fn read(&self) -> Value {
        std::fs::read(&self.path)
            .ok()
            .filter(|b| b.len() <= 1_000_000)
            .and_then(|b| serde_json::from_slice::<Value>(&b).ok())
            .filter(Value::is_object)
            .unwrap_or_else(|| json!({}))
    }

    pub fn status(&self) -> ConsentStatus {
        let v = self.read();
        let rec = &v["easyeda_terms"];
        let ver = rec["version"].as_str().map(str::to_string);
        ConsentStatus {
            accepted: rec["accepted"] == true && ver.as_deref() == Some(TERMS_VERSION),
            accepted_at: rec["accepted_at"].as_str().map(str::to_string),
            terms_version: TERMS_VERSION,
            recorded_version: ver,
            terms_tr: TERMS_TR,
            terms_en: TERMS_EN,
        }
    }

    pub fn is_accepted(&self) -> bool {
        self.status().accepted
    }

    fn write(&self, mut v: Value, rec: Value) -> Result<()> {
        v["easyeda_terms"] = rec;
        if let Some(dir) = self.path.parent() {
            std::fs::create_dir_all(dir).map_err(|e| PartsError::Io(e.to_string()))?;
        }
        let tmp = self.path.with_extension("json.tmp");
        std::fs::write(&tmp, serde_json::to_vec_pretty(&v).unwrap())
            .and_then(|_| std::fs::rename(&tmp, &self.path))
            .map_err(|e| PartsError::Io(format!("ayar dosyası yazılamadı: {e}")))
    }

    /// Records the explicit acceptance of the current terms.
    pub fn accept(&self) -> Result<ConsentStatus> {
        self.write(
            self.read(),
            json!({"accepted": true, "version": TERMS_VERSION, "accepted_at": now_iso()}),
        )?;
        Ok(self.status())
    }

    pub fn revoke(&self) -> Result<ConsentStatus> {
        self.write(
            self.read(),
            json!({"accepted": false, "version": TERMS_VERSION, "revoked_at": now_iso()}),
        )?;
        Ok(self.status())
    }

    /// Error to return when the provider is used without acceptance.
    pub fn required_error() -> PartsError {
        PartsError::Blocked(format!(
            "{REQUIRED_PREFIX}: easyeda sağlayıcısı varsayılan olarak kapalıdır; koşulları okuyup onaylayın. {TERMS_TR}"
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("df_parts_consent_{tag}_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        d.join("DetForge").join("parts_settings.json")
    }

    #[test]
    fn default_is_off_and_missing_file_is_not_an_error() {
        let s = ConsentStore::new(tmp("off"));
        assert!(!s.is_accepted());
        assert_eq!(s.status().recorded_version, None);
    }

    #[test]
    fn accept_persists_and_revoke_turns_off() {
        let p = tmp("flow");
        let s = ConsentStore::new(&p);
        let st = s.accept().unwrap();
        assert!(st.accepted && st.accepted_at.is_some());
        assert!(
            ConsentStore::new(&p).is_accepted(),
            "yeniden açılınca da geçerli"
        );
        assert!(!s.revoke().unwrap().accepted);
        assert!(!ConsentStore::new(&p).is_accepted());
    }

    #[test]
    fn old_terms_version_or_corrupt_file_does_not_count() {
        let p = tmp("old");
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(
            &p,
            r#"{"other":1,"easyeda_terms":{"accepted":true,"version":"easyeda-1999"}}"#,
        )
        .unwrap();
        let s = ConsentStore::new(&p);
        assert!(!s.is_accepted());
        // other settings survive a new acceptance
        s.accept().unwrap();
        assert_eq!(s.read()["other"], 1);
        std::fs::write(&p, "not json").unwrap();
        assert!(!s.is_accepted());
        std::fs::write(
            &p,
            r#"{"easyeda_terms":{"accepted":"yes","version":"easyeda-2026-12-24"}}"#,
        )
        .unwrap();
        assert!(!s.is_accepted(), "yalnız boolean true sayılır");
    }

    #[test]
    fn required_error_is_403_and_carries_terms() {
        let e = ConsentStore::required_error();
        assert_eq!(e.status(), 403);
        assert!(e.message().starts_with(REQUIRED_PREFIX));
        assert!(e.message().contains("ticari olmayan"));
    }
}
