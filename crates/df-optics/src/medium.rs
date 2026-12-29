//! Optical properties of media (crystals, reflectors, greases, windows)

/// Medium type classification
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MediumType {
    /// Scintillator crystal (LYSO, BGO, NaI(Tl), etc.)
    Scintillator,
    /// Reflective wrapper (ESR, Teflon, etc.)
    Reflector,
    /// Optical grease/coupling agent
    Grease,
    /// Photodetector window (SiPM, PMT)
    Window,
    /// Air or other gas
    Gas,
    /// Unknown/other
    Other,
}

impl serde::Serialize for MediumType {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: serde::Serializer,
    {
        match self {
            MediumType::Scintillator => serializer.serialize_str("scintillator"),
            MediumType::Reflector => serializer.serialize_str("reflector"),
            MediumType::Grease => serializer.serialize_str("grease"),
            MediumType::Window => serializer.serialize_str("window"),
            MediumType::Gas => serializer.serialize_str("gas"),
            MediumType::Other => serializer.serialize_str("other"),
        }
    }
}

impl<'de> serde::Deserialize<'de> for MediumType {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        struct Visitor;

        impl<'de> serde::de::Visitor<'de> for Visitor {
            type Value = MediumType;

            fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
                f.write_str("a medium type")
            }

            fn visit_str<E>(self, v: &str) -> Result<Self::Value, E>
            where
                E: serde::de::Error,
            {
                match v {
                    "scintillator" => Ok(MediumType::Scintillator),
                    "reflector" => Ok(MediumType::Reflector),
                    "grease" => Ok(MediumType::Grease),
                    "window" => Ok(MediumType::Window),
                    "gas" => Ok(MediumType::Gas),
                    "other" => Ok(MediumType::Other),
                    _ => Err(E::unknown_variant(
                        v,
                        &[
                            "scintillator",
                            "reflector",
                            "grease",
                            "window",
                            "gas",
                            "other",
                        ],
                    )),
                }
            }
        }

        deserializer.deserialize_any(Visitor)
    }
}

/// Optical medium with wavelength-dependent properties
#[derive(Debug, Clone)]
pub struct Medium {
    pub name: String,
    pub medium_type: MediumType,
    pub refractive_index: f64,
    pub absorption_length_um: f64,
    pub rayleigh_length_um: Option<f64>,
    pub scintillation_yield_photons_per_me_v: f64,
    pub scintillation_decay_time_ns: f64,
}

impl Medium {
    pub fn new(name: &str, medium_type: MediumType, refractive_index: f64) -> Self {
        Self {
            name: name.to_string(),
            medium_type,
            refractive_index,
            absorption_length_um: 1000.0, // default 1 mm
            rayleigh_length_um: None,
            scintillation_yield_photons_per_me_v: 10000.0,
            scintillation_decay_time_ns: 40.0,
        }
    }

    pub fn with_absorption_length(mut self, um: f64) -> Self {
        self.absorption_length_um = um;
        self
    }

    pub fn with_rayleigh_length(mut self, um: f64) -> Self {
        self.rayleigh_length_um = Some(um);
        self
    }

    pub fn with_scintillation_yield(mut self, yield_per_me_v: f64) -> Self {
        self.scintillation_yield_photons_per_me_v = yield_per_me_v;
        self
    }

    pub fn with_decay_time(mut self, ns: f64) -> Self {
        self.scintillation_decay_time_ns = ns;
        self
    }
}

impl serde::Serialize for Medium {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: serde::Serializer,
    {
        use serde::ser::SerializeMap;
        let mut map = serializer.serialize_map(Some(7))?;
        map.serialize_entry("name", &self.name)?;
        map.serialize_entry("medium_type", &self.medium_type)?;
        map.serialize_entry("refractive_index", &self.refractive_index)?;
        map.serialize_entry("absorption_length_um", &self.absorption_length_um)?;
        map.serialize_entry("rayleigh_length_um", &self.rayleigh_length_um)?;
        map.serialize_entry(
            "scintillation_yield_photons_per_me_v",
            &self.scintillation_yield_photons_per_me_v,
        )?;
        map.serialize_entry(
            "scintillation_decay_time_ns",
            &self.scintillation_decay_time_ns,
        )?;
        map.end()
    }
}

impl<'de> serde::Deserialize<'de> for Medium {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        struct Visitor;

        impl<'de> serde::de::Visitor<'de> for Visitor {
            type Value = Medium;

            fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
                f.write_str("a medium")
            }

            fn visit_map<M>(self, mut map: M) -> Result<Self::Value, M::Error>
            where
                M: serde::de::MapAccess<'de>,
            {
                let mut name = None;
                let mut medium_type = None;
                let mut refractive_index = None;
                let mut absorption_length_um = None;
                let mut rayleigh_length_um = None;
                let mut scintillation_yield_photons_per_me_v = None;
                let mut scintillation_decay_time_ns = None;

                while let Some(key) = map.next_key::<String>()? {
                    match key.as_str() {
                        "name" => name = Some(map.next_value()?),
                        "medium_type" => medium_type = Some(map.next_value()?),
                        "refractive_index" => refractive_index = Some(map.next_value()?),
                        "absorption_length_um" => absorption_length_um = Some(map.next_value()?),
                        "rayleigh_length_um" => rayleigh_length_um = Some(map.next_value()?),
                        "scintillation_yield_photons_per_me_v" => {
                            scintillation_yield_photons_per_me_v = Some(map.next_value()?)
                        }
                        "scintillation_decay_time_ns" => {
                            scintillation_decay_time_ns = Some(map.next_value()?)
                        }
                        _ => {
                            let _ = map.next_value::<serde::de::IgnoredAny>()?;
                        }
                    }
                }

                let n = name.ok_or_else(|| serde::de::Error::missing_field("name"))?;
                let mt =
                    medium_type.ok_or_else(|| serde::de::Error::missing_field("medium_type"))?;
                let ri = refractive_index
                    .ok_or_else(|| serde::de::Error::missing_field("refractive_index"))?;
                let al = absorption_length_um.unwrap_or(1000.0);
                let rl = rayleigh_length_um;
                let sy = scintillation_yield_photons_per_me_v.unwrap_or(10000.0);
                let dt = scintillation_decay_time_ns.unwrap_or(40.0);

                Ok(Medium {
                    name: n,
                    medium_type: mt,
                    refractive_index: ri,
                    absorption_length_um: al,
                    rayleigh_length_um: rl,
                    scintillation_yield_photons_per_me_v: sy,
                    scintillation_decay_time_ns: dt,
                })
            }
        }

        deserializer.deserialize_any(Visitor)
    }
}

/// Common scintillator media
pub mod common_media {
    use super::*;

    pub fn lyso() -> Medium {
        // Datasheet bulk optical attenuation length ~420 mm (420,000 um) at 420 nm
        Medium::new("LYSO:Ce", MediumType::Scintillator, 1.82)
            .with_absorption_length(420_000.0)
            .with_rayleigh_length(200_000.0)
            .with_scintillation_yield(32000.0)
            .with_decay_time(40.0)
    }

    pub fn bgo() -> Medium {
        // Datasheet bulk optical attenuation length ~300 mm (300,000 um) at 480 nm
        Medium::new("BGO", MediumType::Scintillator, 2.15)
            .with_absorption_length(300_000.0)
            .with_rayleigh_length(100_000.0)
            .with_scintillation_yield(8200.0)
            .with_decay_time(300.0)
    }

    pub fn nai_tl() -> Medium {
        // Luxium / Saint-Gobain NaI(Tl) datasheet: n = 1.85 at 415 nm, 38,000 ph/MeV, 230 ns
        Medium::new("NaI(Tl)", MediumType::Scintillator, 1.85)
            .with_absorption_length(300_000.0)
            .with_rayleigh_length(150_000.0)
            .with_scintillation_yield(38000.0)
            .with_decay_time(230.0)
    }

    pub fn ej_200() -> Medium {
        // Eljen EJ-200 datasheet: n = 1.58, bulk attenuation 380 cm, 10,000 ph/MeV, 2.1 ns decay
        Medium::new("EJ-200", MediumType::Scintillator, 1.58)
            .with_absorption_length(3_800_000.0)
            .with_rayleigh_length(500_000.0)
            .with_scintillation_yield(10000.0)
            .with_decay_time(2.1)
    }

    pub fn labr3_ce() -> Medium {
        // Luxium BrilLanCe 380 (LaBr3:Ce) datasheet: n = 1.90 at 380 nm, 63,000 ph/MeV, 16 ns
        Medium::new("LaBr3:Ce", MediumType::Scintillator, 1.90)
            .with_absorption_length(350_000.0)
            .with_rayleigh_length(150_000.0)
            .with_scintillation_yield(63000.0)
            .with_decay_time(16.0)
    }

    pub fn csi_tl() -> Medium {
        // Luxium CsI(Tl) datasheet: n = 1.79 at 550 nm, 54,000 ph/MeV, 1000 ns
        Medium::new("CsI(Tl)", MediumType::Scintillator, 1.79)
            .with_absorption_length(300_000.0)
            .with_rayleigh_length(150_000.0)
            .with_scintillation_yield(54000.0)
            .with_decay_time(1000.0)
    }

    pub fn gagg_ce() -> Medium {
        // Furukawa / C&A GAGG:Ce datasheet: n = 1.91 at 520 nm, 46,000 ph/MeV, 90 ns
        Medium::new("GAGG:Ce", MediumType::Scintillator, 1.91)
            .with_absorption_length(350_000.0)
            .with_rayleigh_length(180_000.0)
            .with_scintillation_yield(46000.0)
            .with_decay_time(90.0)
    }

    pub fn ej_309() -> Medium {
        // Eljen EJ-309 liquid PSD scintillator datasheet: n = 1.57 at 424 nm, 12,300 ph/MeV, 3.5 ns fast decay
        Medium::new("EJ-309", MediumType::Scintillator, 1.57)
            .with_absorption_length(1_000_000.0)
            .with_rayleigh_length(500_000.0)
            .with_scintillation_yield(12300.0)
            .with_decay_time(3.5)
    }
}

/// Absorption length from Beer-Lambert law
/// I(z) = I0 * exp(-z / L_abs)
pub fn absorption_length(medium: &Medium, _wavelength_nm: f64) -> f64 {
    // Simplified: use nominal absorption length
    // In reality, this would interpolate from a spectral table
    medium.absorption_length_um
}

/// Rayleigh scattering cross section (approximate, ~1/λ^4)
/// Reference: Geant4 physics reference manual
pub fn rayleigh_cross_section(wavelength_nm: f64) -> f64 {
    // Reference wavelength (nm) and cross section
    const REF_WAVELENGTH: f64 = 500.0; // nm
    const REF_CS: f64 = 1e-28; // m^2 (typical for scintillators)

    let lambda_ratio = REF_WAVELENGTH / wavelength_nm;
    REF_CS * lambda_ratio.powf(4.0)
}

/// Nominal emission peak wavelength (nm) of a scintillator medium
pub fn peak_wavelength_nm(medium: &Medium) -> f64 {
    match medium.name.as_str() {
        "LYSO:Ce" => 420.0,
        "BGO" => 480.0,
        "NaI(Tl)" => 415.0,
        "EJ-200" => 425.0,
        "LaBr3:Ce" => 380.0,
        "CsI(Tl)" => 550.0,
        "GAGG:Ce" => 520.0,
        _ => 420.0,
    }
}

/// Generate a simple scintillation spectrum (normalized)
pub fn scintillation_spectrum(medium: &Medium) -> Vec<(f64, f64)> {
    // Simple Gaussian spectrum centered at peak wavelength
    let peak_nm = peak_wavelength_nm(medium);
    let spread_nm = peak_nm * 0.15;

    let mut spectrum = Vec::new();
    for lambda in (300..=700).step_by(10) {
        let relative_intensity =
            (-(lambda as f64 - peak_nm).powi(2) / (2.0 * spread_nm.powi(2))).exp();
        spectrum.push((lambda as f64, relative_intensity));
    }
    spectrum
}
