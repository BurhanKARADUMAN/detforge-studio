//! Diagnostic probe for the LOD-1.5 surface model (used while building the
//! `t_optics_lod15` benchmark): sweeps the incidence cosine for a
//! dense->rare interface (LYSO -> air) and prints the TIR / Fresnel-reflect /
//! refract branch counts per cosine bin, so the critical-angle threshold and the
//! unpolarized Fresnel reflectance can be checked against the closed forms
//! `cos(theta_c) = sqrt(1 - (n2/n1)^2)` and `R = (Rs + Rp)/2` by eye.
use df_core::Rng;
use df_optics::{common_media, photon::SurfaceInteractionCalculator, SurfaceFinish};

fn main() {
    let calc = SurfaceInteractionCalculator;
    let polished = SurfaceFinish::Polished;
    let n1 = common_media::lyso().refractive_index;
    let n2 = 1.0;
    let mut rng = Rng::new(0xE4_04_70);
    let cos_c = (1.0 - (n2 / n1).powi(2)).sqrt();
    println!("cos_theta_c = {cos_c}");
    for lo in [
        0.0_f64,
        0.5,
        0.7,
        0.8,
        cos_c - 0.05,
        cos_c,
        cos_c + 0.05,
        0.95,
    ] {
        let hi = (lo + 0.05).min(1.0);
        let (mut refr, mut tir, mut refl) = (0_usize, 0_usize, 0_usize);
        let n = 200_000;
        for _ in 0..n {
            let c = rng.next_f64() * (hi - lo) + lo;
            let s = (1.0 - c * c).sqrt();
            let (inter, _) = calc.calculate_interaction(
                [s, 0.0, c],
                [0.0, 0.0, 1.0],
                n1,
                n2,
                &polished,
                &mut rng,
            );
            if inter.is_refract() {
                refr += 1;
            } else if inter.is_tir() {
                tir += 1;
            } else {
                refl += 1;
            }
        }
        println!("cos_i in [{lo:.4},{hi:.4}): refract={refr} tir={tir} reflect={refl} of {n}");
    }
}
