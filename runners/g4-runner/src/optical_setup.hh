#pragma once

#include "G4Box.hh"
#include "G4LogicalBorderSurface.hh"
#include "G4LogicalVolume.hh"
#include "G4Material.hh"
#include "G4MaterialPropertiesTable.hh"
#include "G4NistManager.hh"
#include "G4OpticalSurface.hh"
#include "G4PVPlacement.hh"
#include "G4SystemOfUnits.hh"

#include <algorithm>
#include <string>
#include <vector>

struct OpticalGeometryResult {
    G4LogicalVolume* sensor_lv = nullptr;
};

inline OpticalGeometryResult attach_optical_properties_and_sensor(
    G4Material* air,
    G4Material* scintMat,
    G4LogicalVolume* logicWorld,
    G4VPhysicalVolume* physWorld,
    G4VPhysicalVolume* physScint,
    const std::string& material_id,
    double x_mm,
    double y_mm,
    double z_mm,
    double r_mm,
    const std::string& shape,
    double yield_scale
) {
    // Photon energies strictly increasing: 620 nm -> 344 nm
    std::vector<G4double> energies = {
        2.00 * eV, 2.50 * eV, 2.80 * eV, 2.95 * eV, 3.15 * eV, 3.60 * eV
    };

    // Air optical refractive index
    auto* airMpt = new G4MaterialPropertiesTable();
    std::vector<G4double> airRindex(energies.size(), 1.0003);
    airMpt->AddProperty("RINDEX", energies, airRindex);
    air->SetMaterialPropertiesTable(airMpt);

    // Scintillator optical & scintillation properties (Geant4 11.2 MPT keys)
    bool is_plastic = (material_id == "EJ200" || material_id == "scint.ej200");
    double rindex_val = is_plastic ? 1.58 : 1.82;
    double abs_cm     = is_plastic ? 380.0 : 40.0;
    double yield_mev  = is_plastic ? 10000.0 : 32000.0;
    double decay_ns   = is_plastic ? 2.1 : 41.0;

    std::vector<G4double> scintRindex(energies.size(), rindex_val);
    std::vector<G4double> scintAbs(energies.size(), abs_cm * cm);
    std::vector<G4double> scintSpec = {0.02, 0.15, 0.65, 1.00, 0.45, 0.02};

    auto* scintMpt = new G4MaterialPropertiesTable();
    scintMpt->AddProperty("RINDEX", energies, scintRindex);
    scintMpt->AddProperty("ABSLENGTH", energies, scintAbs);
    scintMpt->AddProperty("SCINTILLATIONCOMPONENT1", energies, scintSpec);
    scintMpt->AddConstProperty("SCINTILLATIONYIELD", (yield_mev * yield_scale) / MeV);
    scintMpt->AddConstProperty("RESOLUTIONSCALE", 1.0);
    scintMpt->AddConstProperty("SCINTILLATIONTIMECONSTANT1", decay_ns * ns);
    scintMpt->AddConstProperty("SCINTILLATIONYIELD1", 1.0);
    scintMat->SetMaterialPropertiesTable(scintMpt);

    // Optical coupling window (SiPM silicone resin, n=1.50) flush against +z face
    auto* nist = G4NistManager::Instance();
    auto* winMat = nist->FindOrBuildMaterial("G4_SILICON_DIOXIDE");
    auto* winMpt = new G4MaterialPropertiesTable();
    std::vector<G4double> winRindex(energies.size(), 1.50);
    std::vector<G4double> winAbs(energies.size(), 100.0 * cm);
    winMpt->AddProperty("RINDEX", energies, winRindex);
    winMpt->AddProperty("ABSLENGTH", energies, winAbs);
    winMat->SetMaterialPropertiesTable(winMpt);

    double hx_mm = (shape == "cylinder") ? r_mm : std::max(0.5 * x_mm, 1.5);
    double hy_mm = (shape == "cylinder") ? r_mm : std::max(0.5 * y_mm, 1.5);
    double win_thick_mm = 1.0;

    auto* solidSensor = new G4Box(
        "OpticalSensorWin",
        hx_mm * mm,
        hy_mm * mm,
        0.5 * win_thick_mm * mm
    );
    auto* logicSensor = new G4LogicalVolume(solidSensor, winMat, "OpticalSensorLV");
    new G4PVPlacement(
        nullptr,
        G4ThreeVector(0.0, 0.0, (0.5 * z_mm + 0.5 * win_thick_mm) * mm),
        logicSensor,
        "OpticalSensor",
        logicWorld,
        false,
        0
    );

    // Diffuse PTFE / Teflon reflector on crystal walls touching World (5 faces; +z touches sensor)
    auto* wrapSurf = new G4OpticalSurface("CrystalPTFEWrap");
    wrapSurf->SetType(dielectric_dielectric);
    wrapSurf->SetFinish(groundfrontpainted);
    wrapSurf->SetModel(unified);
    auto* wrapMpt = new G4MaterialPropertiesTable();
    std::vector<G4double> refl(energies.size(), 0.98);
    std::vector<G4double> zero(energies.size(), 0.0);
    wrapMpt->AddProperty("REFLECTIVITY", energies, refl);
    wrapMpt->AddProperty("SPECULARLOBECONSTANT", energies, zero);
    wrapMpt->AddProperty("SPECULARSPIKECONSTANT", energies, zero);
    wrapMpt->AddProperty("BACKSCATTERCONSTANT", energies, zero);
    wrapSurf->SetMaterialPropertiesTable(wrapMpt);

    new G4LogicalBorderSurface("ScintToWorldPTFE", physScint, physWorld, wrapSurf);
    return OpticalGeometryResult{logicSensor};
}
