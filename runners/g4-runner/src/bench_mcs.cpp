// df-g4-bench-mcs: standalone Geant4 benchmark for regression (validation/benchmarks/n_highland_mcs_g4).
//
// mu- pencil beam (momentum `p_mev`) normally incident on a 4 m x 4 m slab of `material`, thickness
// `thickness_cm`. For each primary that leaves through the back face the projected angles
// theta_x = atan(px/pz), theta_y = atan(py/pz) are recorded; secondaries are killed at creation.
// Output: theta_0 = RMS of the central 98 % of the pooled projected angles, the plain RMS, the fraction of
// primaries reaching the back face, the mean exit momentum, and Geant4's radiation length of the material.
// Arguments (key=value): material, p_mev, thickness_cm, events, seed, out.
// Physics: G4EmStandardPhysics_option4 (muons: WentzelVI multiple scattering + single Coulomb scattering).

#include "G4Box.hh"
#include "G4ClassificationOfNewTrack.hh"
#include "G4EmStandardPhysics_option4.hh"
#include "G4Event.hh"
#include "G4LogicalVolume.hh"
#include "G4NistManager.hh"
#include "G4PVPlacement.hh"
#include "G4ParticleGun.hh"
#include "G4ParticleTable.hh"
#include "G4RunManager.hh"
#include "G4Step.hh"
#include "G4SystemOfUnits.hh"
#include "G4Track.hh"
#include "G4UserStackingAction.hh"
#include "G4UserSteppingAction.hh"
#include "G4VModularPhysicsList.hh"
#include "G4VUserDetectorConstruction.hh"
#include "G4VUserPrimaryGeneratorAction.hh"
#include "Randomize.hh"

#include <algorithm>
#include <cmath>
#include <fstream>
#include <iomanip>
#include <iostream>
#include <string>
#include <vector>

namespace {

struct Cfg {
    std::string material = "G4_Pb";
    double p_mev = 3000.0;
    double thickness_cm = 1.0;
    long events = 20000;
    long seed = 12345;
    std::string out = "bench_mcs.json";
};

struct Tally {
    std::vector<double> angles;  // projected angles [rad], two per transmitted primary
    long transmitted = 0;
    double sum_p_exit = 0.0;
};

class Physics : public G4VModularPhysicsList {
public:
    Physics() {
        SetVerboseLevel(0);
        RegisterPhysics(new G4EmStandardPhysics_option4(0));
    }
};

class Geometry : public G4VUserDetectorConstruction {
public:
    explicit Geometry(const Cfg& c) : fC(c) {}
    G4VPhysicalVolume* Construct() override {
        auto* nist = G4NistManager::Instance();
        auto* vac = nist->FindOrBuildMaterial("G4_Galactic");
        auto* mat = nist->FindOrBuildMaterial(fC.material);
        if (!mat) throw std::runtime_error("unknown material " + fC.material);
        double half = std::max(250.0, fC.thickness_cm + 10.0);
        auto* world = new G4LogicalVolume(new G4Box("W", half * cm, half * cm, half * cm), vac, "W");
        auto* pw = new G4PVPlacement(nullptr, {}, world, "W", nullptr, false, 0);
        auto* s = new G4Box("Slab", 200.0 * cm, 200.0 * cm, 0.5 * fC.thickness_cm * cm);
        fSlab = new G4LogicalVolume(s, mat, "Slab");
        new G4PVPlacement(nullptr, G4ThreeVector(0, 0, 0.5 * fC.thickness_cm * cm), fSlab, "Slab", world, false,
                          0);
        return pw;
    }
    const G4LogicalVolume* Slab() const { return fSlab; }

private:
    Cfg fC;
    G4LogicalVolume* fSlab = nullptr;
};

class Source : public G4VUserPrimaryGeneratorAction {
public:
    explicit Source(const Cfg& c) : fGun(1) {
        fGun.SetParticleDefinition(G4ParticleTable::GetParticleTable()->FindParticle("mu-"));
        fGun.SetParticleMomentum(c.p_mev * MeV);
        fGun.SetParticlePosition(G4ThreeVector(0, 0, -1.0 * mm));
        fGun.SetParticleMomentumDirection(G4ThreeVector(0, 0, 1));
    }
    void GeneratePrimaries(G4Event* ev) override { fGun.GeneratePrimaryVertex(ev); }

private:
    G4ParticleGun fGun;
};

class KillSecondaries : public G4UserStackingAction {
public:
    G4ClassificationOfNewTrack ClassifyNewTrack(const G4Track* t) override {
        return t->GetParentID() == 0 ? fUrgent : fKill;
    }
};

class Stepping : public G4UserSteppingAction {
public:
    Stepping(const Cfg& c, const Geometry* g, Tally* t) : fC(c), fGeo(g), fT(t) {}
    void UserSteppingAction(const G4Step* step) override {
        auto* track = step->GetTrack();
        if (track->GetParentID() != 0) return;
        const auto* pre = step->GetPreStepPoint();
        const auto* post = step->GetPostStepPoint();
        if (pre->GetTouchableHandle()->GetVolume() == nullptr) return;
        if (pre->GetTouchableHandle()->GetVolume()->GetLogicalVolume() != fGeo->Slab()) return;
        if (post->GetStepStatus() != fGeomBoundary) return;
        const G4ThreeVector pos = post->GetPosition();
        if (pos.z() < fC.thickness_cm * cm - 1e-6 * mm) {
            track->SetTrackStatus(fStopAndKill);  // left through the front or a side face
            return;
        }
        const G4ThreeVector p = post->GetMomentum();
        if (p.z() > 0) {
            fT->angles.push_back(std::atan(p.x() / p.z()));
            fT->angles.push_back(std::atan(p.y() / p.z()));
            fT->transmitted += 1;
            fT->sum_p_exit += p.mag() / MeV;
        }
        track->SetTrackStatus(fStopAndKill);
    }

private:
    Cfg fC;
    const Geometry* fGeo;
    Tally* fT;
};

double rms(const std::vector<double>& v) {
    if (v.empty()) return 0.0;
    double s = 0.0;
    for (double a : v) s += a * a;
    return std::sqrt(s / static_cast<double>(v.size()));
}

}  // namespace

int main(int argc, char** argv) {
    Cfg c;
    for (int i = 1; i < argc; ++i) {
        std::string a = argv[i];
        auto eq = a.find('=');
        if (eq == std::string::npos) continue;
        std::string k = a.substr(0, eq), v = a.substr(eq + 1);
        if (k == "material") c.material = v;
        else if (k == "p_mev") c.p_mev = std::stod(v);
        else if (k == "thickness_cm") c.thickness_cm = std::stod(v);
        else if (k == "events") c.events = std::stol(v);
        else if (k == "seed") c.seed = std::stol(v);
        else if (k == "out") c.out = v;
    }
    try {
        CLHEP::HepRandom::setTheSeed(c.seed);
        Tally tally;
        auto* rm = new G4RunManager();
        auto* geo = new Geometry(c);
        rm->SetUserInitialization(geo);
        rm->SetUserInitialization(new Physics());
        rm->SetUserAction(new Source(c));
        rm->SetUserAction(new KillSecondaries());
        rm->SetUserAction(new Stepping(c, geo, &tally));
        rm->Initialize();
        rm->BeamOn(static_cast<G4int>(c.events));

        const G4Material* mat = G4NistManager::Instance()->FindOrBuildMaterial(c.material);
        const double density = mat->GetDensity() / (g / cm3);
        const double x0_cm = mat->GetRadlen() / cm;

        std::vector<double> sorted = tally.angles;
        std::sort(sorted.begin(), sorted.end());
        const size_t n = sorted.size();
        const size_t cut = static_cast<size_t>(std::floor(0.01 * static_cast<double>(n)));
        std::vector<double> core(sorted.begin() + static_cast<long>(cut),
                                 sorted.end() - static_cast<long>(cut));
        // Statistical error of an RMS ~ rms / sqrt(2 N) (Gaussian core)
        const double t98 = rms(core);
        const double t98_err = core.empty() ? 0.0 : t98 / std::sqrt(2.0 * static_cast<double>(core.size()));

        std::ofstream o(c.out);
        o << std::setprecision(10);
        o << "{\n  \"material\": \"" << c.material << "\",\n  \"p_mev\": " << c.p_mev
          << ",\n  \"thickness_cm\": " << c.thickness_cm << ",\n  \"events\": " << c.events
          << ",\n  \"seed\": " << c.seed << ",\n  \"physics\": \"G4EmStandardPhysics_option4\",\n"
          << "  \"density_g_cm3\": " << density << ",\n  \"x0_cm_g4\": " << x0_cm
          << ",\n  \"x0_g_cm2_g4\": " << x0_cm * density << ",\n  \"transmitted\": " << tally.transmitted
          << ",\n  \"mean_p_exit_mev\": "
          << (tally.transmitted > 0 ? tally.sum_p_exit / static_cast<double>(tally.transmitted) : 0.0)
          << ",\n  \"theta0_rms98_rad\": " << t98 << ",\n  \"theta0_rms98_err_rad\": " << t98_err
          << ",\n  \"theta_rms_all_rad\": " << rms(sorted) << "\n}\n";
        delete rm;
        return 0;
    } catch (const std::exception& e) {
        std::cerr << "df-g4-bench-mcs error: " << e.what() << "\n";
        return 2;
    }
}
