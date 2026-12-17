# df-optics

LOD-1.5 Optic Ray-Tracing Engine for DetForge.

Fast, GPU-free 3D optical photon tracking without Geant4:

- Multiple media (crystal/reflector/grease/window/SiPM)
- Surface models: Polished, Ground (UNIFIED), Lambertian (PTFE), ESR (Vikuiti), LUT-Davis
- Fresnel reflection/refraction + TIR
- Absorption length, Rayleigh scattering
- Spectral sampling (LYSO, BGO, NaI(Tl), EJ-200)
- Deterministic `df_core::Rng` for reproducibility

## Usage

```rust
use df_optics::{SurfaceFinish, SurfaceConfig, Medium, common_media, Photon};
use df_core::Rng;

let lyso = common_media::lyso();
let mut photon = Photon::new([0.0, 0.0, 0.0], [0.0, 0.0, 1.0], 420.0, 0.0);
photon.propagate(100.0);
```

## Reference

Aligns with [100ps Surface Study](https://github.com/Stanford-SPRING/100ps-agent):
- Roncal & Cherry, "Surface Roughness Effects in SiPM-based TOF-PET" (2021)
- Stok Davis, "Optical Surface Finish Models for Geant4" (2019)

## License

Apache-2.0
