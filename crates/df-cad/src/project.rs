//! Conversion of `.dfproj` geometry nodes (`df-schema::ProjectFile`) into watertight triangle meshes.

use crate::mesh::{MeshValidation, TriMesh};
use crate::primitives::{box_mesh, cylinder_mesh, hex_prism_mesh};
use df_cad_bridge::{convert_step_to_stl, load_stl};
use df_schema::{eval_expression, resolve_parameters, GeometryNode, GeometryShape, ProjectFile};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

/// Tessellation quality options when converting `.dfproj` geometry nodes into triangle meshes.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct TessellationOptions {
    /// Angular divisions for `GeometryShape::Cylinder` (`>= 3`, default `64`).
    pub cylinder_segments: usize,
    /// Vertex welding tolerance `[mm]` when loading `GeometryShape::ExternalCad` STL/STEP files (`>= 0`, default `1e-5`).
    pub stl_weld_tol_mm: f64,
}

impl Default for TessellationOptions {
    fn default() -> Self {
        Self {
            cylinder_segments: 64,
            stl_weld_tol_mm: 1e-5,
        }
    }
}

/// One tessellated geometry node from a `.dfproj` project, transformed into world coordinates `[mm]`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct NodeMesh {
    pub id: String,
    pub role: String,
    pub component_ref: Option<String>,
    pub mesh: TriMesh,
    pub validation: MeshValidation,
}

/// Converts a single `df-schema::GeometryShape` (in local coordinates, centered at origin) into a [`TriMesh`].
/// If the shape is `ExternalCad`, `project_root` is required to resolve relative paths (and convert STEP if needed).
pub fn shape_to_mesh(
    shape: &GeometryShape,
    resolved_params: &BTreeMap<String, f64>,
    opts: &TessellationOptions,
    project_root: Option<&Path>,
) -> Result<TriMesh, String> {
    match shape {
        GeometryShape::Box { x_mm, y_mm, z_mm } => {
            let x = eval_expression(x_mm, resolved_params)?;
            let y = eval_expression(y_mm, resolved_params)?;
            let z = eval_expression(z_mm, resolved_params)?;
            box_mesh(x, y, z)
        }
        GeometryShape::Cylinder {
            radius_mm,
            length_mm,
        } => {
            let r = eval_expression(radius_mm, resolved_params)?;
            let l = eval_expression(length_mm, resolved_params)?;
            cylinder_mesh(r, l, opts.cylinder_segments)
        }
        GeometryShape::HexPrism {
            across_flats_mm,
            length_mm,
        } => {
            let af = eval_expression(across_flats_mm, resolved_params)?;
            let l = eval_expression(length_mm, resolved_params)?;
            hex_prism_mesh(af, l)
        }
        GeometryShape::ExternalCad { format, path, unit } => {
            let trimmed = path.trim();
            if trimmed.is_empty() {
                return Err("ExternalCad path must not be empty".to_string());
            }
            let raw_path = Path::new(trimmed);
            let abs_path = if raw_path.is_absolute() {
                raw_path.to_path_buf()
            } else {
                let root = project_root.ok_or_else(|| {
                    format!("relative ExternalCad path '{trimmed}' requires a project_root")
                })?;
                root.join(raw_path)
            };
            let fmt_low = format.trim().to_ascii_lowercase();
            let loaded = if fmt_low == "step" || fmt_low == "stp" {
                let stem = abs_path
                    .file_stem()
                    .and_then(|s| s.to_str())
                    .unwrap_or("model");
                let tmp_name = format!("df_cad_step_{stem}_{}.stl", std::process::id());
                let tmp_stl = std::env::temp_dir().join(tmp_name);
                let stl_path = convert_step_to_stl(&abs_path, &tmp_stl)?;
                let res = load_stl(&stl_path, unit);
                let _ = fs::remove_file(&stl_path);
                res?
            } else if fmt_low == "stl" {
                load_stl(&abs_path, unit)?
            } else {
                return Err(format!(
                    "unsupported ExternalCad format '{format}' (use stl|step|stp)"
                ));
            };
            TriMesh::from_loaded_mesh(&loaded, opts.stl_weld_tol_mm)
        }
    }
}

/// Converts a single [`GeometryNode`] into a world-space [`NodeMesh`] (applying `rotation_deg` then `position_mm`)
/// and verifies that the resulting mesh is watertight.
pub fn geometry_node_to_watertight_mesh(
    node: &GeometryNode,
    resolved_params: &BTreeMap<String, f64>,
    opts: &TessellationOptions,
    project_root: Option<&Path>,
) -> Result<NodeMesh, String> {
    let mut mesh = shape_to_mesh(&node.shape, resolved_params, opts, project_root)
        .map_err(|e| format!("geometry node '{}': {e}", node.id))?;
    if node.rotation_deg != [0.0, 0.0, 0.0] {
        mesh.rotate_euler_deg(node.rotation_deg)
            .map_err(|e| format!("geometry node '{}': {e}", node.id))?;
    }
    if node.position_mm != [0.0, 0.0, 0.0] {
        mesh.translate(node.position_mm)
            .map_err(|e| format!("geometry node '{}': {e}", node.id))?;
    }
    let validation = mesh
        .ensure_watertight()
        .map_err(|e| format!("geometry node '{}' is not watertight: {e}", node.id))?;
    Ok(NodeMesh {
        id: node.id.clone(),
        role: node.role.clone(),
        component_ref: node.component_ref.clone(),
        mesh,
        validation,
    })
}

/// Resolves parameters of a [`ProjectFile`] and converts every node in `project.geometry`
/// into a validated watertight [`NodeMesh`].
pub fn project_geometry_to_watertight_meshes(
    project: &ProjectFile,
    opts: &TessellationOptions,
    project_root: Option<&Path>,
) -> Result<Vec<NodeMesh>, String> {
    if project.geometry.is_empty() {
        return Err("project defines zero geometry nodes".to_string());
    }
    let resolved = resolve_parameters(&project.parameters)?;
    let mut out = Vec::with_capacity(project.geometry.len());
    for node in &project.geometry {
        out.push(geometry_node_to_watertight_mesh(
            node,
            &resolved,
            opts,
            project_root,
        )?);
    }
    Ok(out)
}
