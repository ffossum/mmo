use bevy::asset::RenderAssetUsages;
use bevy::mesh::{Indices, PrimitiveTopology};
use bevy::prelude::*;
use mmo_sim::WorldTerrainConfig;

/// Renders the procedural 3D landscape, geometric obstacles, and lighting matching `mmo-sim`.
pub struct WorldRenderPlugin;

impl Plugin for WorldRenderPlugin {
    fn build(&self, app: &mut App) {
        app.insert_resource(ClearColor(Color::srgb(0.55, 0.74, 0.92)))
            .insert_resource(GlobalAmbientLight {
                color: Color::srgb(0.92, 0.95, 1.0),
                brightness: 260.0,
                affects_lightmapped_meshes: true,
            })
            .add_systems(Startup, spawn_world_visuals);
    }
}

/// Generates a procedural 3D terrain `Mesh` whose vertices match `WorldTerrainConfig::sample_height`
/// identically so visuals align with the `avian3d` heightfield collider.
#[must_use]
pub fn build_terrain_mesh(config: &WorldTerrainConfig) -> Mesh {
    let cols_x = config.subdivisions_x + 1;
    let rows_z = config.subdivisions_z + 1;
    let half_x = config.size_x * 0.5;
    let half_z = config.size_z * 0.5;
    let vertex_count = cols_x * rows_z;

    let mut positions = Vec::with_capacity(vertex_count);
    let mut normals = Vec::with_capacity(vertex_count);
    let mut colors = Vec::with_capacity(vertex_count);

    let eps = 0.5;
    for iz in 0..rows_z {
        let z = -half_z + (iz as f32 / config.subdivisions_z as f32) * config.size_z;
        for ix in 0..cols_x {
            let x = -half_x + (ix as f32 / config.subdivisions_x as f32) * config.size_x;
            let y = config.sample_height(x, z);
            positions.push([x, y, z]);

            // Smooth central-difference surface normal.
            let h_l = config.sample_height(x - eps, z);
            let h_r = config.sample_height(x + eps, z);
            let h_d = config.sample_height(x, z - eps);
            let h_u = config.sample_height(x, z + eps);
            let normal = Vec3::new(h_l - h_r, 2.0 * eps, h_d - h_u).normalize();
            normals.push(normal.to_array());

            colors.push(terrain_vertex_color(x, y, z, normal));
        }
    }

    let mut indices = Vec::with_capacity(config.subdivisions_x * config.subdivisions_z * 6);
    for iz in 0..config.subdivisions_z {
        for ix in 0..config.subdivisions_x {
            let i00 = (iz * cols_x + ix) as u32;
            let i10 = (iz * cols_x + ix + 1) as u32;
            let i01 = ((iz + 1) * cols_x + ix) as u32;
            let i11 = ((iz + 1) * cols_x + ix + 1) as u32;

            // Counter-clockwise winding viewed from +Y.
            indices.extend_from_slice(&[i00, i01, i10, i10, i01, i11]);
        }
    }

    let mut mesh = Mesh::new(
        PrimitiveTopology::TriangleList,
        RenderAssetUsages::MAIN_WORLD | RenderAssetUsages::RENDER_WORLD,
    );
    mesh.insert_attribute(Mesh::ATTRIBUTE_POSITION, positions);
    mesh.insert_attribute(Mesh::ATTRIBUTE_NORMAL, normals);
    mesh.insert_attribute(Mesh::ATTRIBUTE_COLOR, colors);
    mesh.insert_indices(Indices::U32(indices));
    mesh
}

fn terrain_vertex_color(x: f32, y: f32, z: f32, normal: Vec3) -> [f32; 4] {
    let dist = (x * x + z * z).sqrt();

    // Central stone plaza with subtle checkerboard tiles so movement speed is legible.
    if dist < 12.2 {
        let tile = ((x.floor() as i32) + (z.floor() as i32)).rem_euclid(2);
        let shade = if tile == 0 { 0.72 } else { 0.65 };
        return [shade, shade * 0.98, shade * 0.92, 1.0];
    }

    // Rolling hills: Classic-WoW-inspired Elwynn meadow greens blended with rock on slopes.
    let slope = (1.0 - normal.y).clamp(0.0, 1.0);
    let elev = ((y + 5.0) / 10.0).clamp(0.0, 1.0);
    let grid = (((x * 0.25).floor() as i32) + ((z * 0.25).floor() as i32)).rem_euclid(2);
    let grid_tint = if grid == 0 { 1.0 } else { 0.94 };

    let grass_r = (0.24 + elev * 0.14) * grid_tint;
    let grass_g = (0.48 + elev * 0.14) * grid_tint;
    let grass_b = (0.18 + elev * 0.06) * grid_tint;

    let rock_blend = (slope * 3.5).clamp(0.0, 1.0);
    let r = grass_r * (1.0 - rock_blend) + 0.48 * rock_blend;
    let g = grass_g * (1.0 - rock_blend) + 0.45 * rock_blend;
    let b = grass_b * (1.0 - rock_blend) + 0.40 * rock_blend;

    [r, g, b, 1.0]
}

fn spawn_world_visuals(
    mut commands: Commands,
    config: Res<WorldTerrainConfig>,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
) {
    // Sun light.
    commands.spawn((
        DirectionalLight {
            illuminance: 14_000.0,
            shadow_maps_enabled: true,
            ..default()
        },
        Transform::from_xyz(35.0, 55.0, 25.0).looking_at(Vec3::ZERO, Vec3::Y),
    ));

    // Procedural terrain mesh.
    let terrain_mesh = meshes.add(build_terrain_mesh(&config));
    let terrain_mat = materials.add(StandardMaterial {
        base_color: Color::WHITE,
        perceptual_roughness: 0.92,
        reflectance: 0.1,
        ..default()
    });
    commands.spawn((
        Name::new("TerrainVisual"),
        Mesh3d(terrain_mesh),
        MeshMaterial3d(terrain_mat),
        Transform::default(),
    ));

    // Geometric obstacles matching `WorldTerrainConfig::static_obstacles()`.
    let obstacle_colors = [
        Color::srgb(0.62, 0.46, 0.34), // Blocking wall (warm sandstone)
        Color::srgb(0.45, 0.50, 0.56), // Walkable low step (slate)
        Color::srgb(0.58, 0.56, 0.52), // Pillar 1 (granite)
        Color::srgb(0.54, 0.52, 0.49), // Pillar 2 (granite)
    ];

    for (idx, obstacle) in config.static_obstacles().into_iter().enumerate() {
        let color = obstacle_colors[idx % obstacle_colors.len()];
        let mesh = meshes.add(Cuboid::new(
            obstacle.half_extents.x * 2.0,
            obstacle.half_extents.y * 2.0,
            obstacle.half_extents.z * 2.0,
        ));
        let mat = materials.add(StandardMaterial {
            base_color: color,
            perceptual_roughness: 0.8,
            ..default()
        });
        commands.spawn((
            Name::new(format!("ObstacleVisual-{idx}")),
            Mesh3d(mesh),
            MeshMaterial3d(mat),
            Transform::from_translation(obstacle.center),
        ));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mmo_sim::DEFAULT_WORLD_SEED;

    #[test]
    fn terrain_mesh_matches_world_terrain_config_dimensions_and_heights() {
        let config = WorldTerrainConfig::new(DEFAULT_WORLD_SEED);
        let mesh = build_terrain_mesh(&config);

        let expected_verts = (config.subdivisions_x + 1) * (config.subdivisions_z + 1);
        assert_eq!(mesh.count_vertices(), expected_verts);

        let expected_indices = config.subdivisions_x * config.subdivisions_z * 6;
        assert_eq!(mesh.indices().unwrap().len(), expected_indices);

        // Verify sampled vertex positions match `sample_height(x, z)`.
        if let Some(bevy::mesh::VertexAttributeValues::Float32x3(positions)) =
            mesh.attribute(Mesh::ATTRIBUTE_POSITION)
        {
            for &[x, y, z] in positions.iter().step_by(37) {
                let expected_y = config.sample_height(x, z);
                assert!(
                    (y - expected_y).abs() < 1e-5,
                    "vertex ({x}, {z}) height {y} != sample_height {expected_y}"
                );
            }
        } else {
            panic!("terrain mesh missing Float32x3 positions");
        }
    }
}
