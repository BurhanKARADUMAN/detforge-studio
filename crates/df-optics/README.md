# df-optics

LOD-1.5 Optic Ray-Tracing Engine for DetForge.

Fast, GPU-free 3D optical photon tracking without Geant4:

- Multiple media (crystal/reflector/grease/window/SiPM)
- Surface models: Polished, Ground (UNIFIED), Lambertian (PTFE), ESR (Vikuiti), Analytic Angular LUT, and Geant4 RealSurface 2.2 DAVIS LUT (LSO/LYSO)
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

## References

- E. Roncali & S. R. Cherry, "Simulation of light transport in scintillators based on 3D characterization of crystal surfaces", *Phys. Med. Biol.* 58 (2013) 2185
- M. Stockhoff, S. Jan, A. Dubois, S. R. Cherry & E. Roncali, "Advanced optical simulation of scintillation detectors in GATE V8.0: first implementation of a reflectance model based on measured data", *Phys. Med. Biol.* 62 (2017) L1–L8

## License

AGPL-3.0-or-later (workspace license)
