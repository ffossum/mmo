use std::collections::HashSet;

use bevy::asset::RenderAssetUsages;
use bevy::mesh::{Indices, PrimitiveTopology};
use bevy::prelude::*;
use mmo_protocol::{CHARACTER_HALF_HEIGHT, CharacterState};
use mmo_sim::{
    SpatialQuery, TerrainManifest, WorldTerrainConfig, ZoneManifest, world_solid_filter,
    world_static_filter,
};

use crate::characters::CharacterVisualSet;
use crate::net::{CombatInputSet, LocalPlayerEntity};
use crate::occlusion::OcclusionCutoutTarget;

/// Upward ray distance used to detect overhead roofs, upper stories, and tall gable ceilings
/// (e.g. looking straight up through an interior stairwell from Floor 1).
const ROOF_PROBE_MAX_DISTANCE: f32 = 12.0;
/// Downward ray distance used to determine which static building a remote upper-floor unit stands on.
const UNIT_FLOOR_PROBE_MAX_DISTANCE: f32 = 3.0;
/// Feet-elevation offset below a story's base `cut_y` where that story transitions in/out.
const STORY_CUTAWAY_LEAD_Y: f32 = 0.60;
/// Hysteresis half-band around `cut_y - STORY_CUTAWAY_LEAD_Y` to prevent flicker on stairs.
const STORY_CUTAWAY_HYSTERESIS_Y: f32 = 0.15;

/// System set in `Update` where overhead roof detection, multi-story building cutaway, and
/// upper-floor unit hiding run before character visuals, combat VFX, UI, and cursor aiming.
#[derive(SystemSet, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct RoofCutawaySet;

/// Tracks whether the local player is currently standing underneath an overhead static roof,
/// upper building story, or transport canopy, driving per-building multi-story cutaway,
/// upper-floor unit hiding, and indoor cursor raycast elevation.
#[derive(Resource, Debug, Default, Clone)]
pub struct PlayerUnderRoof {
    /// World Y of the lowest overhead ceiling/roof hit directly above the player's head.
    pub ceiling_y: Option<f32>,
    /// Name of the static prop whose ceiling is overhead (e.g. `"NorthCave"`, `"TwoStoryHouse"`),
    /// scoping multi-story cutaway strictly to the building the player is currently inside.
    pub prop_name: Option<String>,
    /// Local player's current feet world Y (`position.y - CHARACTER_HALF_HEIGHT`).
    pub player_feet_y: f32,
    /// Lowest world Y among currently hidden cutaway layers of `prop_name` (e.g. `3.15` on Floor 1
    /// of the Two-Story House, `6.60` on Floor 2, or `ceiling_y` inside North Cave).
    pub active_cutaway_y: Option<f32>,
    /// Simulation entities currently standing on a hidden upper floor/roof of `prop_name` that
    /// should be hidden visually (3D rig, floating HP bar, and enemy telegraph).
    pub hidden_sim_entities: HashSet<Entity>,
}

impl PlayerUnderRoof {
    /// Returns `true` when `sim_entity` is currently occluded on a cut-away upper floor/roof
    /// of the building the local player is inside.
    #[must_use]
    pub fn is_entity_hidden(&self, sim_entity: Entity) -> bool {
        self.hidden_sim_entities.contains(&sim_entity)
    }
}

/// Marker placed on each spawned static-prop visual root (`ZoneManifest::static_props`) so
/// descendant cutaway nodes (`CaveRoof`, `Cutaway_Y<meters>_<Label>`) resolve their owning
/// building name and world-space base Y elevation.
#[derive(Component, Debug, Clone)]
pub struct StaticPropVisual {
    pub name: String,
    pub base_y: f32,
}

/// Parses a glTF node name into its building-local cutaway base elevation in meters:
/// - `"CaveRoof"` -> `Some(0.0)` (always hides while inside that prop)
/// - `"Cutaway_Y<float>"` or `"Cutaway_Y<float>_<Label>"` -> `Some(<float>)`
///   (hides while inside that prop on any floor below that elevation)
#[must_use]
pub fn parse_cutaway_height(name: &str) -> Option<f32> {
    if name == "CaveRoof" {
        return Some(0.0);
    }
    let rest = name.strip_prefix("Cutaway_Y")?;
    let num_part = rest.split('_').next().unwrap_or(rest);
    let height = num_part.parse::<f32>().ok()?;
    height.is_finite().then_some(height)
}

/// Pure multi-story cutaway predicate with stair hysteresis.
///
/// - When `cut_y <= 0.0` (e.g. `CaveRoof`), hides whenever inside the prop.
/// - When `cut_y > 0.0` (e.g. `Cutaway_Y3.15_Story2`, `Cutaway_Y6.60_Roof`), hides while the
///   player's feet are below `cut_y - 0.60 m`, using a `±0.15 m` hysteresis band so standing
///   mid-staircase never flickers.
#[must_use]
pub fn should_hide_cutaway_layer(cut_y: f32, local_feet_y: f32, currently_hidden: bool) -> bool {
    if cut_y <= 0.0 {
        return true;
    }
    if currently_hidden {
        local_feet_y <= cut_y - STORY_CUTAWAY_LEAD_Y + STORY_CUTAWAY_HYSTERESIS_Y
    } else {
        local_feet_y < cut_y - STORY_CUTAWAY_LEAD_Y - STORY_CUTAWAY_HYSTERESIS_Y
    }
}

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
                (
                    detect_player_under_roof,
                    update_roof_cutaway,
                    update_hidden_cutaway_units,
                )
                    .chain()
                    .in_set(RoofCutawaySet)
                    .before(CharacterVisualSet)
                    .before(CombatInputSet),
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
                    OcclusionCutoutTarget,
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
            OcclusionCutoutTarget,
            Mesh3d(mesh),
            MeshMaterial3d(mat),
            Transform::from_translation(Vec3::from_array(obstacle.center)),
        ));
    }

    // Prepared 3D `.glb` static props placed identically to `mmo-sim`'s `.col.glb` colliders.
    for prop in &manifest.static_props {
        let scene_handle =
            asset_server.load(GltfAssetLabel::Scene(0).from_asset(prop.visual_asset.clone()));
        let prop_pos = prop.position_vec3();
        commands.spawn((
            Name::new(prop.name.clone()),
            OcclusionCutoutTarget,
            StaticPropVisual {
                name: prop.name.clone(),
                base_y: prop_pos.y,
            },
            WorldAssetRoot(scene_handle),
            Transform::from_translation(prop_pos)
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

/// Casts an upward ray from the local player's head to detect overhead cave ceilings, multi-story
/// floors/roofs, or ship decks, recording both the ceiling elevation and owning static prop name.
fn detect_player_under_roof(
    spatial_query: SpatialQuery,
    local_player: Res<LocalPlayerEntity>,
    states: Query<&CharacterState>,
    collider_names: Query<&Name>,
    mut under_roof: ResMut<PlayerUnderRoof>,
) {
    let Some(pos) = local_player
        .0
        .and_then(|e| states.get(e).ok())
        .map(|s| s.position)
    else {
        under_roof.ceiling_y = None;
        under_roof.prop_name = None;
        under_roof.player_feet_y = 0.0;
        return;
    };

    under_roof.player_feet_y = pos.y - CHARACTER_HALF_HEIGHT;
    let head = pos + Vec3::Y * 0.9;
    let filter = world_solid_filter();
    if let Some(hit) = spatial_query.cast_ray(head, Dir3::Y, ROOF_PROBE_MAX_DISTANCE, true, &filter)
    {
        under_roof.ceiling_y = Some(head.y + hit.distance);
        under_roof.prop_name = collider_names
            .get(hit.entity)
            .ok()
            .map(|n| n.as_str().to_string());
    } else {
        under_roof.ceiling_y = None;
        under_roof.prop_name = None;
    }
}

fn find_owning_static_prop<'a>(
    mut entity: Entity,
    parents: &Query<&ChildOf>,
    props: &'a Query<&StaticPropVisual>,
) -> Option<&'a StaticPropVisual> {
    loop {
        if let Ok(prop) = props.get(entity) {
            return Some(prop);
        }
        let Ok(child_of) = parents.get(entity) else {
            return None;
        };
        entity = child_of.parent();
    }
}

/// Automatically hides roofs and upper building stories above the local player so the high-angle
/// camera sees cleanly into caves, multi-story interiors, and lower ship decks:
/// - `DeckRoof`: hides while riding underneath a moving transport canopy.
/// - `CaveRoof` & `Cutaway_Y<meters>_<Label>`: scoped to the specific `StaticPropVisual` the
///   player is currently inside, hiding only layers above the player's current floor elevation.
fn update_roof_cutaway(
    mut under_roof: ResMut<PlayerUnderRoof>,
    local_player: Res<LocalPlayerEntity>,
    states: Query<&CharacterState>,
    parents: Query<&ChildOf>,
    static_props: Query<&StaticPropVisual>,
    mut cutaway_nodes: Query<(Entity, &Name, &mut Visibility)>,
) {
    let on_transport = local_player
        .0
        .and_then(|e| states.get(e).ok())
        .is_some_and(|s| s.standing_on.is_some());

    let inside_static_prop = (!on_transport && under_roof.ceiling_y.is_some())
        .then_some(under_roof.prop_name.clone())
        .flatten();
    let hide_deck = under_roof.ceiling_y.is_some() && on_transport;

    let mut min_hidden_cut_y: Option<f32> = None;

    for (entity, name, mut vis) in &mut cutaway_nodes {
        let target = if name.as_str() == "DeckRoof" {
            if hide_deck {
                Visibility::Hidden
            } else {
                Visibility::Inherited
            }
        } else if let Some(cut_y) = parse_cutaway_height(name.as_str()) {
            let hide = match (
                inside_static_prop.as_deref(),
                find_owning_static_prop(entity, &parents, &static_props),
            ) {
                (Some(active_prop), Some(owner)) if owner.name == active_prop => {
                    let local_feet_y = under_roof.player_feet_y - owner.base_y;
                    let should_hide =
                        should_hide_cutaway_layer(cut_y, local_feet_y, *vis == Visibility::Hidden);
                    if should_hide {
                        let world_cut_y = if cut_y > 0.0 {
                            Some(owner.base_y + cut_y)
                        } else {
                            under_roof.ceiling_y
                        };
                        if let Some(wy) = world_cut_y {
                            min_hidden_cut_y =
                                Some(min_hidden_cut_y.map_or(wy, |prev| prev.min(wy)));
                        }
                    }
                    should_hide
                }
                // Fallback for standalone cutaway meshes in tests without a StaticPropVisual parent.
                (Some(_), None) if cut_y <= 0.0 => {
                    if let Some(cy) = under_roof.ceiling_y {
                        min_hidden_cut_y = Some(min_hidden_cut_y.map_or(cy, |prev| prev.min(cy)));
                    }
                    true
                }
                _ => false,
            };
            if hide {
                Visibility::Hidden
            } else {
                Visibility::Inherited
            }
        } else {
            continue;
        };

        if *vis != target {
            *vis = target;
        }
    }

    under_roof.active_cutaway_y = min_hidden_cut_y;
}

/// Identifies remote units standing on a cut-away upper floor or rooftop of the specific building
/// the local player is currently inside, so upper-floor NPCs/players hide cleanly without ever
/// hiding outdoor hill monsters or units on other structures.
fn update_hidden_cutaway_units(
    spatial_query: SpatialQuery,
    local_player: Res<LocalPlayerEntity>,
    collider_names: Query<&Name>,
    units: Query<(Entity, &CharacterState)>,
    mut under_roof: ResMut<PlayerUnderRoof>,
) {
    let under_roof = &mut *under_roof;
    under_roof.hidden_sim_entities.clear();

    let (Some(cut_world_y), Some(active_prop)) =
        (under_roof.active_cutaway_y, under_roof.prop_name.as_deref())
    else {
        return;
    };

    let static_filter = world_static_filter();
    let hide_feet_threshold = cut_world_y - 0.15;

    for (entity, state) in &units {
        if Some(entity) == local_player.0 || state.standing_on.is_some() {
            continue;
        }
        let unit_feet_y = state.position.y - CHARACTER_HALF_HEIGHT;
        if unit_feet_y < hide_feet_threshold {
            continue;
        }

        // Confirm the elevated unit actually stands on/above this same building (not an outdoor hill).
        if let Some(hit) = spatial_query.cast_ray(
            state.position,
            Dir3::NEG_Y,
            UNIT_FLOOR_PROBE_MAX_DISTANCE,
            true,
            &static_filter,
        ) && collider_names
            .get(hit.entity)
            .is_ok_and(|n| n.as_str() == active_prop)
        {
            under_roof.hidden_sim_entities.insert(entity);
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

    #[test]
    fn parse_cutaway_height_and_multi_story_hysteresis_work_cleanly() {
        assert_eq!(parse_cutaway_height("CaveRoof"), Some(0.0));
        assert_eq!(parse_cutaway_height("Cutaway_Y3.15_Story2"), Some(3.15));
        assert_eq!(parse_cutaway_height("Cutaway_Y6.60_Roof"), Some(6.6));
        assert_eq!(parse_cutaway_height("Cutaway_Y10.5"), Some(10.5));
        assert_eq!(parse_cutaway_height("HouseFloor1"), None);
        assert_eq!(parse_cutaway_height("DeckRoof"), None);

        // CaveRoof (cut_y = 0.0) always hides while inside the cave.
        assert!(should_hide_cutaway_layer(0.0, 0.0, false));
        assert!(should_hide_cutaway_layer(0.0, 2.0, true));

        // Story 2 (cut_y = 3.15): hide when feet < 2.40, reveal when feet > 2.70.
        assert!(should_hide_cutaway_layer(3.15, 0.0, false));
        assert!(should_hide_cutaway_layer(3.15, 2.35, false));
        assert!(should_hide_cutaway_layer(3.15, 2.60, true)); // hysteresis keeps hidden climbing up
        assert!(!should_hide_cutaway_layer(3.15, 2.75, true)); // pops in near top of stairs
        assert!(!should_hide_cutaway_layer(3.15, 3.40, false)); // fully visible on Floor 2
        assert!(!should_hide_cutaway_layer(3.15, 2.50, false)); // hysteresis keeps visible descending
        assert!(should_hide_cutaway_layer(3.15, 2.35, false)); // hides again back toward Floor 1

        // Roof (cut_y = 6.60): stays hidden on both Floor 1 (0.0) and Floor 2 (3.40).
        assert!(should_hide_cutaway_layer(6.60, 0.0, false));
        assert!(should_hide_cutaway_layer(6.60, 3.40, false));
    }

    #[test]
    fn two_story_house_glb_loads_and_applies_per_story_cutaway() {
        let assets_dir = mmo_sim::resolve_assets_dir();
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
        .init_asset::<StandardMaterial>()
        .init_resource::<PlayerUnderRoof>()
        .init_resource::<LocalPlayerEntity>()
        .add_systems(Update, update_roof_cutaway);

        app.finish();
        app.cleanup();

        let prop = WorldTerrainConfig::default()
            .static_props()
            .into_iter()
            .find(|p| p.name == "TwoStoryHouse")
            .expect("TwoStoryHouse static prop configured in zone_01/zone.ron");

        let handle = app
            .world()
            .resource::<AssetServer>()
            .load(GltfAssetLabel::Scene(0).from_asset(prop.visual_asset));

        app.world_mut().spawn((
            Name::new(prop.name.clone()),
            StaticPropVisual {
                name: prop.name,
                base_y: prop.position.y,
            },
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
                    panic!("failed to load house visual asset: {err}");
                }
                _ => {
                    assert!(
                        Instant::now() < deadline,
                        "timed out waiting for house.glb to load (state={state:?})"
                    );
                    std::thread::sleep(Duration::from_millis(10));
                }
            }
        }
        app.update();
        app.update();

        let vis_of = |world: &mut World, target_name: &str| -> Visibility {
            let mut q = world.query::<(&Name, &Visibility)>();
            q.iter(world)
                .find(|(n, _)| n.as_str() == target_name)
                .map(|(_, v)| *v)
                .unwrap_or_else(|| panic!("expected node '{target_name}' in house.glb"))
        };

        // 1. Outdoors -> Floor 1, Story 2, and Roof are all visible.
        assert_eq!(
            vis_of(app.world_mut(), "HouseFloor1"),
            Visibility::Inherited
        );
        assert_eq!(
            vis_of(app.world_mut(), "Cutaway_Y3.15_Story2"),
            Visibility::Inherited
        );
        assert_eq!(
            vis_of(app.world_mut(), "Cutaway_Y6.60_Roof"),
            Visibility::Inherited
        );

        // 2. Inside TwoStoryHouse on Floor 1 (feet_y = 0.0) -> Story 2 & Roof both hidden!
        *app.world_mut().resource_mut::<PlayerUnderRoof>() = PlayerUnderRoof {
            ceiling_y: Some(3.15),
            prop_name: Some("TwoStoryHouse".to_string()),
            player_feet_y: 0.0,
            ..default()
        };
        app.update();
        assert_eq!(
            vis_of(app.world_mut(), "HouseFloor1"),
            Visibility::Inherited
        );
        assert_eq!(
            vis_of(app.world_mut(), "Cutaway_Y3.15_Story2"),
            Visibility::Hidden
        );
        assert_eq!(
            vis_of(app.world_mut(), "Cutaway_Y6.60_Roof"),
            Visibility::Hidden
        );

        // 3. Inside TwoStoryHouse on Floor 2 (feet_y = 3.40) -> Story 2 visible, Roof still hidden!
        *app.world_mut().resource_mut::<PlayerUnderRoof>() = PlayerUnderRoof {
            ceiling_y: Some(8.6),
            prop_name: Some("TwoStoryHouse".to_string()),
            player_feet_y: 3.40,
            ..default()
        };
        app.update();
        assert_eq!(
            vis_of(app.world_mut(), "Cutaway_Y3.15_Story2"),
            Visibility::Inherited
        );
        assert_eq!(
            vis_of(app.world_mut(), "Cutaway_Y6.60_Roof"),
            Visibility::Hidden
        );

        // 4. Inside a DIFFERENT prop (NorthCave) -> TwoStoryHouse keeps both Story 2 and Roof visible!
        *app.world_mut().resource_mut::<PlayerUnderRoof>() = PlayerUnderRoof {
            ceiling_y: Some(4.0),
            prop_name: Some("NorthCave".to_string()),
            player_feet_y: 0.0,
            ..default()
        };
        app.update();
        assert_eq!(
            vis_of(app.world_mut(), "Cutaway_Y3.15_Story2"),
            Visibility::Inherited
        );
        assert_eq!(
            vis_of(app.world_mut(), "Cutaway_Y6.60_Roof"),
            Visibility::Inherited
        );
    }

    #[test]
    fn upper_floor_units_hide_from_floor_1_and_reappear_on_floor_2_while_outdoor_hills_stay_visible()
     {
        use bevy::time::TimeUpdateStrategy;
        use mmo_sim::{DEFAULT_WORLD_SEED, MmoSimPlugin};

        let mut app = App::new();
        app.add_plugins((
            MinimalPlugins,
            MmoSimPlugin {
                world_seed: DEFAULT_WORLD_SEED,
            },
        ))
        .init_resource::<PlayerUnderRoof>()
        .init_resource::<LocalPlayerEntity>()
        .add_systems(
            Update,
            (
                detect_player_under_roof,
                update_roof_cutaway,
                update_hidden_cutaway_units,
            )
                .chain(),
        );
        let fixed_step = app.world().resource::<Time<Fixed>>().timestep();
        app.insert_resource(TimeUpdateStrategy::ManualDuration(fixed_step));
        app.finish();
        app.cleanup();
        app.update();
        app.update();

        // Spawn lightweight TwoStoryHouse visual cutaway hierarchy matching house.glb.
        let house_root = app
            .world_mut()
            .spawn((
                Name::new("TwoStoryHouse"),
                StaticPropVisual {
                    name: "TwoStoryHouse".to_string(),
                    base_y: 0.0,
                },
                Visibility::Inherited,
            ))
            .id();
        let story2 = app
            .world_mut()
            .spawn((Name::new("Cutaway_Y3.15_Story2"), Visibility::Inherited))
            .id();
        let roof = app
            .world_mut()
            .spawn((Name::new("Cutaway_Y6.60_Roof"), Visibility::Inherited))
            .id();
        app.world_mut()
            .entity_mut(house_root)
            .add_children(&[story2, roof]);

        // Local player, upstairs Defias Bruiser on Floor 2 (y=3.40), and outdoor Timber Wolf on west hills (y=5.11).
        let local_player = app
            .world_mut()
            .spawn(CharacterState::standing_at(13.55, 0.0, 2.5, 0.0))
            .id();
        app.world_mut().resource_mut::<LocalPlayerEntity>().0 = Some(local_player);

        let upstairs_bruiser = app
            .world_mut()
            .spawn(CharacterState::standing_at(18.5, 3.40, 1.0, 0.0))
            .id();
        let hill_wolf = app
            .world_mut()
            .spawn(CharacterState::standing_at(-22.0, 5.11, -6.0, 0.0))
            .id();

        // 1. Standing pressed up against the exterior West wall -> outdoors, nothing cut away or hidden!
        app.update();
        {
            let under = app.world().resource::<PlayerUnderRoof>();
            assert_eq!(under.ceiling_y, None);
            assert_eq!(under.active_cutaway_y, None);
            assert!(!under.is_entity_hidden(upstairs_bruiser));
            assert!(!under.is_entity_hidden(hill_wolf));
        }
        assert_eq!(
            *app.world().get::<Visibility>(story2).unwrap(),
            Visibility::Inherited
        );

        // 2. Step inside Floor 1 -> Story 2 & Roof cut away, upstairs Bruiser HIDDEN, hill Wolf VISIBLE!
        *app.world_mut()
            .get_mut::<CharacterState>(local_player)
            .unwrap() = CharacterState::standing_at(18.5, 0.0, 0.0, 0.0);
        app.update();
        {
            let under = app.world().resource::<PlayerUnderRoof>();
            assert_eq!(under.prop_name.as_deref(), Some("TwoStoryHouse"));
            assert_eq!(under.active_cutaway_y, Some(3.15));
            assert!(
                under.is_entity_hidden(upstairs_bruiser),
                "Defias Bruiser on Floor 2 must be hidden while local player is on Floor 1"
            );
            assert!(
                !under.is_entity_hidden(hill_wolf),
                "outdoor Timber Wolf on higher western hill must NOT be hidden while indoors"
            );
        }

        // 3. Climb onto Floor 2 -> Story 2 & upstairs Bruiser REAPPEAR while Roof stays hidden!
        *app.world_mut()
            .get_mut::<CharacterState>(local_player)
            .unwrap() = CharacterState::standing_at(18.5, 3.40, 0.0, 0.0);
        app.update();
        {
            let under = app.world().resource::<PlayerUnderRoof>();
            assert_eq!(under.prop_name.as_deref(), Some("TwoStoryHouse"));
            assert_eq!(under.active_cutaway_y, Some(6.60));
            assert!(
                !under.is_entity_hidden(upstairs_bruiser),
                "Defias Bruiser on Floor 2 must reappear once local player reaches Floor 2"
            );
            assert!(!under.is_entity_hidden(hill_wolf));
        }
        assert_eq!(
            *app.world().get::<Visibility>(story2).unwrap(),
            Visibility::Inherited
        );
        assert_eq!(
            *app.world().get::<Visibility>(roof).unwrap(),
            Visibility::Hidden
        );
    }
}
