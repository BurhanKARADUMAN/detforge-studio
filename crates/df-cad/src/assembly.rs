//! Assembly and material assignment system for CAD geometries.
//!
//! This module provides functionality for:
//! - Defining component assemblies with hierarchical relationships
//! - Assigning materials to geometry nodes
//! - Generating G4 geometry representations from assembly definitions
//! - Creating LOD-0 (low-detail) versions of assemblies

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// Material properties for a component
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Material {
    /// Material name (e.g., "LYSO", "SiPM", "Aluminum")
    pub name: String,

    /// Material density in g/cm³
    pub density_g_cm3: f64,

    /// Material composition (optional)
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub composition: Vec<(String, f64)>,

    /// Material color for visualization (RGB values 0.0-1.0)
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub color: Vec<f64>,

    /// Optional material description
    #[serde(skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
}

/// Component definition in an assembly
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Component {
    /// Unique identifier for the component
    pub id: String,

    /// Name of the component
    pub name: String,

    /// Material assigned to this component
    pub material: String,

    /// Optional description of the component
    #[serde(skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,

    /// Component geometry definition (simplified for testing)
    #[serde(skip)]
    pub shape: String,

    /// Position in world coordinates [mm]
    pub position_mm: [f64; 3],

    /// Rotation in Euler angles [deg]
    pub rotation_deg: [f64; 3],

    /// Optional parent component (for hierarchical assemblies)
    #[serde(skip_serializing_if = "Option::is_none")]
    pub parent: Option<String>,

    /// Component attributes (custom properties)
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub attributes: BTreeMap<String, String>,
}

/// Assembly definition containing components and their relationships
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Assembly {
    /// Unique identifier for the assembly
    pub id: String,

    /// Name of the assembly
    pub name: String,

    /// List of materials used in this assembly
    #[serde(default)]
    pub materials: Vec<Material>,

    /// List of components in this assembly
    pub components: Vec<Component>,

    /// Optional description of the assembly
    #[serde(skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
}

/// Assembly builder for creating complex component hierarchies
#[derive(Debug, Clone, Default)]
pub struct AssemblyBuilder {
    materials: Vec<Material>,
    components: Vec<Component>,
}

impl AssemblyBuilder {
    /// Creates a new assembly builder
    pub fn new() -> Self {
        Self::default()
    }

    /// Adds a material to the assembly
    pub fn add_material(mut self, material: Material) -> Self {
        self.materials.push(material);
        self
    }

    /// Adds a component to the assembly
    pub fn add_component(mut self, component: Component) -> Self {
        self.components.push(component);
        self
    }

    /// Builds the final assembly
    pub fn build(self, id: impl Into<String>, name: impl Into<String>) -> Assembly {
        Assembly {
            id: id.into(),
            name: name.into(),
            materials: self.materials,
            components: self.components,
            description: None,
        }
    }
}

/// Creates an assembly from a project file
pub fn assembly_from_project(project: &df_schema::ProjectFile) -> Result<Assembly, String> {
    let mut builder = AssemblyBuilder::new();

    // Add materials (in a real implementation, this would come from component definitions)
    // For now, we'll create some basic materials
    builder = builder.add_material(Material {
        name: "LYSO".to_string(),
        density_g_cm3: 3.8,
        composition: vec![
            ("La".to_string(), 0.5),
            ("Y".to_string(), 0.3),
            ("Si".to_string(), 0.1),
            ("O".to_string(), 0.1),
        ],
        color: vec![0.0, 1.0, 0.0], // Green
        description: Some("Lutetium Yttrium Oxyorthosilicate scintillator".to_string()),
    });

    builder = builder.add_material(Material {
        name: "SiPM".to_string(),
        density_g_cm3: 2.33,
        composition: vec![("Si".to_string(), 1.0)],
        color: vec![0.5, 0.5, 0.5], // Gray
        description: Some("Silicon Photomultiplier sensor".to_string()),
    });

    builder = builder.add_material(Material {
        name: "Aluminum".to_string(),
        density_g_cm3: 2.7,
        composition: vec![("Al".to_string(), 1.0)],
        color: vec![0.8, 0.8, 0.8], // Light gray
        description: Some("Aluminum housing material".to_string()),
    });

    builder = builder.add_material(Material {
        name: "Copper".to_string(),
        density_g_cm3: 8.96,
        composition: vec![("Cu".to_string(), 1.0)],
        color: vec![0.8, 0.4, 0.2], // Brown
        description: Some("Copper for electrical connections".to_string()),
    });

    builder = builder.add_material(Material {
        name: "Polystyrene".to_string(),
        density_g_cm3: 1.05,
        composition: vec![("C".to_string(), 0.92), ("H".to_string(), 0.08)],
        color: vec![1.0, 1.0, 1.0], // White
        description: Some("Polystyrene for reflector material".to_string()),
    });

    // Convert geometry nodes to components
    for node in &project.geometry {
        let component = Component {
            id: node.id.clone(),
            name: node.id.clone(),
            material: node.component_ref.as_ref().map_or_else(
                || "Unknown".to_string(),
                |comp| comp.split('.').next_back().unwrap_or("Unknown").to_string(),
            ),
            description: None,
            shape: "box".to_string(), // Simplified - in a real implementation this would be more sophisticated
            position_mm: node.position_mm,
            rotation_deg: node.rotation_deg,
            parent: None,
            attributes: BTreeMap::new(),
        };
        builder = builder.add_component(component);
    }

    Ok(builder.build(
        project.name.clone(),
        format!("Assembly for {}", project.name),
    ))
}

/// Generates G4 geometry representation from an assembly
pub fn generate_g4_geometry(assembly: &Assembly) -> Result<String, String> {
    let mut g4_content = format!("// Geant4 geometry for assembly '{}'\n", assembly.name);
    g4_content.push_str("// Generated by DetForge CAD system\n\n");

    // Add materials
    g4_content.push_str("// Materials\n");
    for material in &assembly.materials {
        g4_content.push_str(&format!(
            "G4Material* {} = new G4Material(\"{}\", {}*g/cm3, {});\n",
            material.name,
            material.name,
            material.density_g_cm3,
            material.composition.len()
        ));

        // Add composition if available
        for (element, fraction) in &material.composition {
            g4_content.push_str(&format!(
                "  {}->AddElement(G4NistManager::Instance()->FindOrBuildElement(\"{}\"), {});\n",
                material.name, element, fraction
            ));
        }
        g4_content.push('\n');
    }

    // Add components (simplified)
    g4_content.push_str("// Components\n");
    for component in &assembly.components {
        g4_content.push_str(&format!("// Component: {}\n", component.name));

        g4_content.push_str(&format!(
            "G4Box* solid_{} = new G4Box(\"box_{}\", 1.0*mm/2, 1.0*mm/2, 1.0*mm/2);\n",
            component.id, component.id
        ));

        g4_content.push_str(&format!(
            "G4LogicalVolume* logic_{} = new G4LogicalVolume(solid_{}, G4Material::GetMaterial(\"{}\"), \"logic_{}\");\n",
            component.id, component.id, component.material, component.id
        ));

        g4_content.push_str(&format!(
            "G4PVPlacement* phys_{} = new G4PVPlacement(0, G4ThreeVector({}*mm, {}*mm, {}*mm), logic_{}, \"phys_{}\", 0, false, 0);\n\n",
            component.id,
            component.position_mm[0],
            component.position_mm[1],
            component.position_mm[2],
            component.id,
            component.id
        ));
    }

    Ok(g4_content)
}

/// Generates a simplified LOD-0 geometry representation for performance
pub fn generate_lod0_geometry(assembly: &Assembly) -> Result<String, String> {
    let mut g4_content = format!("// LOD-0 geometry for assembly '{}'\n", assembly.name);
    g4_content.push_str("// Simplified version for performance\n\n");

    // Add materials (simplified)
    g4_content.push_str("// Materials (simplified)\n");
    for material in &assembly.materials {
        g4_content.push_str(&format!(
            "G4Material* {} = new G4Material(\"{}\", {}*g/cm3, 1);\n",
            material.name, material.name, material.density_g_cm3
        ));
        if !material.composition.is_empty() {
            g4_content.push_str(&format!(
                "  {}->AddElement(G4NistManager::Instance()->FindOrBuildElement(\"{}\"), 1.0);\n",
                material.name, material.composition[0].0
            ));
        }
        g4_content.push('\n');
    }

    // Add simplified components
    g4_content.push_str("// Simplified Components\n");
    for component in &assembly.components {
        g4_content.push_str(&format!("// Simplified component: {}\n", component.name));

        g4_content.push_str(&format!(
            "G4Box* solid_{} = new G4Box(\"box_{}\", 1.0*mm/2, 1.0*mm/2, 1.0*mm/2);\n",
            component.id, component.id
        ));

        g4_content.push_str(&format!(
            "G4LogicalVolume* logic_{} = new G4LogicalVolume(solid_{}, G4Material::GetMaterial(\"{}\"), \"logic_{}\");\n",
            component.id, component.id, component.material, component.id
        ));

        g4_content.push_str(&format!(
            "G4PVPlacement* phys_{} = new G4PVPlacement(0, G4ThreeVector({}*mm, {}*mm, {}*mm), logic_{}, \"phys_{}\", 0, false, 0);\n\n",
            component.id,
            component.position_mm[0],
            component.position_mm[1],
            component.position_mm[2],
            component.id,
            component.id
        ));
    }

    Ok(g4_content)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_material_serialization() {
        let material = Material {
            name: "TestMaterial".to_string(),
            density_g_cm3: 2.5,
            composition: vec![("Si".to_string(), 0.8), ("O".to_string(), 0.2)],
            color: vec![1.0, 0.0, 0.0],
            description: Some("Test material".to_string()),
        };

        let serialized = serde_json::to_string(&material).unwrap();
        let deserialized: Material = serde_json::from_str(&serialized).unwrap();

        assert_eq!(material, deserialized);
    }

    #[test]
    fn test_component_creation() {
        let component = Component {
            id: "test_component".to_string(),
            name: "Test Component".to_string(),
            material: "SiPM".to_string(),
            description: Some("Test component".to_string()),
            shape: "box".to_string(),
            position_mm: [0.0, 0.0, 0.0],
            rotation_deg: [0.0, 0.0, 0.0],
            parent: None,
            attributes: BTreeMap::new(),
        };

        assert_eq!(component.id, "test_component");
        assert_eq!(component.material, "SiPM");
    }

    #[test]
    fn test_assembly_builder() {
        let material = Material {
            name: "TestMaterial".to_string(),
            density_g_cm3: 2.5,
            composition: vec![("Si".to_string(), 0.8), ("O".to_string(), 0.2)],
            color: vec![1.0, 0.0, 0.0],
            description: Some("Test material".to_string()),
        };

        let assembly = AssemblyBuilder::new()
            .add_material(material)
            .build("test_id", "Test Assembly");

        assert_eq!(assembly.id, "test_id");
        assert_eq!(assembly.name, "Test Assembly");
        assert_eq!(assembly.materials.len(), 1);
    }
}
