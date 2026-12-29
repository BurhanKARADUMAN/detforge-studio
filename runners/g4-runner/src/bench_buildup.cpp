// df-g4-bench-buildup: standalone Geant4 benchmark for regression (validation/benchmarks/h_shielding_build_up).
//
// Modes (key=value arguments):
//   mode=slab   Pencil beam normally incident on a 2 m x 2 m slab of thickness `thickness_cm`. Counts
//               primaries that cross the back face without any interaction (uncollided; Rayleigh counts as
//               an interaction, matching NIST mu "total with coherent"), and all photons crossing it.
//   mode=sphere Point isotropic source at the centre of a sphere of radius `radius_cm`. Surface-crossing
//               estimator of air-kerma-weighted fluence, sum E * (mu_en/rho)_air(E) / max(|cos|, 0.01), at each
//               radius in `radii_cm`. Build-up B = total / uncollided, same estimator for both.
// Common: material (G4 NIST name), energy_mev, events, seed, out (JSON path), batches (default 20).
// Physics: G4EmStandardPhysics_option4, fluorescence on, default production cuts; electrons are transported.

#include "G4Box.hh"
#include "G4EmCalculator.hh"
#include "G4EmParameters.hh"
#include "G4EmLivermorePhysics.hh"
#include "G4EmStandardPhysics_option3.hh"
#include "G4EmStandardPhysics_option4.hh"
#include "G4Event.hh"
#include "G4Gamma.hh"
#include "G4LogicalVolume.hh"
#include "G4LossTableManager.hh"
#include "G4NistManager.hh"
#include "G4Orb.hh"
#include "G4PVPlacement.hh"
#include "G4ParticleGun.hh"
#include "G4ParticleTable.hh"
#include "G4ProcessManager.hh"
#include "G4RunManager.hh"
#include "G4VAtomDeexcitation.hh"
#include "G4Step.hh"
#include "G4SystemOfUnits.hh"
#include "G4UserEventAction.hh"
#include "G4UserSteppingAction.hh"
#include "G4VModularPhysicsList.hh"
#include "G4VProcess.hh"
#include "G4VUserDetectorConstruction.hh"
#include "G4VUserPrimaryGeneratorAction.hh"
#include "Randomize.hh"

#include <algorithm>
#include <cmath>
#include <fstream>
#include <iomanip>
#include <iostream>
#include <map>
#include <sstream>
#include <string>
#include <vector>

namespace {

struct Cfg {
    std::string mode = "slab";
    std::string material = "G4_Pb";
    double energy_mev = 1.0;
    double thickness_cm = 1.0;
    double radius_cm = 10.0;
    std::vector<double> radii_cm;
    long events = 100000;
    long seed = 12345;
    int batches = 20;
    std::string out = "bench_buildup.json";
    std::string physics = "option4";  // option4 | option3 | livermore
    bool rayleigh = true;
    bool fluo = true;
};

std::vector<double> parse_list(const std::string& s) {
    std::vector<double> v;
    std::stringstream ss(s);
    std::string tok;
    while (std::getline(ss, tok, ',')) {
        if (!tok.empty()) v.push_back(std::stod(tok));
    }
    return v;
}

// NIST SRD 126, dry air (near sea level), mu_en/rho [cm2/g], 10 keV - 20 MeV.
// https://physics.nist.gov/PhysRefData/XrayMassCoef/ComTab/air.html
// sha256 of the page used: 5172c50ccc52dc4d66372c3c53602e22a73390b9f41c329739e5123949630f21
const double kAirE[] = {0.010, 0.015, 0.020, 0.030, 0.040, 0.050, 0.060, 0.080, 0.100, 0.150, 0.200,
                        0.300, 0.400, 0.500, 0.600, 0.800, 1.000, 1.250, 1.500, 2.000, 3.000, 4.000,
                        5.000, 6.000, 8.000, 10.00, 15.00, 20.00};
const double kAirMuen[] = {4.742,     1.334,     5.389e-1,  1.537e-1,  6.833e-2,  4.098e-2, 3.041e-2,
                           2.407e-2,  2.325e-2,  2.496e-2,  2.672e-2,  2.872e-2,  2.949e-2, 2.966e-2,
                           2.953e-2,  2.882e-2,  2.789e-2,  2.666e-2,  2.547e-2,  2.345e-2, 2.057e-2,
                           1.870e-2,  1.740e-2,  1.647e-2,  1.525e-2,  1.450e-2,  1.353e-2, 1.311e-2};
constexpr int kAirN = sizeof(kAirE) / sizeof(kAirE[0]);

// Log-log interpolation; zero below 10 keV (documented cut-off of the tally).
double air_muen(double e_mev) {
    if (e_mev < kAirE[0]) return 0.0;
    if (e_mev >= kAirE[kAirN - 1]) return kAirMuen[kAirN - 1];
    int i = 0;
    while (i + 1 < kAirN && kAirE[i + 1] < e_mev) ++i;
    double t = std::log(e_mev / kAirE[i]) / std::log(kAirE[i + 1] / kAirE[i]);
    return std::exp(std::log(kAirMuen[i]) + t * std::log(kAirMuen[i + 1] / kAirMuen[i]));
}

class Physics : public G4VModularPhysicsList {
public:
    Physics(const std::string& which, bool enableRayleigh, bool enableFluo)
        : fEnableRayleigh(enableRayleigh), fEnableFluo(enableFluo) {
        SetVerboseLevel(0);
        if (which == "option3") RegisterPhysics(new G4EmStandardPhysics_option3(0));
        else if (which == "livermore") RegisterPhysics(new G4EmLivermorePhysics(0));
        else RegisterPhysics(new G4EmStandardPhysics_option4(0));
        G4EmParameters::Instance()->SetFluo(fEnableFluo);
    }
    void ConstructProcess() override {
        G4VModularPhysicsList::ConstructProcess();
        G4EmParameters::Instance()->SetFluo(fEnableFluo);
        G4EmParameters::Instance()->SetDeexcitationIgnoreCut(fEnableFluo);
        if (auto* de = G4LossTableManager::Instance()->AtomDeexcitation()) {
            de->SetFluo(fEnableFluo);
            de->SetAuger(false);
            de->SetPIXE(false);
        }
        if (!fEnableRayleigh) {
            auto* pman = G4Gamma::Gamma()->GetProcessManager();
            if (pman) {
                auto* plist = pman->GetProcessList();
                for (G4int i = static_cast<G4int>(plist->size()) - 1; i >= 0; --i) {
                    auto* proc = (*plist)[i];
                    if (proc && proc->GetProcessName() == "Rayl") {
                        pman->RemoveProcess(proc);
                    }
                }
            }
        }
    }

private:
    bool fEnableRayleigh = true;
    bool fEnableFluo = true;
};

class Geometry : public G4VUserDetectorConstruction {
public:
    explicit Geometry(const Cfg& c) : fC(c) {}
    G4VPhysicalVolume* Construct() override {
        auto* nist = G4NistManager::Instance();
        auto* vac = nist->FindOrBuildMaterial("G4_Galactic");
        auto* mat = nist->FindOrBuildMaterial(fC.material);
        if (!mat) throw std::runtime_error("unknown material " + fC.material);
        double half = (fC.mode == "slab") ? std::max(150.0, fC.thickness_cm + 10.0) : fC.radius_cm + 10.0;
        auto* world = new G4LogicalVolume(new G4Box("W", half * cm, half * cm, half * cm), vac, "W");
        auto* pw = new G4PVPlacement(nullptr, {}, world, "W", nullptr, false, 0);
        if (fC.mode == "slab") {
            auto* s = new G4Box("Slab", 100.0 * cm, 100.0 * cm, 0.5 * fC.thickness_cm * cm);
            fMediumLV = new G4LogicalVolume(s, mat, "Medium");
            new G4PVPlacement(nullptr, G4ThreeVector(0, 0, 0.5 * fC.thickness_cm * cm), fMediumLV, "Medium",
                              world, false, 0);
        } else {
            fMediumLV = new G4LogicalVolume(new G4Orb("Sphere", fC.radius_cm * cm), mat, "Medium");
            new G4PVPlacement(nullptr, {}, fMediumLV, "Medium", world, false, 0);
        }
        return pw;
    }
    const G4LogicalVolume* Medium() const { return fMediumLV; }

private:
    Cfg fC;
    G4LogicalVolume* fMediumLV = nullptr;
};

class Source : public G4VUserPrimaryGeneratorAction {
public:
    explicit Source(const Cfg& c) : fC(c), fGun(1) {
        fGun.SetParticleDefinition(G4ParticleTable::GetParticleTable()->FindParticle("gamma"));
        fGun.SetParticleEnergy(c.energy_mev * MeV);
    }
    void GeneratePrimaries(G4Event* ev) override {
        if (fC.mode == "slab") {
            fGun.SetParticlePosition(G4ThreeVector(0, 0, -1.0 * mm));
            fGun.SetParticleMomentumDirection(G4ThreeVector(0, 0, 1));
        } else {
            double ct = 2.0 * G4UniformRand() - 1.0;
            double st = std::sqrt(std::max(0.0, 1.0 - ct * ct));
            double ph = CLHEP::twopi * G4UniformRand();
            fGun.SetParticlePosition(G4ThreeVector(0, 0, 0));
            fGun.SetParticleMomentumDirection(G4ThreeVector(st * std::cos(ph), st * std::sin(ph), ct));
        }
        fGun.GeneratePrimaryVertex(ev);
    }

private:
    Cfg fC;
    G4ParticleGun fGun;
};

// Per-batch accumulators: index [batch][radius or 0 for slab].
struct Tally {
    int nb = 20;
    std::vector<std::vector<double>> tot, unc;
    std::vector<long> events;
    long fluo_gammas = 0;
    long rayl_steps = 0;
    void init(int batches, int nr) {
        nb = batches;
        tot.assign(nb, std::vector<double>(nr, 0.0));
        unc.assign(nb, std::vector<double>(nr, 0.0));
        events.assign(nb, 0);
        fluo_gammas = 0;
        rayl_steps = 0;
    }
};

class Stepping : public G4UserSteppingAction {
public:
    Stepping(const Cfg& c, const Geometry* g, Tally* t) : fC(c), fG(g), fT(t) {}
    void SetBatch(int b) { fBatch = b; }
    void ResetEvent() { fPrimaryClean = true; }
    void UserSteppingAction(const G4Step* step) override {
        auto* trk = step->GetTrack();
        if (trk->GetDefinition()->GetParticleName() != "gamma") return;
        auto* pre = step->GetPreStepPoint();
        auto* post = step->GetPostStepPoint();
        const bool primary = trk->GetTrackID() == 1;
        if (!primary && trk->GetCurrentStepNumber() == 1) {
            const auto* cr = trk->GetCreatorProcess();
            if (cr && cr->GetProcessName() == "phot") fT->fluo_gammas += 1;
        }
        const bool uncollided = primary && fPrimaryClean;
        const auto* proc = post->GetProcessDefinedStep();
        const std::string procName = proc ? proc->GetProcessName() : "";
        if (procName == "Rayl") fT->rayl_steps += 1;
        const bool isTransport = procName.empty() || procName == "Transportation" ||
                                 procName == "CoupledTransportation";
        // For broad-beam exposure buildup B_r (Goldstein & Wilkins NYO-3075 / ANSI-ANS-6.4.3),
        // elastic coherent (Rayleigh) scattering transfers zero energy and stays in the uncollided
        // fluence definition in sphere mode; narrow-beam slab transmission keeps total interaction.
        const bool interacted =
            !isTransport && !(fC.mode == "sphere" && procName == "Rayl");
        if (fC.mode == "slab") {
            const double zBack = fC.thickness_cm * cm;
            if (pre->GetPhysicalVolume() && pre->GetPhysicalVolume()->GetLogicalVolume() == fG->Medium() &&
                post->GetStepStatus() == fGeomBoundary && post->GetPosition().z() >= zBack - 1e-6 * mm) {
                fT->tot[fBatch][0] += 1.0;
                if (uncollided && !interacted) fT->unc[fBatch][0] += 1.0;
            }
        } else {
            const double e = pre->GetKineticEnergy() / MeV;
            const double w0 = e * air_muen(e);
            if (w0 > 0.0) {
                const G4ThreeVector p = pre->GetPosition() / cm;
                const G4ThreeVector d = pre->GetMomentumDirection();
                const double len = step->GetStepLength() / cm;
                const double pd = p.dot(d);
                const double pp = p.mag2();
                for (size_t i = 0; i < fC.radii_cm.size(); ++i) {
                    const double r = fC.radii_cm[i];
                    const double disc = pd * pd - (pp - r * r);
                    if (disc <= 0.0) continue;
                    const double sq = std::sqrt(disc);
                    for (double t : {-pd - sq, -pd + sq}) {
                        if (t <= 0.0 || t > len) continue;
                        const G4ThreeVector x = p + t * d;
                        const double cosv = std::abs(d.dot(x.unit()));
                        const double w = w0 / std::max(cosv, 0.01);
                        fT->tot[fBatch][i] += w;
                        if (uncollided) fT->unc[fBatch][i] += w;
                    }
                }
            }
        }
        if (primary && interacted) fPrimaryClean = false;
    }

private:
    Cfg fC;
    const Geometry* fG;
    Tally* fT;
    int fBatch = 0;
    bool fPrimaryClean = true;
};

class Events : public G4UserEventAction {
public:
    Events(Stepping* s, Tally* t, int nb) : fS(s), fT(t), fNb(nb) {}
    void BeginOfEventAction(const G4Event* ev) override {
        int b = ev->GetEventID() % fNb;
        fS->SetBatch(b);
        fS->ResetEvent();
        fT->events[b] += 1;
    }

private:
    Stepping* fS;
    Tally* fT;
    int fNb;
};

void mean_sem(const std::vector<double>& v, double& m, double& s) {
    m = 0.0;
    for (double x : v) m += x;
    m /= v.size();
    double var = 0.0;
    for (double x : v) var += (x - m) * (x - m);
    var /= (v.size() - 1);
    s = std::sqrt(var / v.size());
}

}  // namespace

int main(int argc, char** argv) {
    Cfg c;
    for (int i = 1; i < argc; ++i) {
        std::string a = argv[i];
        auto pos = a.find('=');
        if (pos == std::string::npos) {
            std::cerr << "bad argument (expected key=value): " << a << "\n";
            return 1;
        }
        std::string k = a.substr(0, pos), v = a.substr(pos + 1);
        if (k == "mode") c.mode = v;
        else if (k == "material") c.material = v;
        else if (k == "energy_mev") c.energy_mev = std::stod(v);
        else if (k == "thickness_cm") c.thickness_cm = std::stod(v);
        else if (k == "radius_cm") c.radius_cm = std::stod(v);
        else if (k == "radii_cm") c.radii_cm = parse_list(v);
        else if (k == "events") c.events = std::stol(v);
        else if (k == "seed") c.seed = std::stol(v);
        else if (k == "batches") c.batches = std::stoi(v);
        else if (k == "out") c.out = v;
        else if (k == "physics") c.physics = v;
        else if (k == "rayleigh") c.rayleigh = (v != "0" && v != "false" && v != "off");
        else if (k == "fluo") c.fluo = (v != "0" && v != "false" && v != "off");
        else {
            std::cerr << "unknown key: " << k << "\n";
            return 1;
        }
    }
    if (c.mode != "slab" && c.mode != "sphere") {
        std::cerr << "mode must be slab or sphere\n";
        return 1;
    }
    if (c.mode == "sphere" && c.radii_cm.empty()) {
        std::cerr << "sphere mode needs radii_cm\n";
        return 1;
    }
    if (c.physics != "option4" && c.physics != "option3" && c.physics != "livermore") {
        std::cerr << "physics must be option4, option3 or livermore\n";
        return 1;
    }
    if (c.batches < 2) c.batches = 2;
    try {
        CLHEP::HepRandom::setTheSeed(c.seed);
        Tally tally;
        tally.init(c.batches, c.mode == "slab" ? 1 : static_cast<int>(c.radii_cm.size()));
        auto* rm = new G4RunManager();
        auto* geo = new Geometry(c);
        rm->SetUserInitialization(geo);
        rm->SetUserInitialization(new Physics(c.physics, c.rayleigh, c.fluo));
        auto* step = new Stepping(c, geo, &tally);
        rm->SetUserAction(new Source(c));
        rm->SetUserAction(step);
        rm->SetUserAction(new Events(step, &tally, c.batches));
        rm->Initialize();
        rm->BeamOn(static_cast<G4int>(c.events));

        // Geant4's own total attenuation at the source energy (matches active rayleigh setting).
        // The calculator must be destroyed before the run manager (it reads the EM tables on destruction).
        const G4Material* medMat = G4NistManager::Instance()->FindOrBuildMaterial(c.material);
        double mu_g4 = 0.0;
        {
            G4EmCalculator calc;
            const auto* gammaDef = G4ParticleTable::GetParticleTable()->FindParticle("gamma");
            const std::vector<const char*> procs =
                c.rayleigh ? std::vector<const char*>{"phot", "compt", "conv", "Rayl"}
                           : std::vector<const char*>{"phot", "compt", "conv"};
            for (const char* proc : procs) {
                mu_g4 += calc.ComputeCrossSectionPerVolume(c.energy_mev * MeV, gammaDef, proc, medMat) * cm;
            }
        }
        const double density = medMat->GetDensity() / (g / cm3);

        std::ofstream o(c.out);
        o << std::setprecision(10);
        o << "{\n  \"mode\": \"" << c.mode << "\",\n  \"material\": \"" << c.material
          << "\",\n  \"energy_mev\": " << c.energy_mev << ",\n  \"events\": " << c.events
          << ",\n  \"seed\": " << c.seed << ",\n  \"batches\": " << c.batches
          << ",\n  \"physics\": \"" << c.physics << ", fluo " << (c.fluo ? "on" : "off")
          << ", rayleigh " << (c.rayleigh ? "on" : "off") << "\",\n"
          << "  \"rayleigh\": " << (c.rayleigh ? "true" : "false") << ",\n"
          << "  \"fluo\": " << (c.fluo ? "true" : "false") << ",\n"
          << "  \"rayl_steps\": " << tally.rayl_steps << ",\n"
          << "  \"fluo_gammas\": " << tally.fluo_gammas << ",\n"
          << "  \"mu_g4_per_cm\": " << mu_g4 << ",\n"
          << "  \"density_g_cm3\": " << density << ",\n";
        const int nr = static_cast<int>(tally.tot[0].size());
        if (c.mode == "slab") o << "  \"thickness_cm\": " << c.thickness_cm << ",\n";
        else o << "  \"radius_cm\": " << c.radius_cm << ",\n";
        o << "  \"points\": [\n";
        for (int i = 0; i < nr; ++i) {
            std::vector<double> tf, uf, bf;
            for (int b = 0; b < c.batches; ++b) {
                double n = static_cast<double>(tally.events[b]);
                tf.push_back(tally.tot[b][i] / n);
                uf.push_back(tally.unc[b][i] / n);
                bf.push_back(tally.unc[b][i] > 0 ? tally.tot[b][i] / tally.unc[b][i] : 0.0);
            }
            double tm, ts, um, us, bm, bs;
            mean_sem(tf, tm, ts);
            mean_sem(uf, um, us);
            mean_sem(bf, bm, bs);
            double r = (c.mode == "slab") ? c.thickness_cm : c.radii_cm[i];
            // Analytic uncollided term with Geant4's own mu: slab -> exp(-mu x); sphere -> E mu_en exp(-mu r).
            double ua = std::exp(-mu_g4 * r);
            if (c.mode == "sphere") ua *= c.energy_mev * air_muen(c.energy_mev);
            o << "    {\"depth_cm\": " << r << ", \"mfp_g4\": " << mu_g4 * r << ", \"total\": " << tm
              << ", \"total_sem\": " << ts << ", \"uncollided\": " << um << ", \"uncollided_sem\": " << us
              << ", \"uncollided_analytic\": " << ua << ", \"build_up\": " << bm << ", \"build_up_sem\": " << bs
              << ", \"build_up_analytic\": " << tm / ua << ", \"build_up_analytic_sem\": " << ts / ua << "}"
              << (i + 1 < nr ? "," : "") << "\n";
        }
        o << "  ]\n}\n";
        delete rm;
        return 0;
    } catch (const std::exception& e) {
        std::cerr << "df-g4-bench-buildup error: " << e.what() << "\n";
        return 2;
    }
}
