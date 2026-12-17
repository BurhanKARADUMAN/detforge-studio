/// Surface models for optical photon reflection/refraction.
/// Aligns with 100ps surface study: Polished, Ground (UNIFIED σ_α), Lambertian, ESR, LUT-Davis.
use serde::{Deserialize, Serialize};

/// Surface finish types matching Geant4/RealSurface2.2
#[derive(Debug, Clone, PartialEq, Default)]
pub enum SurfaceFinish {
    /// Specular surface (polished)
    #[default]
    Polished,
    /// Diffuse surface with micro-facet roughness (UNIFIED model with σ_α)
    Ground { sigma_alpha_rad: f64 },
    /// Ideal Lambertian (PTFE/Teflon diffuse reflection)
    Lambertian,
    /// High reflectivity specular mirror (Vikuiti ESR)
    ESR { reflectivity: f64 },
    /// Davis LUT-based angular reflection/transmission lookup table
    LutDavis { lut_path: String },
}

impl serde::Serialize for SurfaceFinish {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: serde::Serializer,
    {
        match self {
            SurfaceFinish::Polished => serializer.serialize_str("polished"),
            SurfaceFinish::Ground { sigma_alpha_rad } => {
                use serde::ser::SerializeMap;
                let mut map = serializer.serialize_map(Some(2))?;
                map.serialize_entry("type", "ground")?;
                map.serialize_entry("sigma_alpha_rad", sigma_alpha_rad)?;
                map.end()
            }
            SurfaceFinish::Lambertian => serializer.serialize_str("lambertian"),
            SurfaceFinish::ESR { reflectivity } => {
                use serde::ser::SerializeMap;
                let mut map = serializer.serialize_map(Some(2))?;
                map.serialize_entry("type", "esr")?;
                map.serialize_entry("reflectivity", reflectivity)?;
                map.end()
            }
            SurfaceFinish::LutDavis { lut_path } => {
                use serde::ser::SerializeMap;
                let mut map = serializer.serialize_map(Some(2))?;
                map.serialize_entry("type", "lut_davis")?;
                map.serialize_entry("lut_path", lut_path)?;
                map.end()
            }
        }
    }
}

impl<'de> serde::Deserialize<'de> for SurfaceFinish {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        struct Visitor;

        impl<'de> serde::de::Visitor<'de> for Visitor {
            type Value = SurfaceFinish;

            fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
                f.write_str("a surface finish")
            }

            fn visit_str<E>(self, v: &str) -> Result<Self::Value, E>
            where
                E: serde::de::Error,
            {
                match v {
                    "polished" => Ok(SurfaceFinish::Polished),
                    "lambertian" => Ok(SurfaceFinish::Lambertian),
                    _ => Err(E::unknown_variant(
                        v,
                        &["polished", "ground", "lambertian", "esr", "lut_davis"],
                    )),
                }
            }

            fn visit_map<M>(self, mut map: M) -> Result<Self::Value, M::Error>
            where
                M: serde::de::MapAccess<'de>,
            {
                let mut ty = None;
                let mut sigma_alpha_rad = None;
                let mut reflectivity = None;
                let mut lut_path = None;

                while let Some(key) = map.next_key::<String>()? {
                    match key.as_str() {
                        "type" => {
                            ty = Some(map.next_value::<String>()?);
                        }
                        "sigma_alpha_rad" => {
                            sigma_alpha_rad = Some(map.next_value::<f64>()?);
                        }
                        "reflectivity" => {
                            reflectivity = Some(map.next_value::<f64>()?);
                        }
                        "lut_path" => {
                            lut_path = Some(map.next_value::<String>()?);
                        }
                        _ => {}
                    }
                }

                match ty.as_deref() {
                    Some("ground") => {
                        let sigma = sigma_alpha_rad
                            .ok_or_else(|| serde::de::Error::missing_field("sigma_alpha_rad"))?;
                        Ok(SurfaceFinish::Ground {
                            sigma_alpha_rad: sigma,
                        })
                    }
                    Some("esr") => {
                        let r = reflectivity
                            .ok_or_else(|| serde::de::Error::missing_field("reflectivity"))?;
                        Ok(SurfaceFinish::ESR { reflectivity: r })
                    }
                    Some("lut_davis") => {
                        let path =
                            lut_path.ok_or_else(|| serde::de::Error::missing_field("lut_path"))?;
                        Ok(SurfaceFinish::LutDavis { lut_path: path })
                    }
                    _ => Err(serde::de::Error::unknown_field(
                        ty.as_deref().unwrap_or(""),
                        &["type", "sigma_alpha_rad", "reflectivity", "lut_path"],
                    )),
                }
            }
        }

        deserializer.deserialize_any(Visitor)
    }
}

/// Surface configuration for a boundary between two media
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SurfaceConfig {
    /// Surface finish model
    pub finish: SurfaceFinish,
    /// Outer medium (outside the boundary)
    pub outer_medium: String,
    /// Inner medium (inside the boundary)
    pub inner_medium: String,
}

impl SurfaceConfig {
    pub fn polished() -> Self {
        Self {
            finish: SurfaceFinish::Polished,
            outer_medium: "air".to_string(),
            inner_medium: "LYSO".to_string(),
        }
    }

    pub fn ground(sigma_alpha_rad: f64) -> Self {
        Self {
            finish: SurfaceFinish::Ground { sigma_alpha_rad },
            outer_medium: "air".to_string(),
            inner_medium: "LYSO".to_string(),
        }
    }

    pub fn lambertian() -> Self {
        Self {
            finish: SurfaceFinish::Lambertian,
            outer_medium: "air".to_string(),
            inner_medium: "LYSO".to_string(),
        }
    }

    pub fn esr(reflectivity: f64) -> Self {
        Self {
            finish: SurfaceFinish::ESR { reflectivity },
            outer_medium: "air".to_string(),
            inner_medium: "LYSO".to_string(),
        }
    }
}

/// Result of surface interaction (reflection or refraction)
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum SurfaceInteraction {
    /// Photon reflected (specular or diffuse)
    Reflect { reflected_direction: [f64; 3] },
    /// Photon refracted (transmitted)
    Refract { transmitted_direction: [f64; 3] },
    /// Total internal reflection
    TIR,
    /// Photon absorbed at surface
    Absorb,
}

impl SurfaceInteraction {
    pub fn is_reflect(&self) -> bool {
        matches!(self, SurfaceInteraction::Reflect { .. })
    }

    pub fn is_refract(&self) -> bool {
        matches!(self, SurfaceInteraction::Refract { .. })
    }

    pub fn is_tir(&self) -> bool {
        matches!(self, SurfaceInteraction::TIR)
    }
}
