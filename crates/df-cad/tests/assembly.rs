//! Tests for the assembly and material assignment system

use df_cad::{generate_g4_geometry, generate_lod0_geometry, AssemblyBuilder, Component, Material};

#[test]
fn test_g4_geometry_generation() {
    // Create a simple assembly for testing
    let material = Material {
        name: "TestMaterial".to_string(),
        density_g_cm3: 2.5,
        composition: vec![("Si".to_string(), 0.8), ("O".to_string(), 0.2)],
        color: vec![1.0, 0.0, 0.0],
        description: Some("Test material".to_string()),
    };

    let component = Component {
        id: "test_component".to_string(),
        name: "Test Component".to_string(),
        material: "TestMaterial".to_string(),
        description: Some("Test component".to_string()),
        shape: "box".to_string(),
        position_mm: [0.0, 0.0, 0.0],
        rotation_deg: [0.0, 0.0, 0.0],
        parent: None,
        attributes: std::collections::BTreeMap::new(),
    };

    let assembly = AssemblyBuilder::new()
        .add_material(material)
        .add_component(component)
        .build("test_id", "Test Assembly");

    // This should not panic and should return valid G4 content
    let result = generate_g4_geometry(&assembly);

    assert!(result.is_ok());
    let g4_content = result.unwrap();
    assert!(!g4_content.is_empty());
}

#[test]
fn test_lod0_geometry_generation() {
    // Create a simple assembly for testing
    let material = Material {
        name: "TestMaterial".to_string(),
        density_g_cm3: 2.5,
        composition: vec![("Si".to_string(), 0.8), ("O".to_string(), 0.2)],
        color: vec![1.0, 0.0, 0.0],
        description: Some("Test material".to_string()),
    };

    let component = Component {
        id: "test_component".to_string(),
        name: "Test Component".to_string(),
        material: "TestMaterial".to_string(),
        description: Some("Test component".to_string()),
        shape: "box".to_string(),
        position_mm: [0.0, 0.0, 0.0],
        rotation_deg: [0.0, 0.0, 0.0],
        parent: None,
        attributes: std::collections::BTreeMap::new(),
    };

    let assembly = AssemblyBuilder::new()
        .add_material(material)
        .add_component(component)
        .build("test_id", "Test Assembly");

    // This should not panic and should return valid LOD-0 content
    let result = generate_lod0_geometry(&assembly);

    assert!(result.is_ok());
    let g4_content = result.unwrap();
    assert!(!g4_content.is_empty());
}

#[test]
fn test_material_serialization() {
    use df_cad::Material;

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
fn test_assembly_builder() {
    use df_cad::{AssemblyBuilder, Material};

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
