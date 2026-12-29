//! Drawing data of `POST /api/assembly/check` (`options.include_geometry`) and the enclosure STL of
//! `POST /api/assembly/enclosure-stl`.
//!
//! The drawing data are the very meshes the check runs on, so the view cannot show something else
//! than what was checked. The one extra body is the coupling layer: it is drawn over the shared area
//! of both faces with the stated thickness, is always marked representative (where the glue really
//! spreads is not known) and takes no part in the check.
//!
//! The STL is one stitched surface instead of six touching walls: a slicer needs a single closed
//! solid. The written bytes are read back and refused when the mesh is not closed or its volume is
//! not the sum of the checked walls and standoffs.

use super::*;
use std::collections::HashMap;

pub const ENCLOSURE_STL_SCHEMA: &str = "detforge.assembly.enclosure-stl/v1";

const EDGE_EPS_MM: f64 = 1e-4;

// ============================================================================
// Meshes for the 3D view
// ============================================================================

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct GeometryBody {
    pub id: String,
    pub category: String,
    pub is_representative: bool,
    /// Direction (assembly frame) times relative step of this body in an exploded view.
    pub explode: [f64; 3],
    /// Flat `x, y, z` list `[mm]` in the assembly frame.
    pub positions_mm: Vec<f64>,
    pub indices: Vec<usize>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct AssemblyGeometry {
    /// Column-major 4x4 matrix from board to assembly coordinates.
    pub board_matrix: Option<[f64; 16]>,
    pub bodies: Vec<GeometryBody>,
}

fn drawn(body: &SolidBody, explode: [f64; 3]) -> GeometryBody {
    GeometryBody {
        id: body.id.clone(),
        category: body.category.clone(),
        is_representative: body.is_representative,
        explode,
        positions_mm: body
            .mesh
            .vertices
            .iter()
            .flatten()
            .map(|&v| r6(v))
            .collect(),
        indices: body.mesh.triangles.iter().flatten().copied().collect(),
    }
}

/// Coupling layer over the area shared by the crystal readout face and the SiPM active area.
fn coupling_body(crystal: &BuiltCrystal, sipm: &BuiltSipm, thickness: f64) -> Option<SolidBody> {
    let (cf, sf) = (&crystal.readout_face, &sipm.active_face);
    if thickness <= 0.0 || dot3(cf.normal, sf.normal) >= 0.0 {
        return None;
    }
    let sipm_uv = sf
        .poly_uv
        .iter()
        .map(|&[u, v]| {
            let rel = sub3(sf.to_world(u, v, 0.0), cf.center);
            [dot3(rel, cf.u_axis), dot3(rel, cf.v_axis)]
        })
        .collect();
    let overlap = clip_convex_polygon_2d(&ensure_ccw_2d(sipm_uv), &cf.poly_uv);
    if overlap.len() < 3 {
        return None;
    }
    let mut mesh = extrude_polygon(&overlap, &[], thickness, SketchPlane::Xy, false).ok()?;
    for v in &mut mesh.vertices {
        *v = cf.to_world(v[0], v[1], v[2]);
    }
    if dot3(cross3(cf.u_axis, cf.v_axis), cf.normal) < 0.0 {
        mesh.flip_winding();
    }
    Some(SolidBody::new(
        "coupling",
        "coupling",
        "shared face area x nominal thickness",
        true,
        mesh,
    ))
}

pub(super) fn assembly_geometry(
    req: &AssemblyCheckRequest,
    crystal: Option<&BuiltCrystal>,
    sipm: Option<&BuiltSipm>,
    pcb: Option<&BuiltPcb>,
    enclosure: Option<&BuiltEnclosure>,
) -> Result<AssemblyGeometry, ApiError> {
    let board_normal = pcb.map(|p| p.pcb_tf.apply_vector([0.0, 0.0, 1.0]));
    let axis = crystal
        .map(|c| c.readout_face.normal)
        .or(board_normal.map(|n| scale3(n, -1.0)))
        .unwrap_or([0.0, 0.0, 1.0]);
    let mut bodies = Vec::new();
    if let Some(c) = crystal {
        bodies.push(drawn(&c.body, scale3(axis, -2.0)));
    }
    if let (Some(c), Some(s)) = (crystal, sipm) {
        if let Some(layer) = coupling_body(c, s, req.coupling.nominal_thickness_mm) {
            bodies.push(drawn(&layer, scale3(axis, -1.0)));
        }
    }
    if let Some(s) = sipm {
        bodies.push(drawn(&s.body, [0.0; 3]));
    }
    if let Some(p) = pcb {
        bodies.push(drawn(&p.board_body, axis));
        bodies.extend(p.parts.iter().map(|part| drawn(&part.body, axis)));
    }
    if let (Some(enc), Some(spec)) = (enclosure, &req.enclosure) {
        let (EnclosureSpec::Parametric { pose, .. } | EnclosureSpec::Stl { pose, .. }) = spec;
        let tf = pose.to_transform("enclosure.pose")?;
        for body in &enc.solids {
            let wall = [
                FaceAxis::PosX,
                FaceAxis::NegX,
                FaceAxis::PosY,
                FaceAxis::NegY,
                FaceAxis::PosZ,
                FaceAxis::NegZ,
            ]
            .into_iter()
            .find(|f| body.id == format!("enclosure:wall_{}", f.as_str()))
            .map(|f| tf.apply_vector(f.normal()));
            let post = enc
                .standoffs
                .iter()
                .find(|s| body.id == format!("enclosure:standoff_{}", s.id))
                .map(|s| scale3(s.inward_axis, -1.0));
            bodies.push(drawn(body, scale3(wall.or(post).unwrap_or([0.0; 3]), 3.0)));
        }
    }
    let board_matrix = pcb.map(|p| {
        let m = p.pcb_tf.to_matrix4();
        std::array::from_fn(|i| m[i % 4][i / 4])
    });
    Ok(AssemblyGeometry {
        board_matrix,
        bodies,
    })
}

// ============================================================================
// Enclosure STL
// ============================================================================

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum EnclosurePiece {
    /// Closed box with floor, walls and lid in one solid.
    #[default]
    Whole,
    /// Floor and side walls, open at `+z`.
    Body,
    /// The `+z` wall alone.
    Lid,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EnclosureStlRequest {
    pub enclosure: EnclosureSpec,
    #[serde(default)]
    pub piece: EnclosurePiece,
}

/// Triangles that share vertices by position.
#[derive(Default)]
struct Surface {
    vertices: Vec<[f64; 3]>,
    triangles: Vec<[usize; 3]>,
    index: HashMap<[i64; 3], usize>,
}

/// Point at `(u, v)` of a plane across `axis`, `d` along that axis (signed coordinate).
fn on_plane(axis: FaceAxis, [u, v]: [f64; 2], d: f64) -> [f64; 3] {
    let (ua, va) = axis.uv_axes();
    let along = axis.normal().map(f64::abs);
    add3(scale3(along, d), add3(scale3(ua, u), scale3(va, v)))
}

impl Surface {
    fn vertex(&mut self, p: [f64; 3]) -> usize {
        let key = p.map(|v| (v * 1e7).round() as i64);
        let next = self.vertices.len();
        let i = *self.index.entry(key).or_insert(next);
        if i == next {
            self.vertices.push(p);
        }
        i
    }

    fn triangle(&mut self, [a, b, c]: [[f64; 3]; 3], outward: [f64; 3]) {
        let up = dot3(cross3(sub3(b, a), sub3(c, a)), outward) >= 0.0;
        let t = if up { [a, b, c] } else { [a, c, b] }.map(|p| self.vertex(p));
        self.triangles.push(t);
    }

    /// Flat face with holes at `d` along `axis`, facing `outward`.
    fn cap(
        &mut self,
        outer: &[[f64; 2]],
        holes: &[Vec<[f64; 2]>],
        axis: FaceAxis,
        d: f64,
        outward: [f64; 3],
    ) -> Result<(), String> {
        // The first cap of an extrusion is the triangulated profile
        let solid = extrude_polygon(outer, holes, 1.0, SketchPlane::Xy, false)?;
        let n = solid.vertices.len() / 2;
        for t in solid.triangles.iter().filter(|t| t.iter().all(|&i| i < n)) {
            let p = t.map(|i| on_plane(axis, [solid.vertices[i][0], solid.vertices[i][1]], d));
            self.triangle(p, outward);
        }
        Ok(())
    }

    /// Wall along a convex ring between two planes, facing away from its middle or towards it.
    fn sleeve(&mut self, ring: &[[f64; 2]], axis: FaceAxis, d0: f64, d1: f64, away: bool) {
        let n = ring.len();
        let mid = ring.iter().fold([0.0; 2], |m, p| {
            [m[0] + p[0] / n as f64, m[1] + p[1] / n as f64]
        });
        for (i, &a) in ring.iter().enumerate() {
            let b = ring[(i + 1) % n];
            let sign = if away { 1.0 } else { -1.0 };
            let out = on_plane(
                axis,
                [
                    sign * (0.5 * (a[0] + b[0]) - mid[0]),
                    sign * (0.5 * (a[1] + b[1]) - mid[1]),
                ],
                0.0,
            );
            let [a0, b0] = [on_plane(axis, a, d0), on_plane(axis, b, d0)];
            let [a1, b1] = [on_plane(axis, a, d1), on_plane(axis, b, d1)];
            self.triangle([a0, b0, b1], out);
            self.triangle([a0, b1, a1], out);
        }
    }
}

fn encode_base64(bytes: &[u8]) -> String {
    const LUT: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let word = (0..3).fold(0u32, |w, i| {
            (w << 8) | u32::from(*chunk.get(i).unwrap_or(&0))
        });
        for i in 0..4 {
            out.push(if i <= chunk.len() {
                LUT[((word >> (18 - 6 * i)) & 63) as usize] as char
            } else {
                '='
            });
        }
    }
    out
}

fn wall_rect(half_u: f64, v0: f64, v1: f64) -> Vec<[f64; 2]> {
    vec![[-half_u, v0], [half_u, v0], [half_u, v1], [-half_u, v1]]
}

/// One closed surface of the asked piece, in the coordinates of the enclosure (cavity centre = 0).
fn enclosure_mesh(spec: &EnclosureSpec, piece: EnclosurePiece) -> Result<TriMesh, ApiError> {
    use FaceAxis::{NegX, NegY, NegZ, PosX, PosY, PosZ};
    let EnclosureSpec::Parametric {
        inner_size_mm,
        wall_thickness_mm: w,
        standoffs,
        openings,
        ..
    } = spec
    else {
        return Err(invalid(
            "enclosure.kind",
            "yalnız ölçüyle tanımlı kutu dışa aktarılır; bu kutu zaten bir STL dosyası.",
            "only an enclosure given by its sizes can be exported; this one already is an STL file.",
        ));
    };
    let [hx, hy, hz] = inner_size_mm.map(|v| 0.5 * v);
    let (ox, oy, oz) = (hx + w, hy + w, hz + w);
    let in_piece = |face: FaceAxis| match piece {
        EnclosurePiece::Whole => true,
        EnclosurePiece::Body => face != PosZ,
        EnclosurePiece::Lid => face == PosZ,
    };

    let mut holes: BTreeMap<FaceAxis, Vec<Vec<[f64; 2]>>> = BTreeMap::new();
    for op in openings.iter().filter(|o| in_piece(o.wall)) {
        let half = match op.wall {
            PosX | NegX => [hy, hz],
            PosY | NegY => [hx, hz],
            PosZ | NegZ => [hx, hy],
        };
        let ring = opening_to_loop_2d(op)?;
        if ring
            .iter()
            .any(|p| p[0].abs() >= half[0] - EDGE_EPS_MM || p[1].abs() >= half[1] - EDGE_EPS_MM)
        {
            return Err(invalid(
                format!("enclosure.openings[{}]", op.id),
                "açıklık kutu iç köşesine giriyor; komşu duvarı da keseceği için bu kutu STL olarak yazılamaz.",
                "the opening reaches the inner corner of the box; it would also cut the next wall, so this box cannot be written as STL.",
            ));
        }
        holes.entry(op.wall).or_default().push(ring);
    }

    let posts: Vec<&StandoffSpec> = standoffs.iter().filter(|s| in_piece(s.base_face)).collect();
    for (i, s) in posts.iter().enumerate() {
        let field = || format!("enclosure.standoffs[{}]", s.id);
        let r = 0.5 * s.outer_diameter_mm;
        if s.position_xy_mm[0].abs() + r >= hx - EDGE_EPS_MM
            || s.position_xy_mm[1].abs() + r >= hy - EDGE_EPS_MM
        {
            return Err(invalid(
                field(),
                "vida direği yan duvara değiyor; tek parça kapalı ağ üretilemez.",
                "the standoff touches a side wall; a single closed mesh cannot be made.",
            ));
        }
        if piece == EnclosurePiece::Whole && s.height_mm >= 2.0 * hz - EDGE_EPS_MM {
            return Err(invalid(
                field(),
                "vida direği karşı duvara değiyor; gövdeyi ve kapağı ayrı ayrı dışa aktarın.",
                "the standoff touches the opposite wall; export the body and the lid separately.",
            ));
        }
        for t in &posts[i + 1..] {
            let apart = (s.position_xy_mm[0] - t.position_xy_mm[0])
                .hypot(s.position_xy_mm[1] - t.position_xy_mm[1])
                > r + 0.5 * t.outer_diameter_mm + EDGE_EPS_MM;
            let meet =
                s.base_face == t.base_face || s.height_mm + t.height_mm >= 2.0 * hz - EDGE_EPS_MM;
            if !apart && meet {
                return Err(invalid(
                    field(),
                    format!("vida direği '{}' direğiyle iç içe.", t.id),
                    format!("the standoff overlaps standoff '{}'.", t.id),
                ));
            }
        }
    }

    let none = Vec::new();
    let cut = |face: FaceAxis| holes.get(&face).unwrap_or(&none);
    let build = |s: &mut Surface| -> Result<(), String> {
        let slab = wall_rect(ox, -oy, oy);
        let room = wall_rect(hx, -hy, hy);
        let ring = |p: &StandoffSpec, dia: f64| {
            circle_poly_2d(
                p.position_xy_mm[0],
                p.position_xy_mm[1],
                0.5 * dia,
                HOLE_SEGMENTS,
            )
        };
        // Inner face of the floor or lid: openings and standoffs leave a gap in it
        let pierced = |face: FaceAxis| {
            let mut all = cut(face).clone();
            let own = posts.iter().filter(|p| p.base_face == face);
            all.extend(own.map(|p| ring(p, p.outer_diameter_mm)));
            all
        };
        if piece == EnclosurePiece::Lid {
            s.cap(&slab, cut(PosZ), PosZ, oz, PosZ.normal())?;
            s.cap(&slab, &pierced(PosZ), PosZ, hz, NegZ.normal())?;
            s.sleeve(&slab, PosZ, hz, oz, true);
        } else {
            let top = if piece == EnclosurePiece::Whole {
                oz
            } else {
                hz
            };
            s.cap(&slab, cut(NegZ), NegZ, -oz, NegZ.normal())?;
            s.cap(&room, &pierced(NegZ), NegZ, -hz, PosZ.normal())?;
            for (face, back, outer, inner, half_out, half_in) in [
                (PosX, NegX, ox, hx, oy, hy),
                (NegX, PosX, -ox, -hx, oy, hy),
                (PosY, NegY, oy, hy, ox, hx),
                (NegY, PosY, -oy, -hy, ox, hx),
            ] {
                let outside = wall_rect(half_out, -oz, top);
                s.cap(&outside, cut(face), face, outer, face.normal())?;
                let inside = wall_rect(half_in, -hz, hz);
                s.cap(&inside, cut(face), face, inner, back.normal())?;
            }
            if piece == EnclosurePiece::Whole {
                s.cap(&slab, cut(PosZ), PosZ, oz, PosZ.normal())?;
                s.cap(&room, &pierced(PosZ), PosZ, hz, NegZ.normal())?;
            } else {
                s.cap(&slab, std::slice::from_ref(&room), PosZ, hz, PosZ.normal())?;
            }
        }
        for (&face, rings) in &holes {
            let (near, far) = match face {
                PosX => (hx, ox),
                NegX => (-hx, -ox),
                PosY => (hy, oy),
                NegY => (-hy, -oy),
                PosZ => (hz, oz),
                NegZ => (-hz, -oz),
            };
            for r in rings {
                s.sleeve(r, face, near, far, false);
            }
        }
        for p in &posts {
            let (foot, tip, up) = if p.base_face == NegZ {
                (-hz, -hz + p.height_mm, PosZ.normal())
            } else {
                (hz, hz - p.height_mm, NegZ.normal())
            };
            let (outer, bore) = (ring(p, p.outer_diameter_mm), ring(p, p.hole_diameter_mm));
            s.sleeve(&outer, PosZ, foot, tip, true);
            s.sleeve(&bore, PosZ, foot, tip, false);
            s.cap(&outer, std::slice::from_ref(&bore), PosZ, tip, up)?;
            s.cap(&bore, &[], PosZ, foot, up)?;
        }
        Ok(())
    };
    let mut surface = Surface::default();
    build(&mut surface)
        .and_then(|()| TriMesh::new(surface.vertices, surface.triangles))
        .map_err(|e| {
            invalid(
                "enclosure",
                format!("tek parça kutu ağı üretilemedi (açıklıklar ya da vida direkleri çakışıyor olabilir): {e}"),
                format!("a single enclosure mesh could not be made (openings or standoffs may overlap): {e}"),
            )
        })
}

pub fn enclosure_stl(root: &Path, req: &EnclosureStlRequest) -> Result<Value, ApiError> {
    // Same input checks and same solids as the assembly check
    let checked = build_enclosure(&req.enclosure, root)?;
    let mesh = enclosure_mesh(&req.enclosure, req.piece)?;
    let is_lid =
        |b: &SolidBody| b.id == "enclosure:wall_+z" || standoff_on_lid(&req.enclosure, &b.id);
    let expected: f64 = checked
        .solids
        .iter()
        .filter(|b| match req.piece {
            EnclosurePiece::Whole => true,
            EnclosurePiece::Body => !is_lid(b),
            EnclosurePiece::Lid => is_lid(b),
        })
        .map(|b| b.volume_mm3)
        .sum();

    let bytes = mesh.to_binary_stl();
    let refuse = |why: String| {
        invalid(
            "enclosure",
            format!("üretilen STL kapalı ağ sınamasını geçmedi, dosya verilmedi: {why}"),
            format!("the STL failed the closed mesh test, no file is given: {why}"),
        )
    };
    let read = parse_stl_bytes(&bytes, "enclosure.stl", "mm").map_err(|e| refuse(e.to_string()))?;
    let again = TriMesh::from_loaded_mesh(&read, 1e-5).map_err(&refuse)?;
    let v = again.ensure_watertight().map_err(&refuse)?;
    if (v.volume_mm3 - expected).abs() > 1e-4 * expected {
        return Err(refuse(format!(
            "{:.4} mm³ != {expected:.4} mm³",
            v.volume_mm3
        )));
    }
    let name = match req.piece {
        EnclosurePiece::Whole => "whole",
        EnclosurePiece::Body => "body",
        EnclosurePiece::Lid => "lid",
    };
    Ok(serde_json::json!({
        "schema": ENCLOSURE_STL_SCHEMA,
        "piece": name,
        "file_name": format!("enclosure_{name}.stl"),
        "stl_base64": encode_base64(&bytes),
        "byte_count": bytes.len(),
        "validation": {
            "is_watertight": v.is_watertight,
            "triangle_count": v.triangle_count,
            "boundary_edges": v.boundary_edges,
            "non_manifold_edges": v.non_manifold_edges,
            "euler_characteristic": v.euler_characteristic,
            "volume_mm3": r6(v.volume_mm3),
            "checked_solids_volume_mm3": r6(expected),
        },
        "frame": text(
            "Birim mm; sıfır noktası kutu iç boşluğunun merkezi, kutunun montajdaki konumu ve dönmesi uygulanmadı.",
            "Unit mm; the origin is the centre of the cavity, the pose of the box in the assembly is not applied.",
        ),
    }))
}

fn standoff_on_lid(spec: &EnclosureSpec, body_id: &str) -> bool {
    let (EnclosureSpec::Parametric { standoffs, .. } | EnclosureSpec::Stl { standoffs, .. }) = spec;
    standoffs
        .iter()
        .any(|s| s.base_face == FaceAxis::PosZ && body_id == format!("enclosure:standoff_{}", s.id))
}

/// `POST /api/assembly/enclosure-stl` HTTP entrypoint.
pub fn handle_enclosure_stl(root: &Path, body: &str) -> DocApiResult {
    let req: EnclosureStlRequest = serde_json::from_str(body).map_err(|e| {
        err(
            400,
            format!("invalid /api/assembly/enclosure-stl JSON: {e}"),
        )
    })?;
    enclosure_stl(root, &req)
}

#[cfg(test)]
#[path = "assembly_export_tests.rs"]
mod tests;
