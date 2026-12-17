#include "G4AnalysisManager.hh"
#include "G4Box.hh"
#include "G4DecayPhysics.hh"
#include "G4EmParameters.hh"
#include "G4EmStandardPhysics_option4.hh"
#include "G4Event.hh"
#include "G4LogicalVolume.hh"
#include "G4Material.hh"
#include "G4NistManager.hh"
#include "G4PVPlacement.hh"
#include "G4ParticleGun.hh"
#include "G4ParticleTable.hh"
#include "G4RunManager.hh"
#include "G4Step.hh"
#include "G4SubtractionSolid.hh"
#include "G4SystemOfUnits.hh"
#include "G4Tubs.hh"
#include "stl_solid.hh"
#include "optical_setup.hh"
#include "G4OpticalPhoton.hh"
#include "G4OpticalPhysics.hh"
#include "G4UserEventAction.hh"
#include "G4UserRunAction.hh"
#include "G4UserSteppingAction.hh"
#include "G4VModularPhysicsList.hh"
#include "G4VProcess.hh"
#include "G4VUserActionInitialization.hh"
#include "G4VUserDetectorConstruction.hh"
#include "G4VUserPrimaryGeneratorAction.hh"
#include "Randomize.hh"

#include <algorithm>
#include <cmath>
#include <cstdio>
#include <fstream>
#include <iomanip>
#include <iostream>
#include <map>
#include <sstream>
#include <string>
#include <vector>

struct ShieldLayerCfg {
    std::string material = "G4_Pb";
    double thickness_mm = 0.0;
    double aperture_mm = 0.0;
};

struct RunConfig {
    std::string particle = "gamma";
    double energy_kev = 511.0;
    int events = 5000;
    long seed = 2026;
    std::string material = "LYSO";
    std::string shape = "box";
    double x_mm = 3.0;
    double y_mm = 3.0;
    double z_mm = 20.0;
    double r_mm = 10.0;
    int optical_mode = 0;
    double optical_yield_scale = 0.02;
    int physical_shielding = 0;
    std::vector<ShieldLayerCfg> shielding_layers;
    std::string out_dir = ".";
    // primary source: pencil | point | disk | beam, relative to the entrance face z = -z_mm/2
    std::string source_kind = "pencil";
    double source_radius_mm = 0.0;
    double source_distance_mm = 10.0;
    double source_cos_max = 1.0;
    std::vector<std::pair<double, double>> source_lines;  // (keV, emission probability)
};

static std::vector<std::pair<double, double>> parse_lines(const std::string& v) {
    std::vector<std::pair<double, double>> out;
    std::stringstream ss(v);
    std::string item;
    while (std::getline(ss, item, ';')) {
        auto c = item.find(':');
        if (c == std::string::npos) continue;
        out.emplace_back(std::stod(item.substr(0, c)), std::stod(item.substr(c + 1)));
    }
    return out;
}

static std::string trim_str(const std::string& s) {
    size_t b = s.find_first_not_of(" \t\r\n");
    if (b == std::string::npos) return "";
    size_t e = s.find_last_not_of(" \t\r\n");
    return s.substr(b, e - b + 1);
}

static std::string normalize_shield_material(const std::string& raw) {
    std::string m = trim_str(raw);
    if (m == "Pb" || m == "G4_Pb") return "G4_Pb";
    if (m == "W" || m == "G4_W") return "G4_W";
    if (m == "Cu" || m == "G4_Cu") return "G4_Cu";
    if (m == "Al" || m == "G4_Al") return "G4_Al";
    if (m == "Fe" || m == "G4_Fe") return "G4_Fe";
    if (m == "HDPE" || m == "G4_POLYETHYLENE") return "G4_POLYETHYLENE";
    if (m == "Water" || m == "G4_WATER") return "G4_WATER";
    if (m == "Concrete" || m == "G4_CONCRETE") return "G4_CONCRETE";
    return m;
}

static ShieldLayerCfg parse_shield_layer_spec(const std::string& raw) {
    std::string s = trim_str(raw);
    char delim = (s.find(':') != std::string::npos) ? ':' : ',';
    std::vector<std::string> parts;
    std::stringstream ss(s);
    std::string tok;
    while (std::getline(ss, tok, delim)) {
        parts.push_back(trim_str(tok));
    }
    if (parts.size() < 2) {
        throw std::runtime_error("Invalid shield layer spec (expected MAT:THICK_MM[:APERTURE_MM]): " + raw);
    }
    ShieldLayerCfg cfg;
    cfg.material = normalize_shield_material(parts[0]);
    cfg.thickness_mm = std::stod(parts[1]);
    cfg.aperture_mm = (parts.size() >= 3 && !parts[2].empty() && parts[2] != "none")
        ? std::stod(parts[2])
        : 0.0;
    return cfg;
}

static void parse_shielding_layers_list(const std::string& val, std::vector<ShieldLayerCfg>& out) {
    std::stringstream ss(val);
    std::string item;
    while (std::getline(ss, item, ';')) {
        std::string t = trim_str(item);
        if (!t.empty()) {
            out.push_back(parse_shield_layer_spec(t));
        }
    }
}

static double total_shield_span_mm(const RunConfig& cfg) {
    if (cfg.physical_shielding == 0 || cfg.shielding_layers.empty()) return 0.0;
    double span = 0.0;
    bool any = false;
    for (const auto& l : cfg.shielding_layers) {
        if (l.thickness_mm > 0.0) {
            span += l.thickness_mm + 0.5;
            any = true;
        }
    }
    return any ? (span + 2.0) : 0.0;
}

static RunConfig load_config(const std::string& path) {
    RunConfig cfg;
    std::ifstream in(path);
    if (!in) {
        throw std::runtime_error("Cannot open run_config.txt: " + path);
    }
    std::string line;
    while (std::getline(in, line)) {
        if (line.empty() || line[0] == '#') continue;
        auto pos = line.find('=');
        if (pos == std::string::npos) continue;
        std::string k = trim_str(line.substr(0, pos));
        std::string v = trim_str(line.substr(pos + 1));
        if (k == "particle") cfg.particle = v;
        else if (k == "energy_kev") cfg.energy_kev = std::stod(v);
        else if (k == "events") cfg.events = std::stoi(v);
        else if (k == "seed") cfg.seed = std::stol(v);
        else if (k == "material") cfg.material = v;
        else if (k == "shape") cfg.shape = v;
        else if (k == "x_mm") cfg.x_mm = std::stod(v);
        else if (k == "y_mm") cfg.y_mm = std::stod(v);
        else if (k == "z_mm") cfg.z_mm = std::stod(v);
        else if (k == "r_mm") cfg.r_mm = std::stod(v);
        else if (k == "optical_mode") cfg.optical_mode = std::stoi(v);
        else if (k == "optical_yield_scale") cfg.optical_yield_scale = std::stod(v);
        else if (k == "out_dir") cfg.out_dir = v;
        else if (k == "source_kind") cfg.source_kind = v;
        else if (k == "source_radius_mm") cfg.source_radius_mm = std::stod(v);
        else if (k == "source_distance_mm") cfg.source_distance_mm = std::stod(v);
        else if (k == "source_cos_max") cfg.source_cos_max = std::stod(v);
        else if (k == "source_lines") cfg.source_lines = parse_lines(v);
        else if (k == "physical_shielding") cfg.physical_shielding = std::stoi(v);
        else if (k == "shielding_layers") {
            parse_shielding_layers_list(v, cfg.shielding_layers);
            if (!cfg.shielding_layers.empty()) cfg.physical_shielding = 1;
        } else if (k == "shield_layer") {
            if (!v.empty()) {
                cfg.shielding_layers.push_back(parse_shield_layer_spec(v));
                cfg.physical_shielding = 1;
            }
        }
    }
    return cfg;
}

class DfPhysicsList : public G4VModularPhysicsList {
public:
    explicit DfPhysicsList(bool enable_optical = false) {
        SetVerboseLevel(0);
        RegisterPhysics(new G4EmStandardPhysics_option4(0));
        RegisterPhysics(new G4DecayPhysics(0));
        if (enable_optical) {
            RegisterPhysics(new G4OpticalPhysics(0));
        }
        auto* emParams = G4EmParameters::Instance();
        emParams->SetFluo(true);
        emParams->SetAuger(true);
        emParams->SetPixe(true);
    }
};

class DfDetectorConstruction : public G4VUserDetectorConstruction {
public:
    explicit DfDetectorConstruction(const RunConfig& cfg) : fCfg(cfg) {}

    G4VPhysicalVolume* Construct() override {
        fShieldLVs.clear();
        auto* nist = G4NistManager::Instance();
        auto* air = nist->FindOrBuildMaterial("G4_AIR");

        G4Material* scintMat = nullptr;
        if (fCfg.material == "LYSO" || fCfg.material == "scint.lyso_ce") {
            auto* Lu = nist->FindOrBuildElement("Lu");
            auto* Y  = nist->FindOrBuildElement("Y");
            auto* Si = nist->FindOrBuildElement("Si");
            auto* O  = nist->FindOrBuildElement("O");
            scintMat = new G4Material("DF_LYSO", 7.1 * g / cm3, 4);
            scintMat->AddElement(Lu, 71.45 * perCent);
            scintMat->AddElement(Y,   4.03 * perCent);
            scintMat->AddElement(Si,  6.37 * perCent);
            scintMat->AddElement(O,  18.15 * perCent);
        } else if (fCfg.material == "EJ200" || fCfg.material == "scint.ej200") {
            scintMat = nist->FindOrBuildMaterial("G4_PLASTIC_SC_VINYLTOLUENE");
        } else {
            scintMat = nist->FindOrBuildMaterial(fCfg.material);
            if (!scintMat) scintMat = nist->FindOrBuildMaterial("G4_SODIUM_IODIDE");
        }

        double shieldSpanMm = total_shield_span_mm(fCfg);
        double maxAperMm = 0.0;
        for (const auto& l : fCfg.shielding_layers) {
            maxAperMm = std::max(maxAperMm, l.aperture_mm);
        }
        double detSpanMm = (fCfg.shape == "cylinder")
            ? (2.0 * fCfg.r_mm)
            : std::max(fCfg.x_mm, fCfg.y_mm);
        double slabSpanMm = std::max({detSpanMm * 4.0, 40.0, maxAperMm * 2.5});
        double gunZMm = -(0.5 * fCfg.z_mm + shieldSpanMm + 10.0);

        double baseWorldHalf = std::max({fCfg.x_mm, fCfg.y_mm, fCfg.z_mm, 2.0 * fCfg.r_mm}) * 3.0 + 40.0;
        double worldHalf = std::max({baseWorldHalf, std::abs(gunZMm) + 25.0, slabSpanMm + 25.0});
        auto* solidWorld = new G4Box("World", worldHalf * mm, worldHalf * mm, worldHalf * mm);
        auto* logicWorld = new G4LogicalVolume(solidWorld, air, "World");
        auto* physWorld = new G4PVPlacement(nullptr, G4ThreeVector(), logicWorld, "World", nullptr, false, 0);

        G4VSolid* solidScint = nullptr;
        if (fCfg.shape == "cylinder") {
            solidScint = new G4Tubs("Scintillator", 0.0, fCfg.r_mm * mm, 0.5 * fCfg.z_mm * mm, 0.0, 360.0 * deg);
        } else if (fCfg.shape.rfind("stl:", 0) == 0) {
            auto stlRes = load_stl_tessellated_solid("Scintillator", fCfg.shape.substr(4));
            solidScint = stlRes.solid;
        } else {
            solidScint = new G4Box("Scintillator", 0.5 * fCfg.x_mm * mm, 0.5 * fCfg.y_mm * mm, 0.5 * fCfg.z_mm * mm);
        }

        fScintLV = new G4LogicalVolume(solidScint, scintMat, "ScintillatorLV");
        auto* physScint = new G4PVPlacement(nullptr, G4ThreeVector(0, 0, 0), fScintLV, "Scintillator", logicWorld, false, 0);

        if (fCfg.physical_shielding != 0 && !fCfg.shielding_layers.empty()) {
            double zCursorMm = -0.5 * fCfg.z_mm - 2.0;
            for (int idx = static_cast<int>(fCfg.shielding_layers.size()) - 1; idx >= 0; --idx) {
                const auto& lay = fCfg.shielding_layers[idx];
                if (lay.thickness_mm <= 0.0) continue;
                std::string matName = normalize_shield_material(lay.material);
                G4Material* shMat = nist->FindOrBuildMaterial(matName);
                if (!shMat) {
                    throw std::runtime_error("Unknown Geant4 NIST shielding material: " + lay.material);
                }
                std::string tag = std::to_string(idx);
                auto* boxSolid = new G4Box(
                    "ShieldSlab_" + tag,
                    0.5 * slabSpanMm * mm,
                    0.5 * slabSpanMm * mm,
                    0.5 * lay.thickness_mm * mm
                );
                G4VSolid* shieldSolid = boxSolid;
                if (lay.aperture_mm > 0.0) {
                    auto* boreSolid = new G4Tubs(
                        "ShieldBore_" + tag,
                        0.0,
                        0.5 * lay.aperture_mm * mm,
                        (0.5 * lay.thickness_mm + 0.05) * mm,
                        0.0,
                        360.0 * deg
                    );
                    shieldSolid = new G4SubtractionSolid(
                        "ShieldCollimator_" + tag,
                        boxSolid,
                        boreSolid
                    );
                }
                auto* shieldLV = new G4LogicalVolume(shieldSolid, shMat, "ShieldLV_" + tag);
                double zCenterMm = zCursorMm - 0.5 * lay.thickness_mm;
                new G4PVPlacement(
                    nullptr,
                    G4ThreeVector(0.0, 0.0, zCenterMm * mm),
                    shieldLV,
                    "ShieldPV_" + tag,
                    logicWorld,
                    false,
                    idx
                );
                fShieldLVs.push_back(shieldLV);
                zCursorMm -= lay.thickness_mm + 0.5;
            }
        }

        if (fCfg.optical_mode != 0) {
            auto optRes = attach_optical_properties_and_sensor(
                air, scintMat, logicWorld, physWorld, physScint,
                fCfg.material, fCfg.x_mm, fCfg.y_mm, fCfg.z_mm, fCfg.r_mm,
                fCfg.shape, fCfg.optical_yield_scale
            );
            fSensorLV = optRes.sensor_lv;
        }
        return physWorld;
    }

    G4LogicalVolume* ScintLV() const { return fScintLV; }
    G4LogicalVolume* SensorLV() const { return fSensorLV; }
    bool IsShieldLV(const G4LogicalVolume* lv) const {
        return std::find(fShieldLVs.begin(), fShieldLVs.end(), lv) != fShieldLVs.end();
    }

private:
    RunConfig fCfg;
    G4LogicalVolume* fScintLV = nullptr;
    G4LogicalVolume* fSensorLV = nullptr;
    std::vector<G4LogicalVolume*> fShieldLVs;
};

class DfPrimaryGenerator : public G4VUserPrimaryGeneratorAction {
public:
    explicit DfPrimaryGenerator(const RunConfig& cfg) : fCfg(cfg) {
        fGun = new G4ParticleGun(1);
        auto* particle = G4ParticleTable::GetParticleTable()->FindParticle(cfg.particle);
        if (!particle) particle = G4ParticleTable::GetParticleTable()->FindParticle("gamma");
        fGun->SetParticleDefinition(particle);
        fGun->SetParticleEnergy(cfg.energy_kev * keV);
        fGun->SetParticleMomentumDirection(G4ThreeVector(0., 0., 1.));
        fGunZMm = -(0.5 * cfg.z_mm + total_shield_span_mm(cfg) + 10.0);
        fUseShieldBeam = (cfg.physical_shielding != 0 && !cfg.shielding_layers.empty());
        fGun->SetParticlePosition(G4ThreeVector(0., 0., fGunZMm * mm));
    }
    ~DfPrimaryGenerator() override { delete fGun; }

    void GeneratePrimaries(G4Event* ev) override {
        const auto& c = fCfg;
        if (c.source_kind != "pencil" || c.source_lines.size() > 1) {
            if (!c.source_lines.empty()) {
                double total = 0.0;
                for (auto& l : c.source_lines) total += l.second;
                double u = G4UniformRand() * total;
                double e = c.source_lines.back().first;
                for (auto& l : c.source_lines) {
                    if (u < l.second) { e = l.first; break; }
                    u -= l.second;
                }
                fGun->SetParticleEnergy(e * keV);
            }
            const double zFace = -0.5 * c.z_mm;
            auto diskPoint = [](double r, double& x, double& y) {
                double rho = r * std::sqrt(G4UniformRand());
                double phi = CLHEP::twopi * G4UniformRand();
                x = rho * std::cos(phi);
                y = rho * std::sin(phi);
            };
            auto coneDir = [&](double cosMax) {
                double ct = 1.0 - G4UniformRand() * (1.0 - cosMax);
                double st = std::sqrt(std::max(0.0, 1.0 - ct * ct));
                double phi = CLHEP::twopi * G4UniformRand();
                return G4ThreeVector(st * std::cos(phi), st * std::sin(phi), ct);
            };
            double x = 0.0, y = 0.0;
            if (c.source_kind == "point") {
                fGun->SetParticlePosition(G4ThreeVector(0, 0, (zFace - c.source_distance_mm) * mm));
                fGun->SetParticleMomentumDirection(coneDir(c.source_cos_max));
            } else if (c.source_kind == "disk") {
                diskPoint(c.source_radius_mm, x, y);
                fGun->SetParticlePosition(G4ThreeVector(x * mm, y * mm, (zFace - c.source_distance_mm) * mm));
                fGun->SetParticleMomentumDirection(coneDir(c.source_cos_max));
            } else if (c.source_kind == "beam") {
                diskPoint(c.source_radius_mm, x, y);
                fGun->SetParticlePosition(G4ThreeVector(x * mm, y * mm, (zFace - 10.0) * mm));
            }
        } else if (fUseShieldBeam) {
            double x0 = 0.0;
            double y0 = 0.0;
            if (fCfg.shape == "cylinder") {
                double r = 0.9999 * std::max(0.1, fCfg.r_mm) * std::sqrt(G4UniformRand());
                double phi = 2.0 * CLHEP::pi * G4UniformRand();
                x0 = r * std::cos(phi);
                y0 = r * std::sin(phi);
            } else {
                x0 = (G4UniformRand() - 0.5) * 0.9999 * std::max(0.1, fCfg.x_mm);
                y0 = (G4UniformRand() - 0.5) * 0.9999 * std::max(0.1, fCfg.y_mm);
            }
            fGun->SetParticlePosition(G4ThreeVector(x0 * mm, y0 * mm, fGunZMm * mm));
        }
        fGun->GeneratePrimaryVertex(ev);
    }

private:
    RunConfig fCfg;
    G4ParticleGun* fGun = nullptr;
    double fGunZMm = -20.0;
    bool fUseShieldBeam = false;
};

struct TrackPoint {
    double x_mm, y_mm, z_mm;
    int pdg;
};

class DfEventAction;

class DfRunAction : public G4UserRunAction {
public:
    explicit DfRunAction(const RunConfig& cfg) : fCfg(cfg) {}

    void BeginOfRunAction(const G4Run*) override {
        auto* man = G4AnalysisManager::Instance();
        man->SetVerboseLevel(0);
        man->SetDefaultFileType("root");
        man->OpenFile(fCfg.out_dir + "/step2_hits.root");
        man->CreateNtuple("Events", "DetForge Geant4 Scintillator Hits");
        man->CreateNtupleIColumn("event_id");
        man->CreateNtupleDColumn("edep_kev");
        man->CreateNtupleIColumn("n_steps");
        man->CreateNtupleDColumn("first_x_mm");
        man->CreateNtupleDColumn("first_y_mm");
        man->CreateNtupleDColumn("first_z_mm");
        man->FinishNtuple();

        fCsv.open(fCfg.out_dir + "/events.csv");
        fCsv << "event_id,edep_kev,interaction\n";
        fSampledTracks.clear();
        fTotalOptCreated = 0;
        fTotalOptDetected = 0;
        fTotalOptTimeSumNs = 0.0;
        nPrimInteracted = 0;
        procCounts.clear();
        nCrystalEnteringEvents = 0;
        nUncollidedEnteringEvents = 0;
        nScatteredEnteringEvents = 0;
        nFluoEnteringEvents = 0;
        nShieldFluoCreated = 0;
    }

    void EndOfRunAction(const G4Run*) override {
        auto* man = G4AnalysisManager::Instance();
        man->Write();
        man->CloseFile();
        if (fCsv.is_open()) fCsv.close();
        {
            std::ofstream sm(fCfg.out_dir + "/summary.txt");
            sm << "n_primaries=" << fCfg.events << "\n"
               << "n_primary_interacted=" << nPrimInteracted << "\n"
               << "n_events_entering_crystal=" << nCrystalEnteringEvents << "\n"
               << "n_uncollided_entering_crystal=" << nUncollidedEnteringEvents << "\n"
               << "n_scattered_entering_crystal=" << nScatteredEnteringEvents << "\n"
               << "n_fluorescence_entering_crystal=" << nFluoEnteringEvents << "\n"
               << "n_fluorescence_created_in_shield=" << nShieldFluoCreated << "\n";
            for (const auto& kv : procCounts) sm << "proc_" << kv.first << "=" << kv.second << "\n";
        }

        if (fCfg.physical_shielding != 0 && !fCfg.shielding_layers.empty()) {
            double obsTx = (fCfg.events > 0)
                ? (static_cast<double>(nCrystalEnteringEvents) / static_cast<double>(fCfg.events))
                : 0.0;
            std::ofstream sj(fCfg.out_dir + "/shielding_summary.json");
            sj << std::fixed << std::setprecision(6)
               << "{\n"
               << "  \"physical_shielding\": true,\n"
               << "  \"n_primaries\": " << fCfg.events << ",\n"
               << "  \"n_events_entering_crystal\": " << nCrystalEnteringEvents << ",\n"
               << "  \"n_uncollided_entering_crystal\": " << nUncollidedEnteringEvents << ",\n"
               << "  \"n_scattered_entering_crystal\": " << nScatteredEnteringEvents << ",\n"
               << "  \"n_fluorescence_entering_crystal\": " << nFluoEnteringEvents << ",\n"
               << "  \"n_fluorescence_created_in_shield\": " << nShieldFluoCreated << ",\n"
               << "  \"observed_g4_transmission\": " << obsTx << "\n"
               << "}\n";
        }

        // Write sampled 3D particle trajectories for 3D Studio UI
        std::ofstream tj(fCfg.out_dir + "/tracks_sample.json");
        tj << std::fixed << std::setprecision(3) << "[\n";
        for (size_t i = 0; i < fSampledTracks.size(); ++i) {
            tj << "  {\"event_id\":" << fSampledTracks[i].first << ",\"points\":[";
            const auto& pts = fSampledTracks[i].second;
            for (size_t j = 0; j < pts.size(); ++j) {
                if (j > 0) tj << ",";
                tj << "[" << pts[j].x_mm << "," << pts[j].y_mm << "," << pts[j].z_mm << "," << pts[j].pdg << "]";
            }
            tj << "]}" << (i + 1 < fSampledTracks.size() ? "," : "") << "\n";
        }
        tj << "]\n";
        if (fCfg.optical_mode != 0) {
            double lce = (fTotalOptCreated > 0)
                ? (static_cast<double>(fTotalOptDetected) / static_cast<double>(fTotalOptCreated))
                : 0.0;
            double mean_t = (fTotalOptDetected > 0)
                ? (fTotalOptTimeSumNs / static_cast<double>(fTotalOptDetected))
                : 0.0;
            std::ofstream oj(fCfg.out_dir + "/optical_summary.json");
            oj << std::fixed << std::setprecision(6)
               << "{\n"
               << "  \"optical_mode\": true,\n"
               << "  \"yield_scale\": " << fCfg.optical_yield_scale << ",\n"
               << "  \"total_created\": " << fTotalOptCreated << ",\n"
               << "  \"total_detected\": " << fTotalOptDetected << ",\n"
               << "  \"measured_lce\": " << lce << ",\n"
               << "  \"mean_arrival_ns\": " << mean_t << "\n"
               << "}\n";
        }
    }

    long nPrimInteracted = 0;
    long long nCrystalEnteringEvents = 0;
    long long nUncollidedEnteringEvents = 0;
    long long nScatteredEnteringEvents = 0;
    long long nFluoEnteringEvents = 0;
    long long nShieldFluoCreated = 0;
    std::map<std::string, long> procCounts;

    void ReportProgress(long done) {
        long step = std::max(1L, static_cast<long>(fCfg.events) / 50);
        if (done % step != 0 && done != fCfg.events) return;
        const std::string tmp = fCfg.out_dir + "/progress.tmp";
        const std::string fin = fCfg.out_dir + "/progress.txt";
        {
            std::ofstream pf(tmp);
            pf << "events_done=" << done << "\nevents_total=" << fCfg.events << "\n";
        }
        std::rename(tmp.c_str(), fin.c_str());
    }
    void AddOpticalCreated() { ++fTotalOptCreated; }
    void AddOpticalDetected(double t_ns) { ++fTotalOptDetected; fTotalOptTimeSumNs += t_ns; }
    void AddShieldFluoCreated() { ++nShieldFluoCreated; }
    const RunConfig& Config() const { return fCfg; }
    std::ofstream& Csv() { return fCsv; }
    std::vector<std::pair<int, std::vector<TrackPoint>>>& SampledTracks() { return fSampledTracks; }

private:
    RunConfig fCfg;
    std::ofstream fCsv;
    std::vector<std::pair<int, std::vector<TrackPoint>>> fSampledTracks;
    long long fTotalOptCreated = 0;
    long long fTotalOptDetected = 0;
    double fTotalOptTimeSumNs = 0.0;
};

class DfEventAction : public G4UserEventAction {
public:
    explicit DfEventAction(DfRunAction* runAction) : fRunAction(runAction) {}

    void BeginOfEventAction(const G4Event*) override {
        fEdepKeV = 0.0;
        fSteps = 0;
        fHasFirst = false;
        fFirstX = fFirstY = fFirstZ = 0.0;
        fPrimaryProc = "other";
        fTrackPts.clear();
        fPrimInt = false;
        fEnteredCrystal = false;
        fEnteredUncollided = false;
        fEnteredFluoXray = false;
        fShieldInteracted = false;
    }

    void EndOfEventAction(const G4Event* ev) override {
        fRunAction->ReportProgress(ev->GetEventID() + 1);
        if (fPrimInt) {
            fRunAction->nPrimInteracted++;
            fRunAction->procCounts[fPrimProc]++;
        }
        if (fEnteredCrystal) {
            fRunAction->nCrystalEnteringEvents++;
            if (fEnteredUncollided) {
                fRunAction->nUncollidedEnteringEvents++;
            } else {
                fRunAction->nScatteredEnteringEvents++;
            }
            if (fEnteredFluoXray) {
                fRunAction->nFluoEnteringEvents++;
            }
        }
        int id = ev->GetEventID();
        if (fEdepKeV <= 0.0) {
            if (fShieldInteracted && fRunAction->SampledTracks().size() < 25 && fTrackPts.size() >= 2) {
                fRunAction->SampledTracks().push_back({id, fTrackPts});
            }
            return;
        }

        auto* man = G4AnalysisManager::Instance();
        man->FillNtupleIColumn(0, id);
        man->FillNtupleDColumn(1, fEdepKeV);
        man->FillNtupleIColumn(2, fSteps);
        man->FillNtupleDColumn(3, fFirstX);
        man->FillNtupleDColumn(4, fFirstY);
        man->FillNtupleDColumn(5, fFirstZ);
        man->AddNtupleRow();

        std::string procLabel = fPrimaryProc;
        if (fEnteredFluoXray && !fEnteredUncollided && fEdepKeV <= 105.0) {
            procLabel = "fluorescence";
        }
        fRunAction->Csv() << id << "," << std::fixed << std::setprecision(4) << fEdepKeV << "," << procLabel << "\n";

        if (fRunAction->SampledTracks().size() < 25 && !fTrackPts.empty()) {
            fRunAction->SampledTracks().push_back({id, fTrackPts});
        }
    }

    void MarkPrimaryInteracted(const std::string& p) {
        if (!fPrimInt) fPrimProc = p;
        fPrimInt = true;
    }

    void MarkShieldInteracted() { fShieldInteracted = true; }

    void MarkCrystalEntry(int trackId, int pdg, double kinE_kev, double primaryE_kev) {
        fEnteredCrystal = true;
        double tol = std::max(0.25, 1e-4 * primaryE_kev);
        if (trackId == 1 && std::abs(kinE_kev - primaryE_kev) <= tol) {
            fEnteredUncollided = true;
        }
        if (trackId > 1 && pdg == 22 && kinE_kev >= 5.0 && kinE_kev <= 110.0) {
            fEnteredFluoXray = true;
        }
    }

    void AddOpticalCreated() { fRunAction->AddOpticalCreated(); }
    void AddOpticalDetected(double t_ns) { fRunAction->AddOpticalDetected(t_ns); }
    void AddShieldFluoCreated() { fRunAction->AddShieldFluoCreated(); }

    void RecordTrackPoint(double x_mm, double y_mm, double z_mm, int pdg) {
        if (fTrackPts.size() < 64) {
            fTrackPts.push_back({x_mm, y_mm, z_mm, pdg});
        }
    }

    void AddStep(double edep_kev, double x_mm, double y_mm, double z_mm, int pdg, const std::string& proc) {
        if (edep_kev > 0.0) {
            fEdepKeV += edep_kev;
            fSteps += 1;
            if (!fHasFirst) {
                fHasFirst = true;
                fFirstX = x_mm;
                fFirstY = y_mm;
                fFirstZ = z_mm;
                if (proc.find("phot") != std::string::npos) fPrimaryProc = "photoelectric";
                else if (proc.find("compt") != std::string::npos) fPrimaryProc = "compton";
                else fPrimaryProc = proc;
            }
        }
        RecordTrackPoint(x_mm, y_mm, z_mm, pdg);
    }

private:
    DfRunAction* fRunAction = nullptr;
    double fEdepKeV = 0.0;
    int fSteps = 0;
    bool fHasFirst = false;
    bool fPrimInt = false;
    bool fEnteredCrystal = false;
    bool fEnteredUncollided = false;
    bool fEnteredFluoXray = false;
    bool fShieldInteracted = false;
    std::string fPrimProc;
    double fFirstX = 0.0, fFirstY = 0.0, fFirstZ = 0.0;
    std::string fPrimaryProc = "other";
    std::vector<TrackPoint> fTrackPts;
};

class DfSteppingAction : public G4UserSteppingAction {
public:
    DfSteppingAction(const DfDetectorConstruction* det, DfEventAction* evAct, double primaryEnergyKeV)
        : fDet(det), fEvAct(evAct), fPrimaryEnergyKeV(primaryEnergyKeV) {}

    void UserSteppingAction(const G4Step* step) override {
        auto* track = step->GetTrack();
        if (track->GetDefinition() == G4OpticalPhoton::OpticalPhotonDefinition()) {
            if (track->GetCurrentStepNumber() == 1) {
                fEvAct->AddOpticalCreated();
            }
            auto* postVol = step->GetPostStepPoint()->GetTouchableHandle()->GetVolume();
            if (postVol && fDet->SensorLV() && postVol->GetLogicalVolume() == fDet->SensorLV()) {
                fEvAct->AddOpticalDetected(step->GetPostStepPoint()->GetGlobalTime() / ns);
                track->SetTrackStatus(fStopAndKill);
            }
            return;
        }

        int pdg = track->GetDefinition()->GetPDGEncoding();
        if (track->GetTrackID() == 1 && track->GetCurrentStepNumber() == 1) {
            auto p0 = step->GetPreStepPoint()->GetPosition();
            fEvAct->RecordTrackPoint(p0.x() / mm, p0.y() / mm, p0.z() / mm, pdg);
        }

        auto* preVol = step->GetPreStepPoint()->GetTouchableHandle()->GetVolume();
        if (!preVol) return;
        auto* lv = preVol->GetLogicalVolume();

        if (fDet->IsShieldLV(lv)) {
            const auto* pPost = step->GetPostStepPoint()->GetProcessDefinedStep();
            if (track->GetTrackID() == 1 && pPost && pPost->GetProcessName().find("ransportation") == std::string::npos) {
                fEvAct->MarkShieldInteracted();
            }
            double preEKeV = step->GetPreStepPoint()->GetKineticEnergy() / keV;
            if (track->GetTrackID() > 1 && pdg == 22 && track->GetCurrentStepNumber() == 1
                && preEKeV >= 5.0 && preEKeV <= 110.0) {
                fEvAct->AddShieldFluoCreated();
                auto pStart = step->GetPreStepPoint()->GetPosition();
                fEvAct->RecordTrackPoint(pStart.x() / mm, pStart.y() / mm, pStart.z() / mm, pdg);
            }
            auto pEnd = step->GetPostStepPoint()->GetPosition();
            fEvAct->RecordTrackPoint(pEnd.x() / mm, pEnd.y() / mm, pEnd.z() / mm, pdg);
            return;
        }

        if (lv != fDet->ScintLV()) return;

        double preEKeV = step->GetPreStepPoint()->GetKineticEnergy() / keV;
        fEvAct->MarkCrystalEntry(track->GetTrackID(), pdg, preEKeV, fPrimaryEnergyKeV);

        if (track->GetTrackID() == 1) {
            const auto* p0 = step->GetPostStepPoint()->GetProcessDefinedStep();
            if (p0 && p0->GetProcessName().find("ransportation") == std::string::npos) {
                fEvAct->MarkPrimaryInteracted(p0->GetProcessName());
            }
        }

        double edep_kev = step->GetTotalEnergyDeposit() / keV;
        auto pos = step->GetPostStepPoint()->GetPosition();
        const auto* proc = step->GetPostStepPoint()->GetProcessDefinedStep();
        std::string procName = proc ? proc->GetProcessName() : "none";
        fEvAct->AddStep(edep_kev, pos.x() / mm, pos.y() / mm, pos.z() / mm, pdg, procName);
    }

private:
    const DfDetectorConstruction* fDet = nullptr;
    DfEventAction* fEvAct = nullptr;
    double fPrimaryEnergyKeV = 511.0;
};

int main(int argc, char** argv) {
    if (argc < 2) {
        std::cerr << "Usage: df-g4-runner <run_config.txt> [--physical-shielding] [--shield-layer MAT:THICK_MM[:APERTURE_MM]]\n";
        return 1;
    }
    std::string arg1 = argv[1];
    if (arg1 == "--capabilities") {
        std::cout << "physical_shielding=1\ncollimator_bore=1\nfluorescence=1\n";
        return 0;
    }
    if (arg1 == "--help" || arg1 == "-h") {
        std::cout << "df-g4-runner <run_config.txt> [--physical-shielding] [--shield-layer MAT:THICK_MM[:APERTURE_MM]]\n";
        return 0;
    }
    try {
        RunConfig cfg = load_config(arg1);
        for (int i = 2; i < argc; ++i) {
            std::string flag = argv[i];
            if (flag == "--physical-shielding") {
                cfg.physical_shielding = 1;
            } else if (flag == "--no-physical-shielding") {
                cfg.physical_shielding = 0;
            } else if (flag == "--shield-layer" && i + 1 < argc) {
                cfg.shielding_layers.push_back(parse_shield_layer_spec(argv[++i]));
                cfg.physical_shielding = 1;
            }
        }
        CLHEP::HepRandom::setTheSeed(cfg.seed);

        auto* runManager = new G4RunManager();
        auto* det = new DfDetectorConstruction(cfg);
        runManager->SetUserInitialization(det);
        runManager->SetUserInitialization(new DfPhysicsList(cfg.optical_mode != 0));

        auto* runAct = new DfRunAction(cfg);
        auto* evAct = new DfEventAction(runAct);
        auto* stepAct = new DfSteppingAction(det, evAct, cfg.energy_kev);
        runManager->SetUserAction(new DfPrimaryGenerator(cfg));
        runManager->SetUserAction(runAct);
        runManager->SetUserAction(evAct);
        runManager->SetUserAction(stepAct);

        runManager->Initialize();
        runManager->BeamOn(cfg.events);

        delete runManager;
        return 0;
    } catch (const std::exception& e) {
        std::cerr << "df-g4-runner error: " << e.what() << "\n";
        return 2;
    }
}