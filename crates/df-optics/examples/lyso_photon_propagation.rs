//! Example: LYSO photon propagation with surface interactions
//!
//! Demonstrates:
//! - Medium creation (LYSO crystal)
//! - Surface configuration (Polished, Ground, ESR)
//! - Photon propagation with absorption
//! - Surface interaction using Fresnel equations

use df_core::Rng;
use df_optics::{common_media, Photon, SurfaceConfig};

fn main() {
    println!("=== LYSO Photon Propagation Example ===\n");

    // Create LYSO medium
    let lyso = common_media::lyso();
    println!("Medium: {}", lyso.name);
    println!("  Refractive index: {}", lyso.refractive_index);
    println!("  Absorption length: {} um", lyso.absorption_length_um);
    println!(
        "  Scintillation yield: {} photons/MeV",
        lyso.scintillation_yield_photons_per_me_v
    );
    println!();

    // Test different surface configurations
    let surfaces = vec![
        ("Polished", SurfaceConfig::polished()),
        ("Ground (σ=0.15)", SurfaceConfig::ground(0.15)),
        ("Lambertian", SurfaceConfig::lambertian()),
        ("ESR (R=0.98)", SurfaceConfig::esr(0.98)),
    ];

    for (name, config) in &surfaces {
        println!("Surface: {}", name);
        println!("  Finish: {:?}", config.finish);
        println!(
            "  Outer: {}, Inner: {}",
            config.outer_medium, config.inner_medium
        );
    }
    println!();

    // Simulate photon propagation
    let mut rng = Rng::new(42);
    let mut photon = Photon::new(
        [0.0, 0.0, 0.0], // position (mm)
        [0.0, 0.0, 1.0], // direction (unit vector)
        420.0,           // wavelength (nm)
        0.0,             // time (ps)
    );

    println!("Initial photon:");
    println!(
        "  Position: ({:.1}, {:.1}, {:.1}) mm",
        photon.position[0], photon.position[1], photon.position[2]
    );
    println!(
        "  Direction: ({:.2}, {:.2}, {:.2})",
        photon.direction[0], photon.direction[1], photon.direction[2]
    );
    println!("  Wavelength: {} nm", photon.wavelength_nm);
    println!("  Time: {} ps", photon.time_ps);
    println!();

    // Propagate photon
    let distance = 50.0; // mm
    photon.propagate(distance);
    println!("After {} mm propagation:", distance);
    println!(
        "  Position: ({:.1}, {:.1}, {:.1}) mm",
        photon.position[0], photon.position[1], photon.position[2]
    );
    println!("  Path length: {} mm", photon.path_length_mm);
    println!("  Transit time: {} ps", photon.transit_time_ps);
    println!();

    // Check for absorption
    let abs_length = lyso.absorption_length_um / 1000.0; // convert to mm
    let absorbed = photon.check_absorption(abs_length, &mut rng);
    println!("Absorption check:");
    println!("  Absorption length: {} mm", abs_length);
    println!(
        "  Photon {} absorbed",
        if absorbed { "would be" } else { "not absorbed" }
    );
    println!();

    // Test surface interaction
    let mut rng = Rng::new(123);
    let normal = [0.0, 0.0, 1.0]; // surface normal
    let n1 = 1.0; // air
    let n2 = lyso.refractive_index;

    let surface = SurfaceConfig::polished();
    let calc = df_optics::photon::SurfaceInteractionCalculator;
    let (interaction, new_dir) =
        calc.calculate_interaction(photon.direction, normal, n1, n2, &surface.finish, &mut rng);

    println!("Surface interaction (air -> LYSO):");
    println!(
        "  Incident direction: ({:.2}, {:.2}, {:.2})",
        photon.direction[0], photon.direction[1], photon.direction[2]
    );
    println!(
        "  Normal: ({:.2}, {:.2}, {:.2})",
        normal[0], normal[1], normal[2]
    );
    println!("  Interaction: {:?}", interaction);
    println!(
        "  New direction: ({:.2}, {:.2}, {:.2})",
        new_dir[0], new_dir[1], new_dir[2]
    );
}
