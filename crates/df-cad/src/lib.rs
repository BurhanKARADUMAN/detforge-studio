//! `df-cad`: 3D CAD primitive mesh generation, affine 3D transformations,
//! watertight CSG mesh boolean operations (`Union`, `Difference`, `Intersection`),
//! parametric feature trees (`extrude`, `revolve`, `chamfer`, linear/grid/circular patterns),
//! `.dfproj` geometry tessellation, and topological/geometric watertight validation.

pub mod assembly;
pub mod boolean;
pub mod feature_tree;
pub mod mesh;
pub mod primitives;
pub mod project;
pub mod transform;

pub use assembly::{
    assembly_from_project, generate_g4_geometry, generate_lod0_geometry, Assembly, AssemblyBuilder,
    Component, Material,
};
pub use boolean::{
    mesh_boolean, mesh_boolean_with_options, mesh_contains_point, mesh_difference,
    mesh_intersection, mesh_union, point_winding_number, BooleanOp, BooleanOptions, CadCsgFile,
    CsgNode, CAD_CSG_SCHEMA_VERSION,
};
pub use feature_tree::{
    chamfer_mesh, chamfer_polygon_2d, circular_pattern, extrude_polygon, grid_pattern,
    linear_pattern, regular_ring_revolve_volume_mm3, revolve_analytical_volume_mm3,
    revolve_polygon, sketch_area_mm2, Axis3, BooleanFeatureOp, BoundsBoxSelector, ChamferOp,
    ChamferSelection, CircularPatternOp, ExtrudeOp, FeatureOp, FeatureStep, FeatureStepReport,
    FeatureTree, FeatureTreeBuild, GridPatternOp, LinearPatternOp, ParamChamferSelection,
    ParamExpr, ParamPrimitive, ParamTransformOp, PatternMerge, PlaneSelector, PrimitiveFeatureOp,
    RevolveOp, Sketch2D, SketchPlane, TransformFeatureOp, CAD_FEATURE_TREE_SCHEMA_VERSION,
};
pub use mesh::{MeshValidation, TriMesh};
pub use primitives::{
    box_mesh, cylinder_mesh, hex_prism_mesh, prism_mesh, sphere_mesh, torus_mesh, Primitive,
};
pub use project::{
    geometry_node_to_watertight_mesh, project_geometry_to_watertight_meshes, shape_to_mesh,
    NodeMesh, TessellationOptions,
};
pub use transform::{compose_ops, Transform3D, TransformOp};
