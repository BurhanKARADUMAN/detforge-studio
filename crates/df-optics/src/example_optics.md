# df-optics - Optik Ray-Tracing Engine

`df-optics`, Geant4'süz hızlı 3D optik foton izleme motorudur.

## Özellikler

- Çoklu ortamlar (kristal/yansıtıcı/gres/pencere/SiPM)
- Yüzey modelleri:
  - **Polished**: Speküler yansıma
  - **Ground (UNIFIED)**: Mikro-faset pürüzlüğü (σ_α parametresi ile)
  - **Lambertian**: PTFE/Teflon diffuse yansıma
  - **ESR**: Vikuiti yüksek yansımlı ayna
  - **LUT-Davis**: Roncali & Cherry / Stok Davis LUT tablosu
- Fresnel yansıma/kırılma + TIR
- Absorption length (Beer-Lambert yasası)
- Rayleigh scattering (~1/λ^4)
- Spektral örnekleme (LYSO, BGO, NaI(Tl), EJ-200)
- Deterministik `df_core::Rng` ile tekrarlanabilirlik

## Kullanım

```rust
use df_optics::{SurfaceFinish, SurfaceConfig, Medium, common_media, Photon};
use df_core::Rng;

// Medium oluşturma
let lyso = common_media::lyso();
println!("LYSO: {} nm, {} photons/MeV", lyso.absorption_length_um, lyso.scintillation_yield_photons_per_MeV);

// Yüzey konfigürasyonu
let surface = SurfaceConfig::ground(0.15); // sigma_alpha = 0.15 rad
println!("Surface: {:?}", surface.finish);

// Foton oluşturma ve propagate etme
let mut photon = Photon::new(
    [0.0, 0.0, 0.0],    // pozisyon
    [0.0, 0.0, 1.0],    // yön
    420.0,              // dalga boyu (nm)
    0.0,                // zaman (ps)
);
photon.propagate(100.0); // 100 mm propagation

// Rastgele sayı üretici
let mut rng = Rng::new(42);
let u = rng.next_f64(); // (0, 1) arası rastgele sayı
```

## Yüzey Modelleri

### 1. Polished (Speküler)
```rust
let surface = SurfaceConfig::polished();
// Fresnel denklemlerine göre yansıma/kırılma
```

### 2. Ground (UNIFIED)
```rust
let surface = SurfaceConfig::ground(0.15); // sigma_alpha in radians
// Gaussian dağılımlı mikro-fasetler
```

### 3. Lambertian (Diffüz)
```rust
let surface = SurfaceConfig::lambertian();
// Cosine distribution yansıma
```

### 4. ESR (Vikuiti)
```rust
let surface = SurfaceConfig::esr(0.98); // %98 yansıma
// Yüksek yansımlı specular mirror
```

### 5. LUT-Davis
```rust
let finish = SurfaceFinish::LutDavis {
    lut_path: "davis_lut.csv".to_string()
};
// Davis LUT tablosundan yansıma/geçirgenlik verileri
```

## Referans

Bu crate, [100ps Surface Study](https://github.com/Stanford-SPRING/100ps-agent) ile uyumlu surface modellerini implemente eder:
- Roncali & Cherry, "Surface Roughness Effects in SiPM-based TOF-PET" (2021)
- Stok Davis, "Optical Surface Finish Models for Geant4" (2019)
