use bevy::asset::RenderAssetUsages;
use bevy::mesh::{Indices, PrimitiveTopology};
use bevy::prelude::*;
use mmo_protocol::CharacterState;
use mmo_sim::{
    SpatialQuery, TerrainManifest, WorldTerrainConfig, ZoneManifest, world_solid_filter,
};

use crate::net::LocalPlayerEntity;

/// Tracks whether the local player is currently standing underneath an overhead static roof/ceiling
/// (`Some(ceiling_y)`), driving automatic `CaveRoof` cutaway and indoor cursor raycast elevation.
#[derive(Resource, Debug, Default, Clone, Copy)]
pub struct PlayerUnderRoof(pub Option<f32>);

/// Renders the procedural 3D landscape, prepared `.glb` static props (such as the North Cave with
/// automatic `CaveRoof` cutaway), geometric obstacles, and lighting matching `mmo-sim`.
pub struct WorldRenderPlugin;

impl Plugin for WorldRenderPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<PlayerUnderRoof>()
            .insert_resource(ClearColor(Color::srgb(0.55, 0.74, 0.92)))
            .insert_resource(GlobalAmbientLight {
                color: Color::srgb(0.92, 0.95, 1.0),
                brightness: 260.0,
                affects_lightmapped_meshes: true,
            })
            .add_systems(Startup, spawn_world_visuals)
            .add_systems(
                Update,
                (detect_player_under_roof, update_roof_cutaway).chain(),
            );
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
    manifest: Res<ZoneManifest>,
    asset_server: Res<AssetServer>,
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

    // Terrain visual matching `ZoneManifest::terrain` (procedural heightfield or `.glb` landscape).
    match &manifest.terrain {
        TerrainManifest::ProceduralPoC { .. } => {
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
        }
        TerrainManifest::TrimeshOnly { visual_assets, .. } => {
            for (idx, visual_asset) in visual_assets.iter().enumerate() {
                let scene_handle =
                    asset_server.load(GltfAssetLabel::Scene(0).from_asset(visual_asset.clone()));
                commands.spawn((
                    Name::new(format!("TerrainMeshVisual-{idx}")),
                    WorldAssetRoot(scene_handle),
                    Transform::default(),
                ));
            }
        }
    }

    // Geometric obstacles from `ZoneManifest::static_obstacles`.
    for obstacle in &manifest.static_obstacles {
        let [r, g, b, a] = obstacle.color_rgba;
        let mesh = meshes.add(Cuboid::new(
            obstacle.half_extents[0] * 2.0,
            obstacle.half_extents[1] * 2.0,
            obstacle.half_extents[2] * 2.0,
        ));
        let mat = materials.add(StandardMaterial {
            base_color: Color::srgba(r, g, b, a),
            perceptual_roughness: 0.8,
            ..default()
        });
        commands.spawn((
            Name::new(obstacle.name.clone()),
            Mesh3d(mesh),
            MeshMaterial3d(mat),
            Transform::from_translation(Vec3::from_array(obstacle.center)),
        ));
    }

    // Prepared 3D `.glb` static props placed identically to `mmo-sim`'s `.col.glb` colliders.
    for prop in &manifest.static_props {
        let scene_handle =
            asset_server.load(GltfAssetLabel::Scene(0).from_asset(prop.visual_asset.clone()));
        commands.spawn((
            Name::new(prop.name.clone()),
            WorldAssetRoot(scene_handle),
            Transform::from_translation(prop.position_vec3())
                .with_rotation(Quat::from_rotation_y(prop.yaw_rad())),
        ));
    }

    // Client-only zone lights from `ZoneManifest::lights`.
    for light in &manifest.lights {
        let [r, g, b] = light.color_rgb;
        commands.spawn((
            Name::new(light.name.clone()),
            PointLight {
                color: Color::srgb(r, g, b),
                intensity: light.intensity,
                range: light.range,
                shadow_maps_enabled: light.shadows,
                ..default()
            },
            Transform::from_translation(Vec3::from_array(light.position)),
        ));
    }
}

/// Casts an upward ray from the local player's head to detect overhead cave ceilings or ship decks.
fn detect_player_under_roof(
    spatial_query: SpatialQuery,
    local_player: Res<LocalPlayerEntity>,
    states: Query<&CharacterState>,
    mut under_roof: ResMut<PlayerUnderRoof>,
) {
    let Some(pos) = local_player
        .0
        .and_then(|e| states.get(e).ok())
        .map(|s| s.position)
    else {
        under_roof.0 = None;
        return;
    };

    let head = pos + Vec3::Y * 0.9;
    let filter = world_solid_filter();
    under_roof.0 = spatial_query
        .cast_ray(head, Dir3::Y, 8.0, true, &filter)
        .map(|hit| head.y + hit.distance);
}

/// Automatically hides `CaveRoof` (when under a cave ceiling) or `DeckRoof` (when on a transport
/// lower deck underneath an upper canopy) so the high-angle camera sees cleanly inside.
fn update_roof_cutaway(
    under_roof: Res<PlayerUnderRoof>,
    local_player: Res<LocalPlayerEntity>,
    states: Query<&CharacterState>,
    mut roofs: Query<(&Name, &mut Visibility)>,
) {
    let on_transport = local_player
        .0
        .and_then(|e| states.get(e).ok())
        .is_some_and(|s| s.standing_on.is_some());

    let hide_cave = under_roof.0.is_some() && !on_transport;
    let hide_deck = under_roof.0.is_some() && on_transport;

    for (name, mut vis) in &mut roofs {
        let target = match name.as_str() {
            "CaveRoof" => {
                if hide_cave {
                    Visibility::Hidden
                } else {
                    Visibility::Inherited
                }
            }
            "DeckRoof" => {
                if hide_deck {
                    Visibility::Hidden
                } else {
                    Visibility::Inherited
                }
            }
            _ => continue,
        };
        if *vis != target {
            *vis = target;
        }
    }
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use super::*;
    use bevy::asset::LoadState;
    use bevy::gltf::GltfPlugin;
    use bevy::image::ImagePlugin;
    use bevy::world_serialization::WorldSerializationPlugin;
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

    #[test]
    fn north_cave_glb_loads_and_spawns_visual_meshes_from_resolved_assets_dir() {
        let assets_dir = mmo_sim::resolve_assets_dir();
        assert!(
            assets_dir.is_absolute(),
            "AssetPlugin::file_path must be absolute so Bevy ignores CARGO_MANIFEST_DIR; got {}",
            assets_dir.display()
        );

        let mut app = App::new();
        app.add_plugins((
            MinimalPlugins,
            AssetPlugin {
                file_path: assets_dir.to_string_lossy().into_owned(),
                ..default()
            },
            WorldSerializationPlugin,
            ImagePlugin::default(),
            GltfPlugin::default(),
        ))
        .init_asset::<Mesh>()
        .init_asset::<StandardMaterial>();

        app.finish();
        app.cleanup();

        let prop = WorldTerrainConfig::default()
            .static_props()
            .into_iter()
            .find(|p| p.name == "NorthCave")
            .expect("NorthCave static prop configured");

        let handle = app
            .world()
            .resource::<AssetServer>()
            .load(GltfAssetLabel::Scene(0).from_asset(prop.visual_asset));

        app.world_mut().spawn((
            Name::new(prop.name),
            WorldAssetRoot(handle.clone()),
            Transform::from_translation(prop.position)
                .with_rotation(Quat::from_rotation_y(prop.yaw)),
        ));

        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            app.update();
            let state = app
                .world()
                .resource::<AssetServer>()
                .get_load_state(handle.id());
            match state {
                Some(LoadState::Loaded) => break,
                Some(LoadState::Failed(err)) => {
                    panic!("failed to load cave visual asset: {err}");
                }
                _ => {
                    assert!(
                        Instant::now() < deadline,
                        "timed out waiting for cave.glb to load (state={state:?})"
                    );
                    std::thread::sleep(Duration::from_millis(10));
                }
            }
        }

        // Pump a couple more frames so WorldAssetSpawner instantiates child entities.
        app.update();
        app.update();

        let mut names_with_meshes = Vec::new();
        let mut all_names = Vec::new();
        {
            let world = app.world_mut();
            let mut q = world.query::<(&Name, Option<&Mesh3d>)>();
            for (name, mesh) in q.iter(world) {
                all_names.push(name.as_str().to_string());
                if mesh.is_some() {
                    names_with_meshes.push(name.as_str().to_string());
                }
            }
        }

        assert!(
            all_names.iter().any(|n| n == "CaveFloor"),
            "expected CaveFloor node in spawned cave scene; found {all_names:?}"
        );
        assert!(
            all_names.iter().any(|n| n == "CaveRoof"),
            "expected CaveRoof node in spawned cave scene; found {all_names:?}"
        );
        assert!(
            all_names.iter().any(|n| n == "CaveWalls"),
            "expected CaveWalls node in spawned cave scene; found {all_names:?}"
        );
        assert!(
            !names_with_meshes.is_empty(),
            "expected spawned cave primitives with Mesh3d; all names={all_names:?}"
        );
    }
}
