//! DetForge FEM solver (E1): own P1 tetrahedral finite elements for electrostatics, heat
//! conduction and linear elasticity, with structured mesh generators and Gmsh import.

pub mod assembly;
pub mod driver;
pub mod elasticity;
pub mod electrostatics;
pub mod heat;
pub mod locate;
pub mod mesh;
pub mod sparse;
