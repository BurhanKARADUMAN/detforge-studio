#pragma once

#include "G4SystemOfUnits.hh"
#include "G4TessellatedSolid.hh"
#include "G4ThreeVector.hh"
#include "G4TriangularFacet.hh"

#include <algorithm>
#include <array>
#include <cmath>
#include <cstdint>
#include <fstream>
#include <limits>
#include <sstream>
#include <stdexcept>
#include <string>
#include <vector>

struct StlLoadResult {
    G4TessellatedSolid* solid = nullptr;
    size_t facet_count = 0;
    double max_abs_mm = 10.0;
};

inline StlLoadResult load_stl_tessellated_solid(const std::string& name, const std::string& path) {
    std::ifstream in(path, std::ios::binary | std::ios::ate);
    if (!in) {
        throw std::runtime_error("Cannot open STL mesh file: " + path);
    }
    std::streamsize fsize = in.tellg();
    in.seekg(0, std::ios::beg);
    std::vector<uint8_t> buf(static_cast<size_t>(fsize));
    if (fsize > 0 && !in.read(reinterpret_cast<char*>(buf.data()), fsize)) {
        throw std::runtime_error("Failed reading STL mesh file: " + path);
    }

    struct RawTri {
        std::array<double, 3> v0;
        std::array<double, 3> v1;
        std::array<double, 3> v2;
    };
    std::vector<RawTri> tris;

    auto push_tri = [&](double x0, double y0, double z0,
                        double x1, double y1, double z1,
                        double x2, double y2, double z2) {
        double e1x = x1 - x0, e1y = y1 - y0, e1z = z1 - z0;
        double e2x = x2 - x0, e2y = y2 - y0, e2z = z2 - z0;
        double cx = e1y * e2z - e1z * e2y;
        double cy = e1z * e2x - e1x * e2z;
        double cz = e1x * e2y - e1y * e2x;
        if (std::sqrt(cx * cx + cy * cy + cz * cz) < 1e-10) return;
        tris.push_back(RawTri{{x0, y0, z0}, {x1, y1, z1}, {x2, y2, z2}});
    };

    bool is_binary = false;
    if (buf.size() >= 84) {
        uint32_t tri_count = 0;
        std::copy_n(buf.data() + 80, 4, reinterpret_cast<uint8_t*>(&tri_count));
        if (static_cast<size_t>(84) + static_cast<size_t>(tri_count) * 50 == buf.size()) {
            is_binary = true;
            tris.reserve(tri_count);
            for (uint32_t i = 0; i < tri_count; ++i) {
                const uint8_t* p = buf.data() + 84 + static_cast<size_t>(i) * 50 + 12;
                float f[9];
                std::copy_n(p, 36, reinterpret_cast<uint8_t*>(f));
                push_tri(f[0], f[1], f[2], f[3], f[4], f[5], f[6], f[7], f[8]);
            }
        }
    }

    if (!is_binary) {
        std::string text(reinterpret_cast<const char*>(buf.data()), buf.size());
        std::istringstream iss(text);
        std::string tok;
        std::vector<double> coords;
        coords.reserve(9);
        while (iss >> tok) {
            if (tok == "vertex" || tok == "VERTEX") {
                double x = 0, y = 0, z = 0;
                if (iss >> x >> y >> z) {
                    coords.push_back(x);
                    coords.push_back(y);
                    coords.push_back(z);
                    if (coords.size() == 9) {
                        push_tri(coords[0], coords[1], coords[2],
                                 coords[3], coords[4], coords[5],
                                 coords[6], coords[7], coords[8]);
                        coords.clear();
                    }
                }
            }
        }
    }

    if (tris.empty()) {
        throw std::runtime_error("STL file produced 0 valid Geant4 facets: " + path);
    }

    // Auto-center STL bounding box to (0, 0, 0) so off-origin CAD exports align with beam & placements
    std::array<double, 3> lo = {
        std::numeric_limits<double>::infinity(),
        std::numeric_limits<double>::infinity(),
        std::numeric_limits<double>::infinity()
    };
    std::array<double, 3> hi = {
        -std::numeric_limits<double>::infinity(),
        -std::numeric_limits<double>::infinity(),
        -std::numeric_limits<double>::infinity()
    };
    for (const auto& t : tris) {
        for (const auto& v : {t.v0, t.v1, t.v2}) {
            for (int k = 0; k < 3; ++k) {
                if (v[k] < lo[k]) lo[k] = v[k];
                if (v[k] > hi[k]) hi[k] = v[k];
            }
        }
    }
    std::array<double, 3> mid = {
        0.5 * (lo[0] + hi[0]),
        0.5 * (lo[1] + hi[1]),
        0.5 * (lo[2] + hi[2])
    };

    double signed_vol = 0.0;
    double max_abs = 1.0;
    for (auto& t : tris) {
        for (int k = 0; k < 3; ++k) {
            t.v0[k] -= mid[k];
            t.v1[k] -= mid[k];
            t.v2[k] -= mid[k];
            max_abs = std::max({max_abs, std::abs(t.v0[k]), std::abs(t.v1[k]), std::abs(t.v2[k])});
        }
        double cx = t.v1[1] * t.v2[2] - t.v1[2] * t.v2[1];
        double cy = t.v1[2] * t.v2[0] - t.v1[0] * t.v2[2];
        double cz = t.v1[0] * t.v2[1] - t.v1[1] * t.v2[0];
        signed_vol += (t.v0[0] * cx + t.v0[1] * cy + t.v0[2] * cz) / 6.0;
    }

    // Flip facet winding automatically if CAD normals point inward
    bool flip_winding = (signed_vol < 0.0);

    auto* solid = new G4TessellatedSolid(name);
    for (const auto& t : tris) {
        G4ThreeVector v0(t.v0[0] * mm, t.v0[1] * mm, t.v0[2] * mm);
        G4ThreeVector v1(t.v1[0] * mm, t.v1[1] * mm, t.v1[2] * mm);
        G4ThreeVector v2(t.v2[0] * mm, t.v2[1] * mm, t.v2[2] * mm);
        if (flip_winding) {
            solid->AddFacet(new G4TriangularFacet(v0, v2, v1, ABSOLUTE));
        } else {
            solid->AddFacet(new G4TriangularFacet(v0, v1, v2, ABSOLUTE));
        }
    }

    solid->SetSolidClosed(true);
    return StlLoadResult{solid, tris.size(), max_abs};
}
