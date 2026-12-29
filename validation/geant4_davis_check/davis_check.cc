// Minimal Geant4 11.2.2 LUTDAVIS code-to-code benchmark for 3x3x20 mm^3 LSO/LYSO.
// Compares directly against DetForge df-optics `SurfaceFinish::RealSurfaceDavis`.
// Usage: ./davis_check <PolishedESR|RoughTeflon> <n_photons> <grease:0|1>

#include "G4Box.hh"
#include "G4LogicalBorderSurface.hh"
#include "G4LogicalVolume.hh"
#include "G4Material.hh"
#include "G4MaterialPropertiesTable.hh"
#include "G4NistManager.hh"
#include "G4OpticalPhoton.hh"
#include "G4OpticalPhysics.hh"
#include "G4OpticalSurface.hh"
#include "G4PVPlacement.hh"
#include "G4ParticleGun.hh"
#include "G4RunManagerFactory.hh"
#include "G4Step.hh"
#include "G4SystemOfUnits.hh"
#include "G4UImanager.hh"
#include "G4UserSteppingAction.hh"
#include "G4VUserActionInitialization.hh"
#include "G4VUserDetectorConstruction.hh"
#include "G4VUserPrimaryGeneratorAction.hh"
#include "FTFP_BERT.hh"
#include "Randomize.hh"

#include <cmath>
#include <iostream>
#include <string>

struct Counters {
    long detected = 0;
    long absorbed = 0;
    long escaped = 0;
    long other = 0;
};

static Counters g_cnt;

class DavisDetector : public G4VUserDetectorConstruction {
public:
    DavisDetector(std::string surf, bool grease) : fSurf(std::move(surf)), fGrease(grease) {}

    G4VPhysicalVolume* Construct() override {
        auto* nist = G4NistManager::Instance();
        auto* air = nist->FindOrBuildMaterial("G4_AIR");

        // Optical properties at 420 nm (2.95 eV) across [2.0, 4.0] eV
        G4double e_pts[2] = {2.0 * eV, 4.0 * eV};
        G4double n_air[2] = {1.0, 1.0};
        auto* mpt_air = new G4MaterialPropertiesTable();
        mpt_air->AddProperty("RINDEX", e_pts, n_air, 2);
        air->SetMaterialPropertiesTable(mpt_air);

        // LYSO crystal: n = 1.82, bulk absorption length = 420 mm (matching df-optics common_media::lyso)
        auto* lyso = new G4Material("LYSO", 7.1 * g / cm3, 1);
        lyso->AddElement(nist->FindOrBuildElement("Lu"), 1);
        G4double n_lyso[2] = {1.82, 1.82};
        G4double abs_lyso[2] = {420.0 * mm, 420.0 * mm};
        auto* mpt_lyso = new G4MaterialPropertiesTable();
        mpt_lyso->AddProperty("RINDEX", e_pts, n_lyso, 2);
        mpt_lyso->AddProperty("ABSLENGTH", e_pts, abs_lyso, 2);
        lyso->SetMaterialPropertiesTable(mpt_lyso);

        // Readout window on +Z: n = 1.50 (optical grease) or 1.00 (air gap)
        auto* win_mat = new G4Material("Window", 1.1 * g / cm3, 1);
        win_mat->AddElement(nist->FindOrBuildElement("Si"), 1);
        G4double n_win_val = fGrease ? 1.50 : 1.00;
        G4double n_win[2] = {n_win_val, n_win_val};
        auto* mpt_win = new G4MaterialPropertiesTable();
        mpt_win->AddProperty("RINDEX", e_pts, n_win, 2);
        win_mat->SetMaterialPropertiesTable(mpt_win);

        auto* world_s = new G4Box("World", 30.0 * mm, 30.0 * mm, 30.0 * mm);
        auto* world_lv = new G4LogicalVolume(world_s, air, "World");
        auto* world_pv = new G4PVPlacement(nullptr, {}, world_lv, "World", nullptr, false, 0);

        // 3 x 3 x 20 mm^3 crystal centered at origin (half sizes 1.5, 1.5, 10.0 mm)
        auto* crys_s = new G4Box("Crystal", 1.5 * mm, 1.5 * mm, 10.0 * mm);
        auto* crys_lv = new G4LogicalVolume(crys_s, lyso, "Crystal");
        auto* crys_pv = new G4PVPlacement(nullptr, {}, crys_lv, "Crystal", world_lv, false, 0);

        // Detector window directly touching +Z face at z = +10.0 mm (thickness 2 mm)
        auto* det_s = new G4Box("Detector", 1.5 * mm, 1.5 * mm, 1.0 * mm);
        auto* det_lv = new G4LogicalVolume(det_s, win_mat, "Detector");
        new G4PVPlacement(nullptr, G4ThreeVector(0, 0, 11.0 * mm), det_lv, "Detector", world_lv, false, 0);

        // RealSurface 2.2 LUTDAVIS border surface on Crystal -> World (the 5 wrapped faces)
        auto* surf = new G4OpticalSurface("DavisWrap", DAVIS,
            fSurf == "PolishedESR" ? PolishedESR_LUT :
            fSurf == "RoughTeflon" ? RoughTeflon_LUT :
            fSurf == "PolishedTeflon" ? PolishedTeflon_LUT : RoughESR_LUT,
            dielectric_LUTDAVIS);
        new G4LogicalBorderSurface("CrystalToWorld", crys_pv, world_pv, surf);

        return world_pv;
    }

private:
    std::string fSurf;
    bool fGrease;
};

class PrimaryGen : public G4VUserPrimaryGeneratorAction {
public:
    PrimaryGen() {
        fGun = new G4ParticleGun(1);
        fGun->SetParticleDefinition(G4OpticalPhoton::OpticalPhotonDefinition());
        fGun->SetParticleEnergy(2.95 * eV); // 420 nm
    }
    ~PrimaryGen() override { delete fGun; }

    void GeneratePrimaries(G4Event* ev) override {
        G4double x = (G4UniformRand() - 0.5) * 3.0 * mm;
        G4double y = (G4UniformRand() - 0.5) * 3.0 * mm;
        G4double z = (G4UniformRand() - 0.5) * 20.0 * mm;
        G4double cost = 1.0 - 2.0 * G4UniformRand();
        G4double sint = std::sqrt(std::max(0.0, 1.0 - cost * cost));
        G4double phi = 2.0 * M_PI * G4UniformRand();
        G4ThreeVector dir(sint * std::cos(phi), sint * std::sin(phi), cost);
        // Random linear polarization perpendicular to direction
        G4ThreeVector pol = dir.orthogonal().unit();
        pol.rotate(2.0 * M_PI * G4UniformRand(), dir);
        fGun->SetParticlePosition(G4ThreeVector(x, y, z));
        fGun->SetParticleMomentumDirection(dir);
        fGun->SetParticlePolarization(pol);
        fGun->GeneratePrimaryVertex(ev);
    }

private:
    G4ParticleGun* fGun;
};

class StepAct : public G4UserSteppingAction {
public:
    void UserSteppingAction(const G4Step* step) override {
        auto* track = step->GetTrack();
        auto* pre = step->GetPreStepPoint();
        auto* post = step->GetPostStepPoint();
        if (!pre || !post) return;
        // Count transmission only once the photon actually steps inside Detector or World
        // (post->GetPhysicalVolume() at a Crystal boundary is the adjacent volume even on reflection!)
        auto* pre_pv = pre->GetPhysicalVolume();
        if (pre_pv && pre_pv->GetName() == "Detector" && step->GetStepLength() > 1e-6 * mm) {
            g_cnt.detected++;
            track->SetTrackStatus(fStopAndKill);
            return;
        }
        if (pre_pv && pre_pv->GetName() == "World" && step->GetStepLength() > 1e-6 * mm) {
            g_cnt.escaped++;
            track->SetTrackStatus(fStopAndKill);
            return;
        }
        if (track->GetTrackStatus() == fStopAndKill) {
            auto* proc = post->GetProcessDefinedStep();
            if (proc && proc->GetProcessName() == "OpAbsorption") {
                g_cnt.absorbed++;
            } else {
                g_cnt.other++;
            }
        }
    }
};

class ActionInit : public G4VUserActionInitialization {
public:
    void Build() const override {
        SetUserAction(new PrimaryGen());
        SetUserAction(new StepAct());
    }
};

int main(int argc, char** argv) {
    std::string surf = argc > 1 ? argv[1] : "PolishedESR";
    int n_photons = argc > 2 ? std::stoi(argv[2]) : 20000;
    bool grease = argc > 3 ? (std::stoi(argv[3]) != 0) : true;

    CLHEP::HepRandom::setTheSeed(20261222L);
    auto* rm = G4RunManagerFactory::CreateRunManager(G4RunManagerType::SerialOnly);
    rm->SetVerboseLevel(0);
    rm->SetUserInitialization(new DavisDetector(surf, grease));
    auto* phys = new FTFP_BERT(0);
    auto* opt = new G4OpticalPhysics(0);
    phys->RegisterPhysics(opt);
    rm->SetUserInitialization(phys);
    rm->SetUserInitialization(new ActionInit());
    rm->Initialize();
    if (n_photons <= 5) {
        G4UImanager::GetUIpointer()->ApplyCommand("/tracking/verbose 1");
    }
    rm->BeamOn(n_photons);

    double lce = static_cast<double>(g_cnt.detected) / static_cast<double>(n_photons);
    std::cout << "G4_DAVIS surf=" << surf
              << " grease=" << (grease ? 1 : 0)
              << " n=" << n_photons
              << " det=" << g_cnt.detected
              << " abs=" << g_cnt.absorbed
              << " esc=" << g_cnt.escaped
              << " other=" << g_cnt.other
              << " LCE=" << lce << std::endl;
    delete rm;
    return 0;
}
