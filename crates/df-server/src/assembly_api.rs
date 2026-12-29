//! `POST /api/assembly/check`: single-frame 3D mechanical & optical assembly verification.
//!
//! Brings crystal, optical coupling layer, SiPM, PCB (board outline, cutouts/holes, and 3D part
//! bodies), and enclosure (parametric box with walls/standoffs/openings OR user STL) into one
//! shared right-handed millimetre coordinate frame using existing `df-cad`, `df-cad-bridge`,
//! `df-pcb`, `df-schema`, and `df-parts` geometry primitives and transforms.
//!
//! Honest reporting guarantees:
//! - Any part body whose height is estimated from its footprint (`F.Fab` / `courtyard`) carries
//!   explicit `is_representative: true` / `"temsilî ölçü"` markers everywhere it appears.
//! - Direct light-path ray scanning excludes surface reflections and material transmittance and
//!   NEVER reports "ışık geçirmez" / "light-tight"; when no direct ray reaches the crystal or
//!   SiPM it reports `"doğrudan yol bulunmadı"` / `"no direct path found"`.

use crate::pcb_doc_api::DocApiResult;
use df_cad::{
    box_mesh, cylinder_mesh, extrude_polygon, hex_prism_mesh, mesh_contains_point, shape_to_mesh,
    MeshValidation, SketchPlane, TessellationOptions, Transform3D, TriMesh,
};
use df_cad_bridge::{parse_stl_bytes, unit_to_mm_scale};
use df_core::{DfError, ErrorKind};
use df_parts::local::LocalLibrary;
use df_pcb::{
    outline_segments_to_ccw_polygon, BoardSide, CutoutKind, DocFootprint, DocPart, PadKind, PcbDoc,
};
use df_schema::{eval_expression, resolve_parameters, GeometryShape, ProjectFile};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;
use std::f64::consts::{PI, TAU};
use std::fs;
use std::path::Path;

pub const ASSEMBLY_CHECK_SCHEMA: &str = "detforge.assembly.check/v1";

const MAX_STL_BYTES: usize = 20 * 1024 * 1024;
const MAX_STL_TRIANGLES: usize = 250_000;
const CYLINDER_SEGMENTS: usize = 64;
const HOLE_SEGMENTS: usize = 24;
const TOUCH_EPS_MM: f64 = 1e-6;
const RAY_EPS_MM: f64 = 1e-5;
const MAX_RAY_SAMPLES_PER_OPENING: usize = 100;
const MAX_STL_SPHERE_RAYS: usize = 10_000;
const MAX_ENCLOSURE_FEATURES: usize = 256;
const EASYEDA_UNIT_MM: f64 = 0.254;

type ApiError = (u16, Vec<DfError>);

/// Text in both UI languages.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Text {
    pub tr: String,
    pub en: String,
}

fn text(tr: impl Into<String>, en: impl Into<String>) -> Text {
    Text {
        tr: tr.into(),
        en: en.into(),
    }
}

fn err(code: u16, msg: impl Into<String>) -> ApiError {
    (
        code,
        vec![DfError::new(ErrorKind::from_http_status(code), msg)],
    )
}

fn invalid(
    field: impl Into<String>,
    tr: impl std::fmt::Display,
    en: impl std::fmt::Display,
) -> ApiError {
    (
        422,
        vec![DfError::invalid(field, format!("EN: {en} TR: {tr}"))],
    )
}

// ============================================================================
// Request DTOs
// ============================================================================

/// 3D rigid pose in the shared right-handed assembly frame (`[mm]`, extrinsic XYZ Euler `[deg]`,
/// matching `df_cad::Transform3D::rotation_euler_deg` + `translation` and `df_schema::GeometryNode`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Pose3D {
    pub position_mm: [f64; 3],
    pub rotation_deg: [f64; 3],
}

impl Pose3D {
    fn to_transform(self, field: &str) -> Result<Transform3D, ApiError> {
        for (i, v) in self.position_mm.iter().enumerate() {
            if !v.is_finite() {
                return Err(invalid(
                    format!("{field}.position_mm[{i}]"),
                    "konum bileşeni sonlu sayı olmalı.",
                    "position component must be finite.",
                ));
            }
        }
        for (i, v) in self.rotation_deg.iter().enumerate() {
            if !v.is_finite() {
                return Err(invalid(
                    format!("{field}.rotation_deg[{i}]"),
                    "dönme açısı sonlu sayı olmalı.",
                    "rotation angle must be finite.",
                ));
            }
        }
        let rot = Transform3D::rotation_euler_deg(self.rotation_deg)
            .map_err(|e| invalid(format!("{field}.rotation_deg"), &e, &e))?;
        let tr = Transform3D::translation(self.position_mm)
            .map_err(|e| invalid(format!("{field}.position_mm"), &e, &e))?;
        Ok(rot.then(&tr))
    }
}

/// Principal face axis in an item's local frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum FaceAxis {
    #[serde(rename = "+x", alias = "pos_x")]
    PosX,
    #[serde(rename = "-x", alias = "neg_x")]
    NegX,
    #[serde(rename = "+y", alias = "pos_y")]
    PosY,
    #[serde(rename = "-y", alias = "neg_y")]
    NegY,
    #[serde(rename = "+z", alias = "pos_z")]
    PosZ,
    #[serde(rename = "-z", alias = "neg_z")]
    NegZ,
}

impl FaceAxis {
    fn normal(self) -> [f64; 3] {
        match self {
            Self::PosX => [1.0, 0.0, 0.0],
            Self::NegX => [-1.0, 0.0, 0.0],
            Self::PosY => [0.0, 1.0, 0.0],
            Self::NegY => [0.0, -1.0, 0.0],
            Self::PosZ => [0.0, 0.0, 1.0],
            Self::NegZ => [0.0, 0.0, -1.0],
        }
    }

    /// Right-handed in-plane basis `(u, v)` on this face:
    /// `±x` -> `(y, z)`, `±y` -> `(x, z)`, `±z` -> `(x, y)`.
    fn uv_axes(self) -> ([f64; 3], [f64; 3]) {
        match self {
            Self::PosX | Self::NegX => ([0.0, 1.0, 0.0], [0.0, 0.0, 1.0]),
            Self::PosY | Self::NegY => ([1.0, 0.0, 0.0], [0.0, 0.0, 1.0]),
            Self::PosZ | Self::NegZ => ([1.0, 0.0, 0.0], [0.0, 1.0, 0.0]),
        }
    }

    fn as_str(self) -> &'static str {
        match self {
            Self::PosX => "+x",
            Self::NegX => "-x",
            Self::PosY => "+y",
            Self::NegY => "-y",
            Self::PosZ => "+z",
            Self::NegZ => "-z",
        }
    }
}

fn default_pos_z() -> FaceAxis {
    FaceAxis::PosZ
}

fn default_neg_z() -> FaceAxis {
    FaceAxis::NegZ
}

fn default_mm() -> String {
    "mm".to_string()
}

fn default_ray_samples() -> usize {
    25
}

fn default_stl_sphere_rays() -> usize {
    512
}

/// Crystal primitive shape (mapped directly to `df-cad` solid generators).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case", deny_unknown_fields)]
pub enum CrystalShapeSpec {
    Box {
        x_mm: f64,
        y_mm: f64,
        z_mm: f64,
    },
    Cylinder {
        radius_mm: f64,
        length_mm: f64,
    },
    HexPrism {
        across_flats_mm: f64,
        length_mm: f64,
    },
}

/// Crystal placement and readout face definition.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CrystalSpec {
    #[serde(default)]
    pub id: Option<String>,
    pub shape: CrystalShapeSpec,
    #[serde(default)]
    pub pose: Pose3D,
    /// Face coupled to the SiPM (default `+z`, matching shipped `.dfproj.json` layouts).
    #[serde(default = "default_pos_z")]
    pub readout_face: FaceAxis,
}

/// Optical coupling layer specification between crystal face and SiPM active face.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct CouplingSpec {
    /// Target / nominal coupling layer thickness `[mm]` (`>= 0`).
    pub nominal_thickness_mm: f64,
    #[serde(default)]
    pub min_thickness_mm: Option<f64>,
    #[serde(default)]
    pub max_thickness_mm: Option<f64>,
    #[serde(default)]
    pub kind: Option<String>,
}

/// SiPM package and active-area specification.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SipmSpec {
    #[serde(default)]
    pub id: Option<String>,
    /// Package outer dimensions `[x_mm, y_mm, z_mm]`.
    pub package_size_mm: [f64; 3],
    /// Photosensitive active area `[u_mm, v_mm]` on `active_face`.
    pub active_area_mm: [f64; 2],
    /// Offset of the active-area center on `active_face` in `[u_mm, v_mm]`.
    #[serde(default)]
    pub active_offset_mm: [f64; 2],
    /// Package face that carries the active area (default `-z`, facing crystal `+z`).
    #[serde(default = "default_neg_z")]
    pub active_face: FaceAxis,
    /// Explicit world pose (used unless `attach_to_pcb_part` is set).
    #[serde(default)]
    pub pose: Pose3D,
    /// Optional PCB `refdes` to rigidly attach the SiPM onto (e.g. `"D_SIPM"`).
    /// When set, the SiPM package sits on that PCB part's side and rotates/moves with the PCB;
    /// `pose` acts as an additional local offset on top of the PCB part frame.
    #[serde(default)]
    pub attach_to_pcb_part: Option<String>,
}

/// Explicit mounting hole on a PCB (supplementing `doc.board.cutouts` `Hole` entries).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BoardMountingHoleSpec {
    pub id: String,
    pub center_mm: [f64; 2],
    pub diameter_mm: f64,
}

/// PCB assembly placement referencing a `detforge.pcb/v2` document.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PcbAssemblySpec {
    /// Unified `detforge.pcb/v2` document.
    pub doc: Value,
    /// Board pose in the shared assembly coordinate system (`[0,0,0]` = board bottom face at `z=0`).
    #[serde(default)]
    pub pose: Pose3D,
    /// Explicit exact heights `[mm]` by component `refdes` (overrides representative estimate).
    #[serde(default)]
    pub part_heights_mm: BTreeMap<String, f64>,
    /// Optional additional mounting holes in board-local XY `[mm]`.
    #[serde(default)]
    pub mounting_holes: Vec<BoardMountingHoleSpec>,
}

/// Opening shape on an enclosure wall.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case", deny_unknown_fields)]
pub enum OpeningShapeSpec {
    Rect { width_mm: f64, height_mm: f64 },
    Circle { diameter_mm: f64 },
}

/// Opening (connector cutout, cable hole, vent, window, etc.) on an enclosure wall.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OpeningSpec {
    pub id: String,
    pub wall: FaceAxis,
    /// Center in wall-local `(u, v)` `[mm]`: `±x` -> `(y, z)`, `±y` -> `(x, z)`, `±z` -> `(x, y)`.
    pub center_uv_mm: [f64; 2],
    pub shape: OpeningShapeSpec,
    #[serde(default)]
    pub purpose: Option<String>,
    /// Optional PCB connector `refdes` expected to align with this opening.
    #[serde(default)]
    pub connector_refdes: Option<String>,
}

/// Screw standoff / boss inside the enclosure.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StandoffSpec {
    pub id: String,
    /// Position in enclosure-local XY `[mm]`.
    pub position_xy_mm: [f64; 2],
    /// Standoff height `[mm]` rising inward from `base_face`.
    pub height_mm: f64,
    pub outer_diameter_mm: f64,
    pub hole_diameter_mm: f64,
    /// Inner enclosure wall the standoff rises from (`-z` floor or `+z` lid; default `-z`).
    #[serde(default = "default_neg_z")]
    pub base_face: FaceAxis,
    /// Optional explicit PCB mounting hole ID to check against.
    #[serde(default)]
    pub board_hole_id: Option<String>,
}

/// Enclosure definition: parametric box or user STL mesh.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case", deny_unknown_fields)]
pub enum EnclosureSpec {
    Parametric {
        /// Interior cavity dimensions `[x_mm, y_mm, z_mm]`.
        inner_size_mm: [f64; 3],
        /// Uniform wall thickness `[mm]` (`> 0`).
        wall_thickness_mm: f64,
        #[serde(default)]
        pose: Pose3D,
        #[serde(default)]
        standoffs: Vec<StandoffSpec>,
        #[serde(default)]
        openings: Vec<OpeningSpec>,
    },
    Stl {
        /// Base64-encoded ASCII or binary STL bytes.
        #[serde(default)]
        stl_base64: Option<String>,
        /// Raw ASCII STL text.
        #[serde(default)]
        stl_ascii: Option<String>,
        /// Workspace-relative `.stl` file path.
        #[serde(default)]
        path: Option<String>,
        /// Coordinate length unit (`mm|cm|m|um|in`, default `"mm"`).
        #[serde(default = "default_mm")]
        unit: String,
        #[serde(default)]
        pose: Pose3D,
        #[serde(default)]
        standoffs: Vec<StandoffSpec>,
        #[serde(default)]
        openings: Vec<OpeningSpec>,
    },
}

/// Connector alignment check target.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ConnectorSpec {
    pub part_refdes: String,
    #[serde(default)]
    pub opening_id: Option<String>,
    /// Connector mating exit axis in part-local frame (default `[1, 0, 0]`).
    #[serde(default)]
    pub axis_local: Option<[f64; 3]>,
    /// Connector cross-section `[width_mm, height_mm]` facing the opening; if omitted, derived
    /// from the part body (marked representative when the body height is representative).
    #[serde(default)]
    pub mating_size_mm: Option<[f64; 2]>,
    #[serde(default)]
    pub max_offset_mm: Option<f64>,
    #[serde(default)]
    pub max_angle_deg: Option<f64>,
    #[serde(default)]
    pub min_radial_clearance_mm: Option<f64>,
}

/// Tolerance & ray-scan options.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct CheckOptions {
    pub min_clearance_mm: f64,
    pub max_optical_offset_mm: f64,
    pub max_optical_tilt_deg: f64,
    pub max_hole_offset_mm: f64,
    pub max_hole_tilt_deg: f64,
    pub max_axial_seating_gap_mm: f64,
    #[serde(default = "default_ray_samples")]
    pub ray_samples_per_opening: usize,
    #[serde(default = "default_stl_sphere_rays")]
    pub stl_sphere_rays: usize,
    /// Also return the checked meshes (`geometry`) for a 3D view.
    pub include_geometry: bool,
}

impl Default for CheckOptions {
    fn default() -> Self {
        Self {
            min_clearance_mm: 0.2,
            max_optical_offset_mm: 0.25,
            max_optical_tilt_deg: 1.0,
            max_hole_offset_mm: 0.25,
            max_hole_tilt_deg: 1.5,
            max_axial_seating_gap_mm: 0.25,
            ray_samples_per_opening: default_ray_samples(),
            stl_sphere_rays: default_stl_sphere_rays(),
            include_geometry: false,
        }
    }
}

/// Top-level request for `POST /api/assembly/check`.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AssemblyCheckRequest {
    /// Optional `.dfproj.json` project to read scintillator/sensor geometry nodes from when
    /// `crystal` or `sipm` is omitted.
    #[serde(default)]
    pub project: Option<ProjectFile>,
    #[serde(default)]
    pub crystal: Option<CrystalSpec>,
    #[serde(default)]
    pub coupling: CouplingSpec,
    #[serde(default)]
    pub sipm: Option<SipmSpec>,
    #[serde(default)]
    pub pcb: Option<PcbAssemblySpec>,
    #[serde(default)]
    pub enclosure: Option<EnclosureSpec>,
    #[serde(default)]
    pub connectors: Vec<ConnectorSpec>,
    #[serde(default)]
    pub options: CheckOptions,
}

// ============================================================================
// Response DTOs
// ============================================================================

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct AssemblySummary {
    pub passed: bool,
    pub has_collisions: bool,
    pub has_direct_light_path: bool,
    pub optical_ok: bool,
    pub connectors_ok: bool,
    pub mounting_holes_ok: bool,
    pub uses_representative_dimensions: bool,
    pub representative_part_refdes: Vec<String>,
    pub skipped_parts_without_body: Vec<String>,
    /// Board cutouts that could not be cut into the 3D board (treated as solid; never `passed`).
    pub omitted_board_cutouts: Vec<String>,
    pub coordinate_frame: Text,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct BodyReport {
    pub id: String,
    pub category: String,
    pub source: String,
    pub is_representative: bool,
    pub measurement_basis: &'static str,
    pub measurement_label: Text,
    pub triangle_count: usize,
    pub bounds_min_mm: [f64; 3],
    pub bounds_max_mm: [f64; 3],
    pub volume_mm3: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct OpticalCouplingReport {
    pub status: &'static str,
    pub facing_opposite: bool,
    pub lateral_offset_mm: f64,
    pub offset_u_mm: f64,
    pub offset_v_mm: f64,
    pub tilt_deg: f64,
    pub gap_center_mm: f64,
    pub gap_min_mm: f64,
    pub gap_max_mm: f64,
    pub nominal_coupling_thickness_mm: f64,
    pub gap_error_mm: f64,
    pub coupling_kind: Option<String>,
    pub crystal_face_area_mm2: f64,
    pub sipm_active_area_mm2: f64,
    pub overlap_area_mm2: f64,
    pub overlap_pct_of_crystal: f64,
    pub overlap_pct_of_sipm: f64,
    pub crystal_overhang_area_mm2: f64,
    pub sipm_unused_area_mm2: f64,
    pub crystal_max_overhang_mm: f64,
    pub sipm_max_overhang_mm: f64,
    pub has_crystal_overhang: bool,
    pub has_sipm_overhang: bool,
    pub crystal_face_center_mm: [f64; 3],
    pub sipm_active_center_mm: [f64; 3],
    pub notes: Vec<Text>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ClearancePairReport {
    pub category: &'static str,
    pub item_a: String,
    pub item_b: String,
    pub colliding: bool,
    /// Signed clearance `[mm]`: positive = open gap, zero = touching, negative = `-penetration_mm`.
    pub clearance_mm: f64,
    /// Deepest sampled point of one body inside the other `[mm]` (lower bound of the true depth).
    pub penetration_mm: f64,
    /// Midpoint of closest points (or deepest penetration point) in assembly world coordinates `[mm]`.
    pub location_mm: [f64; 3],
    pub point_a_mm: [f64; 3],
    pub point_b_mm: [f64; 3],
    pub is_representative: bool,
    pub measurement_basis: &'static str,
    pub measurement_label: Text,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ClearancesReport {
    pub part_enclosure: Vec<ClearancePairReport>,
    pub part_crystal: Vec<ClearancePairReport>,
    /// Board against the enclosure walls (or the whole STL mesh).
    pub board_enclosure: Vec<ClearancePairReport>,
    /// Board against parametric standoffs; contact is intended and left out of `min_clearance`.
    pub board_standoff: Vec<ClearancePairReport>,
    pub board_crystal: Vec<ClearancePairReport>,
    pub crystal_enclosure: Vec<ClearancePairReport>,
    pub sipm_enclosure: Vec<ClearancePairReport>,
    pub min_clearance: Option<ClearancePairReport>,
    /// Smallest clearance computed strictly from non-representative (exact) bodies.
    pub min_clearance_exact_only: Option<ClearancePairReport>,
    pub collision_count: usize,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ConnectorAlignmentItem {
    pub part_refdes: String,
    pub opening_id: Option<String>,
    pub status: &'static str,
    pub offset_u_mm: Option<f64>,
    pub offset_v_mm: Option<f64>,
    pub radial_offset_mm: Option<f64>,
    pub angle_error_deg: Option<f64>,
    pub axial_distance_to_wall_mm: Option<f64>,
    pub opening_clearance_mm: Option<f64>,
    pub fits_through_opening: bool,
    pub location_mm: [f64; 3],
    pub is_representative: bool,
    pub measurement_basis: &'static str,
    pub measurement_label: Text,
    pub message: Text,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct MountingHoleAlignmentItem {
    pub standoff_id: String,
    pub board_hole_id: Option<String>,
    pub status: &'static str,
    pub axis_offset_mm: Option<f64>,
    pub axis_angle_deg: Option<f64>,
    pub axial_gap_mm: Option<f64>,
    pub standoff_hole_diameter_mm: f64,
    pub standoff_outer_diameter_mm: f64,
    pub board_hole_diameter_mm: Option<f64>,
    pub screw_clearance_mm: Option<f64>,
    pub standoff_top_mm: [f64; 3],
    pub board_hole_center_mm: Option<[f64; 3]>,
    pub message: Text,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct MountingHoleAlignmentReport {
    pub items: Vec<MountingHoleAlignmentItem>,
    pub unmatched_board_holes: Vec<String>,
    pub unmatched_standoffs: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct DirectLightRayHit {
    pub opening_id: String,
    pub target: &'static str,
    pub entry_point_mm: [f64; 3],
    pub target_point_mm: [f64; 3],
    pub distance_mm: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct LightPathReport {
    /// `"direct_path_found"` or `"no_direct_path_found"`.
    pub verdict: &'static str,
    /// Honest TR/EN verdict — NEVER says "ışık geçirmez" / "light-tight".
    pub verdict_text: Text,
    pub model_scope: &'static str,
    pub reflections_modeled: bool,
    pub material_transmittance_modeled: bool,
    pub rays_tested: usize,
    pub direct_paths_found: usize,
    pub crystal_direct_paths: usize,
    pub sipm_direct_paths: usize,
    /// Rays blocked exclusively by a representative-height part body (not by walls or PCB).
    pub shadowed_only_by_representative_parts: usize,
    pub direct_paths: Vec<DirectLightRayHit>,
    pub limitation_note: Text,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct AssemblyCheckResponse {
    pub schema: &'static str,
    pub summary: AssemblySummary,
    pub optical_coupling: Option<OpticalCouplingReport>,
    pub clearances: ClearancesReport,
    pub connector_alignment: Vec<ConnectorAlignmentItem>,
    pub mounting_hole_alignment: MountingHoleAlignmentReport,
    pub light_path: Option<LightPathReport>,
    pub bodies: Vec<BodyReport>,
    pub notes: Vec<Text>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub geometry: Option<export::AssemblyGeometry>,
}

// ============================================================================
// Vector math helpers (pure 3D / 2D Euclidean operations)
// ============================================================================

fn add3(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}

fn sub3(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

fn scale3(a: [f64; 3], s: f64) -> [f64; 3] {
    [a[0] * s, a[1] * s, a[2] * s]
}

fn dot3(a: [f64; 3], b: [f64; 3]) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn cross3(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

fn norm3(a: [f64; 3]) -> f64 {
    dot3(a, a).sqrt()
}

fn normalize3(a: [f64; 3]) -> Option<[f64; 3]> {
    let n = norm3(a);
    if n.is_finite() && n > 1e-12 {
        Some([a[0] / n, a[1] / n, a[2] / n])
    } else {
        None
    }
}

fn dist2_3(a: [f64; 3], b: [f64; 3]) -> f64 {
    let d = sub3(a, b);
    dot3(d, d)
}

fn mid3(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [
        0.5 * (a[0] + b[0]),
        0.5 * (a[1] + b[1]),
        0.5 * (a[2] + b[2]),
    ]
}

fn r6(v: f64) -> f64 {
    if v.abs() < 1e-12 {
        0.0
    } else {
        (v * 1e6).round() / 1e6
    }
}

fn r6_3(p: [f64; 3]) -> [f64; 3] {
    [r6(p[0]), r6(p[1]), r6(p[2])]
}

fn check_pos(field: &str, v: f64) -> Result<f64, ApiError> {
    if v.is_finite() && v > 0.0 {
        Ok(v)
    } else {
        Err(invalid(
            field,
            format!("sonlu ve 0'dan büyük olmalı (verilen: {v})."),
            format!("must be finite and > 0 (got {v})."),
        ))
    }
}

fn check_nonneg(field: &str, v: f64) -> Result<f64, ApiError> {
    if v.is_finite() && v >= 0.0 {
        Ok(v)
    } else {
        Err(invalid(
            field,
            format!("sonlu ve >= 0 olmalı (verilen: {v})."),
            format!("must be finite and >= 0 (got {v})."),
        ))
    }
}

// ============================================================================
// Exact 2D convex polygon intersection (Sutherland-Hodgman) & overhang
// ============================================================================

fn poly_signed_area_2d(pts: &[[f64; 2]]) -> f64 {
    if pts.len() < 3 {
        return 0.0;
    }
    let mut sum = 0.0;
    for i in 0..pts.len() {
        let a = pts[i];
        let b = pts[(i + 1) % pts.len()];
        sum += a[0] * b[1] - b[0] * a[1];
    }
    0.5 * sum
}

fn ensure_ccw_2d(mut pts: Vec<[f64; 2]>) -> Vec<[f64; 2]> {
    if poly_signed_area_2d(&pts) < 0.0 {
        pts.reverse();
    }
    pts
}

fn clip_convex_polygon_2d(subject: &[[f64; 2]], clip_ccw: &[[f64; 2]]) -> Vec<[f64; 2]> {
    let mut output = subject.to_vec();
    let n = clip_ccw.len();
    if output.len() < 3 || n < 3 {
        return Vec::new();
    }
    for i in 0..n {
        let cp1 = clip_ccw[i];
        let cp2 = clip_ccw[(i + 1) % n];
        let edge = [cp2[0] - cp1[0], cp2[1] - cp1[1]];
        let input = output;
        output = Vec::new();
        if input.is_empty() {
            break;
        }
        let inside = |p: [f64; 2]| -> bool {
            edge[0] * (p[1] - cp1[1]) - edge[1] * (p[0] - cp1[0]) >= -1e-12
        };
        let intersect = |s: [f64; 2], e: [f64; 2]| -> [f64; 2] {
            let ds = edge[0] * (s[1] - cp1[1]) - edge[1] * (s[0] - cp1[0]);
            let de = edge[0] * (e[1] - cp1[1]) - edge[1] * (e[0] - cp1[0]);
            let denom = ds - de;
            if denom.abs() <= 1e-15 {
                s
            } else {
                let t = (ds / denom).clamp(0.0, 1.0);
                [s[0] + t * (e[0] - s[0]), s[1] + t * (e[1] - s[1])]
            }
        };

        let mut s = *input.last().unwrap();
        for &e in &input {
            let s_in = inside(s);
            let e_in = inside(e);
            if e_in {
                if !s_in {
                    output.push(intersect(s, e));
                }
                output.push(e);
            } else if s_in {
                output.push(intersect(s, e));
            }
            s = e;
        }
    }
    output
}

fn point_inside_convex_ccw_2d(p: [f64; 2], poly_ccw: &[[f64; 2]]) -> bool {
    let n = poly_ccw.len();
    for i in 0..n {
        let a = poly_ccw[i];
        let b = poly_ccw[(i + 1) % n];
        let cross = (b[0] - a[0]) * (p[1] - a[1]) - (b[1] - a[1]) * (p[0] - a[0]);
        if cross < -1e-11 {
            return false;
        }
    }
    true
}

fn point_to_segment_dist_2d(p: [f64; 2], a: [f64; 2], b: [f64; 2]) -> f64 {
    let ab = [b[0] - a[0], b[1] - a[1]];
    let len2 = ab[0] * ab[0] + ab[1] * ab[1];
    if len2 <= 1e-24 {
        return (p[0] - a[0]).hypot(p[1] - a[1]);
    }
    let t = (((p[0] - a[0]) * ab[0] + (p[1] - a[1]) * ab[1]) / len2).clamp(0.0, 1.0);
    let q = [a[0] + t * ab[0], a[1] + t * ab[1]];
    (p[0] - q[0]).hypot(p[1] - q[1])
}

/// Exact maximum distance by which convex `subject` overhangs outside convex `clip_ccw`.
fn max_overhang_mm_2d(subject: &[[f64; 2]], clip_ccw: &[[f64; 2]]) -> f64 {
    let n = clip_ccw.len();
    if subject.is_empty() || n < 3 {
        return 0.0;
    }
    let mut best = 0.0_f64;
    for &p in subject {
        if point_inside_convex_ccw_2d(p, clip_ccw) {
            continue;
        }
        let mut d_min = f64::INFINITY;
        for i in 0..n {
            let d = point_to_segment_dist_2d(p, clip_ccw[i], clip_ccw[(i + 1) % n]);
            if d < d_min {
                d_min = d;
            }
        }
        if d_min.is_finite() && d_min > best {
            best = d_min;
        }
    }
    best
}

// ============================================================================
// Exact 3D triangle primitives, AABB-BVH, mesh distance, collision, raycast
// ============================================================================

#[derive(Debug, Clone, Copy)]
struct Aabb {
    min: [f64; 3],
    max: [f64; 3],
}

impl Aabb {
    fn from_tri(v0: [f64; 3], v1: [f64; 3], v2: [f64; 3]) -> Self {
        Self {
            min: [
                v0[0].min(v1[0]).min(v2[0]),
                v0[1].min(v1[1]).min(v2[1]),
                v0[2].min(v1[2]).min(v2[2]),
            ],
            max: [
                v0[0].max(v1[0]).max(v2[0]),
                v0[1].max(v1[1]).max(v2[1]),
                v0[2].max(v1[2]).max(v2[2]),
            ],
        }
    }

    fn union(self, other: Self) -> Self {
        Self {
            min: [
                self.min[0].min(other.min[0]),
                self.min[1].min(other.min[1]),
                self.min[2].min(other.min[2]),
            ],
            max: [
                self.max[0].max(other.max[0]),
                self.max[1].max(other.max[1]),
                self.max[2].max(other.max[2]),
            ],
        }
    }

    fn centroid(self) -> [f64; 3] {
        mid3(self.min, self.max)
    }

    fn overlaps(self, other: Self, pad: f64) -> bool {
        self.min[0] <= other.max[0] + pad
            && self.max[0] + pad >= other.min[0]
            && self.min[1] <= other.max[1] + pad
            && self.max[1] + pad >= other.min[1]
            && self.min[2] <= other.max[2] + pad
            && self.max[2] + pad >= other.min[2]
    }

    fn dist_sq_to_point(self, p: [f64; 3]) -> f64 {
        let mut s = 0.0;
        for k in 0..3 {
            let v = if p[k] < self.min[k] {
                self.min[k] - p[k]
            } else if p[k] > self.max[k] {
                p[k] - self.max[k]
            } else {
                0.0
            };
            s += v * v;
        }
        s
    }

    fn dist_sq_to_aabb(self, other: Self) -> f64 {
        let mut s = 0.0;
        for k in 0..3 {
            let v = if self.max[k] < other.min[k] {
                other.min[k] - self.max[k]
            } else if other.max[k] < self.min[k] {
                self.min[k] - other.max[k]
            } else {
                0.0
            };
            s += v * v;
        }
        s
    }

    fn ray_intersects(self, orig: [f64; 3], inv_dir: [f64; 3], t_min: f64, t_max: f64) -> bool {
        let mut t0 = t_min;
        let mut t1 = t_max;
        for k in 0..3 {
            let a = (self.min[k] - orig[k]) * inv_dir[k];
            let b = (self.max[k] - orig[k]) * inv_dir[k];
            let lo = a.min(b);
            let hi = a.max(b);
            if lo.is_finite() {
                t0 = t0.max(lo);
            }
            if hi.is_finite() {
                t1 = t1.min(hi);
            }
            if t1 < t0 {
                return false;
            }
        }
        true
    }
}

#[derive(Debug, Clone, Copy)]
struct TriEntry {
    v0: [f64; 3],
    v1: [f64; 3],
    v2: [f64; 3],
    aabb: Aabb,
    centroid: [f64; 3],
}

#[derive(Debug, Clone)]
enum BvhNode {
    Leaf {
        aabb: Aabb,
        start: usize,
        count: usize,
    },
    Internal {
        aabb: Aabb,
        left: usize,
        right: usize,
    },
}

impl BvhNode {
    fn aabb(&self) -> Aabb {
        match *self {
            Self::Leaf { aabb, .. } | Self::Internal { aabb, .. } => aabb,
        }
    }
}

#[derive(Debug, Clone)]
struct MeshBvh {
    tris: Vec<TriEntry>,
    nodes: Vec<BvhNode>,
}

impl MeshBvh {
    fn build(mesh: &TriMesh) -> Self {
        let mut tris: Vec<TriEntry> = mesh
            .triangles
            .iter()
            .map(|&[i0, i1, i2]| {
                let v0 = mesh.vertices[i0];
                let v1 = mesh.vertices[i1];
                let v2 = mesh.vertices[i2];
                let aabb = Aabb::from_tri(v0, v1, v2);
                TriEntry {
                    v0,
                    v1,
                    v2,
                    aabb,
                    centroid: aabb.centroid(),
                }
            })
            .collect();
        let mut nodes = Vec::new();
        if !tris.is_empty() {
            let len = tris.len();
            Self::build_node(&mut tris, &mut nodes, 0, len);
        }
        Self { tris, nodes }
    }

    fn build_node(
        tris: &mut [TriEntry],
        nodes: &mut Vec<BvhNode>,
        start: usize,
        end: usize,
    ) -> usize {
        let mut aabb = tris[start].aabb;
        let mut cmin = tris[start].centroid;
        let mut cmax = tris[start].centroid;
        for t in &tris[start + 1..end] {
            aabb = aabb.union(t.aabb);
            for k in 0..3 {
                cmin[k] = cmin[k].min(t.centroid[k]);
                cmax[k] = cmax[k].max(t.centroid[k]);
            }
        }
        let count = end - start;
        let idx = nodes.len();
        if count <= 8 {
            nodes.push(BvhNode::Leaf { aabb, start, count });
            return idx;
        }
        let ext = [cmax[0] - cmin[0], cmax[1] - cmin[1], cmax[2] - cmin[2]];
        let axis = if ext[0] >= ext[1] && ext[0] >= ext[2] {
            0
        } else if ext[1] >= ext[2] {
            1
        } else {
            2
        };
        if ext[axis] <= 1e-12 {
            nodes.push(BvhNode::Leaf { aabb, start, count });
            return idx;
        }
        let mid = start + count / 2;
        tris[start..end].select_nth_unstable_by(mid - start, |a, b| {
            a.centroid[axis].total_cmp(&b.centroid[axis])
        });
        nodes.push(BvhNode::Leaf {
            aabb,
            start: 0,
            count: 0,
        });
        let left = Self::build_node(tris, nodes, start, mid);
        let right = Self::build_node(tris, nodes, mid, end);
        nodes[idx] = BvhNode::Internal { aabb, left, right };
        idx
    }

    fn root_aabb(&self) -> Option<Aabb> {
        self.nodes.first().map(BvhNode::aabb)
    }

    fn closest_point(&self, p: [f64; 3]) -> Option<(f64, [f64; 3])> {
        if self.nodes.is_empty() {
            return None;
        }
        let mut best_d2 = f64::INFINITY;
        let mut best_q = p;
        let mut stack = vec![0usize];
        while let Some(ni) = stack.pop() {
            match self.nodes[ni] {
                BvhNode::Leaf { aabb, start, count } => {
                    if aabb.dist_sq_to_point(p) >= best_d2 {
                        continue;
                    }
                    for t in &self.tris[start..start + count] {
                        if t.aabb.dist_sq_to_point(p) >= best_d2 {
                            continue;
                        }
                        let q = closest_point_on_triangle(p, t.v0, t.v1, t.v2);
                        let d2 = dist2_3(p, q);
                        if d2 < best_d2 {
                            best_d2 = d2;
                            best_q = q;
                        }
                    }
                }
                BvhNode::Internal { aabb, left, right } => {
                    if aabb.dist_sq_to_point(p) >= best_d2 {
                        continue;
                    }
                    let dl = self.nodes[left].aabb().dist_sq_to_point(p);
                    let dr = self.nodes[right].aabb().dist_sq_to_point(p);
                    if dl < dr {
                        if dr < best_d2 {
                            stack.push(right);
                        }
                        if dl < best_d2 {
                            stack.push(left);
                        }
                    } else {
                        if dl < best_d2 {
                            stack.push(left);
                        }
                        if dr < best_d2 {
                            stack.push(right);
                        }
                    }
                }
            }
        }
        Some((best_d2.sqrt(), best_q))
    }

    fn ray_hit(&self, orig: [f64; 3], dir: [f64; 3], t_min: f64, t_max: f64) -> Option<f64> {
        if self.nodes.is_empty() {
            return None;
        }
        let inv_dir = [
            if dir[0].abs() > 1e-30 {
                1.0 / dir[0]
            } else {
                f64::INFINITY
            },
            if dir[1].abs() > 1e-30 {
                1.0 / dir[1]
            } else {
                f64::INFINITY
            },
            if dir[2].abs() > 1e-30 {
                1.0 / dir[2]
            } else {
                f64::INFINITY
            },
        ];
        let mut best_t = t_max;
        let mut hit = false;
        let mut stack = vec![0usize];
        while let Some(ni) = stack.pop() {
            match self.nodes[ni] {
                BvhNode::Leaf { aabb, start, count } => {
                    if !aabb.ray_intersects(orig, inv_dir, t_min, best_t) {
                        continue;
                    }
                    for t in &self.tris[start..start + count] {
                        if let Some(th) =
                            ray_triangle_moller_trumbore(orig, dir, t.v0, t.v1, t.v2, t_min, best_t)
                        {
                            best_t = th;
                            hit = true;
                        }
                    }
                }
                BvhNode::Internal { aabb, left, right } => {
                    if !aabb.ray_intersects(orig, inv_dir, t_min, best_t) {
                        continue;
                    }
                    stack.push(right);
                    stack.push(left);
                }
            }
        }
        hit.then_some(best_t)
    }
}

/// Exact closest point on 3D line segment `(a, b)` to point `p`.
fn closest_point_on_segment(p: [f64; 3], a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    let ab = sub3(b, a);
    let len2 = dot3(ab, ab);
    if !len2.is_finite() || len2 <= 0.0 {
        return a;
    }
    let t = (dot3(sub3(p, a), ab) / len2).clamp(0.0, 1.0);
    if !t.is_finite() {
        return a;
    }
    add3(a, scale3(ab, t))
}

/// Closest point to `p` on the three edges of triangle `(a, b, c)` (exact for degenerate
/// triangles with zero-length edges or collinear vertices).
fn closest_point_on_tri_edges(p: [f64; 3], a: [f64; 3], b: [f64; 3], c: [f64; 3]) -> [f64; 3] {
    let q_ab = closest_point_on_segment(p, a, b);
    let q_bc = closest_point_on_segment(p, b, c);
    let q_ca = closest_point_on_segment(p, c, a);
    let d_ab = dist2_3(p, q_ab);
    let d_bc = dist2_3(p, q_bc);
    let d_ca = dist2_3(p, q_ca);
    if d_ab <= d_bc && d_ab <= d_ca {
        q_ab
    } else if d_bc <= d_ca {
        q_bc
    } else {
        q_ca
    }
}

/// Exact closest point on triangle `(a, b, c)` to point `p` (Ericson, RTCD §5.1.5),
/// falling back to the boundary edges for degenerate triangles or vanishing denominators.
fn closest_point_on_triangle(p: [f64; 3], a: [f64; 3], b: [f64; 3], c: [f64; 3]) -> [f64; 3] {
    let ab = sub3(b, a);
    let ac = sub3(c, a);
    let bc = sub3(c, b);
    let max_e2 = dot3(ab, ab).max(dot3(ac, ac)).max(dot3(bc, bc));
    if !max_e2.is_finite() || max_e2 <= 0.0 {
        return a;
    }
    let twice_area = norm3(cross3(ab, ac));
    if !twice_area.is_finite() || twice_area <= 1e-12 * max_e2 {
        return closest_point_on_tri_edges(p, a, b, c);
    }

    let ap = sub3(p, a);
    let d1 = dot3(ab, ap);
    let d2 = dot3(ac, ap);
    if d1 <= 0.0 && d2 <= 0.0 {
        return a;
    }
    let bp = sub3(p, b);
    let d3 = dot3(ab, bp);
    let d4 = dot3(ac, bp);
    if d3 >= 0.0 && d4 <= d3 {
        return b;
    }
    let vc = d1 * d4 - d3 * d2;
    if vc <= 0.0 && d1 >= 0.0 && d3 <= 0.0 {
        let denom = d1 - d3;
        if !denom.is_finite() || denom <= 0.0 {
            return closest_point_on_tri_edges(p, a, b, c);
        }
        let v = (d1 / denom).clamp(0.0, 1.0);
        return add3(a, scale3(ab, v));
    }
    let cp = sub3(p, c);
    let d5 = dot3(ab, cp);
    let d6 = dot3(ac, cp);
    if d6 >= 0.0 && d5 <= d6 {
        return c;
    }
    let vb = d5 * d2 - d1 * d6;
    if vb <= 0.0 && d2 >= 0.0 && d6 <= 0.0 {
        let denom = d2 - d6;
        if !denom.is_finite() || denom <= 0.0 {
            return closest_point_on_tri_edges(p, a, b, c);
        }
        let w = (d2 / denom).clamp(0.0, 1.0);
        return add3(a, scale3(ac, w));
    }
    let va = d3 * d6 - d5 * d4;
    if va <= 0.0 && (d4 - d3) >= 0.0 && (d5 - d6) >= 0.0 {
        let num = d4 - d3;
        let denom = num + (d5 - d6);
        if !denom.is_finite() || denom <= 0.0 {
            return closest_point_on_tri_edges(p, a, b, c);
        }
        let w = (num / denom).clamp(0.0, 1.0);
        return add3(b, scale3(bc, w));
    }
    let sum = va + vb + vc;
    if !sum.is_finite() || sum <= 0.0 {
        return closest_point_on_tri_edges(p, a, b, c);
    }
    let v = vb / sum;
    let w = vc / sum;
    if !v.is_finite() || !w.is_finite() || v < 0.0 || w < 0.0 || v + w > 1.0 + 1e-12 {
        return closest_point_on_tri_edges(p, a, b, c);
    }
    add3(a, add3(scale3(ab, v), scale3(ac, w)))
}

/// Exact closest pair of points between line segments `p1-q1` and `p2-q2` (Ericson, RTCD §5.1.9).
fn closest_points_segments(
    p1: [f64; 3],
    q1: [f64; 3],
    p2: [f64; 3],
    q2: [f64; 3],
) -> ([f64; 3], [f64; 3], f64) {
    let d1 = sub3(q1, p1);
    let d2 = sub3(q2, p2);
    let r = sub3(p1, p2);
    let a = dot3(d1, d1);
    let e = dot3(d2, d2);
    let f = dot3(d2, r);
    let (s, t) = if a <= 1e-24 && e <= 1e-24 {
        (0.0, 0.0)
    } else if a <= 1e-24 {
        (0.0, (f / e).clamp(0.0, 1.0))
    } else {
        let c = dot3(d1, r);
        if e <= 1e-24 {
            ((-c / a).clamp(0.0, 1.0), 0.0)
        } else {
            let b = dot3(d1, d2);
            let denom = a * e - b * b;
            let mut s = if denom.abs() > 1e-24 {
                ((b * f - c * e) / denom).clamp(0.0, 1.0)
            } else {
                0.0
            };
            let mut t = (b * s + f) / e;
            if t < 0.0 {
                t = 0.0;
                s = (-c / a).clamp(0.0, 1.0);
            } else if t > 1.0 {
                t = 1.0;
                s = ((b - c) / a).clamp(0.0, 1.0);
            }
            (s, t)
        }
    };
    let c1 = add3(p1, scale3(d1, s));
    let c2 = add3(p2, scale3(d2, t));
    (c1, c2, dist2_3(c1, c2))
}

/// Exact minimum Euclidean distance squared and witness points between two 3D triangles.
fn triangle_triangle_closest(ta: &TriEntry, tb: &TriEntry) -> (f64, [f64; 3], [f64; 3]) {
    let va = [ta.v0, ta.v1, ta.v2];
    let vb = [tb.v0, tb.v1, tb.v2];
    let mut best_d2 = f64::INFINITY;
    let mut best_pa = ta.v0;
    let mut best_pb = tb.v0;

    for &pa in &va {
        let pb = closest_point_on_triangle(pa, tb.v0, tb.v1, tb.v2);
        let d2 = dist2_3(pa, pb);
        if d2 < best_d2 {
            best_d2 = d2;
            best_pa = pa;
            best_pb = pb;
        }
    }
    for &pb in &vb {
        let pa = closest_point_on_triangle(pb, ta.v0, ta.v1, ta.v2);
        let d2 = dist2_3(pa, pb);
        if d2 < best_d2 {
            best_d2 = d2;
            best_pa = pa;
            best_pb = pb;
        }
    }
    let edges_a = [(va[0], va[1]), (va[1], va[2]), (va[2], va[0])];
    let edges_b = [(vb[0], vb[1]), (vb[1], vb[2]), (vb[2], vb[0])];
    for &(a0, a1) in &edges_a {
        for &(b0, b1) in &edges_b {
            let (pa, pb, d2) = closest_points_segments(a0, a1, b0, b1);
            if d2 < best_d2 {
                best_d2 = d2;
                best_pa = pa;
                best_pb = pb;
            }
        }
    }
    (best_d2, best_pa, best_pb)
}

/// Möller-Trumbore ray-triangle intersection on `t in [t_min, t_max]`.
fn ray_triangle_moller_trumbore(
    orig: [f64; 3],
    dir: [f64; 3],
    v0: [f64; 3],
    v1: [f64; 3],
    v2: [f64; 3],
    t_min: f64,
    t_max: f64,
) -> Option<f64> {
    let e1 = sub3(v1, v0);
    let e2 = sub3(v2, v0);
    let pvec = cross3(dir, e2);
    let det = dot3(e1, pvec);
    if det.abs() < 1e-15 {
        return None;
    }
    let inv_det = 1.0 / det;
    let tvec = sub3(orig, v0);
    let u = dot3(tvec, pvec) * inv_det;
    if !(-1e-9..=1.0 + 1e-9).contains(&u) {
        return None;
    }
    let qvec = cross3(tvec, e1);
    let v = dot3(dir, qvec) * inv_det;
    if v < -1e-9 || u + v > 1.0 + 1e-9 {
        return None;
    }
    let t = dot3(e2, qvec) * inv_det;
    if (t_min..=t_max).contains(&t) {
        Some(t)
    } else {
        None
    }
}

/// Checks if segment `(p0, p1)` strictly pierces triangle `(v0, v1, v2)` (endpoints on strictly
/// opposite sides of the triangle plane, intersection inside the triangle). The flag is `true` when
/// the hit is away from the triangle's edges: only then is it a certain surface crossing. A hit on
/// an edge also occurs when two solids merely touch.
fn segment_pierces_triangle(
    p0: [f64; 3],
    p1: [f64; 3],
    v0: [f64; 3],
    v1: [f64; 3],
    v2: [f64; 3],
) -> Option<([f64; 3], bool)> {
    let e1 = sub3(v1, v0);
    let e2 = sub3(v2, v0);
    let n = cross3(e1, e2);
    let n_len = norm3(n);
    if n_len < 1e-14 {
        return None;
    }
    let d0 = dot3(sub3(p0, v0), n) / n_len;
    let d1 = dot3(sub3(p1, v0), n) / n_len;
    // Strictly opposite sides beyond touch tolerance
    if !((d0 > TOUCH_EPS_MM && d1 < -TOUCH_EPS_MM) || (d0 < -TOUCH_EPS_MM && d1 > TOUCH_EPS_MM)) {
        return None;
    }
    let dir = sub3(p1, p0);
    let hit = ray_triangle_moller_trumbore(p0, dir, v0, v1, v2, 1e-7, 1.0 - 1e-7)?;
    let q = add3(p0, scale3(dir, hit));
    let strict = [(v0, v1), (v1, v2), (v2, v0)]
        .iter()
        .all(|&(a, b)| closest_points_segments(q, q, a, b).2 > TOUCH_EPS_MM * TOUCH_EPS_MM);
    Some((q, strict))
}

/// Exact minimum surface distance between two BVHs via branch-and-bound.
fn bvh_min_distance(a: &MeshBvh, b: &MeshBvh) -> Option<(f64, [f64; 3], [f64; 3])> {
    if a.nodes.is_empty() || b.nodes.is_empty() {
        return None;
    }
    let mut best_d2 = f64::INFINITY;
    let mut best_pa = a.tris[0].v0;
    let mut best_pb = b.tris[0].v0;
    let mut stack = vec![(0usize, 0usize)];

    while let Some((na, nb)) = stack.pop() {
        let aabb_a = a.nodes[na].aabb();
        let aabb_b = b.nodes[nb].aabb();
        if aabb_a.dist_sq_to_aabb(aabb_b) >= best_d2 {
            continue;
        }
        match (&a.nodes[na], &b.nodes[nb]) {
            (
                BvhNode::Leaf {
                    start: sa,
                    count: ca,
                    ..
                },
                BvhNode::Leaf {
                    start: sb,
                    count: cb,
                    ..
                },
            ) => {
                for ta in &a.tris[*sa..*sa + *ca] {
                    if ta.aabb.dist_sq_to_aabb(aabb_b) >= best_d2 {
                        continue;
                    }
                    for tb in &b.tris[*sb..*sb + *cb] {
                        if ta.aabb.dist_sq_to_aabb(tb.aabb) >= best_d2 {
                            continue;
                        }
                        let (d2, pa, pb) = triangle_triangle_closest(ta, tb);
                        if d2 < best_d2 {
                            best_d2 = d2;
                            best_pa = pa;
                            best_pb = pb;
                        }
                    }
                }
            }
            (BvhNode::Leaf { .. }, BvhNode::Internal { left, right, .. }) => {
                let dl = aabb_a.dist_sq_to_aabb(b.nodes[*left].aabb());
                let dr = aabb_a.dist_sq_to_aabb(b.nodes[*right].aabb());
                if dl < dr {
                    if dr < best_d2 {
                        stack.push((na, *right));
                    }
                    if dl < best_d2 {
                        stack.push((na, *left));
                    }
                } else {
                    if dl < best_d2 {
                        stack.push((na, *left));
                    }
                    if dr < best_d2 {
                        stack.push((na, *right));
                    }
                }
            }
            (BvhNode::Internal { left, right, .. }, BvhNode::Leaf { .. }) => {
                let dl = a.nodes[*left].aabb().dist_sq_to_aabb(aabb_b);
                let dr = a.nodes[*right].aabb().dist_sq_to_aabb(aabb_b);
                if dl < dr {
                    if dr < best_d2 {
                        stack.push((*right, nb));
                    }
                    if dl < best_d2 {
                        stack.push((*left, nb));
                    }
                } else {
                    if dl < best_d2 {
                        stack.push((*left, nb));
                    }
                    if dr < best_d2 {
                        stack.push((*right, nb));
                    }
                }
            }
            (
                BvhNode::Internal {
                    left: la,
                    right: ra,
                    ..
                },
                BvhNode::Internal {
                    left: lb,
                    right: rb,
                    ..
                },
            ) => {
                let mut pairs = [
                    (
                        *la,
                        *lb,
                        a.nodes[*la].aabb().dist_sq_to_aabb(b.nodes[*lb].aabb()),
                    ),
                    (
                        *la,
                        *rb,
                        a.nodes[*la].aabb().dist_sq_to_aabb(b.nodes[*rb].aabb()),
                    ),
                    (
                        *ra,
                        *lb,
                        a.nodes[*ra].aabb().dist_sq_to_aabb(b.nodes[*lb].aabb()),
                    ),
                    (
                        *ra,
                        *rb,
                        a.nodes[*ra].aabb().dist_sq_to_aabb(b.nodes[*rb].aabb()),
                    ),
                ];
                pairs.sort_by(|x, y| y.2.total_cmp(&x.2));
                for (ia, ib, d) in pairs {
                    if d < best_d2 {
                        stack.push((ia, ib));
                    }
                }
            }
        }
    }
    Some((best_d2.sqrt(), best_pa, best_pb))
}

/// Collects edge/face intersection points between two BVHs (see [`segment_pierces_triangle`]).
fn collect_piercing_points(a: &MeshBvh, b: &MeshBvh) -> Vec<([f64; 3], bool)> {
    let mut pts = Vec::new();
    if a.nodes.is_empty() || b.nodes.is_empty() {
        return pts;
    }
    let mut stack = vec![(0usize, 0usize)];
    while let Some((na, nb)) = stack.pop() {
        let aabb_a = a.nodes[na].aabb();
        let aabb_b = b.nodes[nb].aabb();
        if !aabb_a.overlaps(aabb_b, TOUCH_EPS_MM) {
            continue;
        }
        match (&a.nodes[na], &b.nodes[nb]) {
            (
                BvhNode::Leaf {
                    start: sa,
                    count: ca,
                    ..
                },
                BvhNode::Leaf {
                    start: sb,
                    count: cb,
                    ..
                },
            ) => {
                for ta in &a.tris[*sa..*sa + *ca] {
                    if !ta.aabb.overlaps(aabb_b, TOUCH_EPS_MM) {
                        continue;
                    }
                    let edges_a = [(ta.v0, ta.v1), (ta.v1, ta.v2), (ta.v2, ta.v0)];
                    for tb in &b.tris[*sb..*sb + *cb] {
                        if !ta.aabb.overlaps(tb.aabb, TOUCH_EPS_MM) {
                            continue;
                        }
                        for &(p0, p1) in &edges_a {
                            if let Some(q) = segment_pierces_triangle(p0, p1, tb.v0, tb.v1, tb.v2) {
                                pts.push(q);
                            }
                        }
                        let edges_b = [(tb.v0, tb.v1), (tb.v1, tb.v2), (tb.v2, tb.v0)];
                        for &(p0, p1) in &edges_b {
                            if let Some(q) = segment_pierces_triangle(p0, p1, ta.v0, ta.v1, ta.v2) {
                                pts.push(q);
                            }
                        }
                    }
                }
            }
            (BvhNode::Leaf { .. }, BvhNode::Internal { left, right, .. }) => {
                stack.push((na, *right));
                stack.push((na, *left));
            }
            (BvhNode::Internal { left, right, .. }, BvhNode::Leaf { .. }) => {
                stack.push((*right, nb));
                stack.push((*left, nb));
            }
            (
                BvhNode::Internal {
                    left: la,
                    right: ra,
                    ..
                },
                BvhNode::Internal {
                    left: lb,
                    right: rb,
                    ..
                },
            ) => {
                stack.push((*ra, *rb));
                stack.push((*ra, *lb));
                stack.push((*la, *rb));
                stack.push((*la, *lb));
            }
        }
    }
    pts
}

// ============================================================================
// Solid body wrapper (mesh + BVH + provenance / representative flag)
// ============================================================================

#[derive(Debug, Clone)]
struct SolidBody {
    id: String,
    category: String,
    source: String,
    is_representative: bool,
    mesh: TriMesh,
    bvh: MeshBvh,
    bounds_min: [f64; 3],
    bounds_max: [f64; 3],
    volume_mm3: f64,
}

impl SolidBody {
    fn new(
        id: impl Into<String>,
        category: impl Into<String>,
        source: impl Into<String>,
        is_representative: bool,
        mesh: TriMesh,
    ) -> Self {
        let bvh = MeshBvh::build(&mesh);
        let (bounds_min, bounds_max) = mesh.bounds_mm();
        let volume_mm3 = mesh.signed_volume_mm3().abs();
        Self {
            id: id.into(),
            category: category.into(),
            source: source.into(),
            is_representative,
            mesh,
            bvh,
            bounds_min,
            bounds_max,
            volume_mm3,
        }
    }

    fn to_report(&self) -> BodyReport {
        BodyReport {
            id: self.id.clone(),
            category: self.category.clone(),
            source: self.source.clone(),
            is_representative: self.is_representative,
            measurement_basis: if self.is_representative {
                "representative"
            } else {
                "exact"
            },
            measurement_label: measurement_label(self.is_representative),
            triangle_count: self.mesh.triangles.len(),
            bounds_min_mm: r6_3(self.bounds_min),
            bounds_max_mm: r6_3(self.bounds_max),
            volume_mm3: r6(self.volume_mm3),
        }
    }
}

fn measurement_label(is_representative: bool) -> Text {
    if is_representative {
        text(
            "temsilî ölçü (tahmini gövde ölçüsü — kesin mekanik sonuç değildir)",
            "representative dimension (estimated body size — not an exact measurement)",
        )
    } else {
        text("kesin ölçü", "exact dimension")
    }
}

/// Deepest sampled point of one solid inside the other.
struct Deepest {
    depth: f64,
    pa: [f64; 3],
    pb: [f64; 3],
}

impl Deepest {
    /// `pts` must belong to the other body; `a_in_b` tells which side of the pair they are on.
    fn probe(&mut self, pts: &[[f64; 3]], target: &SolidBody, a_in_b: bool) {
        let t_aabb = Aabb {
            min: target.bounds_min,
            max: target.bounds_max,
        };
        for &p in pts {
            if t_aabb.dist_sq_to_point(p) > 0.0 || !mesh_contains_point(&target.mesh, p) {
                continue;
            }
            if let Some((d, q)) = target.bvh.closest_point(p) {
                if d > TOUCH_EPS_MM && d > self.depth {
                    self.depth = d;
                    (self.pa, self.pb) = if a_in_b { (p, q) } else { (q, p) };
                }
            }
        }
    }

    /// Uses `p` only when it is strictly inside BOTH solids, together with the nearest surface
    /// point of each (for a flat overlap these carry the full overlap depth).
    fn probe_common(&mut self, p: [f64; 3], a: &SolidBody, b: &SolidBody) {
        if !mesh_contains_point(&a.mesh, p) || !mesh_contains_point(&b.mesh, p) {
            return;
        }
        if let (Some((da, qa)), Some((db, qb))) = (a.bvh.closest_point(p), b.bvh.closest_point(p)) {
            if da > TOUCH_EPS_MM && db > TOUCH_EPS_MM {
                self.probe(&[p, qa], b, true);
                self.probe(&[p, qb], a, false);
            }
        }
    }
}

/// Evaluates clearance or penetration between two closed watertight solid bodies. The open gap is
/// the exact mesh distance; the penetration depth is the deepest SAMPLED point (a lower bound).
fn evaluate_solid_pair(
    category: &'static str,
    a: &SolidBody,
    b: &SolidBody,
) -> ClearancePairReport {
    let is_rep = a.is_representative || b.is_representative;
    let aabb_a = Aabb {
        min: a.bounds_min,
        max: a.bounds_max,
    };
    let aabb_b = Aabb {
        min: b.bounds_min,
        max: b.bounds_max,
    };

    // Fast path: disjoint AABBs cannot collide.
    if !aabb_a.overlaps(aabb_b, TOUCH_EPS_MM) {
        let (dist, pa, pb) =
            bvh_min_distance(&a.bvh, &b.bvh).unwrap_or((0.0, a.bounds_min, b.bounds_min));
        return ClearancePairReport {
            category,
            item_a: a.id.clone(),
            item_b: b.id.clone(),
            colliding: false,
            clearance_mm: r6(dist),
            penetration_mm: 0.0,
            location_mm: r6_3(mid3(pa, pb)),
            point_a_mm: r6_3(pa),
            point_b_mm: r6_3(pb),
            is_representative: is_rep,
            measurement_basis: if is_rep { "representative" } else { "exact" },
            measurement_label: measurement_label(is_rep),
        };
    }

    // Candidate overlap: test strict containment and strict surface piercing.
    let mut deep = Deepest {
        depth: 0.0,
        pa: mid3(a.bounds_min, a.bounds_max),
        pb: mid3(a.bounds_min, a.bounds_max),
    };

    // Sample vertices + triangle centroids (capped for huge STLs) of A inside B and B inside A.
    let sample_points = |body: &SolidBody, other_aabb: Aabb| -> Vec<[f64; 3]> {
        let mut out = Vec::new();
        for &v in &body.mesh.vertices {
            if other_aabb.dist_sq_to_point(v) <= 0.0 {
                out.push(v);
            }
        }
        let tri_step = (body.mesh.triangles.len() / 2000).max(1);
        for &[i0, i1, i2] in body.mesh.triangles.iter().step_by(tri_step) {
            let v0 = body.mesh.vertices[i0];
            let v1 = body.mesh.vertices[i1];
            let v2 = body.mesh.vertices[i2];
            let c = [
                (v0[0] + v1[0] + v2[0]) / 3.0,
                (v0[1] + v1[1] + v2[1]) / 3.0,
                (v0[2] + v1[2] + v2[2]) / 3.0,
            ];
            if other_aabb.dist_sq_to_point(c) <= 0.0 {
                out.push(c);
            }
        }
        out
    };

    let pts_a = sample_points(a, aabb_b);
    deep.probe(&pts_a, b, true);
    let pts_b = sample_points(b, aabb_a);
    deep.probe(&pts_b, a, false);

    // Centre of the shared bounding region: catches solids with flush side faces, where every
    // vertex lies on the other body's surface and no edge crosses a face.
    let shared_centre = mid3(
        std::array::from_fn(|k| a.bounds_min[k].max(b.bounds_min[k])),
        std::array::from_fn(|k| a.bounds_max[k].min(b.bounds_max[k])),
    );
    deep.probe_common(shared_centre, a, b);

    let piercing = collect_piercing_points(&a.bvh, &b.bvh);
    if !piercing.is_empty() {
        // Midpoints of crossing points recover the depth when no vertex lies inside
        // (e.g. narrow rod through a thin wall).
        let near: Vec<[f64; 3]> = piercing
            .iter()
            .step_by(piercing.len().div_ceil(16))
            .map(|&(q, _)| q)
            .collect();
        for (i, &p) in near.iter().enumerate() {
            for &q in &near[i + 1..] {
                deep.probe_common(mid3(p, q), a, b);
            }
        }
        if deep.depth <= TOUCH_EPS_MM {
            let dirs = fibonacci_sphere_dirs(26);
            for &p in &near {
                for &d in &dirs {
                    deep.probe_common(add3(p, scale3(d, 1e-3)), a, b);
                }
            }
        }
        if deep.depth <= TOUCH_EPS_MM {
            // Certain crossing whose depth could not be sampled: report the smallest bound.
            if let Some(&(q, _)) = piercing.iter().find(|(_, strict)| *strict) {
                deep = Deepest {
                    depth: TOUCH_EPS_MM * 2.0,
                    pa: q,
                    pb: q,
                };
            }
        }
    }

    if deep.depth > TOUCH_EPS_MM {
        return ClearancePairReport {
            category,
            item_a: a.id.clone(),
            item_b: b.id.clone(),
            colliding: true,
            clearance_mm: r6(-deep.depth),
            penetration_mm: r6(deep.depth),
            location_mm: r6_3(mid3(deep.pa, deep.pb)),
            point_a_mm: r6_3(deep.pa),
            point_b_mm: r6_3(deep.pb),
            is_representative: is_rep,
            measurement_basis: if is_rep { "representative" } else { "exact" },
            measurement_label: measurement_label(is_rep),
        };
    }

    let (dist, pa, pb) =
        bvh_min_distance(&a.bvh, &b.bvh).unwrap_or((0.0, a.bounds_min, b.bounds_min));
    ClearancePairReport {
        category,
        item_a: a.id.clone(),
        item_b: b.id.clone(),
        colliding: false,
        clearance_mm: r6(dist),
        penetration_mm: 0.0,
        location_mm: r6_3(mid3(pa, pb)),
        point_a_mm: r6_3(pa),
        point_b_mm: r6_3(pb),
        is_representative: is_rep,
        measurement_basis: if is_rep { "representative" } else { "exact" },
        measurement_label: measurement_label(is_rep),
    }
}

/// Evaluates `item` against a multi-component target (e.g. parametric enclosure walls + standoffs)
/// and returns the worst (smallest signed clearance / deepest collision) pair.
fn evaluate_against_group<'a>(
    category: &'static str,
    item: &SolidBody,
    group: impl IntoIterator<Item = &'a SolidBody>,
) -> Option<ClearancePairReport> {
    let mut worst: Option<ClearancePairReport> = None;
    for target in group {
        let rep = evaluate_solid_pair(category, item, target);
        let replace = match &worst {
            None => true,
            Some(prev) => rep.clearance_mm < prev.clearance_mm,
        };
        if replace {
            worst = Some(rep);
        }
    }
    worst
}

// ============================================================================
// Geometry builders reusing `df-cad`, `df-cad-bridge`, `df-pcb`, `df-parts`
// ============================================================================

struct FaceFrame {
    center: [f64; 3],
    normal: [f64; 3],
    u_axis: [f64; 3],
    v_axis: [f64; 3],
    /// CCW convex boundary polygon in this face's `(u, v)` coordinates `[mm]`.
    poly_uv: Vec<[f64; 2]>,
    area_mm2: f64,
}

impl FaceFrame {
    fn to_world(&self, u: f64, v: f64, w: f64) -> [f64; 3] {
        add3(
            self.center,
            add3(
                scale3(self.u_axis, u),
                add3(scale3(self.v_axis, v), scale3(self.normal, w)),
            ),
        )
    }
}

struct BuiltCrystal {
    body: SolidBody,
    readout_face: FaceFrame,
    sample_points: Vec<[f64; 3]>,
}

struct BuiltSipm {
    body: SolidBody,
    active_face: FaceFrame,
    sample_points: Vec<[f64; 3]>,
}

struct BuiltBoardHole {
    id: String,
    center_world: [f64; 3],
    normal_world: [f64; 3],
    board_bottom_z_origin: [f64; 3],
    board_top_z_origin: [f64; 3],
    diameter_mm: f64,
}

struct BuiltPart {
    refdes: String,
    body: SolidBody,
    /// Part world transform (`part local -> world`, `det = +1`, local origin on board surface).
    world_tf: Transform3D,
    /// Local box bounds `[x0, y0, x1, y1, z0, z1]` in part-local frame (`z0 = 0`, `z1 = height`).
    local_bounds: [f64; 6],
}

struct BuiltPcb {
    board_body: SolidBody,
    parts: Vec<BuiltPart>,
    holes: Vec<BuiltBoardHole>,
    skipped_parts: Vec<String>,
    omitted_cutouts: Vec<String>,
    pcb_tf: Transform3D,
    thickness_mm: f64,
    doc: PcbDoc,
}

struct BuiltOpening {
    id: String,
    purpose: Option<String>,
    connector_refdes: Option<String>,
    /// Center on the INNER wall surface in world coordinates (STL: outer face of its bounds).
    inner_center: [f64; 3],
    /// Center on the OUTER wall surface in world coordinates.
    outer_center: [f64; 3],
    /// Outward wall normal in world coordinates.
    outward_normal: [f64; 3],
    u_axis: [f64; 3],
    v_axis: [f64; 3],
    shape: OpeningShapeSpec,
}

struct BuiltStandoff {
    id: String,
    board_hole_id: Option<String>,
    /// Axis origin on standoff top face in world coordinates.
    top_center: [f64; 3],
    /// Unit axis pointing from enclosure wall inward toward standoff top in world coordinates.
    inward_axis: [f64; 3],
    outer_diameter_mm: f64,
    hole_diameter_mm: f64,
}

struct BuiltEnclosure {
    solids: Vec<SolidBody>,
    openings: Vec<BuiltOpening>,
    standoffs: Vec<BuiltStandoff>,
    is_stl: bool,
    stl_validation: Option<MeshValidation>,
}

fn rect_poly_2d(cx: f64, cy: f64, w: f64, h: f64) -> Vec<[f64; 2]> {
    let hw = 0.5 * w;
    let hh = 0.5 * h;
    vec![
        [cx - hw, cy - hh],
        [cx + hw, cy - hh],
        [cx + hw, cy + hh],
        [cx - hw, cy + hh],
    ]
}

fn circle_poly_2d(cx: f64, cy: f64, radius: f64, segments: usize) -> Vec<[f64; 2]> {
    let n = segments.max(8);
    (0..n)
        .map(|i| {
            let th = TAU * (i as f64) / (n as f64);
            [cx + radius * th.cos(), cy + radius * th.sin()]
        })
        .collect()
}

fn box_sample_points(hx: f64, hy: f64, hz: f64, tf: &Transform3D) -> Vec<[f64; 3]> {
    let mut pts = Vec::with_capacity(54);
    let coords = [-0.75, 0.0, 0.75];
    for &u in &coords {
        for &v in &coords {
            pts.push(tf.apply_point([u * hx, v * hy, hz]));
            pts.push(tf.apply_point([u * hx, v * hy, -hz]));
            pts.push(tf.apply_point([hx, u * hy, v * hz]));
            pts.push(tf.apply_point([-hx, u * hy, v * hz]));
            pts.push(tf.apply_point([u * hx, hy, v * hz]));
            pts.push(tf.apply_point([u * hx, -hy, v * hz]));
        }
    }
    pts
}

fn build_crystal_from_spec(spec: &CrystalSpec) -> Result<BuiltCrystal, ApiError> {
    let id = spec
        .id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("crystal")
        .to_string();
    let tf = spec.pose.to_transform("crystal.pose")?;
    let (mut mesh, half_extents, face_poly_uv, sample_local) = match &spec.shape {
        CrystalShapeSpec::Box { x_mm, y_mm, z_mm } => {
            let x = check_pos("crystal.shape.x_mm", *x_mm)?;
            let y = check_pos("crystal.shape.y_mm", *y_mm)?;
            let z = check_pos("crystal.shape.z_mm", *z_mm)?;
            let m = box_mesh(x, y, z).map_err(|e| invalid("crystal.shape", &e, &e))?;
            let (fw, fh) = match spec.readout_face {
                FaceAxis::PosX | FaceAxis::NegX => (y, z),
                FaceAxis::PosY | FaceAxis::NegY => (x, z),
                FaceAxis::PosZ | FaceAxis::NegZ => (x, y),
            };
            let poly = rect_poly_2d(0.0, 0.0, fw, fh);
            let samples = box_sample_points(0.5 * x, 0.5 * y, 0.5 * z, &tf);
            (m, [0.5 * x, 0.5 * y, 0.5 * z], poly, samples)
        }
        CrystalShapeSpec::Cylinder {
            radius_mm,
            length_mm,
        } => {
            let r = check_pos("crystal.shape.radius_mm", *radius_mm)?;
            let l = check_pos("crystal.shape.length_mm", *length_mm)?;
            if !matches!(spec.readout_face, FaceAxis::PosZ | FaceAxis::NegZ) {
                return Err(invalid(
                    "crystal.readout_face",
                    "silindir kristalin okuma yüzü +z veya -z olmalıdır.",
                    "cylinder crystal readout_face must be +z or -z.",
                ));
            }
            let m = cylinder_mesh(r, l, CYLINDER_SEGMENTS)
                .map_err(|e| invalid("crystal.shape", &e, &e))?;
            let poly = circle_poly_2d(0.0, 0.0, r, CYLINDER_SEGMENTS);
            let hz = 0.5 * l;
            let mut samples = Vec::new();
            for z in [-hz, 0.0, hz] {
                samples.push(tf.apply_point([0.0, 0.0, z]));
                for k in 0..8 {
                    let th = TAU * (k as f64) / 8.0;
                    samples.push(tf.apply_point([0.8 * r * th.cos(), 0.8 * r * th.sin(), z]));
                }
            }
            (m, [r, r, hz], poly, samples)
        }
        CrystalShapeSpec::HexPrism {
            across_flats_mm,
            length_mm,
        } => {
            let af = check_pos("crystal.shape.across_flats_mm", *across_flats_mm)?;
            let l = check_pos("crystal.shape.length_mm", *length_mm)?;
            if !matches!(spec.readout_face, FaceAxis::PosZ | FaceAxis::NegZ) {
                return Err(invalid(
                    "crystal.readout_face",
                    "altıgen prizma kristalin okuma yüzü +z veya -z olmalıdır.",
                    "hex-prism crystal readout_face must be +z or -z.",
                ));
            }
            let m = hex_prism_mesh(af, l).map_err(|e| invalid("crystal.shape", &e, &e))?;
            let r = af / 3.0_f64.sqrt();
            let poly: Vec<[f64; 2]> = (0..6)
                .map(|i| {
                    let th = TAU * (i as f64) / 6.0;
                    [r * th.cos(), r * th.sin()]
                })
                .collect();
            let hz = 0.5 * l;
            let mut samples = Vec::new();
            for z in [-hz, 0.0, hz] {
                samples.push(tf.apply_point([0.0, 0.0, z]));
                for p in &poly {
                    samples.push(tf.apply_point([0.8 * p[0], 0.8 * p[1], z]));
                }
            }
            (m, [r, 0.5 * af, hz], poly, samples)
        }
    };

    mesh.transform(&tf)
        .map_err(|e| invalid("crystal.pose", &e, &e))?;

    let n_local = spec.readout_face.normal();
    let (u_local, v_local) = spec.readout_face.uv_axes();
    let face_offset = match spec.readout_face {
        FaceAxis::PosX => [half_extents[0], 0.0, 0.0],
        FaceAxis::NegX => [-half_extents[0], 0.0, 0.0],
        FaceAxis::PosY => [0.0, half_extents[1], 0.0],
        FaceAxis::NegY => [0.0, -half_extents[1], 0.0],
        FaceAxis::PosZ => [0.0, 0.0, half_extents[2]],
        FaceAxis::NegZ => [0.0, 0.0, -half_extents[2]],
    };
    let poly_ccw = ensure_ccw_2d(face_poly_uv);
    let area = poly_signed_area_2d(&poly_ccw).abs();

    let readout_face = FaceFrame {
        center: tf.apply_point(face_offset),
        normal: normalize3(tf.apply_vector(n_local)).unwrap_or(n_local),
        u_axis: normalize3(tf.apply_vector(u_local)).unwrap_or(u_local),
        v_axis: normalize3(tf.apply_vector(v_local)).unwrap_or(v_local),
        poly_uv: poly_ccw,
        area_mm2: area,
    };

    Ok(BuiltCrystal {
        body: SolidBody::new(id, "crystal", "df-cad primitive", false, mesh),
        readout_face,
        sample_points: sample_local,
    })
}

fn crystal_from_project(
    project: &ProjectFile,
    root: &Path,
) -> Result<Option<BuiltCrystal>, ApiError> {
    let Some(node) = project
        .geometry
        .iter()
        .find(|n| n.role.eq_ignore_ascii_case("scintillator"))
    else {
        return Ok(None);
    };
    let resolved = resolve_parameters(&project.parameters)
        .map_err(|e| invalid("project.parameters", &e, &e))?;
    let pose = Pose3D {
        position_mm: node.position_mm,
        rotation_deg: node.rotation_deg,
    };
    match &node.shape {
        GeometryShape::Box { x_mm, y_mm, z_mm } => {
            let x = eval_expression(x_mm, &resolved)
                .map_err(|e| invalid("project.geometry", &e, &e))?;
            let y = eval_expression(y_mm, &resolved)
                .map_err(|e| invalid("project.geometry", &e, &e))?;
            let z = eval_expression(z_mm, &resolved)
                .map_err(|e| invalid("project.geometry", &e, &e))?;
            build_crystal_from_spec(&CrystalSpec {
                id: Some(node.id.clone()),
                shape: CrystalShapeSpec::Box {
                    x_mm: x,
                    y_mm: y,
                    z_mm: z,
                },
                pose,
                readout_face: FaceAxis::PosZ,
            })
            .map(Some)
        }
        GeometryShape::Cylinder {
            radius_mm,
            length_mm,
        } => {
            let r = eval_expression(radius_mm, &resolved)
                .map_err(|e| invalid("project.geometry", &e, &e))?;
            let l = eval_expression(length_mm, &resolved)
                .map_err(|e| invalid("project.geometry", &e, &e))?;
            build_crystal_from_spec(&CrystalSpec {
                id: Some(node.id.clone()),
                shape: CrystalShapeSpec::Cylinder {
                    radius_mm: r,
                    length_mm: l,
                },
                pose,
                readout_face: FaceAxis::PosZ,
            })
            .map(Some)
        }
        GeometryShape::HexPrism {
            across_flats_mm,
            length_mm,
        } => {
            let af = eval_expression(across_flats_mm, &resolved)
                .map_err(|e| invalid("project.geometry", &e, &e))?;
            let l = eval_expression(length_mm, &resolved)
                .map_err(|e| invalid("project.geometry", &e, &e))?;
            build_crystal_from_spec(&CrystalSpec {
                id: Some(node.id.clone()),
                shape: CrystalShapeSpec::HexPrism {
                    across_flats_mm: af,
                    length_mm: l,
                },
                pose,
                readout_face: FaceAxis::PosZ,
            })
            .map(Some)
        }
        GeometryShape::ExternalCad { .. } => {
            let mut mesh = shape_to_mesh(
                &node.shape,
                &resolved,
                &TessellationOptions::default(),
                Some(root),
            )
            .map_err(|e| invalid("project.geometry", &e, &e))?;
            let tf = pose.to_transform("project.geometry")?;
            let (lmin, lmax) = mesh.bounds_mm();
            mesh.transform(&tf)
                .map_err(|e| invalid("project.geometry", &e, &e))?;
            let hx = 0.5 * (lmax[0] - lmin[0]);
            let hy = 0.5 * (lmax[1] - lmin[1]);
            let poly = rect_poly_2d(0.0, 0.0, 2.0 * hx, 2.0 * hy);
            let readout_face = FaceFrame {
                center: tf.apply_point([
                    0.5 * (lmin[0] + lmax[0]),
                    0.5 * (lmin[1] + lmax[1]),
                    lmax[2],
                ]),
                normal: normalize3(tf.apply_vector([0.0, 0.0, 1.0])).unwrap_or([0.0, 0.0, 1.0]),
                u_axis: normalize3(tf.apply_vector([1.0, 0.0, 0.0])).unwrap_or([1.0, 0.0, 0.0]),
                v_axis: normalize3(tf.apply_vector([0.0, 1.0, 0.0])).unwrap_or([0.0, 1.0, 0.0]),
                poly_uv: poly,
                area_mm2: (2.0 * hx) * (2.0 * hy),
            };
            let samples = box_sample_points(hx, hy, 0.5 * (lmax[2] - lmin[2]), &tf);
            Ok(Some(BuiltCrystal {
                body: SolidBody::new(
                    node.id.clone(),
                    "crystal",
                    "df-cad project ExternalCad",
                    false,
                    mesh,
                ),
                readout_face,
                sample_points: samples,
            }))
        }
    }
}

fn sipm_from_project(project: &ProjectFile) -> Result<Option<SipmSpec>, ApiError> {
    let Some(node) = project
        .geometry
        .iter()
        .find(|n| n.role.eq_ignore_ascii_case("sensor"))
    else {
        return Ok(None);
    };
    let resolved = resolve_parameters(&project.parameters)
        .map_err(|e| invalid("project.parameters", &e, &e))?;
    let (x, y, z) = match &node.shape {
        GeometryShape::Box { x_mm, y_mm, z_mm } => (
            eval_expression(x_mm, &resolved).map_err(|e| invalid("project.geometry", &e, &e))?,
            eval_expression(y_mm, &resolved).map_err(|e| invalid("project.geometry", &e, &e))?,
            eval_expression(z_mm, &resolved).map_err(|e| invalid("project.geometry", &e, &e))?,
        ),
        GeometryShape::Cylinder {
            radius_mm,
            length_mm,
        } => {
            let r = eval_expression(radius_mm, &resolved)
                .map_err(|e| invalid("project.geometry", &e, &e))?;
            let l = eval_expression(length_mm, &resolved)
                .map_err(|e| invalid("project.geometry", &e, &e))?;
            (2.0 * r, 2.0 * r, l)
        }
        GeometryShape::HexPrism {
            across_flats_mm,
            length_mm,
        } => {
            let af = eval_expression(across_flats_mm, &resolved)
                .map_err(|e| invalid("project.geometry", &e, &e))?;
            let l = eval_expression(length_mm, &resolved)
                .map_err(|e| invalid("project.geometry", &e, &e))?;
            (af, af, l)
        }
        GeometryShape::ExternalCad { .. } => return Ok(None),
    };
    Ok(Some(SipmSpec {
        id: Some(node.id.clone()),
        package_size_mm: [x, y, z],
        active_area_mm: [x, y],
        active_offset_mm: [0.0, 0.0],
        active_face: FaceAxis::NegZ,
        pose: Pose3D {
            position_mm: node.position_mm,
            rotation_deg: node.rotation_deg,
        },
        attach_to_pcb_part: None,
    }))
}

fn build_sipm(spec: &SipmSpec, pcb: Option<&BuiltPcb>) -> Result<BuiltSipm, ApiError> {
    let id = spec
        .id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("sipm")
        .to_string();
    let px = check_pos("sipm.package_size_mm[0]", spec.package_size_mm[0])?;
    let py = check_pos("sipm.package_size_mm[1]", spec.package_size_mm[1])?;
    let pz = check_pos("sipm.package_size_mm[2]", spec.package_size_mm[2])?;
    let au = check_pos("sipm.active_area_mm[0]", spec.active_area_mm[0])?;
    let av = check_pos("sipm.active_area_mm[1]", spec.active_area_mm[1])?;
    if !spec.active_offset_mm[0].is_finite() || !spec.active_offset_mm[1].is_finite() {
        return Err(invalid(
            "sipm.active_offset_mm",
            "etkin alan ofseti sonlu sayı olmalı.",
            "active_offset_mm must be finite.",
        ));
    }

    let (face_u_max, face_v_max, face_half_w) = match spec.active_face {
        FaceAxis::PosX | FaceAxis::NegX => (py, pz, 0.5 * px),
        FaceAxis::PosY | FaceAxis::NegY => (px, pz, 0.5 * py),
        FaceAxis::PosZ | FaceAxis::NegZ => (px, py, 0.5 * pz),
    };
    if au > face_u_max + 1e-6 || av > face_v_max + 1e-6 {
        return Err(invalid(
            "sipm.active_area_mm",
            "SiPM etkin alanı paket yüzünden büyük olamaz.",
            "SiPM active_area_mm cannot exceed package face dimensions.",
        ));
    }

    let local_pose_tf = spec.pose.to_transform("sipm.pose")?;
    let tf = if let Some(refdes) = spec
        .attach_to_pcb_part
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        let pcb = pcb.ok_or_else(|| {
            invalid(
                "sipm.attach_to_pcb_part",
                format!("'{refdes}' parçasına bağlamak için pcb belgesi gerekli."),
                format!("pcb is required to attach SiPM to part '{refdes}'."),
            )
        })?;
        let part = pcb
            .doc
            .parts
            .iter()
            .find(|p| p.refdes.eq_ignore_ascii_case(refdes))
            .ok_or_else(|| {
                invalid(
                    "sipm.attach_to_pcb_part",
                    format!("PCB belgesinde '{refdes}' adlı parça bulunamadı."),
                    format!("part '{refdes}' not found in PCB document."),
                )
            })?;
        // Package sits on the PCB surface (`z_local_part = 0..pz`), centered at `z_local_part = pz/2`.
        let part_to_world = part_local_to_board_tf(part, pcb.thickness_mm)?.then(&pcb.pcb_tf);
        let lift = Transform3D::translation([0.0, 0.0, 0.5 * pz])
            .map_err(|e| invalid("sipm.package_size_mm", &e, &e))?;
        lift.then(&local_pose_tf).then(&part_to_world)
    } else {
        local_pose_tf
    };

    let mut mesh = box_mesh(px, py, pz).map_err(|e| invalid("sipm.package_size_mm", &e, &e))?;
    mesh.transform(&tf)
        .map_err(|e| invalid("sipm.pose", &e, &e))?;

    let n_local = spec.active_face.normal();
    let (u_local, v_local) = spec.active_face.uv_axes();
    let face_center_local = add3(
        scale3(n_local, face_half_w),
        add3(
            scale3(u_local, spec.active_offset_mm[0]),
            scale3(v_local, spec.active_offset_mm[1]),
        ),
    );
    let active_face = FaceFrame {
        center: tf.apply_point(face_center_local),
        normal: normalize3(tf.apply_vector(n_local)).unwrap_or(n_local),
        u_axis: normalize3(tf.apply_vector(u_local)).unwrap_or(u_local),
        v_axis: normalize3(tf.apply_vector(v_local)).unwrap_or(v_local),
        poly_uv: ensure_ccw_2d(rect_poly_2d(0.0, 0.0, au, av)),
        area_mm2: au * av,
    };

    // Sample active face grid + package exterior points for light-path ray scan.
    let mut samples = Vec::new();
    for &su in &[-0.4, 0.0, 0.4] {
        for &sv in &[-0.4, 0.0, 0.4] {
            samples.push(active_face.to_world(su * au, sv * av, 0.0));
        }
    }
    samples.push(tf.apply_point([0.0, 0.0, 0.0]));

    Ok(BuiltSipm {
        body: SolidBody::new(id, "sipm", "df-cad box", false, mesh),
        active_face,
        sample_points: samples,
    })
}

fn part_local_to_board_tf(
    part: &DocPart,
    board_thickness_mm: f64,
) -> Result<Transform3D, ApiError> {
    let rot_z = Transform3D::rotation_z_deg(part.rot)
        .map_err(|e| invalid(format!("pcb.doc.parts[{}].rot", part.refdes), &e, &e))?;
    match part.side {
        BoardSide::Top => {
            let tr = Transform3D::translation([part.x, part.y, board_thickness_mm])
                .map_err(|e| invalid(format!("pcb.doc.parts[{}]", part.refdes), &e, &e))?;
            Ok(rot_z.then(&tr))
        }
        BoardSide::Bottom => {
            let flip = Transform3D::rotation_y_deg(180.0)
                .map_err(|e| invalid(format!("pcb.doc.parts[{}]", part.refdes), &e, &e))?;
            let tr = Transform3D::translation([part.x, part.y, 0.0])
                .map_err(|e| invalid(format!("pcb.doc.parts[{}]", part.refdes), &e, &e))?;
            Ok(flip.then(&rot_z).then(&tr))
        }
    }
}

/// Extracts plan bounds `[x0, y0, x1, y1]` from footprint `F.Fab` graphics, else `courtyard`
/// (matching `ui/pcb/view3d.js::bodyOutline`; never invents a box when neither exists).
fn footprint_plan_bounds(fp: &DocFootprint) -> Option<([f64; 4], &'static str)> {
    let (mut x0, mut y0, mut x1, mut y1) = (
        f64::INFINITY,
        f64::INFINITY,
        f64::NEG_INFINITY,
        f64::NEG_INFINITY,
    );
    let mut grow = |x: f64, y: f64| {
        if x.is_finite() && y.is_finite() {
            x0 = x0.min(x);
            y0 = y0.min(y);
            x1 = x1.max(x);
            y1 = y1.max(y);
        }
    };
    for g in &fp.graphics {
        if !g.layer.ends_with(".Fab") {
            continue;
        }
        if g.kind == "circle" {
            if let (Some(c), Some(r)) = (g.center, g.radius) {
                grow(c[0] - r, c[1] - r);
                grow(c[0] + r, c[1] + r);
            }
        } else {
            if let Some(a) = g.a {
                grow(a[0], a[1]);
            }
            if let Some(b) = g.b {
                grow(b[0], b[1]);
            }
            for &p in &g.poly {
                grow(p[0], p[1]);
            }
        }
    }
    if x1 - x0 > 0.1 && y1 - y0 > 0.1 {
        return Some(([x0, y0, x1, y1], "fab"));
    }
    if let Some(c) = &fp.courtyard {
        if c.max_x - c.min_x > 0.1 && c.max_y - c.min_y > 0.1 {
            return Some(([c.min_x, c.min_y, c.max_x, c.max_y], "courtyard"));
        }
    }
    None
}

/// Representative height matching `ui/pcb/view3d.js::bodyHeight`.
fn representative_part_height_mm(plan: [f64; 4]) -> f64 {
    (0.4 * (plan[2] - plan[0]).min(plan[3] - plan[1])).clamp(0.3, 4.0)
}

/// Parses an ASCII Wavefront OBJ into a `df_cad::TriMesh` (in footprint-local coordinates).
fn parse_obj_to_trimesh(
    text: &str,
    placement: &Value,
    pad_center: [f64; 2],
) -> Result<(TriMesh, [f64; 6]), String> {
    let mut verts: Vec<[f64; 3]> = Vec::new();
    let mut tris: Vec<[usize; 3]> = Vec::new();
    for line in text.lines() {
        let mut parts = line.split_whitespace();
        match parts.next() {
            Some("v") => {
                let x = parts
                    .next()
                    .and_then(|s| s.parse::<f64>().ok())
                    .ok_or("OBJ vertex X")?;
                let y = parts
                    .next()
                    .and_then(|s| s.parse::<f64>().ok())
                    .ok_or("OBJ vertex Y")?;
                let z = parts
                    .next()
                    .and_then(|s| s.parse::<f64>().ok())
                    .ok_or("OBJ vertex Z")?;
                if !x.is_finite() || !y.is_finite() || !z.is_finite() {
                    return Err("OBJ contains non-finite vertex".to_string());
                }
                verts.push([x, y, z]);
            }
            Some("f") => {
                let mut ids = Vec::new();
                for tok in parts {
                    let head = tok.split('/').next().unwrap_or("");
                    let raw = head.parse::<isize>().map_err(|_| "OBJ face index")?;
                    let idx = if raw < 0 {
                        (verts.len() as isize + raw) as usize
                    } else {
                        (raw - 1) as usize
                    };
                    if idx >= verts.len() {
                        return Err("OBJ face index out of range".to_string());
                    }
                    ids.push(idx);
                }
                for k in 2..ids.len() {
                    let (a, b, c) = (ids[0], ids[k - 1], ids[k]);
                    if a != b && b != c && a != c {
                        tris.push([a, b, c]);
                    }
                }
            }
            _ => {}
        }
    }
    if tris.is_empty() {
        return Err("OBJ has zero triangles".to_string());
    }
    if placement.get("c_rotation").is_some() || placement.get("c_origin").is_some() {
        let parse_csv = |key: &str| -> Vec<f64> {
            placement
                .get(key)
                .and_then(Value::as_str)
                .unwrap_or("")
                .split(',')
                .map(|s| s.trim().parse::<f64>().unwrap_or(0.0))
                .collect()
        };
        let turn = parse_csv("c_rotation");
        let rx = *turn.first().unwrap_or(&0.0);
        let ry = *turn.get(1).unwrap_or(&0.0);
        let rz = *turn.get(2).unwrap_or(&0.0);
        let rtf = Transform3D::rotation_euler_deg([rx, ry, rz])?;
        for v in &mut verts {
            *v = rtf.apply_point(*v);
        }
        let (mut mn, mut mx) = ([f64::INFINITY; 3], [f64::NEG_INFINITY; 3]);
        for v in &verts {
            for k in 0..3 {
                mn[k] = mn[k].min(v[k]);
                mx[k] = mx[k].max(v[k]);
            }
        }
        let co = parse_csv("c_origin");
        let fo = parse_csv("fp_origin");
        let mut sx = (co.first().copied().unwrap_or(0.0) - fo.first().copied().unwrap_or(0.0))
            * EASYEDA_UNIT_MM;
        let mut sy = (fo.get(1).copied().unwrap_or(0.0) - co.get(1).copied().unwrap_or(0.0))
            * EASYEDA_UNIT_MM;
        if !(pad_center[0] >= mn[0] + sx
            && pad_center[0] <= mx[0] + sx
            && pad_center[1] >= mn[1] + sy
            && pad_center[1] <= mx[1] + sy)
        {
            sx = pad_center[0] - 0.5 * (mn[0] + mx[0]);
            sy = pad_center[1] - 0.5 * (mn[1] + mx[1]);
        }
        let lift =
            placement.get("z").and_then(Value::as_f64).unwrap_or(0.0) * EASYEDA_UNIT_MM - mn[2];
        for v in &mut verts {
            v[0] += sx;
            v[1] += sy;
            v[2] += lift;
        }
    }
    let mesh = TriMesh::new(verts, tris)?;
    let (mn, mx) = mesh.bounds_mm();
    Ok((mesh, [mn[0], mn[1], mx[0], mx[1], mn[2], mx[2]]))
}

fn try_load_local_part_obj(
    root: &Path,
    part: &DocPart,
    fp: &DocFootprint,
) -> Option<(TriMesh, [f64; 6])> {
    let local_id = part
        .extra
        .get("library")
        .and_then(|l| l.get("id"))
        .and_then(Value::as_str)
        .or(part.model3d.as_deref())?;
    let lib = LocalLibrary::new(root.join("library").join("user_parts"));
    let loaded = lib.load(local_id).ok()?;
    let m = loaded.model3d.filter(|m| m.format == "obj")?;
    let bytes = m.bytes?;
    let text = std::str::from_utf8(&bytes).ok()?;
    let pad_center = if fp.pads.is_empty() {
        [0.0, 0.0]
    } else {
        let sx: f64 = fp.pads.iter().map(|p| p.x).sum();
        let sy: f64 = fp.pads.iter().map(|p| p.y).sum();
        let n = fp.pads.len() as f64;
        [sx / n, sy / n]
    };
    parse_obj_to_trimesh(text, &m.placement, pad_center).ok()
}

fn build_pcb(spec: &PcbAssemblySpec, root: &Path) -> Result<BuiltPcb, ApiError> {
    let doc: PcbDoc = serde_json::from_value(spec.doc.clone()).map_err(|e| {
        invalid(
            "pcb.doc",
            format!("geçersiz detforge.pcb/v2 belgesi: {e}"),
            format!("invalid detforge.pcb/v2 document: {e}"),
        )
    })?;
    let issues = doc.validate_issues();
    if !issues.is_empty() {
        return Err((422, issues));
    }
    for (refdes, &h) in &spec.part_heights_mm {
        check_pos(&format!("pcb.part_heights_mm.{refdes}"), h)?;
    }

    let pcb_tf = spec.pose.to_transform("pcb.pose")?;
    let thickness = doc.board.thickness_mm;
    let outer = outline_segments_to_ccw_polygon(&doc.board.outline, 12)
        .map_err(|e| invalid("pcb.doc.board.outline", &e, &e))?;

    // Collect board cutouts (holes / slots / polygons) for 3D extrusion & mounting hole checks.
    let mut hole_loops: Vec<(String, Vec<[f64; 2]>)> = Vec::new();
    let mut holes_local: Vec<(String, [f64; 2], f64)> = Vec::new();
    for cut in &doc.board.cutouts {
        match cut.kind {
            CutoutKind::Hole => {
                if let (Some(c), Some(d)) = (cut.center, cut.dia) {
                    if d > 0.0 {
                        hole_loops.push((
                            cut.id.clone(),
                            circle_poly_2d(c[0], c[1], 0.5 * d, HOLE_SEGMENTS),
                        ));
                        holes_local.push((cut.id.clone(), c, d));
                    }
                }
            }
            CutoutKind::Slot => {
                if let (Some(o), Some(w), Some(h)) = (cut.origin, cut.width, cut.height) {
                    if w > 0.0 && h > 0.0 {
                        hole_loops.push((
                            cut.id.clone(),
                            vec![
                                [o[0], o[1]],
                                [o[0] + w, o[1]],
                                [o[0] + w, o[1] + h],
                                [o[0], o[1] + h],
                            ],
                        ));
                    }
                }
            }
            CutoutKind::Polygon => {
                if cut.poly.len() >= 3 {
                    hole_loops.push((cut.id.clone(), cut.poly.clone()));
                }
            }
        }
    }
    for mh in &spec.mounting_holes {
        let d = check_pos(
            &format!("pcb.mounting_holes[{}].diameter_mm", mh.id),
            mh.diameter_mm,
        )?;
        if !mh.center_mm[0].is_finite() || !mh.center_mm[1].is_finite() {
            return Err(invalid(
                format!("pcb.mounting_holes[{}].center_mm", mh.id),
                "montaj deliği merkezi sonlu sayı olmalı.",
                "mounting hole center_mm must be finite.",
            ));
        }
        let dup = holes_local.iter().any(|(id, c, _)| {
            id == &mh.id || (c[0] - mh.center_mm[0]).hypot(c[1] - mh.center_mm[1]) < 0.05
        });
        if !dup {
            hole_loops.push((
                mh.id.clone(),
                circle_poly_2d(mh.center_mm[0], mh.center_mm[1], 0.5 * d, HOLE_SEGMENTS),
            ));
            holes_local.push((mh.id.clone(), mh.center_mm, d));
        }
    }
    // Also detect non-plated mounting hole pads (NpThruHole) in parts if not already listed.
    for part in &doc.parts {
        if let Some(fp) = doc.footprints.get(&part.footprint_ref) {
            let ptf = part_local_to_board_tf(part, thickness)?;
            for pad in &fp.pads {
                if pad.kind == PadKind::NpThruHole {
                    if let Some(drill) = pad.drill.filter(|&d| d > 0.0) {
                        let p = ptf.apply_point([pad.x, pad.y, 0.0]);
                        let c = [p[0], p[1]];
                        let dup = holes_local
                            .iter()
                            .any(|(_, hc, _)| (hc[0] - c[0]).hypot(hc[1] - c[1]) < 0.05);
                        if !dup {
                            let hid = format!("{}.{}", part.refdes, pad.num);
                            hole_loops.push((
                                hid.clone(),
                                circle_poly_2d(c[0], c[1], 0.5 * drill, HOLE_SEGMENTS),
                            ));
                            holes_local.push((hid, c, drill));
                        }
                    }
                }
            }
        }
    }

    // Build PCB board watertight 3D TriMesh via df-cad::extrude_polygon (with holes!).
    // A cutout that cannot be cut (crosses the outline or another cutout) is left out and reported.
    let extrude =
        |holes: &[Vec<[f64; 2]>]| extrude_polygon(&outer, holes, thickness, SketchPlane::Xy, false);
    let all_loops: Vec<Vec<[f64; 2]>> = hole_loops.iter().map(|(_, l)| l.clone()).collect();
    let mut omitted_cutouts = Vec::new();
    let mut board_mesh = match extrude(&all_loops) {
        Ok(m) => m,
        Err(_) => {
            let mut mesh = extrude(&[]).map_err(|e| invalid("pcb.doc.board.outline", &e, &e))?;
            let mut kept = Vec::new();
            for (id, lp) in hole_loops {
                kept.push(lp);
                match extrude(&kept) {
                    Ok(m) => mesh = m,
                    Err(_) => {
                        kept.pop();
                        omitted_cutouts.push(id);
                    }
                }
            }
            mesh
        }
    };
    board_mesh
        .transform(&pcb_tf)
        .map_err(|e| invalid("pcb.pose", &e, &e))?;
    let board_body = SolidBody::new(
        format!("pcb:{}", doc.name),
        "pcb_board",
        "df-pcb outline + df-cad extrude_polygon",
        false,
        board_mesh,
    );

    let normal_world = normalize3(pcb_tf.apply_vector([0.0, 0.0, 1.0])).unwrap_or([0.0, 0.0, 1.0]);
    let holes: Vec<BuiltBoardHole> = holes_local
        .into_iter()
        .map(|(id, c, d)| BuiltBoardHole {
            id,
            center_world: pcb_tf.apply_point([c[0], c[1], 0.5 * thickness]),
            normal_world,
            board_bottom_z_origin: pcb_tf.apply_point([c[0], c[1], 0.0]),
            board_top_z_origin: pcb_tf.apply_point([c[0], c[1], thickness]),
            diameter_mm: d,
        })
        .collect();

    // Build 3D part bodies
    let mut parts = Vec::new();
    let mut skipped_parts = Vec::new();
    for part in &doc.parts {
        let Some(fp) = doc.footprints.get(&part.footprint_ref) else {
            skipped_parts.push(part.refdes.clone());
            continue;
        };
        let part_to_board = part_local_to_board_tf(part, thickness)?;
        let world_tf = part_to_board.then(&pcb_tf);

        let explicit_h = spec.part_heights_mm.get(&part.refdes).copied().or_else(|| {
            part.extra
                .get("height_mm")
                .and_then(Value::as_f64)
                .filter(|h| h.is_finite() && *h > 0.0)
        });

        if let Some((mut obj_mesh, local_bounds)) = explicit_h
            .is_none()
            .then(|| try_load_local_part_obj(root, part, fp))
            .flatten()
        {
            if obj_mesh.transform(&world_tf).is_ok() {
                parts.push(BuiltPart {
                    refdes: part.refdes.clone(),
                    body: SolidBody::new(
                        format!("part:{}", part.refdes),
                        "pcb_part",
                        "local_parts_obj",
                        false,
                        obj_mesh,
                    ),
                    world_tf,
                    local_bounds,
                });
                continue;
            }
        }

        let Some((plan, plan_src)) = footprint_plan_bounds(fp) else {
            skipped_parts.push(part.refdes.clone());
            continue;
        };

        let (height, is_rep, source) = match explicit_h {
            // A courtyard is a keep-out outline, not the body: still an estimate.
            Some(h) => (
                h,
                plan_src == "courtyard",
                format!("explicit_height+{plan_src}"),
            ),
            None => (
                representative_part_height_mm(plan),
                true,
                format!("representative_height+{plan_src}"),
            ),
        };
        let w = plan[2] - plan[0];
        let d = plan[3] - plan[1];
        let cx = 0.5 * (plan[0] + plan[2]);
        let cy = 0.5 * (plan[1] + plan[3]);
        let mut pmesh = box_mesh(w, d, height)
            .map_err(|e| invalid(format!("pcb.doc.parts[{}]", part.refdes), &e, &e))?;
        pmesh
            .translate([cx, cy, 0.5 * height])
            .map_err(|e| invalid(format!("pcb.doc.parts[{}]", part.refdes), &e, &e))?;
        pmesh
            .transform(&world_tf)
            .map_err(|e| invalid(format!("pcb.doc.parts[{}]", part.refdes), &e, &e))?;
        parts.push(BuiltPart {
            refdes: part.refdes.clone(),
            body: SolidBody::new(
                format!("part:{}", part.refdes),
                "pcb_part",
                source,
                is_rep,
                pmesh,
            ),
            world_tf,
            local_bounds: [plan[0], plan[1], plan[2], plan[3], 0.0, height],
        });
    }

    Ok(BuiltPcb {
        board_body,
        parts,
        holes,
        skipped_parts,
        omitted_cutouts,
        pcb_tf,
        thickness_mm: thickness,
        doc,
    })
}

fn opening_to_loop_2d(op: &OpeningSpec) -> Result<Vec<[f64; 2]>, ApiError> {
    if !op.center_uv_mm[0].is_finite() || !op.center_uv_mm[1].is_finite() {
        return Err(invalid(
            format!("enclosure.openings[{}].center_uv_mm", op.id),
            "açıklık merkezi sonlu sayı olmalı.",
            "opening center_uv_mm must be finite.",
        ));
    }
    match op.shape {
        OpeningShapeSpec::Rect {
            width_mm,
            height_mm,
        } => {
            let w = check_pos(&format!("enclosure.openings[{}].width_mm", op.id), width_mm)?;
            let h = check_pos(
                &format!("enclosure.openings[{}].height_mm", op.id),
                height_mm,
            )?;
            Ok(rect_poly_2d(op.center_uv_mm[0], op.center_uv_mm[1], w, h))
        }
        OpeningShapeSpec::Circle { diameter_mm } => {
            let d = check_pos(
                &format!("enclosure.openings[{}].diameter_mm", op.id),
                diameter_mm,
            )?;
            Ok(circle_poly_2d(
                op.center_uv_mm[0],
                op.center_uv_mm[1],
                0.5 * d,
                HOLE_SEGMENTS,
            ))
        }
    }
}

fn validate_stl_integrity(bytes: &[u8]) -> Result<(), String> {
    if bytes.is_empty() {
        return Err("STL data is empty".to_string());
    }
    if bytes.len() > MAX_STL_BYTES {
        return Err(format!(
            "STL size ({} bytes) exceeds limit ({MAX_STL_BYTES} bytes)",
            bytes.len()
        ));
    }
    let binary_exact = if bytes.len() >= 84 {
        let count = u32::from_le_bytes([bytes[80], bytes[81], bytes[82], bytes[83]]) as usize;
        count.checked_mul(50).and_then(|n| n.checked_add(84)) == Some(bytes.len())
    } else {
        false
    };
    if binary_exact {
        let count = u32::from_le_bytes([bytes[80], bytes[81], bytes[82], bytes[83]]) as usize;
        if count == 0 {
            return Err("Binary STL declares 0 triangles".to_string());
        }
        if count > MAX_STL_TRIANGLES {
            return Err(format!(
                "Binary STL triangle count ({count}) exceeds limit ({MAX_STL_TRIANGLES})"
            ));
        }
        return Ok(());
    }
    // Check ASCII STL syntax rigorously before handing off to df-cad-bridge
    if let Ok(text) = std::str::from_utf8(bytes) {
        let low = text.to_ascii_lowercase();
        if low.contains("facet") || low.trim_start().starts_with("solid") {
            let mut facet_count = 0usize;
            let mut vertex_count = 0usize;
            let mut has_endsolid = false;
            for raw in text.lines() {
                let line = raw.trim();
                let l = line.to_ascii_lowercase();
                if l.starts_with("facet") {
                    facet_count += 1;
                } else if l.starts_with("vertex") {
                    let toks: Vec<&str> = line.split_whitespace().collect();
                    if toks.len() != 4 {
                        return Err(format!("Malformed ASCII STL vertex line: '{line}'"));
                    }
                    for &tok in &toks[1..4] {
                        let v = tok
                            .parse::<f64>()
                            .map_err(|e| format!("Invalid ASCII STL coordinate '{tok}': {e}"))?;
                        if !v.is_finite() {
                            return Err("ASCII STL contains NaN or Inf coordinate".to_string());
                        }
                    }
                    vertex_count += 1;
                } else if l.starts_with("endsolid") {
                    has_endsolid = true;
                }
            }
            if facet_count == 0 {
                return Err("ASCII STL contains zero facets".to_string());
            }
            if vertex_count != facet_count * 3 {
                return Err(format!(
                    "Truncated or malformed ASCII STL: {facet_count} facet(s) but {vertex_count} vertex line(s)"
                ));
            }
            if !has_endsolid {
                return Err("Truncated ASCII STL: missing 'endsolid' terminator".to_string());
            }
            if facet_count > MAX_STL_TRIANGLES {
                return Err(format!(
                    "ASCII STL triangle count ({facet_count}) exceeds limit ({MAX_STL_TRIANGLES})"
                ));
            }
            return Ok(());
        }
    }
    if bytes.len() < 84 {
        return Err(
            "STL data too short (< 84 bytes for binary STL and not valid ASCII STL)".to_string(),
        );
    }
    let count = u32::from_le_bytes([bytes[80], bytes[81], bytes[82], bytes[83]]) as usize;
    let expected = 84usize.saturating_add(count.saturating_mul(50));
    Err(format!(
        "Corrupt binary STL byte length: header declares {count} triangle(s) ({expected} bytes), got {} bytes",
        bytes.len()
    ))
}

fn build_enclosure(spec: &EnclosureSpec, root: &Path) -> Result<BuiltEnclosure, ApiError> {
    let (EnclosureSpec::Parametric {
        standoffs,
        openings,
        ..
    }
    | EnclosureSpec::Stl {
        standoffs,
        openings,
        ..
    }) = spec;
    if standoffs.len() + openings.len() > MAX_ENCLOSURE_FEATURES {
        return Err(invalid(
            "enclosure",
            format!("en çok {MAX_ENCLOSURE_FEATURES} vida direği ve açıklık verilebilir."),
            format!("at most {MAX_ENCLOSURE_FEATURES} standoffs and openings are accepted."),
        ));
    }
    match spec {
        EnclosureSpec::Parametric {
            inner_size_mm,
            wall_thickness_mm,
            pose,
            standoffs,
            openings,
        } => {
            let ix = check_pos("enclosure.inner_size_mm[0]", inner_size_mm[0])?;
            let iy = check_pos("enclosure.inner_size_mm[1]", inner_size_mm[1])?;
            let iz = check_pos("enclosure.inner_size_mm[2]", inner_size_mm[2])?;
            let w = check_pos("enclosure.wall_thickness_mm", *wall_thickness_mm)?;
            let tf = pose.to_transform("enclosure.pose")?;
            let (hx, hy, hz) = (0.5 * ix, 0.5 * iy, 0.5 * iz);
            let (ox, oy, oz) = (hx + w, hy + w, hz + w);

            // Group openings by wall and validate that each lies strictly inside its wall span.
            let mut openings_by_wall: BTreeMap<FaceAxis, Vec<&OpeningSpec>> = BTreeMap::new();
            let mut seen_op_ids = std::collections::BTreeSet::new();
            for op in openings {
                if op.id.trim().is_empty() || !seen_op_ids.insert(op.id.clone()) {
                    return Err(invalid(
                        format!("enclosure.openings[{}].id", op.id),
                        "açıklık kimliği boş veya yinelenmiş.",
                        "opening id is empty or duplicate.",
                    ));
                }
                openings_by_wall.entry(op.wall).or_default().push(op);
            }

            let mut solids = Vec::new();
            let mut built_openings = Vec::new();

            // 6 non-overlapping walls that seal completely along the edges:
            // ±z: XY outer [-ox, ox] x [-oy, oy], z in [-oz, -hz] and [hz, oz]
            // ±x: YZ outer [-oy, oy] x [-hz, hz], x in [-ox, -hx] and [hx, ox]
            // ±y: XZ outer [-hx, hx] x [-hz, hz], y in [-oy, -hy] and [hy, oy]
            // (outward face, sketch plane, sketch half-extents, shift, centre-to-inner-face distance)
            type WallSpec = (FaceAxis, SketchPlane, [f64; 2], [f64; 3], f64);
            let wall_specs: [WallSpec; 6] = [
                (
                    FaceAxis::NegZ,
                    SketchPlane::Xy,
                    [ox, oy],
                    [0.0, 0.0, -oz],
                    hz,
                ),
                (
                    FaceAxis::PosZ,
                    SketchPlane::Xy,
                    [ox, oy],
                    [0.0, 0.0, hz],
                    hz,
                ),
                (
                    FaceAxis::NegX,
                    SketchPlane::Yz,
                    [oy, hz],
                    [-ox, 0.0, 0.0],
                    hx,
                ),
                (
                    FaceAxis::PosX,
                    SketchPlane::Yz,
                    [oy, hz],
                    [hx, 0.0, 0.0],
                    hx,
                ),
                (
                    FaceAxis::NegY,
                    SketchPlane::Xz,
                    [hx, hz],
                    [0.0, -oy, 0.0],
                    hy,
                ),
                (
                    FaceAxis::PosY,
                    SketchPlane::Xz,
                    [hx, hz],
                    [0.0, hy, 0.0],
                    hy,
                ),
            ];

            for (face, plane, outer_half, shift, inner_dist) in wall_specs {
                let outer_rect = rect_poly_2d(0.0, 0.0, 2.0 * outer_half[0], 2.0 * outer_half[1]);
                let mut holes = Vec::new();
                if let Some(ops) = openings_by_wall.get(&face) {
                    for op in ops {
                        let loop2 = opening_to_loop_2d(op)?;
                        for &[u, v] in &loop2 {
                            if u.abs() >= outer_half[0] - 1e-4 || v.abs() >= outer_half[1] - 1e-4 {
                                return Err(invalid(
                                    format!("enclosure.openings[{}]", op.id),
                                    format!(
                                        "açıklık {} duvar sınırlarının dışına taşıyor (duvar yarı-ölçüsü: {:.2} x {:.2} mm).",
                                        face.as_str(),
                                        outer_half[0],
                                        outer_half[1]
                                    ),
                                    format!(
                                        "opening exceeds {} wall bounds (wall half-extents: {:.2} x {:.2} mm).",
                                        face.as_str(),
                                        outer_half[0],
                                        outer_half[1]
                                    ),
                                ));
                            }
                        }
                        holes.push(loop2);

                        let n_loc = face.normal();
                        let (u_loc, v_loc) = face.uv_axes();
                        let uv_off = add3(
                            scale3(u_loc, op.center_uv_mm[0]),
                            scale3(v_loc, op.center_uv_mm[1]),
                        );
                        let inner_c = add3(scale3(n_loc, inner_dist), uv_off);
                        let outer_c = add3(scale3(n_loc, inner_dist + w), uv_off);
                        built_openings.push(BuiltOpening {
                            id: op.id.clone(),
                            purpose: op.purpose.clone(),
                            connector_refdes: op.connector_refdes.clone(),
                            inner_center: tf.apply_point(inner_c),
                            outer_center: tf.apply_point(outer_c),
                            outward_normal: normalize3(tf.apply_vector(n_loc)).unwrap_or(n_loc),
                            u_axis: normalize3(tf.apply_vector(u_loc)).unwrap_or(u_loc),
                            v_axis: normalize3(tf.apply_vector(v_loc)).unwrap_or(v_loc),
                            shape: op.shape.clone(),
                        });
                    }
                }
                let mut wall_mesh =
                    extrude_polygon(&outer_rect, &holes, w, plane, false).map_err(|e| {
                        invalid(
                            format!("enclosure.wall[{}]", face.as_str()),
                            format!("kutu duvarı üretilemedi: {e}"),
                            format!("failed to build enclosure wall {}: {e}", face.as_str()),
                        )
                    })?;
                wall_mesh
                    .translate(shift)
                    .map_err(|e| invalid("enclosure", &e, &e))?;
                wall_mesh
                    .transform(&tf)
                    .map_err(|e| invalid("enclosure.pose", &e, &e))?;
                solids.push(SolidBody::new(
                    format!("enclosure:wall_{}", face.as_str()),
                    "enclosure_wall",
                    "df-cad extrude_polygon",
                    false,
                    wall_mesh,
                ));
            }

            // Build hollow screw standoffs inside the cavity
            let mut built_standoffs = Vec::new();
            for st in standoffs {
                let h = check_pos(
                    &format!("enclosure.standoffs[{}].height_mm", st.id),
                    st.height_mm,
                )?;
                let od = check_pos(
                    &format!("enclosure.standoffs[{}].outer_diameter_mm", st.id),
                    st.outer_diameter_mm,
                )?;
                let hd = check_pos(
                    &format!("enclosure.standoffs[{}].hole_diameter_mm", st.id),
                    st.hole_diameter_mm,
                )?;
                if hd >= od - 1e-4 {
                    return Err(invalid(
                        format!("enclosure.standoffs[{}].hole_diameter_mm", st.id),
                        "vida direği delik çapı dış çaptan küçük olmalı.",
                        "standoff hole_diameter_mm must be smaller than outer_diameter_mm.",
                    ));
                }
                if h > iz + 1e-6 {
                    return Err(invalid(
                        format!("enclosure.standoffs[{}].height_mm", st.id),
                        "vida direği yüksekliği kutu iç yüksekliğini aşıyor.",
                        "standoff height_mm exceeds enclosure inner Z height.",
                    ));
                }
                if !matches!(st.base_face, FaceAxis::NegZ | FaceAxis::PosZ) {
                    return Err(invalid(
                        format!("enclosure.standoffs[{}].base_face", st.id),
                        "vida direği tabanı -z veya +z olmalıdır.",
                        "standoff base_face must be -z or +z.",
                    ));
                }
                let outer_ring = circle_poly_2d(
                    st.position_xy_mm[0],
                    st.position_xy_mm[1],
                    0.5 * od,
                    HOLE_SEGMENTS,
                );
                let inner_ring = circle_poly_2d(
                    st.position_xy_mm[0],
                    st.position_xy_mm[1],
                    0.5 * hd,
                    HOLE_SEGMENTS,
                );
                let mut smesh =
                    extrude_polygon(&outer_ring, &[inner_ring], h, SketchPlane::Xy, false)
                        .map_err(|e| invalid(format!("enclosure.standoffs[{}]", st.id), &e, &e))?;
                let (z_base, z_top, inward_local) = if st.base_face == FaceAxis::NegZ {
                    (-hz, -hz + h, [0.0, 0.0, 1.0])
                } else {
                    (hz - h, hz - h, [0.0, 0.0, -1.0])
                };
                smesh
                    .translate([0.0, 0.0, z_base])
                    .map_err(|e| invalid(format!("enclosure.standoffs[{}]", st.id), &e, &e))?;
                smesh
                    .transform(&tf)
                    .map_err(|e| invalid("enclosure.pose", &e, &e))?;
                solids.push(SolidBody::new(
                    format!("enclosure:standoff_{}", st.id),
                    "enclosure_standoff",
                    "df-cad extrude_polygon",
                    false,
                    smesh,
                ));
                built_standoffs.push(BuiltStandoff {
                    id: st.id.clone(),
                    board_hole_id: st.board_hole_id.clone(),
                    top_center: tf.apply_point([st.position_xy_mm[0], st.position_xy_mm[1], z_top]),
                    inward_axis: normalize3(tf.apply_vector(inward_local)).unwrap_or(inward_local),
                    outer_diameter_mm: od,
                    hole_diameter_mm: hd,
                });
            }

            Ok(BuiltEnclosure {
                solids,
                openings: built_openings,
                standoffs: built_standoffs,
                is_stl: false,
                stl_validation: None,
            })
        }
        EnclosureSpec::Stl {
            stl_base64,
            stl_ascii,
            path,
            unit,
            pose,
            standoffs,
            openings,
        } => {
            let _ = unit_to_mm_scale(unit).map_err(|e| invalid("enclosure.unit", &e, &e))?;
            let (raw_bytes, label) = if let Some(b64) = stl_base64.as_deref() {
                let bytes = crate::decode_base64(b64).map_err(|e| {
                    invalid(
                        "enclosure.stl_base64",
                        format!("geçersiz STL base64 verisi: {e}"),
                        format!("invalid STL base64 data: {e}"),
                    )
                })?;
                (bytes, "uploaded.stl".to_string())
            } else if let Some(txt) = stl_ascii.as_deref() {
                (txt.as_bytes().to_vec(), "inline_ascii.stl".to_string())
            } else if let Some(rel) = path.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
                let full = crate::resolve_safe_workspace_path(root, rel)
                    .map_err(|e| invalid("enclosure.path", &e, &e))?;
                let bytes = fs::read(&full).map_err(|e| {
                    invalid(
                        "enclosure.path",
                        format!("STL dosyası okunamadı '{rel}': {e}"),
                        format!("cannot read STL file '{rel}': {e}"),
                    )
                })?;
                (bytes, rel.to_string())
            } else {
                return Err(invalid(
                    "enclosure",
                    "STL kutusu için stl_base64, stl_ascii veya path verilmelidir.",
                    "STL enclosure requires stl_base64, stl_ascii, or path.",
                ));
            };

            validate_stl_integrity(&raw_bytes).map_err(|e| {
                invalid(
                    "enclosure.stl",
                    format!("bozuk STL dosyası: {e}"),
                    format!("corrupt STL file: {e}"),
                )
            })?;

            let loaded = parse_stl_bytes(&raw_bytes, &label, unit).map_err(|e| {
                invalid(
                    "enclosure.stl",
                    format!("STL ayrıştırılamadı: {e}"),
                    format!("failed to parse STL: {e}"),
                )
            })?;
            if loaded.summary.degenerate_count > 0 && loaded.summary.triangle_count == 0 {
                return Err(invalid(
                    "enclosure.stl",
                    "STL tümüyle dejenere üçgenlerden oluşuyor.",
                    "STL consists solely of degenerate triangles.",
                ));
            }
            let mut mesh = TriMesh::from_loaded_mesh(&loaded, 1e-5).map_err(|e| {
                invalid(
                    "enclosure.stl",
                    format!("STL ağı oluşturulamadı: {e}"),
                    format!("failed to weld STL mesh: {e}"),
                )
            })?;
            let validation = mesh.ensure_watertight().map_err(|e| {
                invalid(
                    "enclosure.stl",
                    format!("STL kapalı ve tutarlı katı (watertight) değil: {e}"),
                    format!("STL mesh is not a watertight solid: {e}"),
                )
            })?;
            let tf = pose.to_transform("enclosure.pose")?;
            let (lmin, lmax) = mesh.bounds_mm();
            mesh.transform(&tf)
                .map_err(|e| invalid("enclosure.pose", &e, &e))?;

            let solid = SolidBody::new(
                format!("enclosure:stl:{label}"),
                "enclosure_stl",
                format!("df-cad-bridge ({})", loaded.summary.format),
                false,
                mesh,
            );

            // Map any declared openings & standoffs relative to the STL local AABB/pose.
            let mut built_openings = Vec::new();
            for op in openings {
                let _ = opening_to_loop_2d(op)?;
                let n_loc = op.wall.normal();
                let (u_loc, v_loc) = op.wall.uv_axes();
                let dist_out = match op.wall {
                    FaceAxis::PosX => lmax[0],
                    FaceAxis::NegX => -lmin[0],
                    FaceAxis::PosY => lmax[1],
                    FaceAxis::NegY => -lmin[1],
                    FaceAxis::PosZ => lmax[2],
                    FaceAxis::NegZ => -lmin[2],
                };
                let uv_off = add3(
                    scale3(u_loc, op.center_uv_mm[0]),
                    scale3(v_loc, op.center_uv_mm[1]),
                );
                let outer_c = add3(scale3(n_loc, dist_out), uv_off);
                built_openings.push(BuiltOpening {
                    id: op.id.clone(),
                    purpose: op.purpose.clone(),
                    connector_refdes: op.connector_refdes.clone(),
                    // The wall thickness of a user mesh is unknown, so the outer face is used.
                    inner_center: tf.apply_point(outer_c),
                    outer_center: tf.apply_point(outer_c),
                    outward_normal: normalize3(tf.apply_vector(n_loc)).unwrap_or(n_loc),
                    u_axis: normalize3(tf.apply_vector(u_loc)).unwrap_or(u_loc),
                    v_axis: normalize3(tf.apply_vector(v_loc)).unwrap_or(v_loc),
                    shape: op.shape.clone(),
                });
            }
            let mut built_standoffs = Vec::new();
            for st in standoffs {
                let h = check_pos(
                    &format!("enclosure.standoffs[{}].height_mm", st.id),
                    st.height_mm,
                )?;
                let od = check_pos(
                    &format!("enclosure.standoffs[{}].outer_diameter_mm", st.id),
                    st.outer_diameter_mm,
                )?;
                let hd = check_pos(
                    &format!("enclosure.standoffs[{}].hole_diameter_mm", st.id),
                    st.hole_diameter_mm,
                )?;
                if hd >= od - 1e-4 {
                    return Err(invalid(
                        format!("enclosure.standoffs[{}].hole_diameter_mm", st.id),
                        "vida direği delik çapı dış çaptan küçük olmalı.",
                        "standoff hole_diameter_mm must be smaller than outer_diameter_mm.",
                    ));
                }
                if !matches!(st.base_face, FaceAxis::NegZ | FaceAxis::PosZ) {
                    return Err(invalid(
                        format!("enclosure.standoffs[{}].base_face", st.id),
                        "vida direği tabanı -z veya +z olmalıdır.",
                        "standoff base_face must be -z or +z.",
                    ));
                }
                let (z_top, inward_local) = if st.base_face == FaceAxis::NegZ {
                    (lmin[2] + h, [0.0, 0.0, 1.0])
                } else {
                    (lmax[2] - h, [0.0, 0.0, -1.0])
                };
                built_standoffs.push(BuiltStandoff {
                    id: st.id.clone(),
                    board_hole_id: st.board_hole_id.clone(),
                    top_center: tf.apply_point([st.position_xy_mm[0], st.position_xy_mm[1], z_top]),
                    inward_axis: normalize3(tf.apply_vector(inward_local)).unwrap_or(inward_local),
                    outer_diameter_mm: od,
                    hole_diameter_mm: hd,
                });
            }

            Ok(BuiltEnclosure {
                solids: vec![solid],
                openings: built_openings,
                standoffs: built_standoffs,
                is_stl: true,
                stl_validation: Some(validation),
            })
        }
    }
}

// ============================================================================
// Check 1: Crystal face <-> SiPM active area optical alignment & coupling gap
// ============================================================================

fn check_optical_coupling(
    crystal: &BuiltCrystal,
    sipm: &BuiltSipm,
    coupling: &CouplingSpec,
    opts: &CheckOptions,
) -> Result<OpticalCouplingReport, ApiError> {
    let nom = check_nonneg(
        "coupling.nominal_thickness_mm",
        coupling.nominal_thickness_mm,
    )?;
    if let Some(mn) = coupling.min_thickness_mm {
        check_nonneg("coupling.min_thickness_mm", mn)?;
    }
    if let Some(mx) = coupling.max_thickness_mm {
        check_nonneg("coupling.max_thickness_mm", mx)?;
    }

    let cf = &crystal.readout_face;
    let sf = &sipm.active_face;

    // Ideal face-to-face alignment has `cf.normal == -sf.normal`.
    let cos_align = dot3(cf.normal, scale3(sf.normal, -1.0)).clamp(-1.0, 1.0);
    let tilt_deg = cos_align.acos().to_degrees();
    let facing_opposite = cos_align > 0.0;

    let d_center = sub3(sf.center, cf.center);
    let offset_u = dot3(d_center, cf.u_axis);
    let offset_v = dot3(d_center, cf.v_axis);
    let lateral_offset = offset_u.hypot(offset_v);
    let gap_center = dot3(d_center, cf.normal);

    // Project SiPM active polygon onto crystal readout plane & evaluate corner gaps.
    let mut sipm_proj_uv = Vec::with_capacity(sf.poly_uv.len());
    let mut gap_min = f64::INFINITY;
    let mut gap_max = f64::NEG_INFINITY;
    for &[su, sv] in &sf.poly_uv {
        let pw = sf.to_world(su, sv, 0.0);
        let rel = sub3(pw, cf.center);
        let g = dot3(rel, cf.normal);
        gap_min = gap_min.min(g);
        gap_max = gap_max.max(g);
        sipm_proj_uv.push([dot3(rel, cf.u_axis), dot3(rel, cf.v_axis)]);
    }
    let sipm_proj_ccw = ensure_ccw_2d(sipm_proj_uv);
    let overlap_poly = clip_convex_polygon_2d(&sipm_proj_ccw, &cf.poly_uv);
    let overlap_area = if facing_opposite {
        poly_signed_area_2d(&overlap_poly).abs()
    } else {
        0.0
    };

    let c_area = cf.area_mm2.max(1e-12);
    let s_area = sf.area_mm2.max(1e-12);
    let overlap_pct_crystal = (100.0 * overlap_area / c_area).clamp(0.0, 100.0);
    let overlap_pct_sipm = (100.0 * overlap_area / s_area).clamp(0.0, 100.0);
    let crystal_overhang_area = (c_area - overlap_area).max(0.0);
    let sipm_unused_area = (s_area - overlap_area).max(0.0);
    let crystal_max_overhang = if facing_opposite {
        max_overhang_mm_2d(&cf.poly_uv, &sipm_proj_ccw)
    } else {
        0.0
    };
    let sipm_max_overhang = if facing_opposite {
        max_overhang_mm_2d(&sipm_proj_ccw, &cf.poly_uv)
    } else {
        0.0
    };
    let gap_error = gap_center - nom;

    let mut notes = Vec::new();
    let mut ok = true;
    if !facing_opposite {
        ok = false;
        notes.push(text(
            "SiPM etkin yüzü kristal okuma yüzüne bakmıyor (yüz normalleri karşıt değil).",
            "SiPM active face is not facing the crystal readout face (normals are not opposed).",
        ));
    }
    if gap_min < -TOUCH_EPS_MM {
        ok = false;
        notes.push(text(
            format!(
                "Kristal ile SiPM etkin yüzü çarpışıyor (en küçük boşluk {:.4} mm).",
                gap_min
            ),
            format!(
                "Crystal and SiPM active face collide (minimum gap {:.4} mm).",
                gap_min
            ),
        ));
    }
    if lateral_offset > opts.max_optical_offset_mm {
        ok = false;
        notes.push(text(
            format!(
                "Yanal kayma ({:.3} mm) eşiği ({:.3} mm) aşıyor.",
                lateral_offset, opts.max_optical_offset_mm
            ),
            format!(
                "Lateral offset ({:.3} mm) exceeds limit ({:.3} mm).",
                lateral_offset, opts.max_optical_offset_mm
            ),
        ));
    }
    if tilt_deg > opts.max_optical_tilt_deg {
        ok = false;
        notes.push(text(
            format!(
                "Yüzey eğimi ({:.3}°) eşiği ({:.3}°) aşıyor; örtüşme alanı kristal düzlemine dik izdüşümle hesaplandı.",
                tilt_deg, opts.max_optical_tilt_deg
            ),
            format!(
                "Surface tilt ({:.3} deg) exceeds limit ({:.3} deg); overlap area is computed by orthogonal projection onto the crystal face plane.",
                tilt_deg, opts.max_optical_tilt_deg
            ),
        ));
    }
    if let Some(mn) = coupling.min_thickness_mm {
        if gap_min < mn - 1e-6 {
            ok = false;
            notes.push(text(
                format!(
                    "Kuplaj boşluğu alt sınırın altında ({:.4} < {:.4} mm).",
                    gap_min, mn
                ),
                format!(
                    "Coupling gap is below minimum ({:.4} < {:.4} mm).",
                    gap_min, mn
                ),
            ));
        }
    }
    if let Some(mx) = coupling.max_thickness_mm {
        if gap_max > mx + 1e-6 {
            ok = false;
            notes.push(text(
                format!(
                    "Kuplaj boşluğu üst sınırı aşıyor ({:.4} > {:.4} mm).",
                    gap_max, mx
                ),
                format!(
                    "Coupling gap exceeds maximum ({:.4} > {:.4} mm).",
                    gap_max, mx
                ),
            ));
        }
    }

    let status = if gap_min < -TOUCH_EPS_MM || !facing_opposite {
        "collision_or_inverted"
    } else if ok {
        "ok"
    } else {
        "misaligned"
    };

    Ok(OpticalCouplingReport {
        status,
        facing_opposite,
        lateral_offset_mm: r6(lateral_offset),
        offset_u_mm: r6(offset_u),
        offset_v_mm: r6(offset_v),
        tilt_deg: r6(tilt_deg),
        gap_center_mm: r6(gap_center),
        gap_min_mm: r6(gap_min),
        gap_max_mm: r6(gap_max),
        nominal_coupling_thickness_mm: r6(nom),
        gap_error_mm: r6(gap_error),
        coupling_kind: coupling.kind.clone(),
        crystal_face_area_mm2: r6(c_area),
        sipm_active_area_mm2: r6(s_area),
        overlap_area_mm2: r6(overlap_area),
        overlap_pct_of_crystal: r6(overlap_pct_crystal),
        overlap_pct_of_sipm: r6(overlap_pct_sipm),
        crystal_overhang_area_mm2: r6(crystal_overhang_area),
        sipm_unused_area_mm2: r6(sipm_unused_area),
        crystal_max_overhang_mm: r6(crystal_max_overhang),
        sipm_max_overhang_mm: r6(sipm_max_overhang),
        has_crystal_overhang: crystal_max_overhang > 1e-5,
        has_sipm_overhang: sipm_max_overhang > 1e-5,
        crystal_face_center_mm: r6_3(cf.center),
        sipm_active_center_mm: r6_3(sf.center),
        notes,
    })
}

// ============================================================================
// Check 2: Connector <-> enclosure opening alignment
// ============================================================================

fn check_connectors(
    specs: &[ConnectorSpec],
    pcb: Option<&BuiltPcb>,
    enclosure: Option<&BuiltEnclosure>,
) -> Result<Vec<ConnectorAlignmentItem>, ApiError> {
    let mut effective: Vec<ConnectorSpec> = specs.to_vec();
    if let Some(enc) = enclosure {
        for op in &enc.openings {
            if let Some(refdes) = op
                .connector_refdes
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                let already = effective
                    .iter()
                    .any(|c| c.part_refdes.eq_ignore_ascii_case(refdes));
                if !already {
                    effective.push(ConnectorSpec {
                        part_refdes: refdes.to_string(),
                        opening_id: Some(op.id.clone()),
                        axis_local: None,
                        mating_size_mm: None,
                        max_offset_mm: None,
                        max_angle_deg: None,
                        min_radial_clearance_mm: None,
                    });
                }
            }
        }
    }

    let mut out = Vec::with_capacity(effective.len());
    for c in &effective {
        let max_off = c.max_offset_mm.unwrap_or(0.5);
        let max_ang = c.max_angle_deg.unwrap_or(2.0);
        let min_clr = c.min_radial_clearance_mm.unwrap_or(0.2);

        let Some(part) = pcb.and_then(|p| {
            p.parts
                .iter()
                .find(|bp| bp.refdes.eq_ignore_ascii_case(&c.part_refdes))
        }) else {
            out.push(ConnectorAlignmentItem {
                part_refdes: c.part_refdes.clone(),
                opening_id: c.opening_id.clone(),
                status: "missing_part",
                offset_u_mm: None,
                offset_v_mm: None,
                radial_offset_mm: None,
                angle_error_deg: None,
                axial_distance_to_wall_mm: None,
                opening_clearance_mm: None,
                fits_through_opening: false,
                location_mm: [0.0; 3],
                is_representative: false,
                measurement_basis: "exact",
                measurement_label: measurement_label(false),
                message: text(
                    format!(
                        "Kart üzerinde '{}' adlı 3B gövdeli konnektör bulunamadı.",
                        c.part_refdes
                    ),
                    format!(
                        "Connector '{}' with a 3D body was not found on the PCB.",
                        c.part_refdes
                    ),
                ),
            });
            continue;
        };

        let lb = part.local_bounds;
        let center_local = [
            0.5 * (lb[0] + lb[2]),
            0.5 * (lb[1] + lb[3]),
            0.5 * (lb[4] + lb[5]),
        ];
        let center_world = part.world_tf.apply_point(center_local);
        let axis_local = match c.axis_local {
            Some(a) => normalize3(a).ok_or_else(|| {
                invalid(
                    format!("connectors[{}].axis_local", c.part_refdes),
                    "konnektör ekseni sıfır vektör olamaz.",
                    "connector axis_local must be non-zero.",
                )
            })?,
            None => [1.0, 0.0, 0.0],
        };
        let axis_world = normalize3(part.world_tf.apply_vector(axis_local)).unwrap_or(axis_local);

        let opening = enclosure.and_then(|enc| {
            if let Some(oid) = c.opening_id.as_deref() {
                enc.openings.iter().find(|o| o.id == oid)
            } else {
                enc.openings
                    .iter()
                    .filter(|o| {
                        o.connector_refdes
                            .as_deref()
                            .is_some_and(|r| r.eq_ignore_ascii_case(&c.part_refdes))
                            || o.purpose
                                .as_deref()
                                .is_some_and(|p| p.eq_ignore_ascii_case("connector"))
                    })
                    .min_by(|a, b| {
                        let da = dist2_3(center_world, a.inner_center);
                        let db = dist2_3(center_world, b.inner_center);
                        da.total_cmp(&db)
                    })
            }
        });

        let (mating_u, mating_v, is_rep) = if let Some([mw, mh]) = c.mating_size_mm {
            (
                check_pos(
                    &format!("connectors[{}].mating_size_mm[0]", c.part_refdes),
                    mw,
                )?,
                check_pos(
                    &format!("connectors[{}].mating_size_mm[1]", c.part_refdes),
                    mh,
                )?,
                false,
            )
        } else {
            // Project part local bounding box extents onto opening's (u, v) plane.
            let ex = lb[2] - lb[0];
            let ey = lb[3] - lb[1];
            let ez = lb[5] - lb[4];
            if let Some(op) = opening {
                let wx = part.world_tf.apply_vector([ex, 0.0, 0.0]);
                let wy = part.world_tf.apply_vector([0.0, ey, 0.0]);
                let wz = part.world_tf.apply_vector([0.0, 0.0, ez]);
                let span_u = dot3(wx, op.u_axis).abs()
                    + dot3(wy, op.u_axis).abs()
                    + dot3(wz, op.u_axis).abs();
                let span_v = dot3(wx, op.v_axis).abs()
                    + dot3(wy, op.v_axis).abs()
                    + dot3(wz, op.v_axis).abs();
                (span_u, span_v, part.body.is_representative)
            } else {
                (ey, ez, part.body.is_representative)
            }
        };

        let Some(op) = opening else {
            out.push(ConnectorAlignmentItem {
                part_refdes: c.part_refdes.clone(),
                opening_id: c.opening_id.clone(),
                status: "missing_opening",
                offset_u_mm: None,
                offset_v_mm: None,
                radial_offset_mm: None,
                angle_error_deg: None,
                axial_distance_to_wall_mm: None,
                opening_clearance_mm: None,
                fits_through_opening: false,
                location_mm: r6_3(center_world),
                is_representative: is_rep,
                measurement_basis: if is_rep { "representative" } else { "exact" },
                measurement_label: measurement_label(is_rep),
                message: text(
                    format!(
                        "Konnektör '{}' için eşleşen kutu açıklığı bulunamadı.",
                        c.part_refdes
                    ),
                    format!(
                        "No matching enclosure opening found for connector '{}'.",
                        c.part_refdes
                    ),
                ),
            });
            continue;
        };

        let rel = sub3(center_world, op.inner_center);
        let du = dot3(rel, op.u_axis);
        let dv = dot3(rel, op.v_axis);
        let radial = du.hypot(dv);
        let axial = dot3(sub3(op.inner_center, center_world), op.outward_normal);
        let cos_a = dot3(axis_world, op.outward_normal).clamp(-1.0, 1.0);
        let angle_err = cos_a.acos().to_degrees();

        let opening_clr = match op.shape {
            OpeningShapeSpec::Rect {
                width_mm,
                height_mm,
            } => {
                let clr_u = 0.5 * width_mm - (du.abs() + 0.5 * mating_u);
                let clr_v = 0.5 * height_mm - (dv.abs() + 0.5 * mating_v);
                clr_u.min(clr_v)
            }
            OpeningShapeSpec::Circle { diameter_mm } => {
                let r_op = 0.5 * diameter_mm;
                // Worst corner of the shifted rectangle from circle center
                let worst_r = (du.abs() + 0.5 * mating_u).hypot(dv.abs() + 0.5 * mating_v);
                r_op - worst_r
            }
        };

        let fits = opening_clr >= 0.0;
        let status = if !fits {
            "blocked"
        } else if radial > max_off || angle_err > max_ang || opening_clr < min_clr {
            "misaligned"
        } else {
            "ok"
        };
        let msg = match status {
            "ok" => text(
                format!(
                    "Konnektör '{}' açıklık '{}' ile hizalı (kayma {:.3} mm, açı {:.2}°, boşluk {:.3} mm).",
                    c.part_refdes, op.id, radial, angle_err, opening_clr
                ),
                format!(
                    "Connector '{}' aligns with opening '{}' (offset {:.3} mm, angle {:.2} deg, clearance {:.3} mm).",
                    c.part_refdes, op.id, radial, angle_err, opening_clr
                ),
            ),
            "blocked" => text(
                format!(
                    "Konnektör '{}' açıklık '{}' kenarına çarpıyor (boşluk {:.3} mm, kayma {:.3} mm).",
                    c.part_refdes, op.id, opening_clr, radial
                ),
                format!(
                    "Connector '{}' is blocked by opening '{}' edge (clearance {:.3} mm, offset {:.3} mm).",
                    c.part_refdes, op.id, opening_clr, radial
                ),
            ),
            _ => text(
                format!(
                    "Konnektör '{}' açıklık '{}' ile kaçık (kayma {:.3} mm, açı {:.2}°, boşluk {:.3} mm).",
                    c.part_refdes, op.id, radial, angle_err, opening_clr
                ),
                format!(
                    "Connector '{}' is misaligned with opening '{}' (offset {:.3} mm, angle {:.2} deg, clearance {:.3} mm).",
                    c.part_refdes, op.id, radial, angle_err, opening_clr
                ),
            ),
        };

        out.push(ConnectorAlignmentItem {
            part_refdes: c.part_refdes.clone(),
            opening_id: Some(op.id.clone()),
            status,
            offset_u_mm: Some(r6(du)),
            offset_v_mm: Some(r6(dv)),
            radial_offset_mm: Some(r6(radial)),
            angle_error_deg: Some(r6(angle_err)),
            axial_distance_to_wall_mm: Some(r6(axial)),
            opening_clearance_mm: Some(r6(opening_clr)),
            fits_through_opening: fits,
            location_mm: r6_3(op.inner_center),
            is_representative: is_rep,
            measurement_basis: if is_rep { "representative" } else { "exact" },
            measurement_label: measurement_label(is_rep),
            message: msg,
        });
    }
    Ok(out)
}

// ============================================================================
// Check 3: Screw standoff <-> PCB mounting hole alignment
// ============================================================================

fn check_mounting_holes(
    pcb: Option<&BuiltPcb>,
    enclosure: Option<&BuiltEnclosure>,
    opts: &CheckOptions,
) -> MountingHoleAlignmentReport {
    let Some(enc) = enclosure else {
        return MountingHoleAlignmentReport {
            items: Vec::new(),
            unmatched_board_holes: pcb
                .map(|p| p.holes.iter().map(|h| h.id.clone()).collect())
                .unwrap_or_default(),
            unmatched_standoffs: Vec::new(),
        };
    };
    let board_holes: &[BuiltBoardHole] = pcb.map(|p| p.holes.as_slice()).unwrap_or(&[]);
    let mut matched_holes = std::collections::BTreeSet::new();
    let mut unmatched_standoffs = Vec::new();
    let mut items = Vec::with_capacity(enc.standoffs.len());

    for st in &enc.standoffs {
        let hole = if let Some(hid) = st.board_hole_id.as_deref() {
            board_holes.iter().find(|h| h.id == hid)
        } else {
            board_holes.iter().min_by(|a, b| {
                let da = dist2_3(a.center_world, st.top_center);
                let db = dist2_3(b.center_world, st.top_center);
                da.total_cmp(&db)
            })
        };

        let Some(h) = hole else {
            unmatched_standoffs.push(st.id.clone());
            items.push(MountingHoleAlignmentItem {
                standoff_id: st.id.clone(),
                board_hole_id: None,
                status: "unmatched",
                axis_offset_mm: None,
                axis_angle_deg: None,
                axial_gap_mm: None,
                standoff_hole_diameter_mm: r6(st.hole_diameter_mm),
                standoff_outer_diameter_mm: r6(st.outer_diameter_mm),
                board_hole_diameter_mm: None,
                screw_clearance_mm: None,
                standoff_top_mm: r6_3(st.top_center),
                board_hole_center_mm: None,
                message: text(
                    format!(
                        "Vida direği '{}' için kartta eşleşen delik bulunamadı.",
                        st.id
                    ),
                    format!(
                        "No matching PCB mounting hole found for standoff '{}'.",
                        st.id
                    ),
                ),
            });
            continue;
        };

        matched_holes.insert(h.id.clone());
        let v = sub3(h.center_world, st.top_center);
        let proj = dot3(v, st.inward_axis);
        let perp = sub3(v, scale3(st.inward_axis, proj));
        let axis_offset = norm3(perp);
        let axis_angle = dot3(st.inward_axis, h.normal_world)
            .abs()
            .clamp(0.0, 1.0)
            .acos()
            .to_degrees();

        // Seating face of the board facing this standoff: whichever face (bottom or top) is closer
        // along `-st.inward_axis` (signed gap > 0 means hovering above standoff, < 0 means penetrating).
        let g_bot = dot3(sub3(h.board_bottom_z_origin, st.top_center), st.inward_axis);
        let g_top = dot3(sub3(h.board_top_z_origin, st.top_center), st.inward_axis);
        let axial_gap = if g_bot.abs() <= g_top.abs() {
            g_bot
        } else {
            g_top
        };

        let screw_clr = 0.5 * (h.diameter_mm - st.hole_diameter_mm) - axis_offset;
        let status = if axial_gap < -TOUCH_EPS_MM {
            "interference"
        } else if axis_offset > opts.max_hole_offset_mm
            || axis_angle > opts.max_hole_tilt_deg
            || axial_gap.abs() > opts.max_axial_seating_gap_mm
            || screw_clr < -1e-6
        {
            "misaligned"
        } else {
            "ok"
        };
        let message = match status {
            "ok" => text(
                format!(
                    "Vida direği '{}' ↔ kart deliği '{}' hizalı (eksen kayması {:.3} mm, oturma boşluğu {:.3} mm).",
                    st.id, h.id, axis_offset, axial_gap
                ),
                format!(
                    "Standoff '{}' aligns with board hole '{}' (axis offset {:.3} mm, seating gap {:.3} mm).",
                    st.id, h.id, axis_offset, axial_gap
                ),
            ),
            "interference" => text(
                format!(
                    "Kart deliği '{}' vida direği '{}' içine giriyor (eksenel aralık {:.3} mm).",
                    h.id, st.id, axial_gap
                ),
                format!(
                    "Board hole '{}' interferes axially with standoff '{}' (axial gap {:.3} mm).",
                    h.id, st.id, axial_gap
                ),
            ),
            _ => text(
                format!(
                    "Vida direği '{}' ↔ kart deliği '{}' kaçık (eksen kayması {:.3} mm, açı {:.2}°, oturma boşluğu {:.3} mm).",
                    st.id, h.id, axis_offset, axis_angle, axial_gap
                ),
                format!(
                    "Standoff '{}' is misaligned with board hole '{}' (axis offset {:.3} mm, angle {:.2} deg, seating gap {:.3} mm).",
                    st.id, h.id, axis_offset, axis_angle, axial_gap
                ),
            ),
        };

        items.push(MountingHoleAlignmentItem {
            standoff_id: st.id.clone(),
            board_hole_id: Some(h.id.clone()),
            status,
            axis_offset_mm: Some(r6(axis_offset)),
            axis_angle_deg: Some(r6(axis_angle)),
            axial_gap_mm: Some(r6(axial_gap)),
            standoff_hole_diameter_mm: r6(st.hole_diameter_mm),
            standoff_outer_diameter_mm: r6(st.outer_diameter_mm),
            board_hole_diameter_mm: Some(r6(h.diameter_mm)),
            screw_clearance_mm: Some(r6(screw_clr)),
            standoff_top_mm: r6_3(st.top_center),
            board_hole_center_mm: Some(r6_3(h.center_world)),
            message,
        });
    }

    let unmatched_board_holes: Vec<String> = board_holes
        .iter()
        .filter(|h| !matched_holes.contains(&h.id))
        .map(|h| h.id.clone())
        .collect();

    MountingHoleAlignmentReport {
        items,
        unmatched_board_holes,
        unmatched_standoffs,
    }
}

// ============================================================================
// Check 4: Direct line-of-sight light-path ray scan
// ============================================================================

fn opening_sample_points(op: &BuiltOpening, target_samples: usize) -> Vec<[f64; 3]> {
    let n = target_samples.clamp(1, MAX_RAY_SAMPLES_PER_OPENING);
    let side = (n as f64).sqrt().round().max(1.0) as usize;
    let out_offset = scale3(op.outward_normal, 0.02);
    let mut pts = Vec::with_capacity(side * side + 1);
    // Always include exact opening center first so small pinholes are guaranteed to be sampled.
    pts.push(add3(op.outer_center, out_offset));
    if side <= 1 {
        return pts;
    }
    match op.shape {
        OpeningShapeSpec::Rect {
            width_mm,
            height_mm,
        } => {
            let denom = (side - 1) as f64;
            for iu in 0..side {
                let fu = -0.45 + 0.90 * (iu as f64) / denom;
                for iv in 0..side {
                    let fv = -0.45 + 0.90 * (iv as f64) / denom;
                    if fu.abs() < 1e-9 && fv.abs() < 1e-9 {
                        continue;
                    }
                    let p = add3(
                        op.outer_center,
                        add3(
                            out_offset,
                            add3(
                                scale3(op.u_axis, fu * width_mm),
                                scale3(op.v_axis, fv * height_mm),
                            ),
                        ),
                    );
                    pts.push(p);
                }
            }
        }
        OpeningShapeSpec::Circle { diameter_mm } => {
            let r = 0.5 * diameter_mm;
            let rings = (side / 2).max(1);
            for ring in 1..=rings {
                let rad = r * 0.9 * (ring as f64) / (rings as f64);
                let count = 6 * ring;
                for k in 0..count {
                    let th = TAU * (k as f64) / (count as f64);
                    let p = add3(
                        op.outer_center,
                        add3(
                            out_offset,
                            add3(
                                scale3(op.u_axis, rad * th.cos()),
                                scale3(op.v_axis, rad * th.sin()),
                            ),
                        ),
                    );
                    pts.push(p);
                }
            }
        }
    }
    pts
}

fn fibonacci_sphere_dirs(count: usize) -> Vec<[f64; 3]> {
    if count == 0 {
        return Vec::new();
    }
    let golden = PI * (3.0 - 5.0_f64.sqrt());
    (0..count)
        .map(|i| {
            let y = 1.0 - 2.0 * (i as f64 + 0.5) / (count as f64);
            let r = (1.0 - y * y).max(0.0).sqrt();
            let th = golden * (i as f64);
            [r * th.cos(), y, r * th.sin()]
        })
        .collect()
}

fn check_light_paths(
    enclosure: &BuiltEnclosure,
    crystal: Option<&BuiltCrystal>,
    sipm: Option<&BuiltSipm>,
    pcb: Option<&BuiltPcb>,
    opts: &CheckOptions,
) -> Option<LightPathReport> {
    if crystal.is_none() && sipm.is_none() {
        return None;
    }

    // Build occluder lists separated by exact vs representative-height bodies.
    let mut exact_occluders: Vec<&SolidBody> = Vec::new();
    let mut rep_occluders: Vec<&SolidBody> = Vec::new();
    for s in &enclosure.solids {
        exact_occluders.push(s);
    }
    if let Some(p) = pcb {
        exact_occluders.push(&p.board_body);
        for part in &p.parts {
            if part.body.is_representative {
                rep_occluders.push(&part.body);
            } else {
                exact_occluders.push(&part.body);
            }
        }
    }

    let is_blocked = |orig: [f64; 3],
                      dir: [f64; 3],
                      t_max: f64,
                      extra_exact: Option<&SolidBody>|
     -> (bool, bool) {
        let mut hit_exact = false;
        for occ in &exact_occluders {
            if occ.bvh.ray_hit(orig, dir, RAY_EPS_MM, t_max).is_some() {
                hit_exact = true;
                break;
            }
        }
        if !hit_exact {
            if let Some(ex) = extra_exact {
                if ex.bvh.ray_hit(orig, dir, RAY_EPS_MM, t_max).is_some() {
                    hit_exact = true;
                }
            }
        }
        if hit_exact {
            return (true, false);
        }
        for occ in &rep_occluders {
            if occ.bvh.ray_hit(orig, dir, RAY_EPS_MM, t_max).is_some() {
                return (true, true);
            }
        }
        (false, false)
    };

    let mut rays_tested = 0usize;
    let mut crystal_direct_paths = 0usize;
    let mut sipm_direct_paths = 0usize;
    let mut shadowed_only_by_rep = 0usize;
    let mut direct_paths: Vec<DirectLightRayHit> = Vec::new();
    const MAX_REPORTED_HITS: usize = 64;

    // 1. Ray scan from every declared enclosure opening to crystal & SiPM sample points.
    for op in &enclosure.openings {
        let src_pts = opening_sample_points(op, opts.ray_samples_per_opening);
        if let Some(cr) = crystal {
            for &s in &src_pts {
                for &t in &cr.sample_points {
                    let delta = sub3(t, s);
                    let dist = norm3(delta);
                    if dist <= 1e-4 {
                        continue;
                    }
                    let dir = scale3(delta, 1.0 / dist);
                    rays_tested += 1;
                    let (blocked, rep_only) =
                        is_blocked(s, dir, dist - 2e-4, sipm.map(|sp| &sp.body));
                    if !blocked {
                        crystal_direct_paths += 1;
                        if direct_paths.len() < MAX_REPORTED_HITS {
                            direct_paths.push(DirectLightRayHit {
                                opening_id: op.id.clone(),
                                target: "crystal",
                                entry_point_mm: r6_3(s),
                                target_point_mm: r6_3(t),
                                distance_mm: r6(dist),
                            });
                        }
                    } else if rep_only {
                        shadowed_only_by_rep += 1;
                    }
                }
            }
        }
        if let Some(sp) = sipm {
            for &s in &src_pts {
                for &t in &sp.sample_points {
                    let delta = sub3(t, s);
                    let dist = norm3(delta);
                    if dist <= 1e-4 {
                        continue;
                    }
                    let dir = scale3(delta, 1.0 / dist);
                    rays_tested += 1;
                    let (blocked, rep_only) =
                        is_blocked(s, dir, dist - 2e-4, crystal.map(|cr| &cr.body));
                    if !blocked {
                        sipm_direct_paths += 1;
                        if direct_paths.len() < MAX_REPORTED_HITS {
                            direct_paths.push(DirectLightRayHit {
                                opening_id: op.id.clone(),
                                target: "sipm",
                                entry_point_mm: r6_3(s),
                                target_point_mm: r6_3(t),
                                distance_mm: r6(dist),
                            });
                        }
                    } else if rep_only {
                        shadowed_only_by_rep += 1;
                    }
                }
            }
        }
    }

    // 2. Omnidirectional escape scan from crystal & SiPM (catches undeclared holes in STL
    //    enclosures or unsealed seams).
    let n_sphere = if enclosure.is_stl || enclosure.openings.is_empty() {
        opts.stl_sphere_rays.min(MAX_STL_SPHERE_RAYS)
    } else {
        opts.stl_sphere_rays.min(128)
    };
    if n_sphere > 0 {
        let mut enc_aabb = enclosure.solids[0].bvh.root_aabb().unwrap_or(Aabb {
            min: [-100.0; 3],
            max: [100.0; 3],
        });
        for s in enclosure.solids.iter().skip(1) {
            if let Some(b) = s.bvh.root_aabb() {
                enc_aabb = enc_aabb.union(b);
            }
        }
        let diag = norm3(sub3(enc_aabb.max, enc_aabb.min)).max(10.0) * 2.0;
        let dirs = fibonacci_sphere_dirs(n_sphere);

        let mut scan_escape = |target_name: &'static str,
                               origin: [f64; 3],
                               extra_occ: Option<&SolidBody>,
                               counter: &mut usize| {
            for &dir in &dirs {
                rays_tested += 1;
                let (blocked, rep_only) = is_blocked(origin, dir, diag, extra_occ);
                if !blocked {
                    *counter += 1;
                    if direct_paths.len() < MAX_REPORTED_HITS {
                        direct_paths.push(DirectLightRayHit {
                            opening_id: if enclosure.is_stl {
                                "stl_unblocked_ray".to_string()
                            } else {
                                "enclosure_gap".to_string()
                            },
                            target: target_name,
                            entry_point_mm: r6_3(add3(origin, scale3(dir, diag))),
                            target_point_mm: r6_3(origin),
                            distance_mm: r6(diag),
                        });
                    }
                } else if rep_only {
                    shadowed_only_by_rep += 1;
                }
            }
        };

        if let Some(cr) = crystal {
            let center = mid3(cr.body.bounds_min, cr.body.bounds_max);
            scan_escape(
                "crystal",
                center,
                sipm.map(|sp| &sp.body),
                &mut crystal_direct_paths,
            );
        }
        if let Some(sp) = sipm {
            let origin = add3(sp.active_face.center, scale3(sp.active_face.normal, 0.01));
            scan_escape(
                "sipm",
                origin,
                crystal.map(|cr| &cr.body),
                &mut sipm_direct_paths,
            );
        }
    }

    let total_found = crystal_direct_paths + sipm_direct_paths;
    let (verdict, verdict_text) = if total_found > 0 {
        (
            "direct_path_found",
            text("Doğrudan ışık yolu bulundu", "Direct light path found"),
        )
    } else {
        (
            "no_direct_path_found",
            text("Doğrudan yol bulunmadı", "No direct path found"),
        )
    };

    Some(LightPathReport {
        verdict,
        verdict_text,
        model_scope: "direct_line_of_sight_raycast_only",
        reflections_modeled: false,
        material_transmittance_modeled: false,
        rays_tested,
        direct_paths_found: total_found,
        crystal_direct_paths,
        sipm_direct_paths,
        shadowed_only_by_representative_parts: shadowed_only_by_rep,
        direct_paths,
        limitation_note: text(
            "Bu denetim yalnızca açıklıklardan kristale veya SiPM'e doğrudan görüş hattı ışın taraması yapar. Yüzey yansımaları ve malzeme geçirgenliği dışarıdadır; 'doğrudan yol bulunmadı' sonucu kutunun tam sızdırmaz olduğunu kanıtlamaz. Işın sayısı sonludur; STL kutuda bildirilmemiş küçük bir delik ışınların arasında kalabilir.",
            "This check traces direct line-of-sight rays from openings to the crystal or SiPM only. Surface reflections and material transmittance are excluded; 'no direct path found' does not certify complete optical sealing. The number of rays is finite; a small undeclared hole in an STL enclosure can fall between them.",
        ),
    })
}

// ============================================================================
// Top-level assembly evaluator & HTTP handler
// ============================================================================

pub fn evaluate(
    root: &Path,
    req: &AssemblyCheckRequest,
) -> Result<AssemblyCheckResponse, ApiError> {
    check_nonneg("options.min_clearance_mm", req.options.min_clearance_mm)?;
    check_nonneg(
        "options.max_optical_offset_mm",
        req.options.max_optical_offset_mm,
    )?;
    check_nonneg(
        "options.max_optical_tilt_deg",
        req.options.max_optical_tilt_deg,
    )?;
    check_nonneg("options.max_hole_offset_mm", req.options.max_hole_offset_mm)?;
    check_nonneg("options.max_hole_tilt_deg", req.options.max_hole_tilt_deg)?;
    check_nonneg(
        "options.max_axial_seating_gap_mm",
        req.options.max_axial_seating_gap_mm,
    )?;
    if req.options.ray_samples_per_opening == 0
        || req.options.ray_samples_per_opening > MAX_RAY_SAMPLES_PER_OPENING
    {
        return Err(invalid(
            "options.ray_samples_per_opening",
            format!("1..={MAX_RAY_SAMPLES_PER_OPENING} aralığında olmalı."),
            format!("must be in 1..={MAX_RAY_SAMPLES_PER_OPENING}."),
        ));
    }
    if req.options.stl_sphere_rays > MAX_STL_SPHERE_RAYS {
        return Err(invalid(
            "options.stl_sphere_rays",
            format!("0..={MAX_STL_SPHERE_RAYS} aralığında olmalı."),
            format!("must be in 0..={MAX_STL_SPHERE_RAYS}."),
        ));
    }

    // 1. Build all components in the single shared right-handed [mm] coordinate system.
    let mut pcb = match &req.pcb {
        Some(spec) => Some(build_pcb(spec, root)?),
        None => None,
    };
    let crystal = match (&req.crystal, &req.project) {
        (Some(spec), _) => Some(build_crystal_from_spec(spec)?),
        (None, Some(proj)) => crystal_from_project(proj, root)?,
        (None, None) => None,
    };
    let sipm_spec_resolved = match (&req.sipm, &req.project) {
        (Some(spec), _) => Some(spec.clone()),
        (None, Some(proj)) => sipm_from_project(proj)?,
        (None, None) => None,
    };
    let sipm = match &sipm_spec_resolved {
        Some(spec) => Some(build_sipm(spec, pcb.as_ref())?),
        None => None,
    };
    // The given SiPM package replaces the footprint body of the part it is attached to; keeping both
    // would hide the active face behind an estimated block.
    let attached = sipm_spec_resolved
        .as_ref()
        .and_then(|s| s.attach_to_pcb_part.as_deref())
        .map(str::trim)
        .filter(|r| !r.is_empty());
    if let (Some(p), Some(refdes)) = (pcb.as_mut(), attached) {
        p.parts.retain(|b| !b.refdes.eq_ignore_ascii_case(refdes));
        p.skipped_parts.retain(|r| !r.eq_ignore_ascii_case(refdes));
    }
    let enclosure = match &req.enclosure {
        Some(spec) => Some(build_enclosure(spec, root)?),
        None => None,
    };

    if crystal.is_none() && sipm.is_none() && pcb.is_none() && enclosure.is_none() {
        return Err(invalid(
            "assembly",
            "en az bir montaj bileşeni (crystal, sipm, pcb, enclosure veya project) verilmelidir.",
            "at least one assembly item (crystal, sipm, pcb, enclosure, or project) is required.",
        ));
    }

    // 2. Optical coupling check (crystal <-> SiPM).
    let optical_coupling = match (&crystal, &sipm) {
        (Some(cr), Some(sp)) => Some(check_optical_coupling(cr, sp, &req.coupling, &req.options)?),
        _ => None,
    };

    // 3. Collision and minimum clearance checks (part-enclosure, part-crystal, board-enclosure,
    //    plus crystal-enclosure and sipm-enclosure).
    let mut part_enclosure = Vec::new();
    let mut part_crystal = Vec::new();
    let mut board_enclosure = Vec::new();
    let mut board_standoff = Vec::new();
    let mut board_crystal = Vec::new();
    let mut crystal_enclosure = Vec::new();
    let mut sipm_enclosure = Vec::new();

    if let (Some(p), Some(enc)) = (&pcb, &enclosure) {
        let (standoffs, walls): (Vec<&SolidBody>, Vec<&SolidBody>) = enc
            .solids
            .iter()
            .partition(|s| s.category == "enclosure_standoff");
        board_enclosure.extend(evaluate_against_group(
            "board_enclosure",
            &p.board_body,
            walls,
        ));
        board_standoff.extend(evaluate_against_group(
            "board_standoff",
            &p.board_body,
            standoffs,
        ));
        for part in &p.parts {
            if let Some(rep) = evaluate_against_group("part_enclosure", &part.body, &enc.solids) {
                part_enclosure.push(rep);
            }
        }
    }
    if let (Some(p), Some(cr)) = (&pcb, &crystal) {
        board_crystal.push(evaluate_solid_pair(
            "board_crystal",
            &p.board_body,
            &cr.body,
        ));
        for part in &p.parts {
            part_crystal.push(evaluate_solid_pair("part_crystal", &part.body, &cr.body));
        }
    }
    if let (Some(cr), Some(enc)) = (&crystal, &enclosure) {
        if let Some(rep) = evaluate_against_group("crystal_enclosure", &cr.body, &enc.solids) {
            crystal_enclosure.push(rep);
        }
    }
    if let (Some(sp), Some(enc)) = (&sipm, &enclosure) {
        if let Some(rep) = evaluate_against_group("sipm_enclosure", &sp.body, &enc.solids) {
            sipm_enclosure.push(rep);
        }
    }

    let all_pairs = part_enclosure
        .iter()
        .chain(part_crystal.iter())
        .chain(board_enclosure.iter())
        // A board resting on its standoffs is the intended contact, not a small clearance.
        .chain(board_standoff.iter().filter(|p| p.colliding))
        .chain(board_crystal.iter())
        .chain(crystal_enclosure.iter())
        .chain(sipm_enclosure.iter());

    let mut min_clearance: Option<ClearancePairReport> = None;
    let mut min_clearance_exact_only: Option<ClearancePairReport> = None;
    let mut collision_count = 0usize;
    for pair in all_pairs {
        if pair.colliding {
            collision_count += 1;
        }
        if min_clearance
            .as_ref()
            .is_none_or(|prev| pair.clearance_mm < prev.clearance_mm)
        {
            min_clearance = Some(pair.clone());
        }
        if !pair.is_representative
            && min_clearance_exact_only
                .as_ref()
                .is_none_or(|prev| pair.clearance_mm < prev.clearance_mm)
        {
            min_clearance_exact_only = Some(pair.clone());
        }
    }

    let clearances = ClearancesReport {
        part_enclosure,
        part_crystal,
        board_enclosure,
        board_standoff,
        board_crystal,
        crystal_enclosure,
        sipm_enclosure,
        min_clearance,
        min_clearance_exact_only,
        collision_count,
    };

    // 4. Connector alignment check.
    let connector_alignment = check_connectors(&req.connectors, pcb.as_ref(), enclosure.as_ref())?;

    // 5. Mounting hole alignment check.
    let mounting_hole_alignment =
        check_mounting_holes(pcb.as_ref(), enclosure.as_ref(), &req.options);

    // 6. Direct line-of-sight light-path check.
    let light_path = enclosure.as_ref().and_then(|enc| {
        check_light_paths(
            enc,
            crystal.as_ref(),
            sipm.as_ref(),
            pcb.as_ref(),
            &req.options,
        )
    });

    // 7. Collect body inventory & honest representative-dimension flags.
    let mut bodies = Vec::new();
    let mut rep_refdes = Vec::new();
    if let Some(cr) = &crystal {
        bodies.push(cr.body.to_report());
    }
    if let Some(sp) = &sipm {
        bodies.push(sp.body.to_report());
    }
    if let Some(p) = &pcb {
        bodies.push(p.board_body.to_report());
        for part in &p.parts {
            if part.body.is_representative {
                rep_refdes.push(part.refdes.clone());
            }
            bodies.push(part.body.to_report());
        }
    }
    if let Some(enc) = &enclosure {
        for s in &enc.solids {
            bodies.push(s.to_report());
        }
    }

    let skipped_parts = pcb
        .as_ref()
        .map(|p| p.skipped_parts.clone())
        .unwrap_or_default();

    let omitted_cutouts = pcb
        .as_ref()
        .map(|p| p.omitted_cutouts.clone())
        .unwrap_or_default();

    let mut notes = Vec::new();
    if req.sipm.is_none() && sipm.is_some() {
        notes.push(text(
            "SiPM projeden okundu: projede ayrı etkin alan ölçüsü olmadığından etkin alan algılayıcı yüzünün tamamı sayıldı. Gerçek değer için sipm.active_area_mm verin.",
            "SiPM read from the project: it has no separate active-area size, so the whole sensor face is taken as active. Give sipm.active_area_mm for the real value.",
        ));
    }
    if crystal
        .as_ref()
        .is_some_and(|c| c.body.source == "df-cad project ExternalCad")
    {
        notes.push(text(
            "Kristal dış CAD dosyasından okundu: okuma yüzü, sınır kutusunun +z yüzü (dikdörtgen) sayıldı; örtüşme alanı buna göredir.",
            "Crystal read from an external CAD file: its readout face is taken as the rectangular +z face of the bounding box, and the overlap area follows from that.",
        ));
    }
    if clearances.collision_count > 0 {
        notes.push(text(
            "Girişim derinliği örneklenen noktalardan bulunur; gerçek derinliğin alt sınırıdır.",
            "Penetration depth comes from sampled points and is a lower bound of the true depth.",
        ));
    }
    if !omitted_cutouts.is_empty() {
        notes.push(text(
            format!(
                "Şu kart kesikleri 3B karta işlenemedi (kart kenarıyla veya başka kesikle kesişiyor) ve dolu sayıldı: {}.",
                omitted_cutouts.join(", ")
            ),
            format!(
                "These board cutouts could not be cut into the 3D board (they cross the outline or another cutout) and were treated as solid: {}.",
                omitted_cutouts.join(", ")
            ),
        ));
    }
    if !rep_refdes.is_empty() {
        notes.push(text(
            format!(
                "Temsilî ölçü uyarısı: şu parça gövdeleri kılıftan tahmin edilen ölçülerle oluşturuldu ({}); parça yüksekliği (part_heights_mm) ile F.Fab gövde çizgisi ya da 3B model olmadan kesin mekanik onay sayılmaz.",
                rep_refdes.join(", ")
            ),
            format!(
                "Representative dimension notice: the following part bodies use sizes estimated from footprints ({}); do not treat these clearances as exact without part_heights_mm and an F.Fab outline, or a 3D model.",
                rep_refdes.join(", ")
            ),
        ));
    }
    if !skipped_parts.is_empty() {
        notes.push(text(
            format!(
                "Gövde ölçüsü (F.Fab / courtyard / 3B model) bulunmayan parçalar çarpışma denetimine dahil edilmedi: {}.",
                skipped_parts.join(", ")
            ),
            format!(
                "Parts lacking body outline (F.Fab / courtyard / 3D model) were excluded from collision checks rather than invented: {}.",
                skipped_parts.join(", ")
            ),
        ));
    }
    if let Some(lp) = &light_path {
        if lp.shadowed_only_by_representative_parts > 0 {
            notes.push(text(
                format!(
                    "Işık yolu taramasında {} ışın yalnızca temsilî yükseklikli parça gövdesiyle kesildi; gerçek parça yüksekliği daha kısa olursa doğrudan ışık yolu açılabilir.",
                    lp.shadowed_only_by_representative_parts
                ),
                format!(
                    "{} ray(s) in the light-path scan were blocked solely by representative-height part bodies; a shorter actual component could expose a direct path.",
                    lp.shadowed_only_by_representative_parts
                ),
            ));
        }
    }
    if let Some(enc) = &enclosure {
        if let Some(v) = &enc.stl_validation {
            notes.push(text(
                format!(
                    "STL kutu doğrulandı: {} üçgen, hacim {:.2} mm³, Euler χ = {}.",
                    v.triangle_count, v.volume_mm3, v.euler_characteristic
                ),
                format!(
                    "STL enclosure validated: {} triangles, volume {:.2} mm³, Euler χ = {}.",
                    v.triangle_count, v.volume_mm3, v.euler_characteristic
                ),
            ));
        }
    }

    let has_collisions = clearances.collision_count > 0;
    let has_direct_light_path = light_path
        .as_ref()
        .is_some_and(|lp| lp.direct_paths_found > 0);
    let optical_ok = optical_coupling.as_ref().is_none_or(|o| o.status == "ok");
    let connectors_ok = connector_alignment.iter().all(|c| c.status == "ok");
    let mounting_holes_ok = mounting_hole_alignment
        .items
        .iter()
        .all(|m| m.status == "ok")
        && mounting_hole_alignment.unmatched_standoffs.is_empty();
    let clearance_ok = !has_collisions
        && clearances
            .min_clearance
            .as_ref()
            .is_none_or(|m| m.clearance_mm >= req.options.min_clearance_mm - 1e-6);

    let summary = AssemblySummary {
        passed: optical_ok
            && clearance_ok
            && connectors_ok
            && mounting_holes_ok
            && omitted_cutouts.is_empty()
            && !has_direct_light_path,
        has_collisions,
        has_direct_light_path,
        optical_ok,
        connectors_ok,
        mounting_holes_ok,
        uses_representative_dimensions: !rep_refdes.is_empty(),
        representative_part_refdes: rep_refdes,
        skipped_parts_without_body: skipped_parts,
        omitted_board_cutouts: omitted_cutouts,
        coordinate_frame: text(
            "Tek sağ-el 3B montaj koordinat sistemi [mm]; Euler XYZ dışsal dönüş [deg] (df-cad Transform3D).",
            "Single right-handed 3D assembly coordinate frame [mm]; extrinsic XYZ Euler rotation [deg] (df-cad Transform3D).",
        ),
    };

    let geometry = if req.options.include_geometry {
        Some(export::assembly_geometry(
            req,
            crystal.as_ref(),
            sipm.as_ref(),
            pcb.as_ref(),
            enclosure.as_ref(),
        )?)
    } else {
        None
    };

    Ok(AssemblyCheckResponse {
        schema: ASSEMBLY_CHECK_SCHEMA,
        summary,
        optical_coupling,
        clearances,
        connector_alignment,
        mounting_hole_alignment,
        light_path,
        bodies,
        notes,
        geometry,
    })
}

/// `POST /api/assembly/check` HTTP entrypoint.
pub fn handle(root: &Path, body: &str) -> DocApiResult {
    let req: AssemblyCheckRequest = serde_json::from_str(body)
        .map_err(|e| err(400, format!("invalid /api/assembly/check JSON: {e}")))?;
    let resp = evaluate(root, &req)?;
    serde_json::to_value(resp).map_err(|e| err(500, e.to_string()))
}

#[path = "assembly_export.rs"]
pub mod export;

#[cfg(test)]
#[path = "assembly_api_tests.rs"]
mod tests;
