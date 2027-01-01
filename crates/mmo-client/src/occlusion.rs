//! Camera-to-player circular wall occlusion cutout (`ExtendedMaterial<StandardMaterial, ...>`).
//!
//! Upgrades static obstacles, `.glb` props (houses, caves), and moving transports to a PBR
//! material extension that smoothly opens a dithered semi-transparent circular window around the
//! local player whenever an obstacle blocks the camera's sightline—preserving solid shadows and
//! zero transparent sorting artifacts on the opaque pipeline.

use std::collections::HashMap;

use bevy::asset::RenderAssetUsages;
use bevy::pbr::{ExtendedMaterial, MaterialExtension};
use bevy::prelude::*;
use bevy::render::render_resource::{AsBindGroup, BufferUsages};
use bevy::render::storage::ShaderBuffer;
use bevy::shader::ShaderRef;
use mmo_protocol::CHARACTER_HALF_HEIGHT;
use mmo_sim::{SpatialQuery, SpatialQueryFilter, world_solid_filter};

use crate::camera::{CameraTransformSet, OrbitCamera};
use crate::characters::{CharacterVisual, CharacterVisualSet};
use crate::world::{PlayerUnderRoof, RoofCutawaySet};

const OCCLUSION_SHADER_ASSET: &str = "shaders/occlusion_cutout.wesl";

/// Inner world radius (m) at player depth where wall opacity reaches `CUTOUT_MIN_OPACITY`.
const CUTOUT_INNER_RADIUS: f32 = 1.35;
/// Outer world radius (m) at player depth where wall opacity feathers back to `1.0` (opaque).
const CUTOUT_OUTER_RADIUS: f32 = 2.35;
/// Wall opacity inside the inner core (`0.20` = 20% visible semi-transparent dither).
const CUTOUT_MIN_OPACITY: f32 = 0.20;
/// Fade-in rate (1 / 0.14 s) when an obstruction enters the camera-to-player sightline.
const CUTOUT_FADE_IN_SPEED: f32 = 7.0;
/// Fade-out rate (1 / 0.18 s) when the sightline becomes unobstructed again.
const CUTOUT_FADE_OUT_SPEED: f32 = 5.5;
/// Margin in front of the player along the camera ray where occlusion counts (avoids self/behind hits).
const OCCLUSION_PLAYER_MARGIN: f32 = 0.45;

/// Marker placed on world geometry roots (obstacles, buildings, caves, transports) whose
/// `StandardMaterial` meshes should automatically upgrade to `OcclusionCutoutMaterial`.
#[derive(Component, Debug, Default, Clone, Copy)]
pub struct OcclusionCutoutTarget;

/// Packs the 8-float (32-byte) payload written in place into the shared GPU `ShaderBuffer`
/// matching `OcclusionCutoutUniform` in `assets/shaders/occlusion_cutout.wesl`.
#[must_use]
pub fn pack_cutout_buffer_data(chest: Vec3, feet_y: f32, strength: f32) -> [f32; 8] {
    [
        chest.x,
        chest.y,
        chest.z,
        feet_y,
        CUTOUT_INNER_RADIUS,
        CUTOUT_OUTER_RADIUS,
        CUTOUT_MIN_OPACITY,
        strength,
    ]
}

/// PBR `MaterialExtension` adding a depth-guarded circular dither cutout around the local player.
///
/// All upgraded materials share a single fixed-size 32-byte `Handle<ShaderBuffer>` so per-frame
/// updates perform one `queue.write_buffer` with **zero** material bind-group rebuilds.
#[derive(Asset, AsBindGroup, Reflect, Debug, Clone)]
pub struct OcclusionCutoutExt {
    #[storage(100, read_only)]
    pub params_buffer: Handle<ShaderBuffer>,
}

impl MaterialExtension for OcclusionCutoutExt {
    fn fragment_shader() -> ShaderRef {
        OCCLUSION_SHADER_ASSET.into()
    }
}

/// Extended PBR material type used by all occludable world walls, buildings, caves, and ships.
pub type OcclusionCutoutMaterial = ExtendedMaterial<StandardMaterial, OcclusionCutoutExt>;

/// Caches the single shared GPU buffer, upgraded `StandardMaterial -> OcclusionCutoutMaterial`
/// handles (preserving material sharing across meshes), and the smoothed cutout fade state.
#[derive(Resource, Debug, Default)]
struct OcclusionCutoutState {
    shared_buffer: Option<Handle<ShaderBuffer>>,
    upgraded_materials: HashMap<AssetId<StandardMaterial>, Handle<OcclusionCutoutMaterial>>,
    current_strength: f32,
}

impl OcclusionCutoutState {
    fn ensure_shared_buffer(&mut self, buffers: &mut Assets<ShaderBuffer>) -> Handle<ShaderBuffer> {
        if let Some(ref handle) = self.shared_buffer {
            return handle.clone();
        }
        let initial = pack_cutout_buffer_data(Vec3::ZERO, 0.0, 0.0);
        let mut buf = ShaderBuffer::new(initial.to_vec(), RenderAssetUsages::default());
        buf.buffer_usage = BufferUsages::STORAGE | BufferUsages::COPY_DST;
        let handle = buffers.add(buf);
        self.shared_buffer = Some(handle.clone());
        handle
    }
}

/// Client-only plugin providing smooth semi-transparent circular wall cutaways whenever an
/// obstacle blocks the camera's view of the local player.
pub struct OcclusionCutoutPlugin;

impl Plugin for OcclusionCutoutPlugin {
    fn build(&self, app: &mut App) {
        app.add_plugins(MaterialPlugin::<OcclusionCutoutMaterial>::default())
            .init_resource::<OcclusionCutoutState>()
            .add_systems(
                Update,
                (
                    upgrade_occludable_materials,
                    update_occlusion_cutout_uniforms
                        .after(RoofCutawaySet)
                        .after(CharacterVisualSet)
                        .after(CameraTransformSet),
                ),
            );
    }
}

/// Pure helper advancing smoothed cutout fade strength (`0.0` = clear, `1.0` = active cutout).
#[must_use]
pub fn step_cutout_strength(current: f32, is_occluded: bool, dt: f32) -> f32 {
    if is_occluded {
        (current + CUTOUT_FADE_IN_SPEED * dt).clamp(0.0, 1.0)
    } else {
        (current - CUTOUT_FADE_OUT_SPEED * dt).clamp(0.0, 1.0)
    }
}

/// Checks whether any *visible* solid world surface blocks the sightline from `cam_pos` to
/// `player_pos` (sampling chest & head targets), piercing through any already-hidden roofs or
/// upper stories above `indoor_cutaway_y` so hidden ceilings never falsely trigger wall cutout.
#[must_use]
pub fn is_player_occluded_from_camera(
    cam_pos: Vec3,
    player_pos: Vec3,
    indoor_cutaway_y: Option<f32>,
    spatial_query: &SpatialQuery,
    filter: &SpatialQueryFilter,
) -> bool {
    let player_feet_y = player_pos.y - CHARACTER_HALF_HEIGHT;
    let sample_targets = [
        player_pos + Vec3::Y * 0.20, // chest center
        player_pos + Vec3::Y * 0.65, // upper torso / head
    ];

    sample_targets.iter().any(|&target| {
        ray_hits_visible_obstruction(
            cam_pos,
            target,
            player_feet_y,
            indoor_cutaway_y,
            spatial_query,
            filter,
        )
    })
}

fn ray_hits_visible_obstruction(
    cam_pos: Vec3,
    target: Vec3,
    player_feet_y: f32,
    indoor_cutaway_y: Option<f32>,
    spatial_query: &SpatialQuery,
    filter: &SpatialQueryFilter,
) -> bool {
    const MAX_HITS: usize = 16;
    const STEP_EPSILON: f32 = 0.03;

    let delta = target - cam_pos;
    let total_len = delta.length();
    let max_dist = total_len - OCCLUSION_PLAYER_MARGIN;
    if max_dist <= 0.25 {
        return false;
    }
    let Ok(dir) = Dir3::new(delta / total_len) else {
        return false;
    };

    let mut traveled = 0.0_f32;
    for _ in 0..MAX_HITS {
        let remaining = max_dist - traveled;
        if remaining <= STEP_EPSILON {
            break;
        }
        let origin = cam_pos + *dir * traveled;
        let Some(hit) = spatial_query.cast_ray(origin, dir, remaining, false, filter) else {
            return false;
        };

        let total_dist = traveled + hit.distance;
        let hit_point = cam_pos + *dir * total_dist;

        let hidden_by_roof_cutaway = indoor_cutaway_y.is_some_and(|max_y| {
            hit_point.y > max_y || hit.normal.y < -0.25 || dir.dot(hit.normal) > 0.0
        });
        let below_feet = hit_point.y <= player_feet_y + 0.15;

        if !hidden_by_roof_cutaway && !below_feet {
            return true;
        }

        traveled = total_dist + STEP_EPSILON;
    }

    false
}

fn has_cutout_target_ancestor(
    mut entity: Entity,
    targets: &Query<(), With<OcclusionCutoutTarget>>,
    parents: &Query<&ChildOf>,
) -> bool {
    loop {
        if targets.contains(entity) {
            return true;
        }
        let Ok(child_of) = parents.get(entity) else {
            return false;
        };
        entity = child_of.parent();
    }
}

/// Automatically swaps `MeshMaterial3d<StandardMaterial>` to `MeshMaterial3d<OcclusionCutoutMaterial>`
/// on any entity carrying (or descending from) `OcclusionCutoutTarget` once its material is loaded.
#[allow(clippy::too_many_arguments)]
fn upgrade_occludable_materials(
    mut commands: Commands,
    mut state: ResMut<OcclusionCutoutState>,
    mut shader_buffers: ResMut<Assets<ShaderBuffer>>,
    std_materials: Res<Assets<StandardMaterial>>,
    mut ext_materials: ResMut<Assets<OcclusionCutoutMaterial>>,
    targets: Query<(), With<OcclusionCutoutTarget>>,
    parents: Query<&ChildOf>,
    candidates: Query<(Entity, &MeshMaterial3d<StandardMaterial>)>,
) {
    for (entity, std_mat_handle) in &candidates {
        if !has_cutout_target_ancestor(entity, &targets, &parents) {
            continue;
        }
        let std_id = std_mat_handle.0.id();
        let ext_handle = if let Some(cached) = state.upgraded_materials.get(&std_id) {
            cached.clone()
        } else {
            let Some(base_mat) = std_materials.get(std_id) else {
                continue;
            };
            let params_buffer = state.ensure_shared_buffer(&mut shader_buffers);
            let created = ext_materials.add(ExtendedMaterial {
                base: base_mat.clone(),
                extension: OcclusionCutoutExt { params_buffer },
            });
            state.upgraded_materials.insert(std_id, created.clone());
            created
        };

        commands
            .entity(entity)
            .remove::<MeshMaterial3d<StandardMaterial>>()
            .insert(MeshMaterial3d(ext_handle));
    }
}

fn update_occlusion_cutout_uniforms(
    time: Res<Time>,
    spatial_query: SpatialQuery,
    under_roof: Option<Res<PlayerUnderRoof>>,
    mut state: ResMut<OcclusionCutoutState>,
    cameras: Query<&Transform, With<OrbitCamera>>,
    visuals: Query<(&CharacterVisual, &Transform)>,
    mut shader_buffers: ResMut<Assets<ShaderBuffer>>,
) {
    let Ok(cam_tf) = cameras.single() else {
        return;
    };
    let Some(player_pos) = visuals
        .iter()
        .find(|(v, _)| v.is_local)
        .map(|(_, tf)| tf.translation)
    else {
        return;
    };

    // Use the exact lowest hidden cutaway surface elevation (e.g. `3.15m` on Floor 1, `6.60m` on
    // Floor 2) so hidden upper stories/roofs are pierced while ALL visible walls of the current
    // story (all the way up to the ceiling) still trigger the circular wall cutout.
    let indoor_cutaway_y = under_roof
        .as_deref()
        .and_then(|u| u.active_cutaway_y.or(u.ceiling_y))
        .map(|cut_y| cut_y - 0.05);

    let filter = world_solid_filter();
    let occluded = is_player_occluded_from_camera(
        cam_tf.translation,
        player_pos,
        indoor_cutaway_y,
        &spatial_query,
        &filter,
    );

    let prev_strength = state.current_strength;
    let next_strength = step_cutout_strength(prev_strength, occluded, time.delta_secs());
    state.current_strength = next_strength;

    // Skip writing the GPU buffer when cutout has stayed completely inactive (`0.0`).
    if prev_strength == 0.0 && next_strength == 0.0 {
        return;
    }

    let Some(ref buf_handle) = state.shared_buffer else {
        return;
    };
    let Some(mut buf) = shader_buffers.get_mut(buf_handle) else {
        return;
    };

    // Mutate the fixed 32-byte buffer in place -> Bevy performs a single `queue.write_buffer`
    // without invalidating or rebuilding any material bind groups!
    let chest = player_pos + Vec3::Y * 0.25;
    let feet_y = player_pos.y - CHARACTER_HALF_HEIGHT;
    let payload = pack_cutout_buffer_data(chest, feet_y, next_strength);
    if let Some(dst) = buf.cast_slice_mut::<f32>()
        && dst.len() == payload.len()
    {
        dst.copy_from_slice(&payload);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use bevy::time::TimeUpdateStrategy;
    use mmo_sim::{DEFAULT_WORLD_SEED, MmoSimPlugin};

    #[test]
    fn cutout_strength_fades_smoothly_and_clamps() {
        let mut s = 0.0;
        s = step_cutout_strength(s, true, 0.05);
        assert!(s > 0.0 && s < 1.0);
        s = step_cutout_strength(s, true, 1.0);
        assert_eq!(s, 1.0);

        s = step_cutout_strength(s, false, 0.05);
        assert!(s > 0.0 && s < 1.0);
        s = step_cutout_strength(s, false, 1.0);
        assert_eq!(s, 0.0);
    }

    #[test]
    fn occlusion_detection_detects_walls_and_ignores_hidden_ceilings() {
        let mut app = App::new();
        app.add_plugins((
            MinimalPlugins,
            MmoSimPlugin {
                world_seed: DEFAULT_WORLD_SEED,
            },
        ));
        let fixed_step = app.world().resource::<Time<Fixed>>().timestep();
        app.insert_resource(TimeUpdateStrategy::ManualDuration(fixed_step));
        app.finish();
        app.cleanup();
        app.update();
        app.update();

        #[derive(Resource, Default)]
        struct Results {
            open_plaza: bool,
            behind_east_wall: bool,
            house_floor1_center: bool,
            house_floor1_behind_wall: bool,
        }
        app.init_resource::<Results>();

        app.add_systems(Update, |sq: SpatialQuery, mut out: ResMut<Results>| {
            let filter = world_solid_filter();

            // 1. Open central plaza -> unobstructed.
            let plaza_player = Vec3::new(0.0, CHARACTER_HALF_HEIGHT, 0.0);
            let plaza_cam = plaza_player + Vec3::new(0.0, 11.0, 9.5);
            out.open_plaza =
                is_player_occluded_from_camera(plaza_cam, plaza_player, None, &sq, &filter);

            // 2. Standing just east of EastBlockingWall (x in [8..10], y in [0..4], z in [-4..4])
            //    with camera west of the wall looking east -> occluded!
            let behind_wall_player = Vec3::new(10.8, CHARACTER_HALF_HEIGHT, 0.0);
            let west_cam = Vec3::new(4.0, 6.0, 0.0);
            out.behind_east_wall =
                is_player_occluded_from_camera(west_cam, behind_wall_player, None, &sq, &filter);

            // 3. Center of TwoStoryHouse Floor 1 with active_cutaway_y = 3.10 -> hidden Roof/Floor 2
            //    must NOT falsely report occlusion!
            let f1_center = Vec3::new(18.5, CHARACTER_HALF_HEIGHT, 0.0);
            let f1_cam = f1_center + Vec3::new(-9.0, 11.0, 0.0);
            let f1_cutaway = Some(3.15 - 0.05);
            out.house_floor1_center =
                is_player_occluded_from_camera(f1_cam, f1_center, f1_cutaway, &sq, &filter);

            // 4. Inside TwoStoryHouse Floor 1 behind the solid section of the south Floor 1 wall
            //    (x = 16.0 is clear of the centered south window; wall sits at z = +4.65..+5.0)
            //    with camera looking from the south (+Z) hitting the upper Floor 1 wall (~2.3m) -> occluded!
            let f1_south_wall_player = Vec3::new(16.0, CHARACTER_HALF_HEIGHT, 3.8);
            let south_cam = f1_south_wall_player + Vec3::new(0.0, 6.0, 6.5);
            out.house_floor1_behind_wall = is_player_occluded_from_camera(
                south_cam,
                f1_south_wall_player,
                f1_cutaway,
                &sq,
                &filter,
            );
        });
        app.update();

        let res = app.world().resource::<Results>();
        assert!(!res.open_plaza, "open plaza must not trigger wall cutout");
        assert!(
            res.behind_east_wall,
            "EastBlockingWall between camera and player must trigger wall cutout"
        );
        assert!(
            !res.house_floor1_center,
            "hidden Roof/Floor 2 above Floor 1 center must NOT falsely trigger wall cutout"
        );
        assert!(
            res.house_floor1_behind_wall,
            "Floor 1 interior wall between camera and player must trigger wall cutout"
        );
    }

    #[test]
    fn upgrade_occludable_materials_replaces_marked_descendants_and_skips_unmarked() {
        let mut app = App::new();
        app.add_plugins((MinimalPlugins, AssetPlugin::default()))
            .init_asset::<ShaderBuffer>()
            .init_asset::<StandardMaterial>()
            .init_asset::<OcclusionCutoutMaterial>()
            .init_resource::<OcclusionCutoutState>()
            .add_systems(Update, upgrade_occludable_materials);
        app.finish();
        app.cleanup();

        let shared_mat = app
            .world_mut()
            .resource_mut::<Assets<StandardMaterial>>()
            .add(StandardMaterial::from_color(Color::srgb(0.6, 0.5, 0.4)));

        // Marked parent with child mesh (mirrors glTF prop scene hierarchy).
        let prop_root = app.world_mut().spawn(OcclusionCutoutTarget).id();
        let wall_child = app
            .world_mut()
            .spawn(MeshMaterial3d(shared_mat.clone()))
            .id();
        app.world_mut().entity_mut(prop_root).add_child(wall_child);

        // Unmarked entity (e.g. terrain or character) must keep StandardMaterial untouched.
        let terrain = app
            .world_mut()
            .spawn(MeshMaterial3d(shared_mat.clone()))
            .id();

        app.update();

        assert!(
            app.world()
                .get::<MeshMaterial3d<OcclusionCutoutMaterial>>(wall_child)
                .is_some(),
            "descendant of OcclusionCutoutTarget must upgrade to OcclusionCutoutMaterial"
        );
        assert!(
            app.world()
                .get::<MeshMaterial3d<StandardMaterial>>(wall_child)
                .is_none(),
            "upgraded mesh must remove StandardMaterial handle"
        );
        assert!(
            app.world()
                .get::<MeshMaterial3d<StandardMaterial>>(terrain)
                .is_some(),
            "unmarked entity must keep its original StandardMaterial"
        );
    }

    #[test]
    fn occlusion_cutout_wesl_shader_file_exists_and_uses_material_bind_group() {
        let path = mmo_sim::resolve_asset_path(OCCLUSION_SHADER_ASSET);
        let src = std::fs::read_to_string(&path)
            .unwrap_or_else(|err| panic!("failed to read {}: {err}", path.display()));
        assert!(src.contains("@group(constants::MATERIAL_BIND_GROUP) @binding(100)"));
        assert!(src.contains("var<storage, read> cutout"));
        assert!(src.contains("interleaved_gradient_noise"));
        assert!(src.contains("discard;"));
    }
}
